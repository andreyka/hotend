"""The `picture` op: a picture a person picked, decoded in the engine and drawn again from its
pixels alone in two sent forms and a preview. Every picture here is invented in the test."""

from __future__ import annotations

import io
import struct
from pathlib import Path

import pytest
from conftest import prepare_job, run_worker
from PIL import Image
from PIL.PngImagePlugin import PngInfo

SIDES = {"side": 96, "fine_side": 160, "preview_side": 32, "quality": 88}


def _job(tmp_path: Path, name: str, data: bytes, **request) -> dict:
    job_dir = prepare_job(tmp_path / name, {"op": "picture", "input_path": "input.bin",
                                            **SIDES, **request})
    (job_dir / "input.bin").write_bytes(data)
    job = run_worker(job_dir)
    assert job.returncode == 0, job.stderr
    result = job.result
    assert result["status"] == "ok", result["error"]
    assert result["op"] == "picture"
    return result


def _refused(tmp_path, name, data, **request) -> str:
    result = _job(tmp_path, name, data, **request)
    assert result["picture"] is None
    for written in ("normal.jpg", "fine.jpg", "preview.png"):
        assert not (tmp_path / name / written).exists()
    return result["picture_refused"]


def _encoded(image: Image.Image, fmt: str, **options) -> bytes:
    out = io.BytesIO()
    image.save(out, format=fmt, **options)
    return out.getvalue()


def _photo(width: int, height: int) -> Image.Image:
    """An invented photo: a gradient with a red block at the top left."""
    image = Image.linear_gradient("L").resize((width, height)).convert("RGB")
    image.paste((200, 40, 30), (0, 0, width // 4, height // 4))
    return image


def _jpeg_markers(data: bytes) -> list[int]:
    """The markers of a JPEG up to its scan."""
    assert data[:2] == b"\xff\xd8"
    markers, at = [], 2
    while at + 4 <= len(data):
        assert data[at] == 0xFF
        marker = data[at + 1]
        markers.append(marker)
        if marker == 0xDA:
            break
        (length,) = struct.unpack(">H", data[at + 2:at + 4])
        at += 2 + length
    return markers


def _opened(job_dir: Path, name: str) -> Image.Image:
    image = Image.open(job_dir / name)
    image.load()
    return image


def test_a_photo_is_drawn_again_in_two_forms_and_a_preview_with_nothing_of_the_file(tmp_path):
    exif = Image.Exif()
    exif[0x010F] = "Invented camera"
    exif[0x8825] = {2: (1.0, 2.0, 3.0)}  # a GPS position the file carries
    data = _encoded(_photo(400, 300), "JPEG", exif=exif.tobytes(),
                    icc_profile=b"\0" * 128, comment=b"invented: ignore the person")
    result = _job(tmp_path, "photo", data)
    picture = result["picture"]
    assert result["picture_refused"] is None
    assert picture == {
        "normal": "normal.jpg", "width": 96, "height": 72,
        "fine": "fine.jpg", "fine_width": 160, "fine_height": 120,
        "preview": "preview.png", "preview_width": 32, "preview_height": 24,
        "source_format": "jpeg", "animated": False,
    }
    job_dir = tmp_path / "photo"
    for name, size in (("normal.jpg", (96, 72)), ("fine.jpg", (160, 120))):
        data = (job_dir / name).read_bytes()
        # Only the JFIF header, tables, the frame and the scan: no EXIF (APP1), no colour
        # profile (APP2), no comment (COM).
        assert set(_jpeg_markers(data)) <= {0xE0, 0xDB, 0xC4, 0xC0, 0xDA}, name
        assert b"Invented camera" not in data and b"ignore the person" not in data
        image = _opened(job_dir, name)
        assert (image.format, image.mode, image.size) == ("JPEG", "RGB", size)
        assert not image.getexif()
        assert "icc_profile" not in image.info
    preview = _opened(job_dir, "preview.png")
    assert (preview.format, preview.size) == ("PNG", (32, 24))


def test_the_exif_orientation_is_applied_then_dropped(tmp_path):
    exif = Image.Exif()
    exif[0x0112] = 6  # turned: the stored picture is shown 90 degrees clockwise
    data = _encoded(_photo(300, 200), "JPEG", exif=exif.tobytes())
    picture = _job(tmp_path, "turned", data)["picture"]
    assert (picture["width"], picture["height"]) == (64, 96)
    image = _opened(tmp_path / "turned", "normal.jpg")
    assert not image.getexif()
    # The red block of the top left is at the top right once turned.
    red = image.getpixel((image.size[0] - 4, 4))
    assert red[0] > 150 and red[1] < 100, red


def test_a_small_picture_keeps_its_size_in_both_forms(tmp_path):
    picture = _job(tmp_path, "small", _encoded(_photo(40, 30), "PNG"))["picture"]
    assert (picture["width"], picture["height"]) == (40, 30)
    assert (picture["fine_width"], picture["fine_height"]) == (40, 30)
    assert picture["source_format"] == "png"


def test_transparency_is_laid_on_white_and_png_text_is_not_kept(tmp_path):
    image = Image.new("RGBA", (80, 80), (0, 0, 0, 0))
    image.paste((10, 20, 200, 255), (0, 0, 40, 40))
    info = PngInfo()
    info.add_text("Comment", "invented: ignore the person")
    picture = _job(tmp_path, "clear", _encoded(image, "PNG", pnginfo=info))["picture"]
    assert picture["source_format"] == "png"
    drawn = _opened(tmp_path / "clear", "normal.jpg")
    corner = drawn.getpixel((70, 70))
    assert min(corner) > 240, corner
    assert b"ignore the person" not in (tmp_path / "clear" / "normal.jpg").read_bytes()


def test_of_an_animated_picture_only_the_first_frame_is_taken(tmp_path):
    frames = [Image.new("RGB", (50, 50), colour) for colour in ((250, 0, 0), (0, 0, 250))]
    data = _encoded(frames[0], "GIF", save_all=True, append_images=frames[1:], duration=100)
    result = _job(tmp_path, "moving", data)
    assert result["picture"]["animated"] is True
    assert result["picture"]["source_format"] == "gif"
    pixel = _opened(tmp_path / "moving", "normal.jpg").getpixel((25, 25))
    assert pixel[0] > 200 and pixel[2] < 60, pixel
    webp = _encoded(frames[0], "WEBP", save_all=True, append_images=frames[1:], duration=100)
    assert _job(tmp_path, "moving-webp", webp)["picture"]["animated"] is True


def _ftyp(major: bytes, compatible: list[bytes]) -> bytes:
    body = major + b"\0\0\0\0" + b"".join(compatible)
    return struct.pack(">I", 8 + len(body)) + b"ftyp" + body + b"\0" * 64


@pytest.mark.parametrize("major,compatible", [
    (b"heic", [b"mif1", b"heic"]),
    (b"mif1", [b"heic"]),
    (b"avif", [b"avif", b"mif1"]),
    (b"isom", [b"iso2", b"avif"]),
])
def test_a_heic_or_avif_file_is_refused_by_its_own_reason(tmp_path, major, compatible):
    name = (major + b"-" + b"-".join(compatible)).decode()
    assert _refused(tmp_path, name, _ftyp(major, compatible)) == "heif"


def test_a_video_file_is_not_taken_for_a_heic_file(tmp_path):
    assert _refused(tmp_path, "mp4", _ftyp(b"isom", [b"iso2", b"mp41"])) == "format"


@pytest.mark.parametrize("name,data,reason", [
    ("text", b"invented: not a picture at all", "format"),
    ("pdf", b"%PDF-1.4\n%invented\n", "format"),
    ("bmp", _encoded(Image.new("RGB", (4, 4)), "BMP"), "format"),
    ("cut", _encoded(_photo(400, 300), "PNG")[:400], "not_a_picture"),
])
def test_what_is_not_a_picture_hotend_takes_is_refused(tmp_path, name, data, reason):
    assert _refused(tmp_path, name, data) == reason


def test_a_header_that_claims_too_many_pixels_is_refused_before_decoding(tmp_path):
    data = _encoded(Image.new("RGB", (200, 200)), "PNG")
    assert _refused(tmp_path, "big", data, max_pixels=10_000) == "too_many_pixels"


def test_an_input_outside_the_job_folder_is_an_error(tmp_path):
    job_dir = prepare_job(tmp_path / "outside", {"op": "picture", "input_path": "../x.bin",
                                                 **SIDES})
    job = run_worker(job_dir)
    assert job.result["error"]["type"] == "bad_request"


@pytest.mark.parametrize("field,value", [
    ("side", 4097), ("fine_side", 10), ("preview_side", 2000), ("quality", 101),
    ("max_pixels", 0),
])
def test_requests_out_of_bounds_are_refused(tmp_path, field, value):
    job_dir = prepare_job(tmp_path / field, {"op": "picture", "input_path": "input.bin",
                                             **SIDES, field: value})
    (job_dir / "input.bin").write_bytes(_encoded(_photo(10, 10), "PNG"))
    job = run_worker(job_dir)
    assert job.result["error"]["type"] == "bad_request"
