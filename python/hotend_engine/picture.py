"""The `picture` op: a picture a person picked, decoded and drawn again from its pixels alone.

The input is a file the person picked; nothing in it is trusted. It is opened only as one of
a few still raster formats (JPEG, its multi-picture form MPO, PNG, WebP and GIF) and refused
when its header claims more than `max_pixels` pixels (before any pixel is decoded) or when it
cannot be decoded whole. A HEIC or AVIF file (an ISO base media file of an image brand) is
refused by its own reason, so that the person can be told to export it as JPEG or PNG. Of an
animated file only the first picture is taken, and the result says so.

The first picture is turned by its EXIF orientation. A picture that carries a colour profile
is converted from it to sRGB first; a profile that cannot be read or used leaves the pixels as
they are, never a refusal. The picture is then written again from its pixels alone, with no
EXIF, no colour profile, no comment and nothing else of the file, in two sent forms:
`normal.jpg` with its longer side at most `side`, its colour sampled at half size (4:2:0), and
`fine.jpg` with its longer side at most `fine_side`, its colour at full size (4:4:4) for thin
coloured lines and small text; transparency is laid on white. A small `preview.png`
(`preview_side`) is written beside them. A picture smaller than a form's side keeps its size.

Each form is written at `quality` when it fits in its byte cap (`max_bytes` for the normal
form, `fine_max_bytes` for the fine form), and otherwise at the next lower of `LOWER_QUALITIES`
that does (the fine form at half-size colour after the last of them); the result names the
quality and the colour sampling used. A picture that fits at none of them is refused as
`too_busy`.

A grey picture of more than 8 bits (16-bit PNG and the like) is scaled to 8 bits by the range
its pixels use, so that it is not clipped to white.

A refusal is one of `REFUSALS` and carries no text from the file; the core words it.

With `tiles` (2 to 16 files) and `columns`, each file is read as above and the pictures are
laid out in one, left to right and top to bottom in the order given, in rows of `columns`,
each reduced to the same width and parted by a thin white gap of `TILE_GAP` pixels; nothing
else is drawn. The laid-out picture is then written in the forms as one picture is. A tile
that is refused refuses the whole.
"""

from __future__ import annotations

import io
import time
import warnings
from pathlib import Path

NORMAL_NAME = "normal.jpg"
FINE_NAME = "fine.jpg"
PREVIEW_NAME = "preview.png"
# The white gap between laid-out tiles, in pixels.
TILE_GAP = 4
# The formats a picture is read as, by Pillow's name, and how the result names them. A JPEG
# that holds several pictures (MPO) is opened by the JPEG reader and named MPO after.
FORMATS = {"JPEG": "jpeg", "MPO": "jpeg", "PNG": "png", "WEBP": "webp", "GIF": "gif"}
READERS = ["JPEG", "PNG", "WEBP", "GIF"]
REFUSALS = ("not_a_picture", "format", "heif", "too_many_pixels", "too_busy")
# The qualities a form steps down to when it does not fit in `max_bytes` at the one asked for.
LOWER_QUALITIES = (80, 70, 60, 50)
# Pillow's names of the colour samplings.
FULL_CHROMA, HALF_CHROMA = 0, 2
SUBSAMPLING_NAMES = {FULL_CHROMA: "4:4:4", HALF_CHROMA: "4:2:0"}
# Brands of an ISO base media file that hold a HEIC, HEIF or AVIF picture.
HEIF_BRANDS = {b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"hevm", b"hevs",
               b"mif1", b"msf1", b"avif", b"avis"}


class _Refused(Exception):
    def __init__(self, reason: str):
        super().__init__(reason)
        self.reason = reason


def _is_heif(head: bytes) -> bool:
    """Whether the first bytes are an ISO base media `ftyp` box of an image brand."""
    if len(head) < 16 or head[4:8] != b"ftyp":
        return False
    size = int.from_bytes(head[:4], "big")
    brands = [head[8:12]] + [head[at:at + 4] for at in range(16, min(size, len(head)) - 3, 4)]
    return any(brand in HEIF_BRANDS for brand in brands)


def _has_alpha(image) -> bool:
    return image.mode in ("RGBA", "LA", "PA") or (
        image.mode == "P" and "transparency" in image.info)


def _eight_bit(image):
    """A grey picture of more than 8 bits (Pillow's I;16, I and F modes) scaled to 8 bits by
    the range its pixels use; any other picture as it is."""
    if not (image.mode in ("I", "F") or image.mode.startswith("I;16")):
        return image
    values = image.convert("F")
    low, high = values.getextrema()
    if high > low:
        scale = 255.0 / (high - low)
        values = values.point(lambda v: v * scale - low * scale)
    else:
        values = values.point(lambda v: v * 0)
    return values.convert("L")


def _to_srgb(image, icc):
    """The picture converted from its colour profile `icc` to sRGB, its transparency kept; the
    picture as it is when there is no profile or the profile cannot be read or used."""
    if not icc or not isinstance(icc, bytes):
        return image
    from PIL import ImageCms

    try:
        source = ImageCms.ImageCmsProfile(io.BytesIO(icc))
        alpha = image.convert("RGBA").getchannel("A") if _has_alpha(image) else None
        if image.mode == "CMYK":
            colour = image
        elif image.mode in ("L", "LA", "I", "I;16", "F"):
            colour = image.convert("L")
        else:
            colour = image.convert("RGB")
        converted = ImageCms.profileToProfile(
            colour, source, ImageCms.createProfile("sRGB"),
            renderingIntent=ImageCms.Intent.RELATIVE_COLORIMETRIC, outputMode="RGB")
    except (ImageCms.PyCMSError, OSError, ValueError, TypeError):
        return image
    if converted is None or converted.size != image.size:
        return image
    if alpha is not None:
        converted.putalpha(alpha)
    return converted


def _fit(image, side: int):
    """A new RGB image from the pixels alone, reduced to fit `side`."""
    from PIL import Image

    if _has_alpha(image):
        rgba = image.convert("RGBA")
        pixels = Image.new("RGB", rgba.size, (255, 255, 255))
        pixels.paste(rgba, mask=rgba.getchannel("A"))
    else:
        pixels = image.convert("RGB")
    if max(pixels.size) > side:
        scale = side / max(pixels.size)
        size = (max(1, round(pixels.size[0] * scale)), max(1, round(pixels.size[1] * scale)))
        pixels = pixels.resize(size, Image.Resampling.LANCZOS)
    return Image.frombytes("RGB", pixels.size, pixels.tobytes())


def _decode(request, source: Path):
    """The first picture turned upright, the format it was read as, whether the file is
    animated; `_Refused` otherwise."""
    from PIL import Image, ImageOps, UnidentifiedImageError

    with source.open("rb") as head:
        if _is_heif(head.read(64)):
            raise _Refused("heif")
    # Pillow's own guard against huge pictures is a warning, then an error at twice the
    # limit; the header is checked here first, and the guard set to the same limit.
    Image.MAX_IMAGE_PIXELS = request.max_pixels
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("error", Image.DecompressionBombWarning)
            with Image.open(source, formats=READERS) as image:
                width, height = image.size
                if width < 1 or height < 1:
                    raise _Refused("not_a_picture")
                if width * height > request.max_pixels:
                    raise _Refused("too_many_pixels")
                if image.format not in FORMATS:
                    raise _Refused("format")
                animated = image.format != "MPO" and bool(getattr(image, "is_animated", False))
                image.seek(0)
                image.load()
                icc = image.info.get("icc_profile")
                upright = _to_srgb(_eight_bit(ImageOps.exif_transpose(image)), icc)
                return upright.copy(), FORMATS[image.format], animated
    except (Image.DecompressionBombError, Image.DecompressionBombWarning):
        raise _Refused("too_many_pixels") from None
    except UnidentifiedImageError:
        raise _Refused("format") from None
    except (OSError, ValueError, SyntaxError, EOFError):
        raise _Refused("not_a_picture") from None


def _write_jpeg(image, path: Path, request, cap: int, samplings) -> tuple[int, int]:
    """Writes `image` as a JPEG at the first quality and colour sampling that fit in `cap`
    bytes: the quality asked for, then each lower one, for each sampling in turn. Returns the
    quality and sampling used; `_Refused("too_busy")` when none fits."""
    qualities = [request.quality] + [q for q in LOWER_QUALITIES if q < request.quality]
    for subsampling in samplings:
        for quality in qualities:
            try:
                # With optimize, Pillow's encoder holds the whole file in a buffer of one byte
                # a pixel and fails past it: such a file is too busy at this quality.
                image.save(path, format="JPEG", quality=quality, optimize=True,
                           subsampling=subsampling)
            except OSError:
                path.unlink(missing_ok=True)
                continue
            if path.stat().st_size <= cap:
                return quality, subsampling
            path.unlink()
    raise _Refused("too_busy")


def _laid_out(pictures: list, columns: int, side: int):
    """The pictures in rows of `columns`, each `side`-wide share of the width, on white."""
    from PIL import Image

    width = max(1, (side - TILE_GAP * (columns - 1)) // columns)
    tiles = [_fit(picture, max(picture.size) * width // max(1, picture.size[0]))
             for picture in pictures]
    height = max(tile.size[1] for tile in tiles)
    rows = -(-len(tiles) // columns)
    canvas = Image.new("RGB", (columns * width + TILE_GAP * (columns - 1),
                               rows * height + TILE_GAP * (rows - 1)), (255, 255, 255))
    for index, tile in enumerate(tiles):
        row, column = divmod(index, columns)
        canvas.paste(tile, (column * (width + TILE_GAP), row * (height + TILE_GAP)))
    return canvas


def run_picture(request, job_dir: Path, timings: dict, result: dict) -> dict:
    from .context import resolve_inside

    started = time.perf_counter()
    if request.tiles is None:
        sources = [resolve_inside(job_dir, request.input_path, "input_path")]
    else:
        sources = [resolve_inside(job_dir, tile, "tiles") for tile in request.tiles]
    result.update({"picture": None, "picture_refused": None})
    try:
        decoded = [_decode(request, source) for source in sources]
        if request.tiles is None:
            upright, source_format, animated = decoded[0]
        else:
            upright = _laid_out([one[0] for one in decoded], request.columns, request.side)
            source_format, animated = decoded[0][1], False
    except _Refused as refused:
        result["picture_refused"] = refused.reason
        return result
    normal = _fit(upright, request.side)
    fine = _fit(upright, request.fine_side)
    preview = _fit(normal, request.preview_side)
    try:
        quality, _ = _write_jpeg(normal, job_dir / NORMAL_NAME, request, request.max_bytes,
                                 (HALF_CHROMA,))
        fine_quality, fine_subsampling = _write_jpeg(
            fine, job_dir / FINE_NAME, request, request.fine_max_bytes,
            (FULL_CHROMA, HALF_CHROMA))
    except _Refused as refused:
        (job_dir / NORMAL_NAME).unlink(missing_ok=True)
        result["picture_refused"] = refused.reason
        return result
    preview.save(job_dir / PREVIEW_NAME, format="PNG", compress_level=6)
    result["picture"] = {
        "normal": NORMAL_NAME, "width": normal.size[0], "height": normal.size[1],
        "fine": FINE_NAME, "fine_width": fine.size[0], "fine_height": fine.size[1],
        "preview": PREVIEW_NAME, "preview_width": preview.size[0],
        "preview_height": preview.size[1], "source_format": source_format,
        "animated": animated, "quality": quality, "fine_quality": fine_quality,
        "fine_subsampling": SUBSAMPLING_NAMES[fine_subsampling],
    }
    timings["picture_s"] = round(time.perf_counter() - started, 3)
    return result
