# Plate pictures: before and after

The main plate picture (`Metadata/plate_1.png`, 512 x 512) that a sliced file carries for the
printer and Bambu Connect, for the same public sample: `python/tests/models/cable_box.py`,
built and prepared by the engine for the X2D context of the engine tests (one plate, box
and lid), with no spool colour set (the neutral thumbnail grey `#a6a6a6`).

- `before.png`: the earlier way. The engine's diagnostic iso view of the plate (768 x 768:
  model colours, outlines, bounding box with dimensions, axis triad, caption) scaled to
  512 with a box filter, as `hotend_slicer::previews` did.
- `after.png`: `render.render_thumbnails`, the `plate` thumbnail: the parts alone in the
  filament colour on a transparent background, in perspective from the front (front left
  here: the lid lies behind the box from both front directions, a tie), with a soft contact
  shadow that fades out on every side, darker cavities, no plate, grid or text.

Both were drawn by the engine alone (Python), no slicer involved.
