"""Deterministic PNG views of the model for the AI and for thumbnails.

Choice: a numpy z-buffer rasteriser over the tessellation that already exists for the viewer,
with Pillow only for PNG encoding and the caption text.

Why not the alternatives: build123d's hidden-line SVG projection gives line drawings without
shading (a vision model cannot tell a boss from a pocket), needs an SVG rasteriser on top and
its hidden-line pass takes seconds on filleted parts; OpenGL, VTK and pyrender need a GPU, a
display or a system Mesa; matplotlib's 3D plots sort whole polygons instead of pixels, so
concave parts render wrongly, and it writes a config directory. The rasteriser here has exact
per-pixel depth, no dependency beyond numpy and Pillow, reads and writes no files, and renders
a typical part (tens of thousands of triangles, 768 px) well under a second per view.

What a view shows: orthographic projection, smooth-shaded faces in the part colours, the
B-rep edges that are visible (depth-tested), an outline wherever depth or part changes, the
bounding box with its three dimensions, an axis triad, and a caption with the view name, the
box size in millimetres and a colour legend of the parts.

The same input gives the same bytes: no randomness, no timestamps in the PNG.
"""

from __future__ import annotations

import io
from dataclasses import dataclass

import numpy as np
from PIL import Image, ImageDraw, ImageFont

from .tessellate import PartMesh

SUPERSAMPLE = 2
BACKGROUND = (255, 255, 255)
EDGE_COLOR = np.array([24, 24, 28], dtype=np.uint8)
BOX_COLOR = (150, 150, 158)
TEXT_COLOR = (20, 20, 24)
AXIS_COLORS = {"X": (200, 40, 40), "Y": (30, 140, 50), "Z": (40, 70, 200)}
CHUNK_PIXELS = 1_000_000

# name -> (direction from the model towards the camera, up vector)
VIEWS: dict[str, tuple[tuple[float, float, float], tuple[float, float, float]]] = {
    "iso": ((1.0, -1.0, 1.0), (0.0, 0.0, 1.0)),
    "front": ((0.0, -1.0, 0.0), (0.0, 0.0, 1.0)),
    "back": ((0.0, 1.0, 0.0), (0.0, 0.0, 1.0)),
    "right": ((1.0, 0.0, 0.0), (0.0, 0.0, 1.0)),
    "left": ((-1.0, 0.0, 0.0), (0.0, 0.0, 1.0)),
    "top": ((0.0, 0.0, 1.0), (0.0, 1.0, 0.0)),
    "bottom": ((0.0, 0.0, -1.0), (0.0, -1.0, 0.0)),
}


@dataclass
class _Camera:
    right: np.ndarray
    up: np.ndarray
    toward: np.ndarray  # unit vector from the model to the camera
    scale: float
    origin: np.ndarray  # pixel position of the projected (0, 0)

    def project(self, points: np.ndarray) -> np.ndarray:
        """World points (n, 3) -> pixel x, pixel y (down), depth (larger is farther)."""
        x = points @ self.right * self.scale + self.origin[0]
        y = -(points @ self.up) * self.scale + self.origin[1]
        return np.stack([x, y, -(points @ self.toward)], axis=1)


def _basis(view: str) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    toward, up_hint = (np.array(v, dtype=float) for v in VIEWS[view])
    toward /= np.linalg.norm(toward)
    right = np.cross(up_hint, toward)
    right /= np.linalg.norm(right)
    return right, np.cross(toward, right), toward


def _camera(view: str, low: np.ndarray, high: np.ndarray, area: tuple[int, int, int, int]) -> _Camera:
    """Fit the bounding box [low, high] into the pixel rectangle `area` = (x0, y0, x1, y1)."""
    right, up, toward = _basis(view)
    corners = np.array([[x, y, z] for x in (low[0], high[0]) for y in (low[1], high[1])
                        for z in (low[2], high[2])])
    u, v = corners @ right, corners @ up
    span_u, span_v = max(np.ptp(u), 1e-9), max(np.ptp(v), 1e-9)
    x0, y0, x1, y1 = area
    scale = min((x1 - x0) / span_u, (y1 - y0) / span_v)
    origin = np.array([
        (x0 + x1) / 2 - (u.min() + u.max()) / 2 * scale,
        (y0 + y1) / 2 + (v.min() + v.max()) / 2 * scale,
    ])
    return _Camera(right, up, toward, scale, origin)


def _rasterize(points: np.ndarray, triangles: np.ndarray, width: int, height: int):
    """Z-buffer the triangles.

    Returns (depth, triangle index, weight of corner 0, weight of corner 1) images; the index
    is -1 where nothing was drawn. Every triangle is expanded to the pixels of its bounding
    box in one vectorised step; the nearest candidate per pixel wins through np.minimum.at.
    """
    depth = np.full(width * height, np.inf, dtype=np.float32)
    owner = np.full(width * height, -1, dtype=np.int32)
    bary0 = np.zeros(width * height, dtype=np.float32)
    bary1 = np.zeros(width * height, dtype=np.float32)
    shape = (height, width)
    if len(triangles) == 0:
        return depth.reshape(shape), owner.reshape(shape), bary0.reshape(shape), bary1.reshape(shape)
    tri = points[triangles].astype(np.float32)
    xs, ys, zs = tri[:, :, 0], tri[:, :, 1], tri[:, :, 2]
    area2 = (xs[:, 1] - xs[:, 0]) * (ys[:, 2] - ys[:, 0]) - (xs[:, 2] - xs[:, 0]) * (ys[:, 1] - ys[:, 0])
    bx0 = np.clip(np.floor(xs.min(axis=1)), 0, width - 1).astype(np.int32)
    bx1 = np.clip(np.ceil(xs.max(axis=1)), 0, width - 1).astype(np.int32)
    by0 = np.clip(np.floor(ys.min(axis=1)), 0, height - 1).astype(np.int32)
    by1 = np.clip(np.ceil(ys.max(axis=1)), 0, height - 1).astype(np.int32)
    on_screen = (xs.max(axis=1) >= 0) & (xs.min(axis=1) <= width) & (ys.max(axis=1) >= 0) & (
        ys.min(axis=1) <= height
    )
    index = np.flatnonzero((np.abs(area2) > 1e-9) & on_screen).astype(np.int32)
    box_w = bx1[index] - bx0[index] + 1
    counts = box_w.astype(np.int64) * (by1[index] - by0[index] + 1)
    ends = np.cumsum(counts)
    best = np.empty(width * height, dtype=np.float32)
    start = 0
    while start < len(index):
        base = ends[start - 1] if start else 0
        stop = max(int(np.searchsorted(ends, base + CHUNK_PIXELS, side="right")), start + 1)
        sel = index[start:stop]
        cnt = counts[start:stop]
        local = np.repeat(np.arange(len(sel), dtype=np.int32), cnt)
        within = np.arange(int(cnt.sum()), dtype=np.int32) - np.repeat(
            (np.cumsum(cnt) - cnt).astype(np.int32), cnt
        )
        w = box_w[start:stop][local]
        t = sel[local]
        px = bx0[t] + within % w
        py = by0[t] + within // w
        cx, cy = px.astype(np.float32) + np.float32(0.5), py.astype(np.float32) + np.float32(0.5)
        x0, y0, x1, y1, x2, y2 = xs[t, 0], ys[t, 0], xs[t, 1], ys[t, 1], xs[t, 2], ys[t, 2]
        inv = np.float32(1.0) / area2[t]
        w0 = ((x1 - cx) * (y2 - cy) - (x2 - cx) * (y1 - cy)) * inv
        w1 = ((x2 - cx) * (y0 - cy) - (x0 - cx) * (y2 - cy)) * inv
        w2 = np.float32(1.0) - w0 - w1
        inside = np.flatnonzero((w0 >= -1e-6) & (w1 >= -1e-6) & (w2 >= -1e-6))
        t = t[inside]
        pix = py[inside] * np.int32(width) + px[inside]
        z = w0[inside] * zs[t, 0] + w1[inside] * zs[t, 1] + w2[inside] * zs[t, 2]
        best.fill(np.inf)
        np.minimum.at(best, pix, z)
        winners = np.flatnonzero((z <= best[pix]) & (z < depth[pix]))
        won = pix[winners]
        depth[won] = z[winners]
        owner[won] = t[winners]
        bary0[won] = w0[inside][winners]
        bary1[won] = w1[inside][winners]
        start = stop
    return depth.reshape(shape), owner.reshape(shape), bary0.reshape(shape), bary1.reshape(shape)


def _shade(normals, triangles, tri_color, owner, bary0, bary1, camera):
    """Per-pixel colour: one key light plus ambient, lit per vertex and interpolated."""
    height, width = owner.shape
    image = np.empty((height, width, 3), dtype=np.uint8)
    image[:] = BACKGROUND
    ys, xs = np.nonzero(owner >= 0)
    if len(ys) == 0:
        return image
    facing = normals @ camera.toward
    # Two-sided: a surface seen from behind (an open shell) is lit as if it faced the camera.
    lit = np.where(facing[:, None] < 0, -normals, normals)
    light = -0.45 * camera.right + 0.6 * camera.up + 0.66 * camera.toward
    light /= np.linalg.norm(light)
    vertex_light = (0.42 + 0.58 * np.clip(lit @ light, 0.0, 1.0) + 0.08 * np.abs(facing)).astype(
        np.float32
    )
    t = owner[ys, xs]
    corners = triangles[t]
    w0, w1 = bary0[ys, xs], bary1[ys, xs]
    intensity = (
        vertex_light[corners[:, 0]] * w0
        + vertex_light[corners[:, 1]] * w1
        + vertex_light[corners[:, 2]] * (1.0 - w0 - w1)
    )
    image[ys, xs] = np.clip(tri_color[t] * intensity[:, None], 0, 255).astype(np.uint8)
    return image


def _dilate(mask: np.ndarray, radius: int) -> np.ndarray:
    out = mask.copy()
    for _ in range(radius):
        grown = out.copy()
        grown[1:, :] |= out[:-1, :]
        grown[:-1, :] |= out[1:, :]
        grown[:, 1:] |= out[:, :-1]
        grown[:, :-1] |= out[:, 1:]
        out = grown
    return out


def _edge_mask(segments: np.ndarray, camera: _Camera, depth: np.ndarray, bias: float) -> np.ndarray:
    """Pixels covered by B-rep edges that are not hidden behind a nearer surface."""
    height, width = depth.shape
    mask = np.zeros((height, width), dtype=bool)
    if len(segments) == 0:
        return mask
    a, b = camera.project(segments[:, 0]), camera.project(segments[:, 1])
    steps = np.maximum(np.ceil(np.abs(b[:, :2] - a[:, :2]).max(axis=1) / 0.7).astype(np.int64), 1) + 1
    seg = np.repeat(np.arange(len(a)), steps)
    frac = (np.arange(int(steps.sum())) - np.repeat(np.cumsum(steps) - steps, steps)) / np.repeat(
        steps - 1, steps
    )
    sample = a[seg] + (b[seg] - a[seg]) * frac[:, None]
    px, py = np.floor(sample[:, 0]).astype(np.int64), np.floor(sample[:, 1]).astype(np.int64)
    ok = (px >= 0) & (px < width) & (py >= 0) & (py < height)
    px, py, z = px[ok], py[ok], sample[ok, 2]
    # Compare with the farthest depth in the 3x3 neighbourhood: an edge lies exactly on its
    # surface, and at a silhouette the pixel itself may already belong to what is behind.
    far = np.where(np.isfinite(depth), depth, np.float32(np.finfo(np.float32).max))
    padded = np.pad(far, 1, mode="edge")
    local_far = far.copy()
    for dy in range(3):
        for dx in range(3):
            np.maximum(local_far, padded[dy:dy + height, dx:dx + width], out=local_far)
    visible = z <= local_far[py, px] + bias
    mask[py[visible], px[visible]] = True
    return mask


def _outline_mask(depth: np.ndarray, part_id: np.ndarray, jump: float) -> np.ndarray:
    """Pixels where the part changes or the depth jumps: silhouettes of curved surfaces."""
    finite = np.where(np.isfinite(depth), depth, np.float32(1e30))
    mask = np.zeros(depth.shape, dtype=bool)
    for axis in (0, 1):
        a = [slice(None)] * 2
        b = [slice(None)] * 2
        a[axis], b[axis] = slice(1, None), slice(None, -1)
        a, b = tuple(a), tuple(b)
        diff = (part_id[a] != part_id[b]) | (np.abs(finite[a] - finite[b]) > jump)
        # Draw on the nearer of the two pixels so the line hugs the object in front; where
        # two parts are flush the choice is fixed, so the line does not flicker between them.
        nearer_a = finite[a] <= finite[b] + jump * 0.05
        mask[a] |= diff & nearer_a
        mask[b] |= diff & ~nearer_a
    return mask


def _font(size: int) -> ImageFont.ImageFont:
    return ImageFont.load_default(size=size)


def _hex_rgb(color: str) -> tuple[int, int, int]:
    value = color.lstrip("#")
    try:
        return tuple(int(value[i:i + 2], 16) for i in (0, 2, 4))  # type: ignore[return-value]
    except ValueError:
        return (160, 160, 160)


def _fmt(value: float) -> str:
    # Preserve small features down to a micron without displaying floating
    # point noise on integer dimensions. Never label a thin part as zero.
    if 0 < value < 0.001:
        return "<0.001"
    text = f"{value:.3f}".rstrip("0").rstrip(".")
    return text + ".0" if "." not in text and value < 1000 else text


def render_view(
    meshes: list[PartMesh],
    view: str,
    size: tuple[int, int] = (768, 768),
    bbox: tuple[tuple[float, float, float], tuple[float, float, float]] | None = None,
    note: str = "",
) -> bytes:
    """Render one named view of the parts and return PNG bytes.

    `bbox` is the exact model bounding box for the dimensions; when omitted the box of the
    tessellation is used. `note` is appended to the caption (for example a section plane).
    """
    if view not in VIEWS:
        raise ValueError(f"unknown view {view!r}; choose from {', '.join(VIEWS)}")
    width, height = size
    ss = SUPERSAMPLE
    big_w, big_h = width * ss, height * ss
    caption_h = max(44, height // 11)
    margin = max(34, width // 14)

    verts = [m.vertices for m in meshes if len(m.vertices)]
    if bbox is not None:
        low, high = np.array(bbox[0], dtype=float), np.array(bbox[1], dtype=float)
    elif verts:
        allv = np.concatenate(verts)
        low, high = allv.min(axis=0), allv.max(axis=0)
    else:
        low, high = np.zeros(3), np.ones(3)
    dims = high - low

    area = (margin * ss, margin * ss, (width - margin) * ss, (height - caption_h - margin) * ss)
    camera = _camera(view, low, high, area)

    points, normals, triangles, colors, part_of_tri, segments = [], [], [], [], [], []
    offset = 0
    for index, mesh in enumerate(meshes):
        if len(mesh.triangles) == 0:
            continue
        kept = mesh.triangles
        if mesh.manifold()[0] is not None:
            # A closed mesh never shows its back faces; skipping them halves the work.
            kept = kept[mesh.triangle_normals_and_areas()[0] @ camera.toward > -1e-9]
        points.append(camera.project(mesh.vertices))
        normals.append(mesh.normals)
        triangles.append((kept + offset).astype(np.int32))
        colors.append(np.tile(np.array(_hex_rgb(mesh.color), dtype=np.float32), (len(kept), 1)))
        part_of_tri.append(np.full(len(kept), index, dtype=np.int64))
        segments.append(mesh.segments)
        offset += len(mesh.vertices)
    if points:
        pts, nrm, tri = np.concatenate(points), np.concatenate(normals), np.concatenate(triangles)
        col, part_tri = np.concatenate(colors), np.concatenate(part_of_tri)
        seg = np.concatenate(segments)
    else:
        pts = nrm = np.zeros((0, 3))
        tri = np.zeros((0, 3), dtype=np.int32)
        col, part_tri, seg = np.zeros((0, 3), np.float32), np.zeros(0, np.int64), np.zeros((0, 2, 3))

    depth, owner, bary0, bary1 = _rasterize(pts, tri, big_w, big_h)
    image = _shade(nrm, tri, col, owner, bary0, bary1, camera)

    diagonal = float(np.linalg.norm(dims)) or 1.0
    part_id = np.where(owner >= 0, part_tri[np.clip(owner, 0, None)] if len(part_tri) else -1, -1)
    lines = _edge_mask(seg, camera, depth, bias=diagonal * 2e-3)
    lines |= _outline_mask(depth, part_id, jump=diagonal * 0.02)
    lines = _dilate(lines, ss - 1)
    image[lines] = EDGE_COLOR

    # Bounding box wireframe with one labelled edge per axis. It is drawn only on the
    # background, so it never hides the model.
    def corner(ix: int, iy: int, iz: int) -> np.ndarray:
        return np.array([(low, high)[ix][0], (low, high)[iy][1], (low, high)[iz][2]])

    centre = camera.project(((low + high) / 2)[None, :])[0, :2]
    box_edges: dict[int, list] = {0: [], 1: [], 2: []}
    for axis in range(3):
        for i in (0, 1):
            for j in (0, 1):
                idx_a, idx_b = [i, j], [i, j]
                idx_a.insert(axis, 0)
                idx_b.insert(axis, 1)
                pa, pb = camera.project(np.array([corner(*idx_a), corner(*idx_b)]))[:, :2]
                mid = (pa + pb) / 2
                # Prefer the edge farthest from the centre on screen, lower ones first.
                score = np.linalg.norm(mid - centre) + 0.25 * (mid[1] - centre[1])
                box_edges[axis].append((score, pa, pb))
    box_layer = Image.new("L", (big_w, big_h), 0)
    box_draw = ImageDraw.Draw(box_layer)
    labelled = {}
    for axis, edges in box_edges.items():
        for _, pa, pb in edges:
            box_draw.line([tuple(pa), tuple(pb)], fill=120, width=ss)
        score, pa, pb = max(edges, key=lambda e: e[0])
        if np.linalg.norm(pb - pa) >= 12 * ss:
            labelled[axis] = (pa, pb)
    for pa, pb in labelled.values():
        box_draw.line([tuple(pa), tuple(pb)], fill=255, width=ss + 1)
    layer = np.asarray(box_layer)
    background = ~_dilate(owner >= 0, 1)
    pixels = image
    pixels[(layer > 0) & background] = BOX_COLOR
    pixels[(layer > 200) & background] = TEXT_COLOR
    canvas = Image.fromarray(pixels, "RGB").resize((width, height), Image.Resampling.BOX)
    draw = ImageDraw.Draw(canvas)

    font = _font(max(13, height // 48))
    centre = centre / ss
    for axis, (pa, pb) in labelled.items():
        label = "XYZ"[axis]
        mid = (pa + pb) / 2 / ss
        out = mid - centre
        out = out / (np.linalg.norm(out) or 1.0)
        text = f"{label} {_fmt(dims[axis])}"
        box = draw.textbbox((0, 0), text, font=font)
        tw, th = box[2] - box[0], box[3] - box[1]
        pos = mid + out * (max(tw, th) / 2 + 6) - np.array([tw / 2, th / 2])
        pos = np.clip(pos, [2, 2], [width - tw - 2, height - caption_h - th - 4])
        draw.text(tuple(pos), text, font=font, fill=AXIS_COLORS[label])

    # Axis triad, bottom-left above the caption.
    triad = np.array([margin * 0.75, height - caption_h - margin * 0.75])
    arm = margin * 0.5
    for label, axis in zip("XYZ", np.eye(3), strict=True):
        d = np.array([axis @ camera.right, -(axis @ camera.up)])
        tip = triad + d * arm
        if np.linalg.norm(d) < 0.15:
            draw.ellipse([triad[0] - 3, triad[1] - 3, triad[0] + 3, triad[1] + 3], outline=AXIS_COLORS[label])
            continue
        draw.line([tuple(triad), tuple(tip)], fill=AXIS_COLORS[label], width=2)
        draw.text(tuple(tip + d * 7 - np.array([4, 7])), label, font=font, fill=AXIS_COLORS[label])

    # Caption: view name and box size, then the part legend.
    top = height - caption_h
    draw.rectangle([0, top, width, height], fill=(244, 244, 246))
    draw.line([0, top, width, top], fill=(190, 190, 196), width=1)
    size_text = f"{_fmt(dims[0])} x {_fmt(dims[1])} x {_fmt(dims[2])} mm"
    extra = f"  |  {note}" if note else ""
    titles = (
        f"{view} view  |  bounding box {size_text} (X x Y x Z){extra}",
        f"{view} view  |  box {size_text}{extra}",
        f"{view}  |  {size_text}",
    )
    # The longest wording that fits the picture's width.
    title = next((t for t in titles if draw.textlength(t, font=font) <= width - 16), titles[-1])
    draw.text((8, top + 4), title, font=font, fill=TEXT_COLOR)
    x, y = 8, top + 4 + font.size + 6
    swatch = font.size - 2
    for mesh in meshes:
        label_w = draw.textlength(mesh.name, font=font)
        if x + swatch + 6 + label_w > width - 8:
            draw.text((x, y), "...", font=font, fill=TEXT_COLOR)
            break
        draw.rectangle([x, y + 2, x + swatch, y + 2 + swatch], fill=_hex_rgb(mesh.color), outline=TEXT_COLOR)
        draw.text((x + swatch + 5, y), mesh.name, font=font, fill=TEXT_COLOR)
        x += swatch + 5 + label_w + 16

    buffer = io.BytesIO()
    canvas.save(buffer, format="PNG", optimize=False, compress_level=6)
    return buffer.getvalue()


# ---- Plate thumbnails ----------------------------------------------------------------------
#
# The pictures a sliced file carries for the printer and Bambu Connect (`plate_<n>.png` and
# its companions), drawn by Hotend: what a person sees of the plate before it prints, not a
# diagram for the assistant. render_view above stays the assistant's picture.
#
# What a thumbnail shows: the parts alone, on a transparent background, in the filament colour
# of the print job (never the model script's part colours), in perspective from the front,
# framed on the parts with a margin, with a soft contact shadow under them that fades out on
# every side. Of the two front directions (front left, front right) the one is taken in which
# the least visible piece shows the most of itself; front left on a tie. Key, fill and rim
# light with a soft specular, worked out in linear light, and the inside of open cavities a
# little darker (ambient occlusion from a height map seen from above). No edges, no text, no
# box, no triad. The unlit picture is the same view in flat colour, without the shadow; the
# top picture is orthographic from above, the parts alone.
#
# The same input gives the same bytes: no randomness, no timestamps in the PNG.

THUMB_SUPERSAMPLE = 3
# From the parts towards the camera: front left, then front right. The first wins a tie.
THUMB_VIEWS = ((-0.6, -1.0, 0.75), (0.6, -1.0, 0.75))
THUMB_FOV_DEG = 30.0
# Free border of the frame, as a share of the picture side.
THUMB_MARGIN = 0.07
# The lights, in world directions towards the light, for the front-left view (mirrored in x
# for the front-right one): key from the left above, a weak fill from the front right, a rim
# from behind.
THUMB_KEY = (-0.6, -0.2, 0.9)
THUMB_FILL = (0.6, -0.8, 0.25)
THUMB_RIM = (0.3, 0.9, 0.45)
THUMB_SHADOW_RGB = (38, 38, 42)
# The side of the pictures the view is chosen on, the most pieces that are looked at one by
# one (front left beyond that), and how much better the second view must be.
THUMB_PICK_SIDE = 128
THUMB_PICK_MAX_PIECES = 16
THUMB_TIE = 0.02
# The thumbnails a plate gets: name -> side in pixels.
THUMBNAILS = {"plate": 512, "plate_small": 128, "plate_no_light": 512, "top": 512}
_HEX = "0123456789abcdefABCDEF"
_MAP_CELLS = 256
# The supersampled picture's per-pixel work goes in bands of this many rows, and lighting in
# chunks of this many drawn pixels, so that its peak memory stays a small share of the
# engine job's limit (the result does not depend on either).
_THUMB_BAND_ROWS = 96
_THUMB_LIGHT_CHUNK = 1 << 18


def _thumb_color(color: str) -> np.ndarray:
    """`#rrggbb` -> linear RGB in [0, 1]. Raises ValueError on anything else."""
    if len(color) != 7 or color[0] != "#" or any(c not in _HEX for c in color[1:]):
        raise ValueError(f"a thumbnail colour is written #rrggbb, not {color[:16]!r}")
    srgb = np.array([int(color[i:i + 2], 16) for i in (1, 3, 5)], dtype=np.float64) / 255.0
    return _to_linear(srgb)


def _to_linear(srgb: np.ndarray) -> np.ndarray:
    return np.where(srgb <= 0.04045, srgb / 12.92, ((srgb + 0.055) / 1.055) ** 2.4)


def _to_srgb(linear: np.ndarray) -> np.ndarray:
    linear = np.clip(linear, 0.0, 1.0)
    return np.where(linear <= 0.0031308, linear * 12.92, 1.055 * linear ** (1 / 2.4) - 0.055)


def _box_blur(image: np.ndarray, radius: int) -> np.ndarray:
    """Three box blurs along both axes: close to a Gaussian of sigma ~ radius."""
    if radius < 1:
        return image
    out = image
    for _ in range(3):
        for axis in (0, 1):
            padded = np.pad(out, [(radius + 1, radius) if a == axis else (0, 0) for a in (0, 1)])
            summed = np.cumsum(padded, axis=axis)
            hi = [slice(None)] * 2
            lo = [slice(None)] * 2
            hi[axis] = slice(2 * radius + 1, None)
            lo[axis] = slice(None, -(2 * radius + 1))
            out = (summed[tuple(hi)] - summed[tuple(lo)]) / (2 * radius + 1)
    return out


@dataclass
class _Perspective:
    eye: np.ndarray
    right: np.ndarray
    up: np.ndarray
    forward: np.ndarray  # unit, from the camera into the scene
    focal: float
    centre: np.ndarray

    def project(self, points: np.ndarray) -> np.ndarray:
        """World points -> pixel x, pixel y (down), depth -1/distance (smaller is nearer).
        -1/distance is affine in screen space, so the rasteriser may interpolate it."""
        rel = points - self.eye
        dist = np.maximum(rel @ self.forward, 1e-6)
        x = (rel @ self.right) / dist * self.focal + self.centre[0]
        y = -(rel @ self.up) / dist * self.focal + self.centre[1]
        return np.stack([x, y, -1.0 / dist], axis=1)

    def rays(self, width: int, rows: range) -> np.ndarray:
        """Direction (not unit; its forward part is 1) through the centre of every pixel of
        the given rows."""
        px = (np.arange(width) + 0.5 - self.centre[0]) / self.focal
        py = (np.arange(rows.start, rows.stop) + 0.5 - self.centre[1]) / self.focal
        return (self.forward[None, None, :] + px[None, :, None] * self.right[None, None, :]
                - py[:, None, None] * self.up[None, None, :])

    def view_at(self, ys: np.ndarray, xs: np.ndarray) -> np.ndarray:
        """Unit direction from the pixels (row, column) back towards the camera."""
        px = (xs + 0.5 - self.centre[0]) / self.focal
        py = (ys + 0.5 - self.centre[1]) / self.focal
        rays = (self.forward[None, :] + px[:, None] * self.right[None, :]
                - py[:, None] * self.up[None, :])
        return -rays / np.linalg.norm(rays, axis=1, keepdims=True)


def _frame_perspective(points: np.ndarray, target: np.ndarray, radius: float, side: int,
                       toward: tuple[float, float, float]) -> _Perspective:
    toward_v = np.array(toward, dtype=float)
    toward_v /= np.linalg.norm(toward_v)
    forward = -toward_v
    right = np.cross(forward, np.array([0.0, 0.0, 1.0]))
    right /= np.linalg.norm(right)
    up = np.cross(right, forward)
    half = np.radians(THUMB_FOV_DEG) / 2
    eye = target + toward_v * (radius / np.sin(half))
    rel = points - eye
    dist = np.maximum(rel @ forward, 1e-6)
    u, v = (rel @ right) / dist, (rel @ up) / dist
    span = max(np.ptp(u), np.ptp(v), 1e-9)
    focal = side * (1 - 2 * THUMB_MARGIN) / span
    centre = np.array([side / 2 - (u.min() + u.max()) / 2 * focal,
                       side / 2 + (v.min() + v.max()) / 2 * focal])
    return _Perspective(eye, right, up, forward, focal, centre)


def _scene(meshes: list[PartMesh], keep) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """All pieces as one mesh: vertices, vertex normals, the triangles `keep` lets through,
    and the piece (index in `meshes`) of every triangle."""
    verts, norms, tris, piece = [], [], [], []
    offset = 0
    for index, mesh in enumerate(meshes):
        kept = mesh.triangles
        if mesh.manifold()[0] is not None:
            kept = kept[keep(mesh)]
        verts.append(mesh.vertices)
        norms.append(mesh.normals)
        tris.append((kept + offset).astype(np.int32))
        piece.append(np.full(len(kept), index, dtype=np.int64))
        offset += len(mesh.vertices)
    if not verts:
        return (np.zeros((0, 3)), np.zeros((0, 3)), np.zeros((0, 3), dtype=np.int32),
                np.zeros(0, dtype=np.int64))
    return np.concatenate(verts), np.concatenate(norms), np.concatenate(tris), np.concatenate(piece)


def _facing(eye: np.ndarray):
    """The triangles of a mesh that face a camera at `eye` (for a closed mesh)."""
    def keep(mesh):
        normals = mesh.triangle_normals_and_areas()[0]
        centres = mesh.vertices[mesh.triangles].mean(axis=1)
        return np.sum(normals * (eye - centres), axis=1) > -1e-9
    return keep


@dataclass
class _Maps:
    """Height maps of the pieces seen from above, on a grid over their footprint."""
    origin: np.ndarray  # world x, y of the corner of cell (0, 0)
    step: float         # mm per cell
    lowest: np.ndarray  # lowest z of the pieces over each cell, inf where none
    highest: np.ndarray  # highest z, 0 where none

    def cell(self, x: np.ndarray, y: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
        ix = np.floor((x - self.origin[0]) / self.step).astype(np.int64)
        iy = np.floor((y - self.origin[1]) / self.step).astype(np.int64)
        inside = (ix >= 0) & (iy >= 0) & (ix < _MAP_CELLS) & (iy < _MAP_CELLS)
        return np.clip(ix, 0, _MAP_CELLS - 1), np.clip(iy, 0, _MAP_CELLS - 1), inside


def _maps(verts, tris, low, high, size_mm) -> _Maps:
    # Room for the softest shadow to fade out inside the grid.
    pad = 0.3 * size_mm + 14.0
    span = max(high[0] - low[0], high[1] - low[1], 1e-6) + 2 * pad
    step = span / _MAP_CELLS
    origin = np.array([(low[0] + high[0]) / 2 - span / 2, (low[1] + high[1]) / 2 - span / 2])
    xy = np.stack([(verts[:, 0] - origin[0]) / step, (verts[:, 1] - origin[1]) / step], axis=1)
    depth_low, owner, _, _ = _rasterize(np.column_stack([xy, verts[:, 2]]), tris, _MAP_CELLS,
                                        _MAP_CELLS)
    depth_high, owner_high, _, _ = _rasterize(np.column_stack([xy, -verts[:, 2]]), tris,
                                              _MAP_CELLS, _MAP_CELLS)
    lowest = np.where(owner >= 0, depth_low, np.inf)
    highest = np.where(owner_high >= 0, -depth_high, 0.0)
    return _Maps(origin, step, lowest, highest)


def _shadow(maps: _Maps, size_mm: float) -> np.ndarray:
    """Opacity of the contact shadow per cell: darker the nearer a piece comes to the plate,
    softly blurred, zero long before the edge of the grid."""
    height = 0.05 * size_mm + 1.5
    near = np.where(np.isfinite(maps.lowest), np.exp(-np.maximum(maps.lowest, 0.0) / height),
                    0.0)
    radius = max(1, round((0.025 * size_mm + 1.2) / maps.step))
    tight = _box_blur(near, radius)
    wide = _box_blur(near, radius * 3)
    return np.clip(0.62 * tight + 0.38 * wide, 0.0, 0.85)


def _occlusion(verts: np.ndarray, norms: np.ndarray, maps: _Maps, size_mm: float) -> np.ndarray:
    """How much of the sky each vertex does not see, 0 to 1, from the height map: in eight
    directions on the side its normal faces, the highest rise of the pieces within reach. The
    floor and the inner walls of an open box come out dark, outer walls and tops light."""
    if len(verts) == 0:
        return np.zeros(0)
    angles = np.arange(8) * (np.pi / 4)
    dirs = np.stack([np.cos(angles), np.sin(angles)], axis=1)
    reach = size_mm * np.array([0.04, 0.09, 0.18, 0.35]) + maps.step * 1.5
    nxy = norms[:, :2]
    # A direction into the piece's own material is not looked along.
    toward = nxy @ dirs.T                              # (n, 8)
    use = toward > -0.3
    lift = norms[:, 2:3] * maps.step                   # start just off the surface
    horizon = np.zeros((len(verts), 8))
    for distance in reach:
        x = verts[:, 0:1] + dirs[None, :, 0] * distance + nxy[:, 0:1] * maps.step
        y = verts[:, 1:2] + dirs[None, :, 1] * distance + nxy[:, 1:2] * maps.step
        ix, iy, inside = maps.cell(x, y)
        rise = np.where(inside, maps.highest[iy, ix], 0.0) - (verts[:, 2:3] + lift)
        horizon = np.maximum(horizon, np.clip(rise / distance, 0.0, None))
    blocked = horizon / np.sqrt(1.0 + horizon ** 2)    # sine of the horizon's elevation
    counted = np.maximum(use.sum(axis=1), 1)
    return np.clip((blocked * use).sum(axis=1) / counted, 0.0, 1.0)


def _lights(toward: tuple[float, float, float]):
    mirror = np.array([-1.0 if toward[0] > 0 else 1.0, 1.0, 1.0])
    return tuple(np.array(d) * mirror / np.linalg.norm(d) for d in (THUMB_KEY, THUMB_FILL,
                                                                    THUMB_RIM))


def _lit(normals, occlusion, triangles, owner, bary0, bary1, base, toward, lights,
         view_at=None):
    """Linear colour of the drawn pixels: ambient sky and key, fill and rim light, soft
    specular; ambient and fill are cut where the vertex sees little of the sky. In chunks of
    drawn pixels; `view_at(ys, xs)` gives the direction to the camera (else `toward`)."""
    ys, xs = np.nonzero(owner >= 0)
    colour = np.empty((len(ys), 3))
    for start in range(0, len(ys), _THUMB_LIGHT_CHUNK):
        part = slice(start, start + _THUMB_LIGHT_CHUNK)
        colour[part] = _lit_pixels(normals, occlusion, triangles, owner, bary0, bary1, base,
                                   toward, lights, view_at, ys[part], xs[part])
    return ys, xs, colour


def _lit_pixels(normals, occlusion, triangles, owner, bary0, bary1, base, toward, lights,
                view_at, ys, xs):
    t = owner[ys, xs]
    corners = triangles[t]
    w0 = bary0[ys, xs][:, None].astype(np.float64)
    w1 = bary1[ys, xs][:, None].astype(np.float64)
    w2 = 1.0 - w0 - w1
    n = normals[corners[:, 0]] * w0 + normals[corners[:, 1]] * w1 + normals[corners[:, 2]] * w2
    occ = (occlusion[corners[:, 0]] * w0[:, 0] + occlusion[corners[:, 1]] * w1[:, 0]
           + occlusion[corners[:, 2]] * w2[:, 0])
    n /= np.maximum(np.linalg.norm(n, axis=1, keepdims=True), 1e-12)
    v = np.broadcast_to(toward, n.shape) if view_at is None else view_at(ys, xs)
    facing = np.sum(n * v, axis=1)
    n = np.where(facing[:, None] < 0, -n, n)  # an open shell seen from behind
    facing = np.abs(facing)
    key, fill, rim = lights
    sky = 0.5 + 0.5 * n[:, 2]
    open_sky = 1.0 - 0.75 * occ
    diffuse = np.clip(n @ key, 0, None)
    light = ((0.07 + 0.12 * sky) * open_sky + 1.45 * diffuse * (1.0 - 0.45 * occ)
             + 0.10 * np.clip(n @ fill, 0, None) * open_sky)
    half = key + v
    half /= np.linalg.norm(half, axis=1, keepdims=True)
    spec = 0.06 * np.clip(np.sum(n * half, axis=1), 0, None) ** 24 * (1.0 - occ)
    rim_light = 0.25 * np.clip(n @ rim, 0, None) * (1.0 - facing) ** 2 * open_sky
    return base[None, :] * (light + rim_light * 0.6)[:, None] + (
        spec + rim_light * 0.2)[:, None]


def _premultiplied_downsample(rgb: np.ndarray, alpha: np.ndarray, factor: int) -> np.ndarray:
    """Linear RGB and coverage at the supersampled size -> 8-bit straight RGBA, box-filtered
    with premultiplied colour so that edges blend into transparency without a dark fringe."""
    h, w = alpha.shape
    out = np.empty((h // factor, w // factor, 4), dtype=np.uint8)
    rows = factor * max(1, _THUMB_BAND_ROWS // factor)
    for top in range(0, h, rows):
        band = slice(top, min(top + rows, h))
        a_big = alpha[band]
        pre = np.concatenate([rgb[band] * a_big[:, :, None], a_big[:, :, None]], axis=2)
        small = pre.reshape(-1, factor, w // factor, factor, 4).mean(axis=(1, 3))
        a = small[:, :, 3]
        colour = np.where(a[:, :, None] > 1e-6,
                          small[:, :, :3] / np.maximum(a, 1e-6)[:, :, None], 0.0)
        piece = out[top // factor:(band.stop) // factor]
        piece[:, :, :3] = np.round(_to_srgb(colour) * 255.0)
        piece[:, :, 3] = np.round(np.clip(a, 0, 1) * 255.0)
        piece[a <= 0.5 / 255.0, :3] = 0
    return out


def _png(rgba: np.ndarray) -> bytes:
    buffer = io.BytesIO()
    Image.fromarray(rgba, "RGBA").save(buffer, format="PNG", optimize=False, compress_level=6)
    return buffer.getvalue()


def _framing_points(shapes, low, high, size_mm) -> np.ndarray:
    allv = np.concatenate([m.vertices for m in shapes])
    sample = allv[:: max(1, len(allv) // 20000)]
    grow = 0.06 * size_mm
    footprint = np.array([[x, y, 0.0] for x in (low[0] - grow, high[0] + grow)
                          for y in (low[1] - grow, high[1] + grow)])
    return np.concatenate([sample, footprint])


def _choose_view(shapes, points, target, radius) -> tuple[float, float, float]:
    """The front direction in which the least visible piece shows the most of itself, judged
    on small pictures with a piece id per pixel; the first of THUMB_VIEWS on a tie, and when
    there are too many pieces to look at one by one."""
    if len(shapes) < 2 or len(shapes) > THUMB_PICK_MAX_PIECES:
        return THUMB_VIEWS[0]
    side = THUMB_PICK_SIDE
    scores = []
    for toward in THUMB_VIEWS:
        camera = _frame_perspective(points, target, radius, side, toward)
        verts, _, tris, piece = _scene(shapes, _facing(camera.eye))
        projected = camera.project(verts)
        _, owner, _, _ = _rasterize(projected, tris, side, side)
        seen = np.bincount(piece[owner[owner >= 0]], minlength=len(shapes))
        worst = 1.0
        for index in range(len(shapes)):
            alone = tris[piece == index]
            _, mine, _, _ = _rasterize(projected, alone, side, side)
            whole = int((mine >= 0).sum())
            if whole:
                worst = min(worst, seen[index] / whole)
        scores.append(worst)
    return THUMB_VIEWS[1] if scores[1] > scores[0] + THUMB_TIE else THUMB_VIEWS[0]


def render_thumbnails(meshes: list[PartMesh], color: str) -> dict[str, bytes]:
    """The plate's thumbnails as PNG bytes, by name ([`THUMBNAILS`]): `plate` (512, lit),
    `plate_small` (128, the same picture), `plate_no_light` (512, flat colour) and `top`
    (512, orthographic from above). All 8-bit RGBA, the parts alone on transparency.

    `color` is the filament colour of the print job, `#rrggbb`; every part is drawn in it.
    Raises ValueError for a colour written otherwise.
    """
    base = _thumb_color(color)
    side = THUMBNAILS["plate"]
    ss = THUMB_SUPERSAMPLE
    big = side * ss
    shapes = [m for m in meshes if len(m.triangles)]
    if not shapes:
        blank = _png(np.zeros((side, side, 4), dtype=np.uint8))
        small = _png(np.zeros((THUMBNAILS["plate_small"],) * 2 + (4,), dtype=np.uint8))
        return {"plate": blank, "plate_small": small, "plate_no_light": blank, "top": blank}
    allv = np.concatenate([m.vertices for m in shapes])
    low, high = allv.min(axis=0), allv.max(axis=0)
    dims = high - low
    size_mm = float(max(dims[0], dims[1], dims[2], 1.0))
    radius = 0.5 * float(np.linalg.norm(dims)) or 1.0
    target = (low + high) / 2

    points = _framing_points(shapes, low, high, size_mm)
    toward = _choose_view(shapes, points, target, radius)
    lights = _lights(toward)
    camera = _frame_perspective(points, target, radius, big, toward)

    all_verts, _, all_tris, _ = _scene(shapes, lambda mesh: slice(None))
    maps = _maps(all_verts, all_tris, low, high, size_mm)
    shadow = _shadow(maps, size_mm)

    verts, norms, tris, _ = _scene(shapes, _facing(camera.eye))
    occlusion = _occlusion(verts, norms, maps, size_mm)
    depth, owner, bary0, bary1 = _rasterize(camera.project(verts), tris, big, big)

    # The shadow: where the ray meets the plate (z = 0) and no piece is in front; in bands of
    # rows.
    parts_front = np.empty((big, big), dtype=bool)
    alpha = np.empty((big, big))
    for top in range(0, big, _THUMB_BAND_ROWS):
        band = range(top, min(top + _THUMB_BAND_ROWS, big))
        rows = slice(band.start, band.stop)
        rays = camera.rays(big, band)
        with np.errstate(divide="ignore", invalid="ignore"):
            hit_t = np.where(rays[:, :, 2] < -1e-9, -camera.eye[2] / rays[:, :, 2], np.inf)
        finite = np.isfinite(hit_t)
        hx = np.where(finite, camera.eye[0] + hit_t * rays[:, :, 0], 0.0)
        hy = np.where(finite, camera.eye[1] + hit_t * rays[:, :, 1], 0.0)
        ix, iy, inside = maps.cell(hx, hy)
        shadow_alpha = np.where(finite & inside, shadow[iy, ix], 0.0)
        plate_depth = np.where(finite, -1.0 / np.maximum(hit_t, 1e-6), np.inf)
        front = (owner[rows] >= 0) & (depth[rows] <= plate_depth + 1e-12)
        parts_front[rows] = front
        alpha[rows] = np.where(front, 1.0, shadow_alpha)
    del depth
    shadow_rgb = _to_linear(np.array(THUMB_SHADOW_RGB) / 255.0)

    ys, xs, colour = _lit(norms, occlusion, tris, owner, bary0, bary1, base, -camera.forward,
                          lights, camera.view_at)
    del bary0, bary1
    rgb = np.broadcast_to(shadow_rgb, (big, big, 3)).copy()
    rgb[ys, xs] = np.where(parts_front[ys, xs, None], colour, rgb[ys, xs])
    del ys, xs, colour, parts_front
    lit_small = _premultiplied_downsample(rgb, alpha, ss * side // THUMBNAILS["plate_small"])
    lit = _premultiplied_downsample(rgb, alpha, ss)
    del rgb, alpha
    flat_alpha = (owner >= 0).astype(np.float64)
    del owner
    flat = _premultiplied_downsample(np.broadcast_to(base, (big, big, 3)), flat_alpha, ss)
    del flat_alpha

    # From above, orthographic, the parts alone.
    area = (THUMB_MARGIN * big, THUMB_MARGIN * big, big - THUMB_MARGIN * big,
            big - THUMB_MARGIN * big)
    top_cam = _camera("top", low, high, area)
    tverts, tnorms, ttris, _ = _scene(
        shapes, lambda mesh: mesh.triangle_normals_and_areas()[0] @ top_cam.toward > -1e-9)
    tocc = _occlusion(tverts, tnorms, maps, size_mm)
    _, towner, tb0, tb1 = _rasterize(top_cam.project(tverts), ttris, big, big)
    tys, txs, tcolour = _lit(tnorms, tocc, ttris, towner, tb0, tb1, base, top_cam.toward,
                             _lights(THUMB_VIEWS[0]))
    del tb0, tb1
    top_rgb = np.zeros((big, big, 3))
    top_rgb[tys, txs] = tcolour
    del tys, txs, tcolour
    top = _premultiplied_downsample(top_rgb, (towner >= 0).astype(np.float64), ss)

    return {"plate": _png(lit), "plate_small": _png(lit_small), "plate_no_light": _png(flat),
            "top": _png(top)}
