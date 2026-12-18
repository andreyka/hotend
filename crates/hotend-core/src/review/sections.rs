//! Keep one central section for context. The other can expose an off-axis
//! bore profile that both centre cuts miss, at the same two-picture cost.
use super::{CheckResult, EngineResult, FILE_PARTS, SECTIONS, evidence::compact, section_offsets};
use crate::engine::{BBox, Section, SectionPlane};
use serde_json::Value;

/// STEP reports centres in millimetres to three decimal places.
const EPS: f64 = 0.001;

pub(super) struct BoreSpan {
    pub(super) center: [f64; 3],
    pub(super) axis: [f64; 3],
    pub(super) diameter: f64,
    pub(super) through: bool,
}

/// Older rows only have the foot of the infinite axis. Never substitute it
/// for the measured centre of a blind or stepped span.
pub(super) fn bore_span(hole: &Value, bounds: &BBox) -> Option<BoreSpan> {
    let point = |v: &Value| {
        let [x, y, z] = v.as_array()?.as_slice() else {
            return None;
        };
        Some([x.as_f64()?, y.as_f64()?, z.as_f64()?])
    };
    let center = point(&hole["center"])?;
    let diameter = hole["diameter"].as_f64()?;
    if diameter <= 0.0
        || hole["length"].as_f64()? <= 0.0
        || (0..3).any(|i| {
            !(bounds.min[i] < bounds.max[i]
                && bounds.min[i] - EPS <= center[i]
                && center[i] <= bounds.max[i] + EPS)
        })
    {
        return None;
    }
    Some(BoreSpan {
        center,
        axis: point(&hole["axis"])?,
        diameter,
        through: hole["through"].as_bool()?,
    })
}

/// Plane offsets indexed by their normal, X then Y.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sections([f64; 2]);

impl Sections {
    pub(crate) fn for_model(result: &EngineResult, files: Option<&CheckResult>) -> Self {
        let (y, x) = section_offsets(result);
        let centre = Self([x, y]);
        let Some(row) = files.filter(|row| row.step_verified()) else {
            return centre;
        };
        let mut spans = Vec::new();
        for part in row.data["step"]
            .as_array()
            .into_iter()
            .flatten()
            .take(FILE_PARTS)
        {
            let Some(host) = result
                .parts
                .iter()
                .find(|p| p.is_valid && part["name"] == p.name)
            else {
                continue;
            };
            for hole in part["holes"].as_array().into_iter().flatten().take(64) {
                let Some(span) = bore_span(hole, &host.bbox) else {
                    continue;
                };
                let [a, b, c] = span.axis.map(f64::abs);
                // Never turn a rounded centre at the outer wall into a
                // tangential cut that could leave nothing to render.
                if matches!([a, b, c], [1., 0., 0.] | [0., 1., 0.] | [0., 0., 1.])
                    && (0..2).all(|i| {
                        span.axis[i] != 0.
                            || (host.bbox.min[i] + EPS < span.center[i]
                                && span.center[i] < host.bbox.max[i] - EPS)
                    })
                {
                    spans.push(span);
                }
            }
        }
        centre.cover(&spans)
    }

    // Count a span once across the two views, only when a plane contains
    // its axis. Prefer exposing blind depths on ties. Keep both centre cuts
    // unless moving one would reveal strictly more spans.
    fn cover(self, spans: &[BoreSpan]) -> Self {
        let retained = |s: &BoreSpan, i: usize| {
            s.axis[i] == 0.0 && (s.center[i] - self.0[i]).abs() <= EPS / 2.
        };
        let baseline = spans
            .iter()
            .filter(|s| retained(s, 0) || retained(s, 1))
            .count();
        let mut best = self;
        let mut high = (baseline, 0);
        for i in 0..2 {
            // Group the STEP measurements at their reported precision.
            // Sorting avoids comparing every bore to every possible cut.
            let mut candidates = Vec::new();
            let mut kept = (0, 0);
            for span in spans {
                if retained(span, 1 - i) {
                    kept.0 += 1;
                    kept.1 += usize::from(!span.through);
                } else if span.axis[i] == 0.0 {
                    candidates.push(span);
                }
            }
            candidates.sort_unstable_by(|a, b| a.center[i].total_cmp(&b.center[i]));
            for group in candidates.chunk_by(|a, b| a.center[i] == b.center[i]) {
                let count = kept.0 + group.len();
                let blind = kept.1 + group.iter().filter(|s| !s.through).count();
                if count > baseline && (count, blind) > high {
                    best = self;
                    best.0[i] = group[0].center[i];
                    high = (count, blind);
                }
            }
        }
        best
    }

    /// The worker retains Y >= offset for XZ and X <= offset for YZ. Look
    /// directly at each exposed face from the side that was removed.
    pub(crate) fn views(self) -> [(&'static str, &'static str, Section); 2] {
        let Self([x, y]) = self;
        [
            (
                SECTIONS[0],
                "front",
                Section {
                    plane: SectionPlane::XZ,
                    offset: y,
                },
            ),
            (
                SECTIONS[1],
                "right",
                Section {
                    plane: SectionPlane::YZ,
                    offset: x,
                },
            ),
        ]
    }

    pub(super) fn caption(self, views: &[String]) -> String {
        let [(a, front, xz), (b, right, yz)] = self.views();
        format!(
            "Pictures: {}; {a} at Y={} mm ({front}), {b} at X={} mm ({right}).\n",
            views.join(", "),
            compact(xz.offset),
            compact(yz.offset)
        )
    }
}
