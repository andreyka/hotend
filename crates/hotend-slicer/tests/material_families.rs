//! The material table and the G-code check's start-routine rows held to material families:
//! every material a plan can take to the slicer is of a family those rows know, so their
//! scoping never refuses a file after slicing; a material of any other family is refused
//! when the settings name it, before anything is planned or sliced.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use hotend_printer::{Profiles, Section};
use hotend_slicer::SystemProfiles;
use hotend_slicer::backend::catalogue;

#[test]
fn every_material_the_slicer_takes_has_its_own_start_routine_rows() {
    let table = SystemProfiles::builtin().unwrap();
    let catalogue = catalogue(&table, "bambu-x2d").expect("the X2D has a table");
    let families: Vec<String> = catalogue
        .materials
        .iter()
        .map(|entry| entry.family.clone().expect("every material has a family"))
        .collect();
    let known = ["PLA", "PETG", "TPU"];
    for family in &families {
        assert!(known.contains(&family.as_str()), "{family}");
    }
    let profiles = Profiles::builtin().unwrap();
    let x2d = profiles.printer("bambu-x2d").unwrap();
    for (code, section) in [
        ("M1015.3", Section::Start),
        ("M1015.4", Section::Start),
        ("M142", Section::Body),
    ] {
        let start: Vec<_> = x2d
            .family()
            .gcode
            .rows_of(code)
            .iter()
            .filter(|row| row.applies_in(section))
            .collect();
        for family in &families {
            let holding = start
                .iter()
                .filter(|row| row.holds_for(std::iter::once(family.as_str())))
                .count();
            assert_eq!(holding, 1, "{code} for {family}");
        }
        // Every start row is held to families, and to no family the table lacks.
        for row in &start {
            let scope = row.families.as_ref().expect("held to families");
            for family in scope {
                assert!(families.contains(family), "{code}: {family}");
            }
        }
    }
    // A material of another family is not in the table: the settings refuse it with the
    // materials the table lists, before a plan or a slice.
    let mut settings = hotend_core::Settings {
        printer_id: "bambu-x2d".into(),
        ..Default::default()
    };
    settings.material.id = "abs-generic".into();
    settings.material.family = "ABS".into();
    let error = settings.validate_material(Some(&catalogue)).unwrap_err();
    assert!(
        error.contains("`abs-generic` is not a material Hotend has a slicer profile for")
            && error
                .contains("known materials are: pla-basic, pla-generic, petg-basic, tpu-generic"),
        "{error}"
    );
}
