//! The brief's supports line and the slicer: the kind and the angle the brief names are the
//! ones the installed Bambu Studio profiles hold (the keymap's `installed` values, which every
//! measured slice echoed), and the rule data's own. This test is the one link between the
//! rule data and the keymap: a change to either alone fails it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use hotend_core::settings::Settings;
use hotend_settings::RuleBook;
use hotend_settings::model::Field;
use hotend_settings::rules::STOCK_SUPPORT_KIND;
use hotend_slicer::keymap::{Keymap, Role};

#[test]
fn the_briefs_supports_line_names_what_the_installed_profiles_hold() {
    let keymap = Keymap::builtin().unwrap();
    let kind_row = keymap.row(Role::Process, "support_type").unwrap();
    assert_eq!(kind_row.field, Field::SupportsKind);
    let installed_kind = kind_row
        .installed
        .as_deref()
        .expect("installed support kind");
    // Hotend's token for the installed slicer text.
    let (token, _) = kind_row
        .tokens
        .iter()
        .find(|(_, text)| text == installed_kind)
        .expect("the installed kind is one of the row's tokens");
    let angle_row = keymap
        .row(Role::Process, "support_threshold_angle")
        .unwrap();
    assert_eq!(angle_row.field, Field::SupportsThreshold);
    let installed_angle: i64 = angle_row
        .installed
        .as_deref()
        .expect("installed support angle")
        .parse()
        .unwrap();

    // The rule data and the rules' stock kind are those.
    assert_eq!(STOCK_SUPPORT_KIND.as_str(), *token);
    let threshold = RuleBook::builtin().unwrap().data().supports.threshold_deg;
    assert_eq!(threshold, installed_angle);

    // And the brief says them.
    let brief = hotend_core::brief::brief(&Settings::default(), None, &[]);
    let line = brief
        .lines()
        .find(|line| line.starts_with("supports = "))
        .expect("a supports line");
    assert!(
        line.starts_with(&format!(
            "supports = {token}, threshold {installed_angle} degrees from the bed,"
        )),
        "{line}"
    );
}
