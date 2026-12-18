//! The proof: a sliced file judged against the print settings Hotend asked for
//! (a first, narrow version).
//!
//! The sliced G-code is hostile input. [`scan`] reads it once, with the limits of the output
//! reader, and keeps only parsed values: the settings block (with the keys of values it had to
//! drop), the plate, the filament list, and per first layer the state in force at every
//! extruding move (bed target, part, auxiliary and chamber fans, feed rate per feature). The
//! state is tracked from the first line, so what the start routine sets counts. [`judge`] is
//! pure: it compares that scan with the settings and gives a [`ProofReport`], which holds only
//! numbers, flags, Hotend's own tokens, ids of Hotend's tables and codes. No text of the file
//! is copied into it.
//!
//! Order, each a precondition of the next:
//! 1. completeness: the scan read the whole file, the settings block ended inside the bytes
//!    kept for it, every enabled keymap key is stated once and not dropped, the first two
//!    layer markers and a third layer were seen, every extruding move of the first layer
//!    carries a feature of the closed list, and its feed rate, bed target and fan states were
//!    commanded. Otherwise `proof_incomplete`: a row never passes because nothing was seen;
//! 2. the echo: every enabled keymap row's stated value lies in its field's hard range
//!    (`profile_value_out_of_range`); every field Hotend asked for states the asked value
//!    (a limit: at most the limit, and one of the values the helper wrote); an unwritten
//!    sticking field states the recorded baseline of rule STK-1 (`setting_not_applied`);
//! 3. the measured facts, read from the commands: the plate, one filament, the bed target at
//!    every extruding move of layer 1 and at the first of layer 3, the part fan off and the
//!    auxiliary fans at most the asked percentage on layer 1, the part fan first on after the
//!    asked number of layers, the feed rates of layer 1 per feature, the brim present exactly
//!    when one is asked for, and no prime tower.
//!
//! The marker words, the fan words and the feature list are printer-family facts. They are in
//! a slicer-side data table (`profiles/bambu-gcode-facts.toml`) for now, because this crate does
//! not depend on `hotend-printer`, where they belong.

pub mod analysis;
mod spatial;
pub use spatial::{ModelEnvelope, SpatialEvidence};

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::sync::OnceLock;

use hotend_settings::model::{Field, PrintSettings, Value};
use serde::{Deserialize, Serialize};

use crate::error::SlicerError;
use crate::keymap::{Echo, Keymap, Op, Row};
use crate::output::gcode::ScanLimits;
use crate::system::{BedType, SystemProfiles};

const FACTS_TOML: &str = include_str!("../profiles/bambu-gcode-facts.toml");
const FACTS_FILE: &str = "profiles/bambu-gcode-facts.toml";

/// Most settings kept from one settings block.
const MAX_CONFIG_KEYS: usize = 4096;
/// Longest setting value kept; a longer one is recorded as dropped, by its key.
const MAX_CONFIG_VALUE: usize = 512;
/// Most entries an echoed value may have.
const MAX_ECHO_ENTRIES: usize = 16;
/// How far a commanded bed temperature may lie from the asked one.
const BED_SLACK_C: f64 = 1.0;
/// How far a first layer feed rate may lie above the asked speed.
const SPEED_SLACK_MM_S: f64 = 0.5;
/// How far a commanded layer height may lie from the planned one, mm.
const HEIGHT_SLACK_MM: f64 = 0.001;

/// Which first layer speed holds for a feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    Wall,
    Fill,
}

/// One feature of the closed list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    pub name: String,
    pub bound: Bound,
    pub verified: bool,
}

/// The printer-family facts the proof reads (`profiles/bambu-gcode-facts.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GcodeFacts {
    schema: u32,
    pub revision: String,
    pub measured_on: String,
    pub layer_marker: String,
    pub feature_prefix: String,
    pub config_start: String,
    pub config_end: String,
    pub part_fans: Vec<u8>,
    pub aux_fans: Vec<u8>,
    pub chamber_fan: u8,
    pub tower_word: String,
    pub brim_feature: String,
    /// The comment that ends the printer's start routine, and the one that starts its end
    /// routine: the part's moves lie between them.
    pub start_end: String,
    pub end_start: String,
    /// The feature of the outer wall, whose speed and acceleration have limits of their own.
    pub outer_wall_feature: String,
    /// The feature of wall lines that hang over nothing, held to the outer wall's speed limit.
    pub overhang_wall_feature: String,
    /// The features of support material, on any layer: support is present exactly when the
    /// file has an extruding move under one of them.
    pub support_features: Vec<String>,
    pub feature: Vec<Feature>,
}

impl GcodeFacts {
    /// The table compiled into this build.
    pub fn builtin() -> Result<&'static GcodeFacts, SlicerError> {
        static BUILTIN: OnceLock<Result<GcodeFacts, String>> = OnceLock::new();
        BUILTIN
            .get_or_init(|| GcodeFacts::from_toml(FACTS_TOML))
            .as_ref()
            .map_err(|message| SlicerError::Data {
                file: FACTS_FILE,
                message: message.clone(),
            })
    }

    /// Parses and checks a table in the format of the data file.
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let facts: GcodeFacts = toml::from_str(text).map_err(|e| e.to_string())?;
        if facts.schema != 1 {
            return Err(format!("unsupported schema {}", facts.schema));
        }
        let word = |text: &str| {
            (1..=40).contains(&text.len())
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | ' '))
                && !text.starts_with(' ')
                && !text.ends_with(' ')
        };
        let words = [
            &facts.layer_marker,
            &facts.feature_prefix,
            &facts.config_start,
            &facts.config_end,
            &facts.tower_word,
            &facts.brim_feature,
            &facts.start_end,
            &facts.end_start,
            &facts.outer_wall_feature,
            &facts.overhang_wall_feature,
        ];
        if !words.iter().all(|text| word(text)) {
            return Err("a marker word has a character that is not allowed".into());
        }
        if facts.support_features.is_empty()
            || facts
                .support_features
                .iter()
                .any(|name| !word(name) || name.contains(':'))
        {
            return Err("every support feature is a plain name".into());
        }
        if facts.feature.is_empty()
            || facts.feature.iter().any(|feature| {
                !word(&feature.name) || feature.name.contains(':') || !feature.verified
            })
        {
            return Err("every feature is a plain, measured name".into());
        }
        if !facts
            .feature
            .iter()
            .any(|feature| feature.name == facts.brim_feature)
        {
            return Err("the brim feature is not in the feature list".into());
        }
        if !facts
            .feature
            .iter()
            .any(|feature| feature.name == facts.outer_wall_feature)
        {
            return Err("the outer wall feature is not in the feature list".into());
        }
        let fan_ok = |index: &u8| *index <= 15;
        if facts.part_fans.is_empty()
            || facts.aux_fans.is_empty()
            || !facts.part_fans.iter().chain(&facts.aux_fans).all(fan_ok)
            || !fan_ok(&facts.chamber_fan)
        {
            return Err("the fan words are not plain fan indices".into());
        }
        Ok(facts)
    }

    fn feature_index(&self, name: &str) -> Option<usize> {
        self.feature.iter().position(|feature| feature.name == name)
    }
}

/// The first layer as the commands set it: the state in force at its extruding moves.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct FirstLayer {
    /// Extruding moves in X or Y.
    pub moves: u64,
    /// Moves under no feature or a feature that is not in the closed list.
    pub unlisted: u64,
    /// The highest feed rate per feature of the closed list, in mm/s.
    pub feed_max_mm_s: BTreeMap<usize, f64>,
    /// Moves with no feed rate commanded before them.
    pub feed_unknown: u64,
    /// The lowest and highest bed target in force.
    pub bed_c: Option<[f64; 2]>,
    pub bed_unknown: u64,
    /// The highest part fan value (0 to 255) in force.
    pub part_fan_max: Option<f64>,
    pub part_fan_unknown: u64,
    /// The highest auxiliary fan value (0 to 255) in force.
    pub aux_fan_max: Option<f64>,
    pub aux_fan_unknown: u64,
    /// The highest chamber fan value (0 to 255) in force.
    pub chamber_fan_max: Option<f64>,
    /// Moves under the brim feature.
    pub brim_moves: u64,
}

/// What one G-code stream shows the proof. Parsed values only.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ProofScan {
    /// The settings block, by key. Values are kept only as long as a value may be; they are
    /// parsed by [`judge`] and never copied into a report.
    pub config: BTreeMap<String, String>,
    /// Keys stated twice.
    pub duplicate: BTreeSet<String>,
    /// Keys whose value was too long to keep.
    pub dropped: BTreeSet<String>,
    /// The settings block started and ended inside the bytes kept for it.
    pub config_complete: bool,
    /// The filament numbers of the header's `; filament:` line.
    pub filament_ids: Vec<u32>,
    /// Layer markers seen.
    pub layers_seen: u32,
    pub first_layer: FirstLayer,
    /// The bed target at the first extruding move of layer 3: `Some(None)` when it was never
    /// commanded, `None` when layer 3 had no extruding move.
    pub layer_3_bed_c: Option<Option<f64>>,
    /// The layer of the first part fan command above 0 after the first layer marker.
    pub first_part_fan_on_layer: Option<u32>,
    /// A feature whose name contains the tower word was seen.
    pub tower_seen: bool,
    /// Extruding moves under a support feature, on any layer.
    pub support_moves: u64,
    /// Positive filament motion on support paths within a complete native print section.
    pub support_filament_mm: Option<f64>,
    /// The box of every support extruding move, `[[x low, x high], [y low, y high]]` in mm:
    /// the start and end of each (an arc: the box of its whole circle); `None` without one.
    pub support_box: Option<[[f64; 2]; 2]>,
    /// Actual support endpoints between the start and end routines. Unlike the
    /// conservative edge-warning box this excludes untraversed portions of arcs.
    pub support_endpoints: Option<[[f64; 2]; 2]>,
    /// The part's extruding moves from the commands: after the start routine's end marker and
    /// before the end routine's start marker.
    pub part: PartMoves,
    /// Optional spatial measurements. These never waive a check.
    pub spatial: Option<SpatialEvidence>,
    /// The stream was longer than the scan limit or could not be read to its end.
    pub incomplete: bool,
}

/// The part's extruding moves as the commands give them: their heights, and on layer 2 and
/// up their speed and acceleration. Layers are counted by the layer marker; the heights are
/// the commanded `Z` (absolute or relative, set by `G92`, unknown after `G28`), so the
/// marker's layer 1 is checked against the commands: it must be the lowest height at which
/// the part extrudes, and no other extruding move may lie at or below it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PartMoves {
    /// The start routine's end marker was seen.
    pub start_ended: bool,
    /// Extruding moves of the part: after the start routine, before the end routine.
    pub moves: u64,
    /// The lowest and highest height of the extruding moves of layer 1.
    pub layer_1_z: Option<[f64; 2]>,
    /// The lowest and highest height of the extruding moves of layer 2.
    pub layer_2_z: Option<[f64; 2]>,
    /// The lowest height of an extruding move that is not on layer 1.
    pub other_lowest_z: Option<f64>,
    /// Extruding moves with no height commanded before them.
    pub z_unknown: u64,
    /// Extruding moves of the part on layer 2 and up.
    pub above_layer_1: u64,
    /// Outer wall moves on layer 2 and up.
    pub outer_wall_moves: u64,
    /// The highest feed rate of the outer wall on layer 2 and up, in mm/s.
    pub outer_wall_feed_max_mm_s: Option<f64>,
    /// The highest feed rate of wall lines that hang over nothing on layer 2 and up, mm/s.
    pub overhang_wall_feed_max_mm_s: Option<f64>,
    /// Such moves with no feed rate commanded before them.
    pub overhang_wall_feed_unknown: u64,
    /// Outer wall moves on layer 2 and up with no feed rate commanded before them.
    pub outer_wall_feed_unknown: u64,
    /// The highest acceleration in force at an extruding move on layer 2 and up, mm/s².
    pub accel_max: Option<f64>,
    /// Extruding moves on layer 2 and up with no readable acceleration in force.
    pub accel_unknown: u64,
    /// The highest acceleration in force at an outer wall move on layer 2 and up, mm/s².
    pub outer_wall_accel_max: Option<f64>,
    /// Outer wall moves on layer 2 and up with no readable acceleration in force.
    pub outer_wall_accel_unknown: u64,
}

struct State<'a> {
    facts: &'a GcodeFacts,
    scan: ProofScan,
    spatial: Option<spatial::Tracker>,
    in_config: bool,
    config_started: bool,
    layer: u32,
    feature: Option<Option<usize>>,
    feature_is_brim: bool,
    feature_is_support: bool,
    support_filament_mm: f64,
    feed_mm_min: Option<f64>,
    bed_c: Option<f64>,
    fans: [Option<f64>; 16],
    e_absolute: bool,
    e: f64,
    /// `G91`: X and Y are relative.
    xy_relative: bool,
    /// The nozzle's X and Y, when known.
    at: [Option<f64>; 2],
    /// The commanded height, when known.
    z: Option<f64>,
    /// The acceleration of the last `M204 S<value>`; `None` before one, or after an `M204` of
    /// any other form.
    accel: Option<f64>,
    feature_is_outer_wall: bool,
    feature_is_overhang_wall: bool,
    /// The start routine's end marker was seen.
    after_start: bool,
    /// The end routine's start marker was seen: its moves are not the part's.
    in_end: bool,
}

impl State<'_> {
    fn comment(&mut self, body: &str, in_header: bool, too_long: bool) {
        let facts = self.facts;
        if body == facts.config_start && in_header {
            self.in_config = true;
            self.config_started = true;
            return;
        }
        if body == facts.config_end {
            if self.in_config && in_header {
                self.scan.config_complete = self.config_started;
            }
            self.in_config = false;
            return;
        }
        if self.in_config && in_header {
            let (key, value) = match body.split_once(" = ") {
                Some((key, value)) => (key.trim(), Some(value.trim())),
                None => match body.strip_suffix(" =") {
                    Some(key) => (key.trim(), Some("")),
                    None => (body.split(' ').next().unwrap_or(""), None),
                },
            };
            let plain = !key.is_empty()
                && key.len() <= 64
                && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !plain {
                return;
            }
            match value {
                Some(value) if !too_long && value.len() <= MAX_CONFIG_VALUE => {
                    if self.scan.config.contains_key(key) {
                        self.scan.duplicate.insert(key.to_owned());
                    } else if self.scan.config.len() < MAX_CONFIG_KEYS {
                        self.scan.config.insert(key.to_owned(), value.to_owned());
                    } else {
                        self.scan.dropped.insert(key.to_owned());
                    }
                }
                _ if self.scan.dropped.len() < MAX_CONFIG_KEYS => {
                    self.scan.dropped.insert(key.to_owned());
                }
                _ => {}
            }
            return;
        }
        if too_long {
            return;
        }
        if body == facts.layer_marker {
            self.layer = self.layer.saturating_add(1);
            self.scan.layers_seen = self.layer;
            if let Some(spatial) = &mut self.spatial {
                spatial.layer(self.layer, &self.scan.config);
            }
            return;
        }
        if body == facts.start_end {
            self.after_start = true;
            self.scan.part.start_ended = true;
            return;
        }
        if body == facts.end_start {
            self.in_end = true;
            return;
        }
        if let Some(spatial) = &mut self.spatial {
            spatial.comment(body);
        }
        if let Some(name) = body.strip_prefix(facts.feature_prefix.as_str()) {
            let name = name.trim();
            if name
                .to_ascii_lowercase()
                .contains(&facts.tower_word.to_ascii_lowercase())
            {
                self.scan.tower_seen = true;
            }
            self.feature = Some(facts.feature_index(name));
            self.feature_is_brim = name == facts.brim_feature;
            self.feature_is_outer_wall = name == facts.outer_wall_feature;
            self.feature_is_overhang_wall = name == facts.overhang_wall_feature;
            self.feature_is_support = facts.support_features.iter().any(|known| known == name);
            if let Some(spatial) = &mut self.spatial {
                spatial.feature(
                    name,
                    self.feature_is_brim,
                    self.feature_is_support,
                    self.feature_is_outer_wall || self.feature_is_overhang_wall,
                );
            }
            return;
        }
        if in_header
            && !self.config_started
            && self.scan.filament_ids.is_empty()
            && let Some(rest) = body.strip_prefix("filament:")
        {
            let ids: Option<Vec<u32>> = rest
                .split(',')
                .take(65)
                .map(|id| {
                    id.trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|id| (1..=64).contains(id))
                })
                .collect();
            self.scan.filament_ids = ids.filter(|ids| ids.len() <= 64).unwrap_or_default();
        }
    }

    fn command(&mut self, line: &str) {
        let mut words = line.split_whitespace();
        let Some(word) = words.next() else {
            return;
        };
        if word.eq_ignore_ascii_case("M204") {
            // Only `M204 S<value>` sets the acceleration Hotend reads; any other form leaves it
            // unknown.
            let mut rest = line.split_whitespace().skip(1);
            self.accel = match (rest.next(), rest.next()) {
                (Some(token), None) => token
                    .strip_prefix(['S', 's'])
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite() && (0.0..=100_000.0).contains(value)),
                _ => None,
            };
            return;
        }
        let mut params: [Option<f64>; 9] = [None; 9];
        const LETTERS: [char; 9] = ['X', 'Y', 'E', 'F', 'S', 'P', 'Z', 'I', 'J'];
        let mut ambiguous = false;
        for token in words.by_ref().take(16) {
            let mut chars = token.chars();
            let Some(letter) = chars.next().map(|c| c.to_ascii_uppercase()) else {
                continue;
            };
            if let Some(index) = LETTERS.iter().position(|known| *known == letter) {
                if params[index].is_some() {
                    ambiguous = true;
                    continue;
                }
                params[index] = chars
                    .as_str()
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && value.abs() <= 100_000.0);
                ambiguous |= params[index].is_none();
            }
        }
        let [x, y, e, f, s, p, z, i, j] = params;
        let code = word.to_ascii_uppercase();
        // The historic proof consumes the first readable value. Geometry must not
        // silently inherit a position after an ambiguous move or unsupported frame.
        if self.after_start
            && !self.in_end
            && (matches!(
                code.as_str(),
                "G18" | "G19" | "G20" | "G53" | "G68" | "G90.1"
            ) || (matches!(code.as_str(), "G0" | "G1" | "G2" | "G3" | "G92")
                && (ambiguous || words.next().is_some())))
        {
            self.spatial = None;
        }
        match code.as_str() {
            "M140" | "M190" => {
                if let Some(s) = s.filter(|s| (0.0..=1000.0).contains(s)) {
                    self.bed_c = Some(s);
                }
            }
            "M106" | "M107" => {
                let index = p.map_or(Some(0), |p| {
                    (p.fract() == 0.0 && (0.0..16.0).contains(&p)).then_some(p as usize)
                });
                let Some(index) = index else {
                    return;
                };
                let value = if word.eq_ignore_ascii_case("M107") {
                    Some(0.0)
                } else {
                    s.filter(|s| (0.0..=255.0).contains(s))
                };
                if let Some(value) = value {
                    self.fans[index] = Some(value);
                    let part = self
                        .facts
                        .part_fans
                        .iter()
                        .any(|fan| usize::from(*fan) == index);
                    if part
                        && value > 0.0
                        && self.layer >= 1
                        && self.scan.first_part_fan_on_layer.is_none()
                    {
                        self.scan.first_part_fan_on_layer = Some(self.layer);
                    }
                }
            }
            "M82" => self.e_absolute = true,
            "M83" => self.e_absolute = false,
            "G92" => {
                if let Some(e) = e {
                    self.e = e;
                }
                if x.is_some() || y.is_some() {
                    self.at = [x.or(self.at[0]), y.or(self.at[1])];
                }
                if z.is_some() {
                    self.z = z;
                }
            }
            "G90" => self.xy_relative = false,
            "G91" => self.xy_relative = true,
            "G28" => {
                self.at = [None, None];
                self.z = None;
            }
            "G0" | "G1" | "G2" | "G3" => {
                if let Some(f) = f.filter(|f| *f > 0.0) {
                    self.feed_mm_min = Some(f);
                }
                if let Some(z) = z {
                    self.z = if self.xy_relative {
                        self.z.map(|now| now + z)
                    } else {
                        Some(z)
                    };
                }
                let extruded = match e {
                    None => 0.0,
                    Some(e) if self.e_absolute => {
                        let delta = e - self.e;
                        self.e = e;
                        delta
                    }
                    Some(e) => {
                        // An M82 following relative moves resumes at the current E.
                        self.e += e;
                        e
                    }
                };
                let from = self.at;
                let relative = self.xy_relative;
                let step = |now: Option<f64>, word: Option<f64>| match word {
                    None => now,
                    Some(value) if relative => now.map(|now| now + value),
                    Some(value) => Some(value),
                };
                let to = [step(from[0], x), step(from[1], y)];
                self.at = to;
                let clockwise = code == "G2";
                let arc = clockwise || code == "G3";
                let moved = x.is_some() || y.is_some();
                if extruded > 0.0
                    && self.after_start
                    && !self.in_end
                    && (moved || arc)
                    && let Some(spatial) = &mut self.spatial
                    && spatial
                        .extrude(from, to, self.z, arc.then_some((clockwise, [i, j])))
                        .is_none()
                {
                    self.spatial = None;
                }
                // E-only primes, retractions and stationary XY moves lay no support.
                // A full circle can end where it began and omit X/Y altogether.
                if extruded > 0.0
                    && self.feature_is_support
                    && self.after_start
                    && !self.in_end
                    && self.layer > 0
                    && (arc || from != to)
                {
                    self.support_filament_mm += extruded;
                }
                if extruded > 0.0 && moved {
                    if self.feature_is_support {
                        self.support_span(from, to, arc.then_some([i, j]));
                    }
                    self.extruding_move();
                }
            }
            _ => {}
        }
    }

    /// Widens the box of support material by one support extruding move: its start and
    /// its end, and for an arc the box of its whole circle (never less than the arc).
    fn support_span(
        &mut self,
        from: [Option<f64>; 2],
        to: [Option<f64>; 2],
        arc: Option<[Option<f64>; 2]>,
    ) {
        let include = |bounds: &mut Option<[[f64; 2]; 2]>, x: f64, y: f64| {
            let found = bounds.get_or_insert([[x, x], [y, y]]);
            found[0] = [found[0][0].min(x), found[0][1].max(x)];
            found[1] = [found[1][0].min(y), found[1][1].max(y)];
        };
        for [x, y] in [from, to] {
            if let (Some(x), Some(y)) = (x, y) {
                include(&mut self.scan.support_box, x, y);
                if self.after_start && !self.in_end && self.layer > 0 && from != to {
                    include(&mut self.scan.support_endpoints, x, y);
                }
            }
        }
        if let (Some([i, j]), [Some(x), Some(y)]) = (arc, from)
            && (i.is_some() || j.is_some())
        {
            let (i, j) = (i.unwrap_or(0.0), j.unwrap_or(0.0));
            let (centre_x, centre_y, radius) = (x + i, y + j, i.hypot(j));
            include(
                &mut self.scan.support_box,
                centre_x - radius,
                centre_y - radius,
            );
            include(
                &mut self.scan.support_box,
                centre_x + radius,
                centre_y + radius,
            );
        }
    }

    /// One extruding move of the part: its height, and on layer 2 and up its speed and
    /// acceleration.
    fn part_move(&mut self) {
        let layer = self.layer;
        let outer_wall = self.feature_is_outer_wall;
        let overhang_wall = self.feature_is_overhang_wall;
        let (z, accel, feed) = (self.z, self.accel, self.feed_mm_min);
        let part = &mut self.scan.part;
        part.moves += 1;
        let widen = |range: &mut Option<[f64; 2]>, z: f64| {
            *range = Some(range.map_or([z, z], |[low, high]| [low.min(z), high.max(z)]));
        };
        match z {
            None => part.z_unknown += 1,
            Some(z) => {
                if layer == 1 {
                    widen(&mut part.layer_1_z, z);
                } else {
                    part.other_lowest_z = Some(part.other_lowest_z.map_or(z, |low| low.min(z)));
                }
                if layer == 2 {
                    widen(&mut part.layer_2_z, z);
                }
            }
        }
        if layer < 2 {
            return;
        }
        part.above_layer_1 += 1;
        if outer_wall {
            part.outer_wall_moves += 1;
        }
        let max = |known: &mut Option<f64>, value: f64| {
            *known = Some(known.map_or(value, |known| known.max(value)));
        };
        match accel {
            Some(accel) => max(&mut part.accel_max, accel),
            None => part.accel_unknown += 1,
        }
        if overhang_wall {
            match feed {
                Some(feed) => max(&mut part.overhang_wall_feed_max_mm_s, feed / 60.0),
                None => part.overhang_wall_feed_unknown += 1,
            }
        }
        if outer_wall {
            match accel {
                Some(accel) => max(&mut part.outer_wall_accel_max, accel),
                None => part.outer_wall_accel_unknown += 1,
            }
            match feed {
                Some(feed) => max(&mut part.outer_wall_feed_max_mm_s, feed / 60.0),
                None => part.outer_wall_feed_unknown += 1,
            }
        }
    }

    fn extruding_move(&mut self) {
        let facts = self.facts;
        if self.layer == 3 && self.scan.layer_3_bed_c.is_none() {
            self.scan.layer_3_bed_c = Some(self.bed_c);
        }
        if self.feature_is_support {
            self.scan.support_moves += 1;
        }
        if self.after_start && !self.in_end {
            self.part_move();
        }
        if self.layer != 1 {
            return;
        }
        let first = &mut self.scan.first_layer;
        first.moves += 1;
        match self.feature {
            Some(Some(index)) => match self.feed_mm_min {
                Some(feed) => {
                    let speed = feed / 60.0;
                    let known = first.feed_max_mm_s.entry(index).or_insert(speed);
                    *known = known.max(speed);
                }
                None => first.feed_unknown += 1,
            },
            _ => first.unlisted += 1,
        }
        if self.feature_is_brim {
            first.brim_moves += 1;
        }
        match self.bed_c {
            Some(bed) => {
                first.bed_c = Some(
                    first
                        .bed_c
                        .map_or([bed, bed], |[low, high]| [low.min(bed), high.max(bed)]),
                );
            }
            None => first.bed_unknown += 1,
        }
        let max = |known: &mut Option<f64>, value: f64| {
            *known = Some(known.map_or(value, |known| known.max(value)));
        };
        for fan in &facts.part_fans {
            match (self.fans[usize::from(*fan)], *fan) {
                (Some(value), _) => max(&mut first.part_fan_max, value),
                // `M106` without `P` must be known; a part fan word that was never used is
                // not one the file drives.
                (None, 0) => first.part_fan_unknown += 1,
                (None, _) => {}
            }
        }
        for fan in &facts.aux_fans {
            match self.fans[usize::from(*fan)] {
                Some(value) => max(&mut first.aux_fan_max, value),
                None => first.aux_fan_unknown += 1,
            }
        }
        if let Some(value) = self.fans[usize::from(facts.chamber_fan)] {
            max(&mut first.chamber_fan_max, value);
        }
    }
}

/// Scans a G-code stream for the proof. `limits` are those of the output reader: the header
/// and the settings block are read only from the first `header_bytes`, at most `scan_bytes`
/// are read, and lines over `line_bytes` are not looked at (the key of a setting on such a
/// line is recorded as dropped).
pub fn scan<R: Read>(reader: R, facts: &GcodeFacts, limits: &ScanLimits) -> ProofScan {
    let mut state = State::new(facts);
    scan_lines(reader, limits, &mut state, |s, text, header, long| {
        s.line(text, header, long)
    });
    if !state.scan.incomplete {
        state.scan.spatial = state.spatial.and_then(spatial::Tracker::finish);
        if state.after_start && state.in_end && state.layer > 0 && state.scan.spatial.is_some() {
            state.scan.support_filament_mm = Some(state.support_filament_mm);
        }
    }
    state.scan
}

impl<'a> State<'a> {
    fn new(facts: &'a GcodeFacts) -> Self {
        Self {
            facts,
            scan: ProofScan::default(),
            spatial: Some(spatial::Tracker::new()),
            in_config: false,
            config_started: false,
            layer: 0,
            feature: None,
            feature_is_brim: false,
            feature_is_support: false,
            support_filament_mm: 0.0,
            feed_mm_min: None,
            bed_c: None,
            fans: [None; 16],
            e_absolute: true,
            e: 0.0,
            xy_relative: false,
            at: [None, None],
            z: None,
            accel: None,
            feature_is_outer_wall: false,
            feature_is_overhang_wall: false,
            after_start: false,
            in_end: false,
        }
    }

    fn line(&mut self, text: &str, in_header: bool, too_long: bool) {
        if too_long && self.after_start && !self.in_end {
            self.spatial = None;
        }
        match text.strip_prefix(';') {
            Some(body) => self.comment(body.trim(), in_header, too_long),
            None if !too_long => {
                let code = text.split(';').next().unwrap_or("");
                if !code.is_empty() {
                    self.command(code);
                }
            }
            // A command too long to read could set the height or the acceleration: both are
            // unknown after it.
            None => {
                self.z = None;
                self.accel = None;
            }
        }
    }
}

// The advisory reader shares byte limits and motion state with proof, but never
// returns a ProofScan. Only scan() above applies the printer's unmodified dialect.
fn scan_lines<R: Read>(
    mut reader: R,
    limits: &ScanLimits,
    state: &mut State<'_>,
    mut process: impl FnMut(&mut State<'_>, &str, bool, bool),
) {
    let mut line: Vec<u8> = Vec::new();
    let mut too_long = false;
    let mut line_start: u64 = 0;
    let mut offset: u64 = 0;
    let mut chunk = vec![0u8; 64 * 1024];
    let mut finish = |state: &mut State, line: &mut Vec<u8>, too_long: bool, start: u64| {
        // A line over the cap keeps its first bytes, enough to name the key it holds.
        let text = String::from_utf8_lossy(line);
        let text = text.trim();
        process(state, text, start < limits.header_bytes, too_long);
        line.clear();
    };
    loop {
        let wanted = (limits.scan_bytes - offset).min(chunk.len() as u64) as usize;
        if wanted == 0 {
            let mut probe = [0u8; 1];
            state.scan.incomplete = !matches!(reader.read(&mut probe), Ok(0));
            break;
        }
        let read = match reader.read(&mut chunk[..wanted]) {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => {
                state.scan.incomplete = true;
                break;
            }
        };
        for &byte in &chunk[..read] {
            offset += 1;
            if byte == b'\n' {
                finish(state, &mut line, too_long, line_start);
                too_long = false;
                line_start = offset;
            } else if line.len() < limits.line_bytes {
                line.push(byte);
            } else {
                too_long = true;
            }
        }
    }
    if !state.scan.incomplete {
        finish(state, &mut line, too_long, line_start);
    }
}

/// The values of rule STK-1 that an unwritten sticking field must state.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Baseline {
    pub elephant_foot_mm: f64,
    pub first_layer_height_mm: f64,
    pub first_layer_line_width_mm: f64,
    /// The first layer acceleration must be at most this.
    pub first_layer_accel_mm_s2: f64,
}

impl Baseline {
    /// The baseline of `hotend-settings`' rule data.
    pub fn builtin() -> Result<Self, SlicerError> {
        let book = hotend_settings::RuleBook::builtin().map_err(|error| SlicerError::Data {
            file: "hotend-settings data/print-rules.toml",
            message: error.to_string(),
        })?;
        let baseline = &book.data().baseline;
        Ok(Self {
            elephant_foot_mm: baseline.elephant_foot_mm,
            first_layer_height_mm: baseline.first_layer_height_mm,
            first_layer_line_width_mm: baseline.first_layer_line_width_mm,
            first_layer_accel_mm_s2: baseline.first_layer_accel_mm_s2 as f64,
        })
    }

    /// The value an unwritten `field` must state, and whether it is a ceiling.
    fn of(&self, field: Field) -> Option<(f64, bool)> {
        match field {
            Field::ElephantFoot => Some((self.elephant_foot_mm, false)),
            Field::FirstLayerHeight => Some((self.first_layer_height_mm, false)),
            Field::FirstLayerLineWidth => Some((self.first_layer_line_width_mm, false)),
            Field::FirstLayerAccel => Some((self.first_layer_accel_mm_s2, true)),
            _ => None,
        }
    }
}

/// What a sliced file must show.
#[derive(Debug, Clone, PartialEq)]
pub struct Expected {
    /// The settings that were asked for.
    pub settings: PrintSettings,
    /// The plate the slice was for.
    pub bed: BedType,
    /// The new entries the profile helper wrote, by key; `None` for a file sliced elsewhere.
    pub written: Option<BTreeMap<String, Vec<String>>>,
    pub baseline: Baseline,
}

impl Expected {
    /// The expectation for `settings`, with the plate of the settings from Hotend's table.
    pub fn for_settings(
        settings: &PrintSettings,
        written: Option<BTreeMap<String, Vec<String>>>,
    ) -> Result<Self, SlicerError> {
        let plate = settings.plate_type().ok_or_else(|| {
            SlicerError::InvalidJob("the print settings name no plate type".into())
        })?;
        let bed = SystemProfiles::builtin()?.bed_type(plate.as_str())?.clone();
        Ok(Self {
            settings: settings.clone(),
            bed,
            written,
            baseline: Baseline::builtin()?,
        })
    }
}

/// How a proof ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofStatus {
    Passed,
    Failed,
    Incomplete,
}

/// One keymap row: what was asked and what the file states, parsed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EchoRow {
    pub field: Field,
    /// The key, from Hotend's keymap.
    pub key: String,
    /// The name of the plate a bed temperature row holds for, and whether it is the plate in
    /// use; `None` for the other rows.
    pub plate: Option<(String, bool)>,
    pub asked: Option<Echo>,
    pub echoed: Vec<Echo>,
    pub ok: bool,
    pub code: Option<&'static str>,
}

/// One measured fact.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FactRow {
    pub id: &'static str,
    pub asked: Option<f64>,
    pub measured: Option<f64>,
    pub ok: bool,
    pub code: Option<&'static str>,
}

/// The outcome of a proof. Parsed values, Hotend's tokens and codes only.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProofReport {
    pub status: ProofStatus,
    /// The code of the first failure.
    pub code: Option<&'static str>,
    /// What made the proof incomplete, in Hotend's words (keys of its own keymap at most).
    pub missing: Vec<String>,
    pub echo: Vec<EchoRow>,
    pub facts: Vec<FactRow>,
    /// How near support material comes to each side of the reach (a measured fact beside
    /// the support count; it warns, never fails). Set by the slicer, which knows the reach.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub support_edge: Option<SupportEdge>,
    /// Predicted footprint and support proximity. Advisory only, independent of status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spatial: Option<SpatialEvidence>,
}

/// The smallest distance of any support extruding move to each limit of the reach, mm
/// (negative beyond it).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SupportEdge {
    pub x_low_mm: f64,
    pub x_high_mm: f64,
    pub y_low_mm: f64,
    pub y_high_mm: f64,
}

impl SupportEdge {
    /// The distances of the scan's support material to the reach `x` and `y`; `None`
    /// without support material.
    pub fn of(scan: &ProofScan, x: [f64; 2], y: [f64; 2]) -> Option<Self> {
        let [[x_low, x_high], [y_low, y_high]] = scan.support_box?;
        Some(Self {
            x_low_mm: x_low - x[0],
            x_high_mm: x[1] - x_high,
            y_low_mm: y_low - y[0],
            y_high_mm: y[1] - y_high,
        })
    }

    /// The sides nearer than `below` mm, by name, with their distances.
    pub fn near(&self, below: f64) -> Vec<(&'static str, f64)> {
        [
            ("left (low X)", self.x_low_mm),
            ("right (high X)", self.x_high_mm),
            ("front (low Y)", self.y_low_mm),
            ("back (high Y)", self.y_high_mm),
        ]
        .into_iter()
        .filter(|(_, distance)| *distance < below)
        .collect()
    }

    /// The warning when support material comes nearer than `below` mm to a side: which
    /// side, how near, what the slicer may have done and what can be done.
    pub fn warning(&self, below: f64) -> Option<String> {
        let near = self.near(below);
        if near.is_empty() {
            return None;
        }
        let sides: Vec<String> = near
            .iter()
            .map(|(side, distance)| format!("the {side} edge ({distance:.2} mm from it)"))
            .collect();
        Some(format!(
            "support material reaches {} of the printable area, nearer than {below} mm; the \
             slicer may have cut supports off there without saying so. Check the overhang \
             near that edge, or move or turn the part",
            sides.join(" and ")
        ))
    }
}

impl ProofReport {
    /// Whether every row passed.
    pub fn passed(&self) -> bool {
        self.status == ProofStatus::Passed
    }

    /// A plain sentence on what failed, built from field names and parsed values.
    pub fn sentence(&self) -> String {
        if self.status == ProofStatus::Incomplete {
            return format!(
                "the sliced file does not show enough to compare it with the print settings \
                 ({}), so it is not used",
                self.missing.join("; ")
            );
        }
        let mut parts = Vec::new();
        for row in self.echo.iter().filter(|row| !row.ok).take(4) {
            let echoed: Vec<String> = row.echoed.iter().map(ToString::to_string).collect();
            let what = match (row.code, &row.asked) {
                (Some("profile_value_out_of_range"), _) => match &row.plate {
                    Some((plate, in_use)) => format!(
                        "the {plate}'s {} is {} in the sliced file{}, outside what Hotend allows \
                         for it",
                        row.field.plain_name(),
                        echoed.join(" and "),
                        if *in_use {
                            " (the plate in use)"
                        } else {
                            " (a plate not in use)"
                        }
                    ),
                    None => format!(
                        "the {} is {} in the sliced file, outside what Hotend allows for it",
                        row.field.plain_name(),
                        echoed.join(" and ")
                    ),
                },
                (_, Some(asked)) => format!(
                    "the {}: asked {asked}, the sliced file states {}",
                    row.field.plain_name(),
                    echoed.join(" and ")
                ),
                _ => format!(
                    "the {} is {} in the sliced file, not the value Hotend counts on; the \
                     installed profile holds another value",
                    row.field.plain_name(),
                    echoed.join(" and ")
                ),
            };
            parts.push(what);
        }
        for fact in self.facts.iter().filter(|fact| !fact.ok).take(4) {
            parts.push(fact_sentence(fact));
        }
        format!("{}. Nothing of this slice is used", parts.join("; "))
    }

    /// The error for a proof that did not pass.
    pub fn error(&self) -> SlicerError {
        SlicerError::Proof {
            code: self.code.unwrap_or("proof_incomplete"),
            message: self.sentence(),
        }
    }
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "nothing".to_owned(), crate::keymap::decimal_text)
}

fn fact_sentence(fact: &FactRow) -> String {
    let (asked, measured) = (number(fact.asked), number(fact.measured));
    match fact.id {
        "plate" => "the sliced file is not for the plate that was asked for".to_owned(),
        "one_filament" => format!("the sliced file uses {measured} filaments instead of one"),
        "bed_first_layer" => {
            format!("the bed is at {measured} C during the first layer instead of {asked} C")
        }
        "bed_layer_3" => format!("the bed is at {measured} C on layer 3 instead of {asked} C"),
        "part_fan_first_layer" => format!(
            "the part cooling fan runs at {measured} of 255 during the first layer instead of \
             being off"
        ),
        "aux_fans_first_layer" => format!(
            "the auxiliary fans run at {measured} of 255 during the first layer, above the \
             asked {asked} percent"
        ),
        "part_fan_delay" => format!(
            "the part cooling fan starts on layer {measured}, before layer {asked} would allow"
        ),
        "first_layer_wall_speed" => format!(
            "brim and walls of the first layer are printed at up to {measured} mm/s instead of \
             at most {asked} mm/s"
        ),
        "first_layer_fill_speed" => format!(
            "the bottom of the first layer is printed at up to {measured} mm/s instead of at \
             most {asked} mm/s"
        ),
        "brim" if fact.asked.is_some_and(|width| width > 0.0) => {
            "the first layer has no brim although one was asked for".to_owned()
        }
        "brim" => "the first layer has a brim although none was asked for".to_owned(),
        "prime_tower" => "the sliced file prints a prime tower".to_owned(),
        "first_layer_height" => {
            format!("the first layer is printed at a height of {measured} mm instead of {asked} mm")
        }
        "first_layer_lowest" => format!(
            "the part extrudes at {measured} mm outside its first layer, which lies at {asked} mm: \
             the first layer is not the lowest"
        ),
        "second_layer_height" => format!(
            "the second layer is printed at a height of {measured} mm instead of {asked} mm"
        ),
        "outer_wall_speed" => format!(
            "outer walls above the first layer are printed at up to {measured} mm/s, above the \
             limit of {asked} mm/s"
        ),
        "acceleration" => format!(
            "the part is printed above the first layer at an acceleration of up to {measured} \
             mm/s2, above the limit of {asked} mm/s2"
        ),
        "outer_wall_acceleration" => format!(
            "outer walls above the first layer are printed at an acceleration of up to \
             {measured} mm/s2, above the limit of {asked} mm/s2"
        ),
        "supports" if fact.asked.is_some_and(|asked| asked > 0.0) => {
            "the sliced file has no support material although supports were asked for".to_owned()
        }
        "supports" => {
            "the sliced file has support material although supports were not asked for".to_owned()
        }
        _ => format!("{}: asked {asked}, measured {measured}", fact.id),
    }
}

/// The asked number of a whole or decimal field.
fn asked_number(settings: &PrintSettings, field: Field) -> Option<f64> {
    settings.get(field).number()
}

/// Whether a row's out-of-range echo is the installed profile's own 0 for a plate not in use,
/// passed through: the row holds a bed temperature of another plate than the one the file is
/// for (and the file states the planned plate, `planned_plate`), every entry is exactly 0, and
/// Hotend did not write the key (the helper's written keys are known and do not hold it).
///
/// A measurement, 30 November 2026, Linux command line 02.09.01.70: the installed PETG profile
/// (`Bambu PETG Basic`) holds 0 for the Cool Plate keys, and the real program writes that 0
/// into every PETG file, whatever the plate (the test
/// `the_real_bambu_studio_slices_petg_on_every_plate_but_the_cool_plate`). Nothing else is
/// let through: 0 on the plate in use, a 0 Hotend wrote, any other value out of range, and
/// any of it in a file that states another plate than the planned one stay refused.
fn passed_through_zero(
    row: &Row,
    expected: &Expected,
    echoed: &[Echo],
    planned_plate: bool,
) -> bool {
    let unused_plate = row
        .plate
        .is_some_and(|plate| plate.as_str() != expected.bed.id);
    let not_written = expected
        .written
        .as_ref()
        .is_some_and(|written| !written.contains_key(&row.key));
    planned_plate
        && unused_plate
        && not_written
        && !echoed.is_empty()
        && echoed
            .iter()
            .all(|echo| matches!(echo, Echo::Number(number) if *number == 0.0))
}

fn echo_row(
    row: &Row,
    expected: &Expected,
    beds: &[BedType],
    text: &str,
    planned_plate: bool,
) -> EchoRow {
    let settings = &expected.settings;
    let entries = row.echo_entries(text);
    let echoed: Vec<Echo> = if entries.is_empty() || entries.len() > MAX_ECHO_ENTRIES {
        vec![Echo::Unreadable]
    } else {
        entries
            .iter()
            .map(|entry| row.parse_echo(entry, beds))
            .collect()
    };
    let value = settings.get(row.field);
    let asked = (Keymap::applies(row, settings) && !value.is_unset())
        .then(|| row.expected(&value, &expected.bed.id))
        .flatten();
    let mut code = None;
    if !echoed.iter().all(|echo| row.echo_in_range(echo))
        && !passed_through_zero(row, expected, &echoed, planned_plate)
    {
        code = Some("profile_value_out_of_range");
    } else if let Some(asked) = &asked {
        let ok = match (row.op, asked) {
            (Op::Cap, Echo::Number(cap)) => {
                let written: Option<Vec<f64>> = expected
                    .written
                    .as_ref()
                    .and_then(|written| written.get(&row.key))
                    .map(|new| {
                        new.iter()
                            .filter_map(|text| crate::keymap::plain_number(text))
                            .collect()
                    });
                echoed.iter().all(|echo| match echo {
                    Echo::Number(number) => {
                        *number <= cap + 1e-9
                            && written.as_ref().is_none_or(|written| {
                                written.iter().any(|value| (value - number).abs() < 0.005)
                            })
                    }
                    _ => false,
                })
            }
            _ => echoed.iter().all(|echo| echo.same(asked)),
        };
        if !ok {
            code = Some("setting_not_applied");
        }
    } else if value.is_unset()
        && let Some((baseline, ceiling)) = expected.baseline.of(row.field)
    {
        let ok = echoed.iter().all(|echo| match echo {
            Echo::Number(number) if ceiling => *number <= baseline + 1e-9,
            Echo::Number(number) => (number - baseline).abs() < 0.005,
            _ => false,
        });
        if !ok {
            code = Some("setting_not_applied");
        }
    }
    let plate = row.plate.map(|plate| {
        let name = beds
            .iter()
            .find(|bed| bed.id == plate.as_str())
            .map_or_else(|| plate.as_str().to_owned(), |bed| bed.name.clone());
        (name, plate.as_str() == expected.bed.id)
    });
    EchoRow {
        field: row.field,
        key: row.key.clone(),
        plate,
        asked,
        echoed,
        ok: code.is_none(),
        code,
    }
}

/// Judges a scan against what was asked. Pure.
pub fn judge(
    expected: &Expected,
    scan: &ProofScan,
    keymap: &Keymap,
    facts: &GcodeFacts,
    beds: &[BedType],
) -> ProofReport {
    let settings = &expected.settings;
    let rows: Vec<&Row> = keymap.rows().iter().filter(|row| row.enabled).collect();

    // 1. Completeness.
    let mut missing = Vec::new();
    if scan.incomplete {
        missing
            .push("the file is longer than Hotend reads, or could not be read to its end".into());
    }
    if !scan.config_complete {
        missing.push("the settings block is missing or does not end where Hotend reads it".into());
    }
    let absent: Vec<&str> = rows
        .iter()
        .filter(|row| !scan.config.contains_key(&row.key))
        .map(|row| row.key.as_str())
        .collect();
    if scan.config_complete && !absent.is_empty() {
        missing.push(format!("settings not stated: {}", absent.join(", ")));
    }
    let doubtful: Vec<&str> = rows
        .iter()
        .filter(|row| scan.duplicate.contains(&row.key) || scan.dropped.contains(&row.key))
        .map(|row| row.key.as_str())
        .collect();
    if !doubtful.is_empty() {
        missing.push(format!(
            "settings stated twice or too long to read: {}",
            doubtful.join(", ")
        ));
    }
    let first = &scan.first_layer;
    if scan.layers_seen < 3 {
        missing.push("fewer than three layer markers".into());
    } else if first.moves == 0 {
        missing.push("no extruding move on the first layer".into());
    }
    if first.unlisted > 0 {
        missing.push(
            "a first layer move under a feature Hotend has not measured, or under none".into(),
        );
    }
    if first.feed_unknown > 0 {
        missing.push("a first layer move without a commanded speed".into());
    }
    if scan.layers_seen >= 3 && scan.layer_3_bed_c.is_none() {
        missing.push("no extruding move on layer 3".into());
    }
    if scan.filament_ids.is_empty() {
        missing.push("the header does not list the filaments".into());
    }
    let part = &scan.part;
    if !part.start_ended {
        missing.push("the end of the printer's start routine is not marked".into());
    } else if part.z_unknown > 0 {
        missing.push("an extruding move of the part with no height commanded before it".into());
    } else if part.layer_1_z.is_none() || part.layer_2_z.is_none() {
        missing.push("no extruding move of the part on layer 1 or layer 2".into());
    }
    let asks = |field: Field| asked_number(settings, field).is_some();
    // An outer wall limit cannot be shown to hold by a file that prints the part above the
    // first layer with no outer wall there: the feature name may have changed.
    if (asks(Field::OuterWallSpeedCap) || asks(Field::OuterWallAccelCap))
        && part.above_layer_1 > 0
        && part.outer_wall_moves == 0
    {
        missing.push(
            "no outer wall move above the first layer, so its limits cannot be shown to hold"
                .into(),
        );
    }
    if asks(Field::OuterWallSpeedCap)
        && part.outer_wall_feed_unknown + part.overhang_wall_feed_unknown > 0
    {
        missing.push("an outer wall move with no commanded speed".into());
    }
    if asks(Field::AccelCap) && part.accel_unknown > 0 {
        missing.push(
            "an extruding move on layer 2 or later with no acceleration Hotend can read".into(),
        );
    }
    if asks(Field::OuterWallAccelCap) && part.outer_wall_accel_unknown > 0 {
        missing.push(
            "an outer wall move on layer 2 or later with no acceleration Hotend can read".into(),
        );
    }
    if !missing.is_empty() {
        return ProofReport {
            status: ProofStatus::Incomplete,
            code: Some("proof_incomplete"),
            missing,
            echo: Vec::new(),
            facts: Vec::new(),
            support_edge: None,
            spatial: None,
        };
    }

    // 2. The echo. Whether the file states the planned plate is known first: only then may a
    // plate not in use hold the installed profile's own 0 (`passed_through_zero`).
    let planned_plate = scan
        .config
        .get("curr_bed_type")
        .is_some_and(|stated| *stated == expected.bed.slicer_value);
    let echo: Vec<EchoRow> = rows
        .iter()
        .map(|row| echo_row(row, expected, beds, &scan.config[&row.key], planned_plate))
        .collect();

    // 3. The measured facts.
    let mut fact_rows = Vec::new();
    let mut fact = |id: &'static str,
                    asked: Option<f64>,
                    measured: Option<f64>,
                    ok: bool,
                    code: &'static str| {
        fact_rows.push(FactRow {
            id,
            asked,
            measured,
            ok,
            code: (!ok).then_some(code),
        });
    };
    let plate_ok = scan
        .config
        .get("curr_bed_type")
        .is_some_and(|stated| *stated == expected.bed.slicer_value);
    fact("plate", None, None, plate_ok, "bed_type_not_applied");
    let filaments = scan.filament_ids.len() as f64;
    fact(
        "one_filament",
        Some(1.0),
        Some(filaments),
        scan.filament_ids == [1],
        "unexpected_filament_change",
    );
    let first_bed = asked_number(settings, Field::FirstLayerBed);
    let worst = |range: Option<[f64; 2]>, asked: Option<f64>| match (range, asked) {
        (Some([low, high]), Some(asked)) => Some(if (low - asked).abs() > (high - asked).abs() {
            low
        } else {
            high
        }),
        (Some([_, high]), None) => Some(high),
        _ => None,
    };
    let measured = worst(first.bed_c, first_bed);
    let bed_ok = first.bed_unknown == 0
        && matches!((measured, first_bed), (Some(m), Some(a)) if (m - a).abs() <= BED_SLACK_C);
    fact(
        "bed_first_layer",
        first_bed,
        measured,
        bed_ok,
        "bed_temperature_not_applied",
    );
    let layers_bed = asked_number(settings, Field::LayersBed);
    let layer_3 = scan.layer_3_bed_c.flatten();
    let bed_3_ok =
        matches!((layer_3, layers_bed), (Some(m), Some(a)) if (m - a).abs() <= BED_SLACK_C);
    fact(
        "bed_layer_3",
        layers_bed,
        layer_3,
        bed_3_ok,
        "bed_temperature_not_applied",
    );
    let part_ok = first.part_fan_unknown == 0 && first.part_fan_max.is_some_and(|max| max == 0.0);
    fact(
        "part_fan_first_layer",
        Some(0.0),
        first.part_fan_max,
        part_ok,
        "fan_on_first_layer",
    );
    let aux_pct = asked_number(settings, Field::AuxFanFirstLayers);
    let aux_ok = first.aux_fan_unknown == 0
        && matches!((first.aux_fan_max, aux_pct), (Some(max), Some(pct)) if max / 255.0 * 100.0 <= pct + 0.5);
    fact(
        "aux_fans_first_layer",
        aux_pct,
        first.aux_fan_max,
        aux_ok,
        "fan_on_first_layer",
    );
    let off_layers = asked_number(settings, Field::PartFanOffLayers);
    let delay_ok = match (scan.first_part_fan_on_layer, off_layers) {
        (None, Some(_)) => true,
        (Some(layer), Some(off)) => f64::from(layer) > off,
        _ => false,
    };
    fact(
        "part_fan_delay",
        off_layers.map(|off| off + 1.0),
        scan.first_part_fan_on_layer.map(f64::from),
        delay_ok,
        "fan_on_first_layer",
    );
    for (id, bound, field) in [
        (
            "first_layer_wall_speed",
            Bound::Wall,
            Field::FirstLayerWallSpeed,
        ),
        (
            "first_layer_fill_speed",
            Bound::Fill,
            Field::FirstLayerInfillSpeed,
        ),
    ] {
        let asked = asked_number(settings, field);
        let measured = first
            .feed_max_mm_s
            .iter()
            .filter(|(index, _)| facts.feature.get(**index).is_some_and(|f| f.bound == bound))
            .map(|(_, speed)| *speed)
            .fold(None, |known: Option<f64>, speed| {
                Some(known.map_or(speed, |k| k.max(speed)))
            });
        let ok = match (measured, asked) {
            (Some(measured), Some(asked)) => measured <= asked + SPEED_SLACK_MM_S,
            (None, Some(_)) => true,
            _ => false,
        };
        fact(id, asked, measured, ok, "first_layer_too_fast");
    }
    let width = asked_number(settings, Field::BrimWidth).unwrap_or(0.0);
    let brim_asked = width > 0.0 && settings.get(Field::BrimKind) != Value::Token("none");
    let brim_ok = (first.brim_moves > 0) == brim_asked;
    fact(
        "brim",
        Some(if brim_asked { width } else { 0.0 }),
        Some(first.brim_moves as f64),
        brim_ok,
        if brim_asked {
            "brim_missing"
        } else {
            "brim_unexpected"
        },
    );
    // Support material is present exactly when supports were asked for: the echo of the key
    // alone does not show that the program made any.
    let support_asked = settings.get(Field::SupportsEnabled) == Value::Flag(true);
    fact(
        "supports",
        Some(if support_asked { 1.0 } else { 0.0 }),
        Some(scan.support_moves as f64),
        (scan.support_moves > 0) == support_asked,
        if support_asked {
            "support_missing"
        } else {
            "support_unexpected"
        },
    );
    fact(
        "prime_tower",
        Some(0.0),
        Some(if scan.tower_seen { 1.0 } else { 0.0 }),
        !scan.tower_seen,
        "unexpected_prime_tower",
    );
    // The heights from the commands, against the planned first layer height (the asked one,
    // or the baseline the installed profile must hold) and the preset's layer height.
    let planned_first = asked_number(settings, Field::FirstLayerHeight)
        .unwrap_or(expected.baseline.first_layer_height_mm);
    let layer_height = settings
        .process()
        .map(|process| process.layer_height_hundredths() as f64 / 100.0);
    let farthest = |range: Option<[f64; 2]>, from: f64| {
        range.map(|[low, high]| {
            if (low - from).abs() > (high - from).abs() {
                low
            } else {
                high
            }
        })
    };
    let within = |range: Option<[f64; 2]>, wanted: Option<f64>| {
        matches!((range, wanted), (Some([low, high]), Some(wanted))
            if (low - wanted).abs() <= HEIGHT_SLACK_MM && (high - wanted).abs() <= HEIGHT_SLACK_MM)
    };
    fact(
        "first_layer_height",
        Some(planned_first),
        farthest(part.layer_1_z, planned_first),
        within(part.layer_1_z, Some(planned_first)),
        "first_layer_height_not_applied",
    );
    let layer_1_top = part.layer_1_z.map(|[_, high]| high);
    fact(
        "first_layer_lowest",
        layer_1_top,
        part.other_lowest_z,
        matches!((part.other_lowest_z, layer_1_top), (Some(other), Some(top)) if other > top + HEIGHT_SLACK_MM),
        "extrusion_below_first_layer",
    );
    let second = layer_height.map(|height| planned_first + height);
    fact(
        "second_layer_height",
        second,
        farthest(part.layer_2_z, second.unwrap_or(planned_first)),
        within(part.layer_2_z, second),
        "first_layer_height_not_applied",
    );
    // The motion limits, from the commands, whenever the plan asked for them.
    if let Some(cap) = asked_number(settings, Field::OuterWallSpeedCap) {
        // The outer wall and the wall lines that hang over nothing (`Overhang wall`).
        let measured = match (
            part.outer_wall_feed_max_mm_s,
            part.overhang_wall_feed_max_mm_s,
        ) {
            (Some(outer), Some(overhang)) => Some(outer.max(overhang)),
            (outer, overhang) => outer.or(overhang),
        };
        fact(
            "outer_wall_speed",
            Some(cap),
            measured,
            measured.is_none_or(|speed| speed <= cap + SPEED_SLACK_MM_S),
            "outer_wall_too_fast",
        );
    }
    if let Some(cap) = asked_number(settings, Field::AccelCap) {
        let measured = part.accel_max;
        fact(
            "acceleration",
            Some(cap),
            measured,
            measured.is_none_or(|accel| accel <= cap),
            "acceleration_above_limit",
        );
    }
    if let Some(cap) = asked_number(settings, Field::OuterWallAccelCap) {
        let measured = part.outer_wall_accel_max;
        fact(
            "outer_wall_acceleration",
            Some(cap),
            measured,
            measured.is_none_or(|accel| accel <= cap),
            "acceleration_above_limit",
        );
    }
    // Reported, never judged: the start routine sets it and no key controls it.
    fact(
        "chamber_fan_first_layer",
        None,
        first.chamber_fan_max,
        true,
        "",
    );

    let code = echo
        .iter()
        .find_map(|row| row.code)
        .or_else(|| fact_rows.iter().find_map(|fact| fact.code));
    ProofReport {
        status: if code.is_some() {
            ProofStatus::Failed
        } else {
            ProofStatus::Passed
        },
        code,
        missing: Vec::new(),
        echo,
        facts: fact_rows,
        support_edge: None,
        spatial: scan.spatial.clone(),
    }
}

/// Reads the sliced `.gcode.3mf` at `path` as hostile input and judges it. A file Hotend did
/// not make is read the same way.
pub fn check_sliced_file(
    path: &std::path::Path,
    plate: u32,
    expected: &Expected,
) -> Result<ProofReport, SlicerError> {
    let keymap = Keymap::builtin()?;
    let facts = GcodeFacts::builtin()?;
    let beds = &SystemProfiles::builtin()?.bed_types;
    let file = std::fs::File::open(path).map_err(|e| SlicerError::io("open", path, e))?;
    let scan = crate::output::bambu::scan_for_proof(
        file,
        plate,
        facts,
        &crate::output::OutputLimits::default(),
    )?;
    Ok(judge(expected, &scan, keymap, facts, beds))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn limits() -> ScanLimits {
        ScanLimits {
            header_bytes: 1 << 20,
            scan_bytes: 1 << 30,
            line_bytes: 4096,
        }
    }

    #[test]
    fn support_filament_counts_deposited_paths_only_inside_the_print() {
        let facts = GcodeFacts::builtin().unwrap();
        let text = "M83
; FEATURE: Support
G1 X90 Y90 E50
; MACHINE_START_GCODE_END
; CHANGE_LAYER
; LINE_WIDTH: 0.5
; FEATURE: Outer wall
G1 X10 Y10 Z0.2
G1 X20 E1
; FEATURE: Support
G1 X30 E2
G1 E-1
G1 E1
G1 X30 Y10 E8
G1 Z.3 E1
G1 Z.2
; FEATURE: Support interface
G2 X40 Y10 I5 J0 E3
G92 E10
M82
G1 X50 E14
G1 X51 E13
G1 X52
; FEATURE: Support transition
G3 I5 J0 E18
; MACHINE_END_GCODE_START
G1 X120 E200";
        let parsed = scan(text.as_bytes(), facts, &limits());
        assert_eq!(parsed.support_filament_mm, Some(2. + 3. + 4. + 5.));
        let without_end = text.split("; MACHINE_END_GCODE_START").next().unwrap();
        assert_eq!(
            scan(without_end.as_bytes(), facts, &limits()).support_filament_mm,
            None
        );
        let truncated = ScanLimits {
            scan_bytes: text.len() as u64 - 3,
            ..limits()
        };
        assert!(
            scan(text.as_bytes(), facts, &truncated)
                .support_filament_mm
                .is_none()
        );
        let unknown = text.replace("; FEATURE: Support interface", "; FEATURE: Unknown");
        assert!(
            scan(unknown.as_bytes(), facts, &limits())
                .support_filament_mm
                .is_none()
        );
    }

    #[test]
    fn measured_zero_requires_a_complete_print_section() {
        let facts = GcodeFacts::builtin().unwrap();
        let text = "; MACHINE_START_GCODE_END
; CHANGE_LAYER
; LINE_WIDTH: 0.5
; FEATURE: Outer wall
G1 X10 Y10 Z0.2
G1 X20 E1
; MACHINE_END_GCODE_START";
        assert_eq!(
            scan(text.as_bytes(), facts, &limits()).support_filament_mm,
            Some(0.)
        );
        assert_eq!(
            scan("".as_bytes(), facts, &limits()).support_filament_mm,
            None
        );
    }

    #[test]
    fn the_builtin_facts_load_and_a_bad_table_does_not() {
        let facts = GcodeFacts::builtin().unwrap();
        assert_eq!(facts.layer_marker, "CHANGE_LAYER");
        // Brim, outer and inner walls, bottom surface, gap fill, support and its interface.
        assert_eq!(facts.feature.len(), 7);
        assert!(facts.feature_index("Support interface").is_some());
        assert!(facts.feature_index("Support transition").is_none());
        for (from, to) in [
            ("schema = 1", "schema = 2"),
            (
                "layer_marker = \"CHANGE_LAYER\"",
                "layer_marker = \"CHANGE;LAYER\"",
            ),
            (
                "name = \"Brim\"\nbound = \"wall\"\nverified = true",
                "name = \"Brim\"\nbound = \"wall\"\nverified = false",
            ),
            ("chamber_fan = 3", "chamber_fan = 99"),
            ("brim_feature = \"Brim\"", "brim_feature = \"Skirt\""),
        ] {
            assert!(FACTS_TOML.contains(from), "{from}");
            assert!(
                GcodeFacts::from_toml(&FACTS_TOML.replacen(from, to, 1)).is_err(),
                "{to}"
            );
        }
    }

    #[test]
    fn the_state_in_force_at_each_first_layer_move_is_recorded() {
        let facts = GcodeFacts::builtin().unwrap();
        // Written by hand: the marker words are the real ones, every value is made up.
        let text = "\
; HEADER_BLOCK_START
; filament: 1
; HEADER_BLOCK_END
; CONFIG_BLOCK_START
; wall_loops = 3
; wall_loops = 4
; CONFIG_BLOCK_END
M140 S61
M106 P2 S100
M106 S0
M83
; CHANGE_LAYER
M106 P2 S0
; FEATURE: Brim
G1 X1 Y1 F1200
G1 X2 Y1 E0.5
; FEATURE: Bottom surface
G1 X3 Y1 E0.5 F1800
G1 E.8 F3000
; CHANGE_LAYER
M140 S57
M106 S255
; CHANGE_LAYER
G1 X4 Y1 E0.5
; CHANGE_LAYER
";
        let scan = scan(text.as_bytes(), facts, &limits());
        assert!(scan.config_complete);
        assert_eq!(scan.duplicate, BTreeSet::from(["wall_loops".to_owned()]));
        assert_eq!(scan.filament_ids, [1]);
        assert_eq!(scan.layers_seen, 4);
        let first = &scan.first_layer;
        assert_eq!(first.moves, 2);
        assert_eq!(first.unlisted, 0);
        assert_eq!(first.brim_moves, 1);
        assert_eq!(first.bed_c, Some([61.0, 61.0]));
        assert_eq!(first.part_fan_max, Some(0.0));
        assert_eq!(first.aux_fan_max, Some(0.0));
        // The feed rates per feature, in mm/s; the move without X or Y does not count.
        let brim = facts.feature_index("Brim").unwrap();
        let bottom = facts.feature_index("Bottom surface").unwrap();
        assert_eq!(first.feed_max_mm_s[&brim], 20.0);
        assert_eq!(first.feed_max_mm_s[&bottom], 30.0);
        assert_eq!(scan.layer_3_bed_c, Some(Some(57.0)));
        assert_eq!(scan.first_part_fan_on_layer, Some(2));
    }

    /// Support material near the edge of the reach: the box of the support moves is
    /// measured from the commands, and a side nearer than the rule data's 2.0 mm warns and
    /// names the side. Constructed files: at 1.39 mm (the measured clip) it warns; at 2.5 mm
    /// it does not; a move of another feature at the edge does not count; relative moves,
    /// arcs and an unknown position are followed.
    #[test]
    fn support_material_at_the_edge_of_the_reach_is_measured_and_warns() {
        let facts = GcodeFacts::builtin().unwrap();
        let below = hotend_settings::RuleBook::builtin()
            .unwrap()
            .data()
            .supports
            .edge_warn_mm;
        assert_eq!(below, 2.0);
        let edge = |body: &str| {
            let text = format!("G90\nG28\nM83\n; CHANGE_LAYER\n{body}");
            let scanned = scan(text.as_bytes(), facts, &limits());
            SupportEdge::of(&scanned, [0.0, 256.0], [0.0, 256.0])
        };
        // 1.39 mm from the front edge: warns, names the front.
        let clipped =
            edge("; FEATURE: Support\nG1 X150 Y40 F3000\nG1 X160 Y1.39 E0.4\nG1 X170 Y30 E0.4\n")
                .unwrap();
        assert_eq!(clipped.y_low_mm, 1.39);
        assert_eq!(clipped.x_low_mm, 150.0);
        assert_eq!(clipped.near(below), [("front (low Y)", 1.39)]);
        assert_eq!(
            clipped.warning(below).unwrap(),
            "support material reaches the front (low Y) edge (1.39 mm from it) of the \
             printable area, nearer than 2 mm; the slicer may have cut supports off there \
             without saying so. Check the overhang near that edge, or move or turn the part"
        );
        // 2.5 mm: no warning.
        let kept = edge("; FEATURE: Support\nG1 X150 Y40 F3000\nG1 X160 Y2.5 E0.4\n").unwrap();
        assert_eq!(kept.y_low_mm, 2.5);
        assert_eq!(kept.warning(below), None);
        // A wall at the edge, support moves inside: the wall does not count.
        let wall = edge(
            "; FEATURE: Outer wall\nG1 X0.5 Y0.5 F3000\nG1 X255.5 Y0.5 E3\n\
             ; FEATURE: Support\nG1 X100 Y100\nG1 X120 Y100 E0.4\n",
        )
        .unwrap();
        assert_eq!(
            [wall.x_low_mm, wall.x_high_mm, wall.y_low_mm, wall.y_high_mm],
            [100.0, 136.0, 100.0, 156.0]
        );
        assert_eq!(wall.warning(below), None);
        // No support material: nothing measured.
        assert_eq!(edge("; FEATURE: Outer wall\nG1 X1 Y1\nG1 X5 Y1 E1\n"), None);
        // A travel under the support feature is not support material: only where extrusion
        // starts and ends counts.
        let travel =
            edge("; FEATURE: Support\nG1 X254.5 Y100\nG1 X130 Y100\nG1 X120 Y110 E0.4\n").unwrap();
        assert_eq!(travel.x_high_mm, 126.0);
        // Relative moves: from X 100 Y 100, 155 mm to the right ends 1 mm from the right edge.
        let relative = edge("; FEATURE: Support\nG1 X100 Y100\nG91\nG1 X155 E0.4\nG90\n").unwrap();
        assert_eq!(relative.x_high_mm, 1.0);
        assert_eq!(relative.near(below), [("right (high X)", 1.0)]);
        // An arc: the box of its whole circle (radius 10 round X 100 Y 11): 1 mm from the front.
        let arc = edge("; FEATURE: Support\nG1 X90 Y11\nG2 X110 Y11 I10 J0 E0.4\n").unwrap();
        assert_eq!(arc.y_low_mm, 1.0);
        // Two sides at once are both named.
        let both = edge("; FEATURE: Support interface\nG1 X1 Y100\nG1 X1 Y255 E0.4\n").unwrap();
        assert_eq!(
            both.near(below),
            [("left (low X)", 1.0), ("back (high Y)", 1.0)]
        );
        assert!(both.warning(below).unwrap().starts_with(
            "support material reaches the left (low X) edge (1.00 mm from it) and the back \
             (high Y) edge (1.00 mm from it) of the printable area"
        ));
        // After homing the position is unknown until an absolute move: a relative support
        // move from nowhere counts only its own end once known.
        let unknown =
            edge("G91\n; FEATURE: Support\nG1 X5 Y5 E0.4\nG90\nG1 X50 Y50 E0.4\n").unwrap();
        assert_eq!(unknown.x_low_mm, 50.0);
    }

    #[test]
    fn a_setting_too_long_to_keep_is_recorded_by_its_key() {
        let facts = GcodeFacts::builtin().unwrap();
        let text = format!(
            "; CONFIG_BLOCK_START\n; brim_width = {}\n; skirt_loops = {}\n; CONFIG_BLOCK_END\n",
            "5".repeat(600),
            "0".repeat(5000)
        );
        let scanned = scan(text.as_bytes(), facts, &limits());
        assert!(scanned.config.is_empty());
        assert_eq!(
            scanned.dropped,
            BTreeSet::from(["brim_width".to_owned(), "skirt_loops".to_owned()])
        );
        // A settings block that does not end inside the header bytes is not complete.
        let late = scan(
            "; CONFIG_BLOCK_START\n; a = 1\n".as_bytes(),
            facts,
            &limits(),
        );
        assert!(!late.config_complete);
    }
}
