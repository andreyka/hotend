//! Advisory evidence from the commanded paths. A width here is the slicer's nominal
//! bead width. Neither the contact footprint nor the envelope measures printed plastic.
//! A failed reconstruction withholds measurements. It cannot override a proof failure.
use std::collections::BTreeMap;

use serde::Serialize;

mod footprint;
#[cfg(test)]
mod tests;
use footprint::{Contact, Layers};

/// Counts and dimensions for one sliced plate. Missing fields are unassessed.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct SpatialEvidence {
    /// Predicted deposited model envelope (excluding brim and support).
    pub model_size_mm: Option<[f64; 3]>,
    /// X and Y intervals of that envelope in plate coordinates.
    pub model_bounds_mm: Option<[[f64; 2]; 2]>,
    /// Empty unless all model paths could be attributed to bounded numeric object IDs.
    pub objects: Vec<ModelEnvelope>,
    /// Approximate union area of model beads on the first layer.
    pub first_layer_contact_mm2: Option<f64>,
    pub first_layer_islands: Option<u32>,
    pub smallest_island_mm2: Option<f64>,
    /// Only assessed with a brim. Model contact patches >= 1 mm² with no nearby brim.
    pub islands_without_brim: Option<u32>,
    /// Substantial disconnected wall islands above the bed with no nearby previous
    /// material or support within the planned contact gap. A review hint, not a verdict.
    pub unsupported_islands: Option<u32>,
    pub first_unsupported_layer: Option<u32>,
}

/// Numeric object labels belong to this slice, not to the CAD model.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelEnvelope {
    pub object_id: u32,
    pub bounds_mm: [[f64; 2]; 2],
    pub height_mm: f64,
}

impl ModelEnvelope {
    fn point(&mut self, p: [f64; 2], radius: f64, z: f64) {
        for (bounds, x) in self.bounds_mm.iter_mut().zip(p) {
            bounds[0] = bounds[0].min(x - radius);
            bounds[1] = bounds[1].max(x + radius);
        }
        self.height_mm = self.height_mm.max(z);
    }

    fn empty(object_id: u32) -> Self {
        Self {
            object_id,
            bounds_mm: [[f64::INFINITY, f64::NEG_INFINITY]; 2],
            height_mm: 0.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Wall,
    Model,
    Brim,
    Skirt,
    Support,
    Unknown,
}

/// The advisory reader can still report motion bounds when no bead widths are
/// declared. A missing width always withholds the actual deposited envelope.
#[derive(Default)]
pub(super) struct Centerlines {
    pub(super) bounds: Option<[[f64; 2]; 3]>,
    pub(super) missing_width: bool,
    pub(super) narrow_gap: bool,
}

impl Centerlines {
    fn record(&mut self, [x, y]: [f64; 2], z: f64) {
        let bounds = self.bounds.get_or_insert([[x, x], [y, y], [z, z]]);
        for (axis, point) in bounds.iter_mut().zip([x, y, z]) {
            axis[0] = axis[0].min(point);
            axis[1] = axis[1].max(point);
        }
    }
}

pub(super) struct Tracker {
    centers: Option<Centerlines>,
    kind: Kind,
    width: Option<f64>,
    object: Option<u32>,
    objects: Option<BTreeMap<u32, ModelEnvelope>>,
    envelope: ModelEnvelope,
    contact: Option<Contact>,
    layers: Option<Layers>,
    evidence: SpatialEvidence,
    layer: u32,
    arc_steps_left: usize,
}

impl Tracker {
    pub(super) fn new() -> Self {
        Self {
            kind: Kind::Unknown,
            centers: None,
            width: None,
            object: None,
            objects: Some(BTreeMap::new()),
            envelope: ModelEnvelope::empty(0),
            contact: None,
            layers: None,
            evidence: SpatialEvidence::default(),
            layer: 0,
            arc_steps_left: 1_000_000,
        }
    }

    pub(super) fn advisory() -> Self {
        Self {
            centers: Some(Centerlines::default()),
            ..Self::new()
        }
    }

    pub(super) fn skirt(&mut self) {
        self.kind = Kind::Skirt;
    }

    // Variable gap fill can end in a very thin extrusion. Preserve its explicit
    // positive width in advisory analysis only. The proof's width rules are fixed.
    pub(super) fn external_width(&mut self, text: &str, gap_fill: bool) {
        let Some(centers) = &mut self.centers else {
            return;
        };
        self.width = text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|w| (0.05..=3.0).contains(w) || (gap_fill && *w > 0.0 && *w < 0.05));
        centers.narrow_gap |= self.width.is_some_and(|w| w < 0.05);
    }

    pub(super) fn centers(&self) -> Option<&Centerlines> {
        self.centers.as_ref()
    }

    pub(super) fn layer(&mut self, layer: u32, config: &BTreeMap<String, String>) {
        self.end_layer();
        self.layer = layer;
        self.object = None;
        if layer == 1 {
            self.contact = Some(Contact::new(self.centers.is_some()));
            let gap = config
                .get("support_top_z_distance")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| (0.0..=1.0).contains(v));
            self.layers = Some(Layers::new(gap));
        }
    }

    fn end_layer(&mut self) {
        if let Some(contact) = self.contact.take() {
            contact.measure(&mut self.evidence);
        }
        if let Some(layers) = &mut self.layers {
            layers.finish_layer(self.layer);
        }
    }

    pub(super) fn comment(&mut self, text: &str) {
        if let Some(id) = text.strip_prefix("OBJECT_ID:") {
            self.object = id.trim().parse().ok();
        } else if let Some(width) = text.strip_prefix("LINE_WIDTH:") {
            self.width = width
                .trim()
                .parse()
                .ok()
                .filter(|v| (0.05..=3.0).contains(v));
        }
    }

    pub(super) fn feature(&mut self, name: &str, brim: bool, support: bool, wall: bool) {
        self.kind = if brim {
            Kind::Brim
        } else if support {
            Kind::Support
        } else if wall {
            Kind::Wall
        } else {
            // Unlike the proof's first layer list, these names can occur on later layers.
            match name {
                "Inner wall"
                | "Bottom surface"
                | "Top surface"
                | "Gap infill"
                | "Sparse infill"
                | "Internal solid infill"
                | "Floating vertical shell"
                | "Bridge"
                | "Internal bridge"
                | "Ironing" => Kind::Model,
                _ => Kind::Unknown,
            }
        };
    }

    /// Return None rather than attributing an unknown path to geometry or reporting a
    /// partial envelope. Arc offsets are XY centre offsets in mm, clockwise for G2.
    pub(super) fn extrude(
        &mut self,
        from: [Option<f64>; 2],
        to: [Option<f64>; 2],
        z: Option<f64>,
        arc: Option<(bool, [Option<f64>; 2])>,
    ) -> Option<()> {
        let a = [from[0]?, from[1]?];
        let b = [to[0]?, to[1]?];
        let z = z.filter(|v| (0.0..=100_000.0).contains(v))?;
        if self.layer == 0 || self.kind == Kind::Unknown || !valid(a) || !valid(b) {
            return None;
        }
        if self.kind == Kind::Skirt {
            return Some(());
        }
        if a == b && arc.is_none() {
            return Some(());
        }
        self.record(a, z)?;
        self.record(b, z)?;
        if let Some((clockwise, [i, j])) = arc {
            let (i, j) = (i.unwrap_or(0.0), j.unwrap_or(0.0));
            let centre = [a[0] + i, a[1] + j];
            let radius = i.hypot(j);
            let end = [b[0] - centre[0], b[1] - centre[1]];
            if !(0.001..=150_000.0).contains(&radius)
                || (end[0].hypot(end[1]) - radius).abs() > 0.05
            {
                return None;
            }
            let start = (-j).atan2(-i);
            let sign = if clockwise { -1.0 } else { 1.0 };
            let angle = if a == b {
                std::f64::consts::TAU
            } else {
                ((end[1].atan2(end[0]) - start) * sign).rem_euclid(std::f64::consts::TAU)
            };
            // Endpoints plus the cardinal points traversed by this arc give
            // exact axis bounds. A large radius is common for nearly straight
            // curves. It does not imply a long move or require a giant raster.
            for [x, y] in [[1.0_f64, 0.0_f64], [0., 1.], [-1., 0.], [0., -1.]] {
                let sweep = ((y.atan2(x) - start) * sign).rem_euclid(std::f64::consts::TAU);
                if sweep <= angle {
                    self.record([centre[0] + radius * x, centre[1] + radius * y], z)?;
                }
            }
            if self.contact.is_none() && self.layers.is_none() {
                return Some(());
            }
            // For an arc of angle t, the maximum chord error is bounded by
            // r*t²/8. Keep it below 0.01 mm, allowing for the separate 0.05 mm
            // endpoint tolerance above. Exhausting the independent raster budget
            // drops unfinished rasters, never a partial sum or the analytic bounds.
            let steps = (radius / (8.0 * 0.01)).sqrt().max(6.0);
            let n = (angle * steps).ceil().max(1.0) as usize;
            let Some(remaining) = self.arc_steps_left.checked_sub(n) else {
                self.contact = None;
                self.layers = None;
                return Some(());
            };
            self.arc_steps_left = remaining;
            let mut last = a;
            for step in 1..=n {
                let t = start + sign * angle * step as f64 / n as f64;
                let p = if step == n {
                    b
                } else {
                    [centre[0] + radius * t.cos(), centre[1] + radius * t.sin()]
                };
                self.rasterize(last, p, z)?;
                last = p;
            }
        } else if a != b {
            self.rasterize(a, b, z)?;
        }
        Some(())
    }

    fn record(&mut self, point: [f64; 2], z: f64) -> Option<()> {
        if !valid(point) {
            return None;
        }
        if matches!(self.kind, Kind::Wall | Kind::Model) {
            if let Some(centers) = &mut self.centers {
                centers.record(point, z);
                if self.width.is_none() {
                    centers.missing_width = true;
                    self.contact = None;
                    self.layers = None;
                    return Some(());
                }
            }
            let r = self.width? * 0.5;
            self.envelope.point(point, r, z);
            if let Some(objects) = self.objects.as_mut() {
                if let Some(id) = self.object
                    && (objects.len() < 256 || objects.contains_key(&id))
                {
                    objects
                        .entry(id)
                        .or_insert_with(|| ModelEnvelope::empty(id))
                        .point(point, r, z);
                } else {
                    self.objects = None;
                }
            }
        }
        Some(())
    }

    fn rasterize(&mut self, a: [f64; 2], b: [f64; 2], z: f64) -> Option<()> {
        let model = matches!(self.kind, Kind::Wall | Kind::Model);
        if (model || self.kind == Kind::Brim)
            && let Some(contact) = &mut self.contact
            && !contact.line(a, b, self.width?, self.kind == Kind::Brim)
        {
            self.contact = None;
        }
        if self.kind != Kind::Brim
            && let Some(layers) = &mut self.layers
            && !layers.line(a, b, z, self.kind)
        {
            self.layers = None;
        }
        Some(())
    }

    pub(super) fn finish(mut self) -> Option<SpatialEvidence> {
        self.end_layer();
        let [[x0, x1], [y0, y1]] = self.envelope.bounds_mm;
        if !x0.is_finite() || self.centers.as_ref().is_some_and(|c| c.missing_width) {
            return None;
        }
        self.evidence.model_bounds_mm = Some(self.envelope.bounds_mm);
        self.evidence.model_size_mm = Some([x1 - x0, y1 - y0, self.envelope.height_mm]);
        self.evidence.objects = self.objects.unwrap_or_default().into_values().collect();
        if let Some(layers) = self.layers {
            layers.measure(&mut self.evidence);
        }
        Some(self.evidence)
    }
}

fn valid(point: [f64; 2]) -> bool {
    point.iter().all(|v| v.abs() <= 100_000.0)
}
