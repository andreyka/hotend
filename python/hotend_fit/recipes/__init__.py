"""Recipes: short model scripts for common maker tasks, written for Hotend's script form.

Each module of this package is a complete model script (`PARAMS`, optionally `CONTRACT`, and
`build(p, ctx)`) that builds through the engine at its defaults in PLA and PETG. The
engine's docs index serves each one as an entry of kind `recipe` (`read_docs` "keyhole",
"magnet pocket", "insert"): its docstring says what it shows and when to use it, followed by its code. Joints come from the
feature cards; where no card fits, the gap comes from `ctx.fit.clearance` and the docstring
says that no card verifies it.
"""

from __future__ import annotations


def list_recipes() -> list[str]:
    """The recipes for common maker tasks, each a short model script to start from, found by
    `read_docs` under `hotend_fit.recipes.<name>`: bevel_pair, board_on_standoffs, box_screw_lid,
    box_snap_lid, cable_slot, device_case, device_stand, divider_tray, drawer_organiser,
    fillet_refused, heat_set_insert, hinge_pin, keyhole_hanger, knob_d_shaft, label_recess,
    magnet_pocket, motion_gate, port_opening, side_text, snap_hook_closure, spacer_washer,
    split_two_parts, spur_train, teardrop_hole, threaded_pair, tube_clip, vented_wall, wall_bracket."""
    import pkgutil

    return sorted(info.name for info in pkgutil.iter_modules(__path__))
