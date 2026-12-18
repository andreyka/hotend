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
    Support,
    Unknown,
}

pub(super) struct Tracker {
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

    pub(super) fn layer(&mut self, layer: u32, config: &BTreeMap<String, String>) {
        self.end_layer();
        self.layer = layer;
        self.object = None;
        if layer == 1 {
            self.contact = Some(Contact::new());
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
        if let Some((clockwise, [i, j])) = arc {
            let (i, j) = (i.unwrap_or(0.0), j.unwrap_or(0.0));
            let centre = [a[0] + i, a[1] + j];
            let radius = i.hypot(j);
            let end = [b[0] - centre[0], b[1] - centre[1]];
            if !(0.001..=1000.0).contains(&radius) || (end[0].hypot(end[1]) - radius).abs() > 0.05 {
                return None;
            }
            let start = (-j).atan2(-i);
            let sign = if clockwise { -1.0 } else { 1.0 };
            let angle = if a == b {
                std::f64::consts::TAU
            } else {
                ((end[1].atan2(end[0]) - start) * sign).rem_euclid(std::f64::consts::TAU)
            };
            // Chords <= 0.15 mm and <= 10 degrees. Independent budget for hostile arcs.
            let n = (angle * (radius / 0.15).max(6.0)).ceil().max(1.0) as usize;
            self.arc_steps_left = self.arc_steps_left.checked_sub(n)?;
            let mut last = a;
            for step in 1..=n {
                let t = start + sign * angle * step as f64 / n as f64;
                let p = if step == n {
                    b
                } else {
                    [centre[0] + radius * t.cos(), centre[1] + radius * t.sin()]
                };
                self.segment(last, p, z)?;
                last = p;
            }
        } else if a != b {
            self.segment(a, b, z)?;
        }
        Some(())
    }

    fn segment(&mut self, a: [f64; 2], b: [f64; 2], z: f64) -> Option<()> {
        let model = matches!(self.kind, Kind::Wall | Kind::Model);
        if model {
            let r = self.width? * 0.5;
            self.envelope.point(a, r, z);
            self.envelope.point(b, r, z);
            if let Some(objects) = self.objects.as_mut() {
                if let Some(id) = self.object
                    && (objects.len() < 256 || objects.contains_key(&id))
                {
                    let object = objects
                        .entry(id)
                        .or_insert_with(|| ModelEnvelope::empty(id));
                    object.point(a, r, z);
                    object.point(b, r, z);
                } else {
                    self.objects = None;
                }
            }
        }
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
        if !x0.is_finite() {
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
