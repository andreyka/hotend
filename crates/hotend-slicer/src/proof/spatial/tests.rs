#![allow(clippy::unwrap_used)]
use super::*;
use crate::output::gcode::ScanLimits;
use crate::proof::{GcodeFacts, scan};

fn read(paths: &str) -> Option<SpatialEvidence> {
    let text = format!(
        "; CONFIG_BLOCK_START
; support_top_z_distance = 0.2
; CONFIG_BLOCK_END
M83
G1 X500 Y600 Z10 E1
; MACHINE_START_GCODE_END
; CHANGE_LAYER
; LINE_WIDTH: 0.5
; OBJECT_ID: 12
; FEATURE: Outer wall
G1 X10 Y10 Z0.2
{paths}
; MACHINE_END_GCODE_START
G1 X450 Y470 Z500 E4"
    );
    scan(
        text.as_bytes(),
        GcodeFacts::builtin().unwrap(),
        &ScanLimits {
            header_bytes: 65536,
            scan_bytes: 65536,
            line_bytes: 200,
        },
    )
    .spatial
}

#[test]
fn first_layer_union_ignores_travel_retrace_support_and_brim() {
    let e = read(
        "G1 X20 E1
G1 X10 E1
; FEATURE: Brim
G1 X10 Y10.6
G1 X20 E1
; OBJECT_ID: 8
; FEATURE: Outer wall
G1 X30 Y10
G1 X40 E1
; FEATURE: Support
G1 X100 Y100
G1 X110 E1",
    )
    .unwrap();
    assert_eq!(e.model_bounds_mm, Some([[9.75, 40.25], [9.75, 10.25]]));
    assert_eq!(e.model_size_mm, Some([30.5, 0.5, 0.2]));
    assert_eq!(e.objects.len(), 2);
    assert_eq!(e.objects[0].object_id, 8);
    assert_eq!(e.objects[0].bounds_mm[0], [29.75, 40.25]);
    assert_eq!(e.objects[1].object_id, 12);
    assert_eq!(e.first_layer_islands, Some(2));
    assert_eq!(e.islands_without_brim, Some(1));
    assert!((e.first_layer_contact_mm2.unwrap() - 10.4).abs() < 0.35);
    assert!((e.smallest_island_mm2.unwrap() - 5.2).abs() < 0.2);
    assert_eq!(e.unsupported_islands, None);
}

#[test]
fn only_local_support_under_the_wall_counts_across_a_contact_gap() {
    let gcode = "G1 X20 E1
; FEATURE: Support interface
G1 X30 Y30
G1 X40 E1
; CHANGE_LAYER
; FEATURE: Outer wall
G1 X10 Y10 Z.4
G1 X20 E1
; CHANGE_LAYER
G1 X30 Y30 Z.6
G1 X40 E1";
    let held = read(gcode).unwrap();
    assert_eq!(held.unsupported_islands, Some(0));
    assert_eq!(held.first_unsupported_layer, None);
    assert_eq!(held.islands_without_brim, None);
    assert!(held.objects.is_empty(), "no object ID above layer 1");
    let displaced = read(&gcode.replacen("X30 Y30", "X30 Y70", 1)).unwrap();
    assert_eq!(displaced.unsupported_islands, Some(1));
    assert_eq!(displaced.first_unsupported_layer, Some(3));
    assert_eq!(held.model_bounds_mm, displaced.model_bounds_mm);
    let stale = read(&gcode.replace("Z.6", "Z.8")).unwrap();
    assert_eq!(stale.unsupported_islands, Some(1));
}

#[test]
fn a_contact_at_one_end_and_intentional_bridge_fill_do_not_trigger() {
    let e = read(
        "G1 X15 E1
; CHANGE_LAYER
G1 X15 Y10 Z.4
G1 X40 E1
; FEATURE: Bridge
G1 X70 Y50
G1 X80 E1",
    )
    .unwrap();
    assert_eq!(e.unsupported_islands, Some(0));
}

#[test]
fn arc_turns_relative_travel_and_retractions_preserve_envelope() {
    let e = read(
        "G3 X20 Y10 I5 J0 E2
G91
G1 X4 E.5
G1 Y50 E-1
G90
; LINE_WIDTH: 0.6
G1 X15 Y10
G1 X15 Y13 E1",
    )
    .unwrap();
    let size = e.model_size_mm.unwrap();
    assert_eq!(size[0], 14.5);
    assert!((size[1] - 8.55).abs() < 0.005);
    assert_eq!(e.model_bounds_mm.unwrap()[1][1], 13.3);
}

#[test]
fn incomplete_or_unreadable_paths_do_not_claim_measurements() {
    assert!(read("G1 X20 E1\n; FEATURE: Unmeasured\nG1 X25 E1").is_none());
    assert!(read("G1 X20 E1\n; LINE_WIDTH: NaN\nG1 X25 E1").is_none());
    assert!(read("G1 X20 E1\nG2 X25 R5 E1").is_none());
    assert!(read("G1 X20 E1\nG28\nG1 X21 E1").is_none());
    let outside = read("G1 X99999 Y99999 E1").unwrap();
    assert!(outside.first_layer_contact_mm2.is_none());
    assert!(outside.unsupported_islands.is_none());
    let mixed = read("G1 X20 E1\n; CHANGE_LAYER\nG1 X10 Z.4 E1\nG1 X20 Z.5 E1").unwrap();
    assert!(mixed.unsupported_islands.is_none());
    assert_eq!(mixed.first_layer_islands, Some(1));
}

#[test]
fn too_many_object_ids_withhold_the_object_breakdown() {
    use std::fmt::Write;
    let mut paths = String::new();
    for id in 1..=257 {
        writeln!(&mut paths, "; OBJECT_ID: {id}\nG1 X{} E1", 10 + id % 2).unwrap();
    }
    let e = read(&paths).unwrap();
    assert!(e.objects.is_empty());
    assert_eq!(e.first_layer_islands, Some(1));
}

#[test]
fn ambiguous_commands_and_unsupported_frames_withhold_envelopes() {
    for movement in [
        "G1 XNaN Y12 E1",
        "G1 X12 X13 E1",
        "G1 X12 ENaN",
        "G18\nG2 X15 Y15 I0 J5 E1",
        "G1 X30 Y12 E1 X12",
    ] {
        assert!(
            read(&format!("G1 X20 E1\n{movement}")).is_none(),
            "{movement}"
        );
    }
}

#[test]
fn resource_exhaustion_never_publishes_a_partial_footprint() {
    let mut t = Tracker::new();
    t.layer(1, &BTreeMap::new());
    t.feature("Outer wall", false, false, true);
    t.comment("LINE_WIDTH: 3");
    for _ in 0..500 {
        t.extrude([Some(-4.0); 2], [Some(260.0); 2], Some(0.2), None)
            .unwrap();
        if t.contact.is_none() {
            break;
        }
    }
    let e = t.finish().unwrap();
    assert_eq!(e.model_size_mm, Some([267., 267., 0.2]));
    assert!(e.first_layer_contact_mm2.is_none());
    assert!(e.first_layer_islands.is_none());
}

#[test]
fn spent_arc_raster_budget_preserves_exact_envelope_without_partial_maps() {
    let mut t = Tracker::new();
    t.layer(1, &BTreeMap::new());
    t.feature("Outer wall", false, false, true);
    t.comment("LINE_WIDTH: 0.5");
    t.arc_steps_left = 0;
    t.extrude(
        [Some(10.), Some(20.)],
        [Some(10.), Some(20.)],
        Some(0.2),
        Some((true, [Some(5.), Some(0.)])),
    )
    .unwrap();
    let result = t.finish().unwrap();
    assert_eq!(
        result.model_bounds_mm,
        Some([[9.75, 20.25], [14.75, 25.25]])
    );
    assert!(result.first_layer_contact_mm2.is_none());
    assert!(result.unsupported_islands.is_none());
}
