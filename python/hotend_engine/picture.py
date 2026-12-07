"""The `picture` op: a picture a person picked, decoded and drawn again from its pixels alone.

The input is a file the person picked; nothing in it is trusted. It is opened only as one of
a few still raster formats (JPEG, its multi-picture form MPO, PNG, WebP and GIF) and refused
when its header claims more than `max_pixels` pixels (before any pixel is decoded) or when it
cannot be decoded whole. A HEIC or AVIF file (an ISO base media file of an image brand) is
refused by its own reason, so that the person can be told to export it as JPEG or PNG. Of an
animated file only the first picture is taken, and the result says so.

The first picture is turned by its EXIF orientation and written again from its pixels alone,
with no EXIF, no colour profile, no comment and nothing else of the file, in two sent forms:
`normal.jpg` with its longer side at most `side` and `fine.jpg` with its longer side at most
`fine_side`, both JPEG at `quality`; transparency is laid on white. A small `preview.png`
(`preview_side`) is written beside them. A picture smaller than a form's side keeps its size.

A refusal is one of `REFUSALS` and carries no text from the file; the core words it.
"""

from __future__ import annotations

import time
import warnings
from pathlib import Path

NORMAL_NAME = "normal.jpg"
FINE_NAME = "fine.jpg"
PREVIEW_NAME = "preview.png"
# The formats a picture is read as, by Pillow's name, and how the result names them. A JPEG
# that holds several pictures (MPO) is opened by the JPEG reader and named MPO after.
FORMATS = {"JPEG": "jpeg", "MPO": "jpeg", "PNG": "png", "WEBP": "webp", "GIF": "gif"}
READERS = ["JPEG", "PNG", "WEBP", "GIF"]
REFUSALS = ("not_a_picture", "format", "heif", "too_many_pixels")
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


def _fit(image, side: int):
    """A new RGB image from the pixels alone, reduced to fit `side`."""
    from PIL import Image

    if image.mode in ("RGBA", "LA", "PA") or (
            image.mode == "P" and "transparency" in image.info):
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
                upright = ImageOps.exif_transpose(image)
                return upright.copy(), FORMATS[image.format], animated
    except (Image.DecompressionBombError, Image.DecompressionBombWarning):
        raise _Refused("too_many_pixels") from None
    except UnidentifiedImageError:
        raise _Refused("format") from None
    except (OSError, ValueError, SyntaxError, EOFError):
        raise _Refused("not_a_picture") from None


def run_picture(request, job_dir: Path, timings: dict, result: dict) -> dict:
    from .context import resolve_inside

    started = time.perf_counter()
    source = resolve_inside(job_dir, request.input_path, "input_path")
    result.update({"picture": None, "picture_refused": None})
    try:
        upright, source_format, animated = _decode(request, source)
    except _Refused as refused:
        result["picture_refused"] = refused.reason
        return result
    normal = _fit(upright, request.side)
    fine = _fit(upright, request.fine_side)
    preview = _fit(normal, request.preview_side)
    for image, name in ((normal, NORMAL_NAME), (fine, FINE_NAME)):
        image.save(job_dir / name, format="JPEG", quality=request.quality, optimize=True)
    preview.save(job_dir / PREVIEW_NAME, format="PNG", compress_level=6)
    result["picture"] = {
        "normal": NORMAL_NAME, "width": normal.size[0], "height": normal.size[1],
        "fine": FINE_NAME, "fine_width": fine.size[0], "fine_height": fine.size[1],
        "preview": PREVIEW_NAME, "preview_width": preview.size[0],
        "preview_height": preview.size[1], "source_format": source_format,
        "animated": animated,
    }
    timings["picture_s"] = round(time.perf_counter() - started, 3)
    return result
