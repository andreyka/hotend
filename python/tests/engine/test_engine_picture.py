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
        "quality": 88, "fine_quality": 88, "fine_subsampling": "4:4:4",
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
    ("max_pixels", 0), ("max_bytes", 1000), ("fine_max_bytes", 17 * 1024 * 1024),
])
def test_requests_out_of_bounds_are_refused(tmp_path, field, value):
    job_dir = prepare_job(tmp_path / field, {"op": "picture", "input_path": "input.bin",
                                             **SIDES, field: value})
    (job_dir / "input.bin").write_bytes(_encoded(_photo(10, 10), "PNG"))
    job = run_worker(job_dir)
    assert job.result["error"]["type"] == "bad_request"


def _s15(value: float) -> bytes:
    return struct.pack(">i", round(value * 65536))


def _icc_red_and_green_swapped() -> bytes:
    """An invented RGB display profile that is clearly not sRGB: sRGB's red and green
    primaries swapped, so that a red pixel of the file is green light."""
    def xyz(x, y, z):
        return b"XYZ \0\0\0\0" + _s15(x) + _s15(y) + _s15(z)

    name = b"invented profile, not sRGB\0"
    tags = [
        (b"desc", b"desc\0\0\0\0" + struct.pack(">I", len(name)) + name + b"\0" * 78),
        (b"cprt", b"text\0\0\0\0" + b"invented\0"),
        (b"wtpt", xyz(0.9642, 1.0, 0.8249)),
        (b"rXYZ", xyz(0.3851, 0.7169, 0.0971)),
        (b"gXYZ", xyz(0.4361, 0.2225, 0.0139)),
        (b"bXYZ", xyz(0.1431, 0.0606, 0.7141)),
        (b"rTRC", b"curv\0\0\0\0" + struct.pack(">IH", 1, 0x0233)),
        (b"gTRC", b"curv\0\0\0\0" + struct.pack(">IH", 1, 0x0233)),
        (b"bTRC", b"curv\0\0\0\0" + struct.pack(">IH", 1, 0x0233)),
    ]
    at = 128 + 4 + 12 * len(tags)
    table, body = struct.pack(">I", len(tags)), b""
    for signature, data in tags:
        data += b"\0" * (-len(data) % 4)
        table += signature + struct.pack(">II", at + len(body), len(data))
        body += data
    size = at + len(body)
    header = (struct.pack(">I", size) + b"\0" * 4 + struct.pack(">I", 0x02100000) + b"mntr"
              + b"RGB " + b"XYZ " + b"\0" * 12 + b"acsp" + b"\0" * 24 + struct.pack(">I", 0)
              + _s15(0.9642) + _s15(1.0) + _s15(0.8249) + b"\0" * 48)
    assert len(header) == 128
    return header + table + body


def _sampling(data: bytes) -> list[int]:
    """The sampling factors of a JPEG's components, from its frame header."""
    at = 2
    while True:
        marker = data[at + 1]
        (length,) = struct.unpack(">H", data[at + 2:at + 4])
        if marker in (0xC0, 0xC2):
            count = data[at + 9]
            return [data[at + 11 + 3 * n] for n in range(count)]
        at += 2 + length


def test_a_colour_profile_is_converted_to_srgb_before_it_is_dropped(tmp_path):
    picture = Image.new("RGB", (64, 48), (200, 30, 30))
    plain = _job(tmp_path, "plain", _encoded(picture, "PNG"))
    assert plain["picture"] is not None
    red = _opened(tmp_path / "plain", "normal.jpg").getpixel((32, 24))
    assert red[0] > 180 and red[1] < 60, red

    profiled = _encoded(picture, "PNG", icc_profile=_icc_red_and_green_swapped())
    _job(tmp_path, "profiled", profiled)
    for name in ("normal.jpg", "fine.jpg", "preview.png"):
        drawn = _opened(tmp_path / "profiled", name)
        assert "icc_profile" not in drawn.info, name
        pixel = drawn.getpixel((drawn.size[0] // 2, drawn.size[1] // 2))
        # The file's red is green light in its profile: green in sRGB.
        assert pixel[1] > 170 and pixel[0] < 70 and pixel[2] < 70, (name, pixel)

    # Transparency is kept through the conversion and laid on white after.
    clear = Image.new("RGBA", (64, 48), (0, 0, 0, 0))
    clear.paste((200, 30, 30, 255), (0, 0, 32, 48))
    _job(tmp_path, "profiled-clear",
         _encoded(clear, "PNG", icc_profile=_icc_red_and_green_swapped()))
    drawn = _opened(tmp_path / "profiled-clear", "normal.jpg")
    assert min(drawn.getpixel((56, 24))) > 240
    left = drawn.getpixel((8, 24))
    assert left[1] > 170 and left[0] < 70, left


@pytest.mark.parametrize("profile", [
    b"invented: not a colour profile at all" * 8,
    _icc_red_and_green_swapped()[:200],
])
def test_a_profile_that_cannot_be_used_leaves_the_pixels_as_they_are(tmp_path, profile):
    data = _encoded(Image.new("RGB", (64, 48), (200, 30, 30)), "PNG", icc_profile=profile)
    result = _job(tmp_path, "broken", data)
    assert result["picture_refused"] is None
    drawn = _opened(tmp_path / "broken", "normal.jpg")
    assert "icc_profile" not in drawn.info
    pixel = drawn.getpixel((32, 24))
    assert pixel[0] > 180 and pixel[1] < 60, pixel


def test_the_fine_form_keeps_its_colour_at_full_size_the_normal_form_at_half(tmp_path):
    picture = _job(tmp_path, "chroma", _encoded(_photo(400, 300), "PNG"))["picture"]
    assert (picture["quality"], picture["fine_quality"]) == (88, 88)
    assert picture["fine_subsampling"] == "4:4:4"
    # Luma sampled 2x2 against 1x1 colour is 4:2:0; all 1x1 is 4:4:4.
    assert _sampling((tmp_path / "chroma" / "normal.jpg").read_bytes()) == [0x22, 0x11, 0x11]
    assert _sampling((tmp_path / "chroma" / "fine.jpg").read_bytes()) == [0x11, 0x11, 0x11]


def _noise(width: int, height: int) -> Image.Image:
    """An invented picture of random pixels: as busy as a picture can be."""
    import random

    pixels = random.Random(7).randbytes(width * height * 3)
    return Image.frombytes("RGB", (width, height), pixels)


def test_a_busy_picture_steps_down_in_quality_to_fit_the_byte_cap(tmp_path):
    cap = 64 * 1024
    result = _job(tmp_path, "busy", _encoded(_noise(300, 300), "PNG"),
                  side=300, fine_side=300, preview_side=32, max_bytes=cap,
                  fine_max_bytes=cap)
    picture = result["picture"]
    assert (picture["fine_quality"], picture["fine_subsampling"]) != (88, "4:4:4")
    for name in ("normal.jpg", "fine.jpg"):
        assert (tmp_path / "busy" / name).stat().st_size <= cap, name


def test_a_picture_too_busy_at_every_quality_is_refused(tmp_path):
    data = _encoded(_noise(1000, 1000), "PNG")
    assert _refused(tmp_path, "too-busy", data, side=1000, fine_side=1000,
                    preview_side=32, max_bytes=64 * 1024,
                    fine_max_bytes=64 * 1024) == "too_busy"


def test_a_busy_picture_at_the_sent_sides_fits_the_byte_caps_without_lower_steps(tmp_path):
    caps = {"normal.jpg": 1536 * 1024, "fine.jpg": 3 * 1024 * 1024}
    result = _job(tmp_path, "busy-full", _encoded(_noise(2576, 2576), "PNG", compress_level=1),
                  side=1568, fine_side=2576, preview_side=384,
                  max_bytes=caps["normal.jpg"], fine_max_bytes=caps["fine.jpg"])
    picture = result["picture"]
    assert (picture["fine_width"], picture["width"]) == (2576, 1568)
    assert picture["quality"] >= 50 and picture["fine_quality"] >= 50
    for name, cap in caps.items():
        assert (tmp_path / "busy-full" / name).stat().st_size <= cap, name


def test_a_grey_picture_of_16_bits_keeps_its_gradient(tmp_path):
    import struct as packing

    width, height = 256, 32
    row = [1000 + x * 230 for x in range(width)]
    raw = b"".join(packing.pack("<" + "H" * width, *row) for _ in range(height))
    grey = Image.frombytes("I;16", (width, height), raw)
    plain = _encoded(grey, "PNG")
    profiled = _encoded(grey, "PNG", icc_profile=_icc_red_and_green_swapped())
    for name, data in (("grey16", plain), ("grey16-profiled", profiled)):
        result = _job(tmp_path, name, data)
        assert result["picture_refused"] is None
        for drawn_name in ("normal.jpg", "fine.jpg", "preview.png"):
            drawn = _opened(tmp_path / name, drawn_name)
            w, h = drawn.size
            left, middle, right = (drawn.convert("L").getpixel((x, h // 2))
                                   for x in (1, w // 2, w - 2))
            assert left < 30 and 100 < middle < 160 and right > 225, (
                name, drawn_name, left, middle, right)


def test_tiles_are_laid_out_in_rows_in_their_order_with_a_thin_white_gap(tmp_path):
    colours = [(200, 30, 30), (30, 200, 30), (30, 30, 200), (220, 220, 30), (30, 220, 220)]
    job_dir = prepare_job(tmp_path / "tiles", {
        "op": "picture", "input_path": "unused.bin", "side": 304, "fine_side": 304,
        "preview_side": 304, "quality": 95, "tiles": [f"tile-{n}.bin" for n in range(5)],
        "columns": 3})
    for n, colour in enumerate(colours):
        (job_dir / f"tile-{n}.bin").write_bytes(_encoded(Image.new("RGB", (160, 90), colour), "PNG"))
    job = run_worker(job_dir)
    assert job.returncode == 0, job.stderr
    out = job.result["picture"]
    # Three columns of 98 pixels and two gaps of 4; two rows of 55 (98 * 90 / 160) and a gap.
    assert (out["width"], out["height"]) == (302, 114)
    preview = Image.open(job_dir / "preview.png").convert("RGB")
    assert preview.size == (302, 114)

    def near(pixel, colour):
        return all(abs(a - b) < 30 for a, b in zip(pixel, colour, strict=True))

    centres = [(49, 27), (151, 27), (253, 27), (49, 86), (151, 86)]
    for centre, colour in zip(centres, colours, strict=True):
        assert near(preview.getpixel(centre), colour), (centre, preview.getpixel(centre))
    # The gap and the empty last cell are white.
    assert near(preview.getpixel((99, 27)), (255, 255, 255))
    assert near(preview.getpixel((253, 86)), (255, 255, 255))


def test_a_refused_tile_refuses_the_whole_and_tiles_need_columns(tmp_path):
    job_dir = prepare_job(tmp_path / "bad", {
        "op": "picture", "input_path": "unused.bin", "side": 96, "fine_side": 96,
        "preview_side": 32, "tiles": ["a.bin", "b.bin"], "columns": 2})
    (job_dir / "a.bin").write_bytes(_encoded(Image.new("RGB", (40, 30), (9, 9, 9)), "PNG"))
    (job_dir / "b.bin").write_bytes(b"not a picture")
    job = run_worker(job_dir)
    assert job.returncode == 0, job.stderr
    assert job.result["picture"] is None
    assert job.result["picture_refused"] == "format"
    for bad in ({"tiles": ["a.bin", "b.bin"]}, {"columns": 2},
                {"tiles": ["a.bin", "b.bin"], "columns": 3}, {"tiles": ["a.bin"], "columns": 1}):
        job_dir = prepare_job(tmp_path / f"bad-{len(str(bad))}", {
            "op": "picture", "input_path": "a.bin", "side": 96, "fine_side": 96,
            "preview_side": 32, **bad})
        job = run_worker(job_dir)
        assert job.result["error"]["type"] == "bad_request", bad
