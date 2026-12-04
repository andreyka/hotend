"""The plate thumbnails: the pictures a sliced file carries for the printer and Bambu Connect.

They are drawn from invented shapes here, in process (no worker), and once through the worker
in a prepare request (test_engine_prepare.py). The stored pictures under
`data/thumbnails/` are Hotend's own renders of the scene below; after a deliberate change to
the look, write them again with `HOTEND_WRITE_THUMBNAILS=1` and look at them before
committing.
"""

from __future__ import annotations

import inspect
import io
import os
from pathlib import Path

import numpy as np
import pytest
from build123d import Box, Cylinder, Location
from PIL import Image

from hotend_engine import render
from hotend_engine.parts import NamedPart
from hotend_engine.render import THUMBNAILS, render_thumbnails
from hotend_engine.tessellate import tessellate

STORED = Path(__file__).resolve().parent / "data" / "thumbnails"
RED = "#d03a2f"


def _scene(colours=("#4c78a8", "#f58518")):
    """A box with a post beside it, on a 256 mm plate."""
    box = Box(40, 30, 20).moved(Location((110, 120, 10)))
    post = Cylinder(6, 35).moved(Location((150, 130, 17.5)))
    parts = [NamedPart("box", box, colours[0]), NamedPart("post", post, colours[1])]
    return list(tessellate(parts).meshes.values())


@pytest.fixture(scope="module")
def pictures():
    return render_thumbnails(_scene(), RED)


def _rgba(png: bytes) -> np.ndarray:
    image = Image.open(io.BytesIO(png))
    assert image.mode == "RGBA"
    return np.asarray(image)


def test_every_thumbnail_is_rgba_at_bambu_studios_size(pictures):
    assert set(pictures) == set(THUMBNAILS) == {"plate", "plate_small", "plate_no_light", "top"}
    for name, side in THUMBNAILS.items():
        image = Image.open(io.BytesIO(pictures[name]))
        assert (image.size, image.mode) == ((side, side), "RGBA"), name
        # 8-bit RGBA, colour type 6, as Bambu Studio writes them.
        assert pictures[name][24:26] == bytes([8, 6]), name


def test_the_background_is_transparent_and_the_parts_are_there(pictures):
    for name in THUMBNAILS:
        pixels = _rgba(pictures[name])
        corners = pixels[[0, 0, -1, -1], [0, -1, 0, -1]]
        assert (corners[:, 3] == 0).all(), name
        opaque = pixels[:, :, 3] == 255
        assert opaque.mean() > 0.04, name      # not empty
        assert opaque.mean() < 0.9, name       # and not a filled square


def test_the_parts_are_drawn_in_the_filament_colour_not_the_models_colours(pictures):
    red = np.array([0xD0, 0x3A, 0x2F])
    flat = _rgba(pictures["plate_no_light"])
    solid = flat[flat[:, :, 3] == 255][:, :3].astype(int)
    exact = (np.abs(solid - red).max(axis=1) <= 1).mean()
    assert exact > 0.5                          # the flat picture is the colour itself
    for name in ("plate", "top"):
        pixels = _rgba(pictures[name])
        solid = pixels[pixels[:, :, 3] == 255][:, :3].astype(int)
        reddish = (solid[:, 0] > solid[:, 1] + 40) & (solid[:, 0] > solid[:, 2] + 40)
        assert reddish.mean() > 0.5, name
    # The lit picture is shaded: several tones of the colour, not one flat fill. (From above
    # every upward face faces the same way, so the top picture may be one tone.)
    pixels = _rgba(pictures["plate"])
    solid = pixels[pixels[:, :, 3] == 255][:, :3].astype(int)
    assert len(np.unique(solid[:, 0])) > 20
    # The model's own part colours change nothing.
    assert render_thumbnails(_scene(("#00ff00", "#0000ff")), RED) == pictures


def test_a_grey_spool_gives_grey_parts():
    pixels = _rgba(render_thumbnails(_scene(), "#a6a6a6")["plate_no_light"])
    solid = pixels[pixels[:, :, 3] == 255][:, :3].astype(int)
    assert (solid.max(axis=1) - solid.min(axis=1)).max() <= 12


def test_there_is_no_text_box_edge_or_triad(pictures):
    # No near-black opaque pixel anywhere: no caption, no outline, no box lines. (The shadow
    # is dark but never opaque.)
    for name in THUMBNAILS:
        pixels = _rgba(pictures[name])
        seen = pixels[pixels[:, :, 3] == 255][:, :3].astype(int)
        assert seen.max(axis=1).min() > 40, name
    # And the code that draws them writes no text.
    source = inspect.getsource(render_thumbnails)
    assert "ImageDraw" not in source and ".text(" not in source


def test_only_a_soft_shadow_lies_under_the_parts_with_no_plate_and_no_edge(pictures):
    pixels = _rgba(pictures["plate"])
    alpha = pixels[:, :, 3].astype(int)
    shadow = (alpha > 0) & (alpha < 255)
    assert shadow.mean() > 0.02                 # the parts sit on something
    # It is a dark, see-through shade, not a plate: away from the parts' own soft edges, no
    # light pixel that is not opaque.
    near_parts = alpha == 255
    for _ in range(3):
        near_parts = (near_parts | np.roll(near_parts, 1, 0) | np.roll(near_parts, -1, 0)
                      | np.roll(near_parts, 1, 1) | np.roll(near_parts, -1, 1))
    assert pixels[shadow & ~near_parts & (alpha > 32)][:, :3].max() < 80
    # It fades out on every side before the edge of the picture: no visible cut.
    border = np.concatenate([alpha[0], alpha[-1], alpha[:, 0], alpha[:, -1]])
    assert border.max() <= 2
    # Without a plate, the picture reaches transparency smoothly: no jump of opacity
    # between neighbours outside the parts.
    away = ~near_parts
    for axis in (0, 1):
        step = np.abs(np.diff(alpha, axis=axis))
        both = (away[1:, :] & away[:-1, :]) if axis == 0 else (away[:, 1:] & away[:, :-1])
        assert step[both].max() <= 20, axis
    # The top picture is the parts alone: only the edges of the parts are partly covered.
    top_alpha = _rgba(pictures["top"])[:, :, 3]
    assert ((top_alpha > 0) & (top_alpha < 255)).mean() < 0.01


def test_the_view_is_the_front_one_that_shows_the_hidden_piece_best():
    from hotend_engine.render import THUMB_VIEWS, _choose_view, _framing_points

    def chosen(parts):
        meshes = list(tessellate(parts).meshes.values())
        allv = np.concatenate([m.vertices for m in meshes])
        low, high = allv.min(axis=0), allv.max(axis=0)
        size = float(max(high - low))
        points = _framing_points(meshes, low, high, size)
        radius = 0.5 * float(np.linalg.norm(high - low))
        return _choose_view(meshes, points, (low + high) / 2, radius)

    wall = Box(60, 6, 40).moved(Location((128, 100, 20)))
    # A low block behind the wall's right end is hidden from the front left (the wall
    # covers it) and seen from the front right past the wall's end.
    hidden_right = Box(12, 12, 8).moved(Location((166, 112, 4)))
    assert chosen([NamedPart("wall", wall, "#888888"),
                   NamedPart("block", hidden_right, "#888888")]) == THUMB_VIEWS[1]
    # Mirrored, and with nothing hidden either way: the front left, so the choice is stable.
    hidden_left = Box(12, 12, 8).moved(Location((90, 112, 4)))
    assert chosen([NamedPart("wall", wall, "#888888"),
                   NamedPart("block", hidden_left, "#888888")]) == THUMB_VIEWS[0]
    apart = Box(12, 12, 8).moved(Location((128, 60, 4)))
    assert chosen([NamedPart("wall", wall, "#888888"),
                   NamedPart("block", apart, "#888888")]) == THUMB_VIEWS[0]


def test_the_same_scene_gives_the_same_bytes(pictures):
    assert render_thumbnails(_scene(), RED) == pictures


def test_a_colour_written_otherwise_is_refused():
    for colour in ("red", "#12345", "#gggggg", "d03a2f", "#d03a2f00", ""):
        with pytest.raises(ValueError, match="#rrggbb"):
            render_thumbnails(_scene(), colour)


def test_nothing_to_draw_gives_transparent_pictures():
    pictures = render_thumbnails([], RED)
    for name, side in THUMBNAILS.items():
        pixels = _rgba(pictures[name])
        assert pixels.shape == (side, side, 4) and not pixels[:, :, 3].any(), name


def test_the_pictures_match_the_stored_ones(pictures):
    if os.environ.get("HOTEND_WRITE_THUMBNAILS") == "1":
        STORED.mkdir(parents=True, exist_ok=True)
        for name, png in pictures.items():
            (STORED / f"{name}.png").write_bytes(png)
    for name in THUMBNAILS:
        stored = _rgba((STORED / f"{name}.png").read_bytes()).astype(int)
        drawn = _rgba(pictures[name]).astype(int)
        assert stored.shape == drawn.shape, name
        difference = np.abs(stored - drawn)
        # A tolerance for floating point between machines, not for a change of look.
        assert difference.mean() < 0.5, (name, difference.mean())
        assert (difference.max(axis=2) > 24).mean() < 0.002, name


def test_the_assistants_views_are_not_changed_by_the_thumbnails():
    # render_view keeps its own look: white background, caption, box and triad.
    png = render.render_view(_scene(), "iso", (200, 160))
    image = Image.open(io.BytesIO(png))
    assert image.mode == "RGB" and image.size == (200, 160)
