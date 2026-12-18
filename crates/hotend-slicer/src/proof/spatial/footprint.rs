//! Fixed-size maps with padding. The advisory first layer allows a 512 mm bed.
//! Out-of-bounds coordinates, mixed extrusion heights on one layer and work beyond
//! budget omit the respective assessment.
//! Neither allocation nor a flood fill scales with the number of moves in a file.
use super::{Kind, SpatialEvidence};

const BED: usize = 256;
const PAD: usize = 8;
const SIDE: usize = BED + 2 * PAD;

fn in_map(a: [f64; 2], b: [f64; 2]) -> bool {
    // Four millimetres of guard cells at each edge for bead radii and neighbourhoods.
    a.into_iter().chain(b).all(|v| (-4.0..=260.0).contains(&v))
}

fn neighbours(i: usize, stride: usize) -> [usize; 8] {
    let above = i - stride;
    let below = i + stride;
    [
        above - 1,
        above,
        above + 1,
        i - 1,
        i + 1,
        below - 1,
        below,
        below + 1,
    ]
}

// Split the first-layer and vertical assessments. Only the first layer needs a fine
// raster and exact distance to a nominal extrusion bead. Count overlaps once.
const SCALE: usize = 6;
const MODEL: u8 = 1;
const NEAR_BRIM: u8 = 2;

pub(super) struct Contact {
    stride: usize,
    cells: Vec<u8>,
    budget: usize,
    has_brim: bool,
}

impl Contact {
    pub(super) fn new(large: bool) -> Self {
        let side_mm = if large { 512 } else { BED };
        let stride = (side_mm + 2 * PAD) * SCALE;
        Self {
            stride,
            cells: vec![0; stride * stride],
            budget: 24_000_000,
            has_brim: false,
        }
    }

    pub(super) fn line(&mut self, a: [f64; 2], b: [f64; 2], width: f64, brim: bool) -> bool {
        let limit = (self.stride / SCALE - 2 * PAD) as f64 + 4.0;
        if !a.into_iter().chain(b).all(|v| (-4.0..=limit).contains(&v)) {
            return false;
        }
        self.has_brim |= brim;
        let bit = if brim { NEAR_BRIM } else { MODEL };
        let radius = (width * 0.5 + if brim { 0.6 } else { 0.0 }) * SCALE as f64;
        // Rasterize a narrow band about the major axis, even for a full-bed diagonal.
        // Break raster ties so a line exactly three cells wide occupies three rows.
        let scale = |p: [f64; 2]| p.map(|v| (v + PAD as f64) * SCALE as f64 - 0.5 + 1e-7);
        let [mut x, mut y] = scale(a);
        let [mut end_x, mut end_y] = scale(b);
        let swap = (end_x - x).abs() < (end_y - y).abs();
        if swap {
            std::mem::swap(&mut x, &mut y);
            std::mem::swap(&mut end_x, &mut end_y);
        }
        let (dx, dy) = (end_x - x, end_y - y);
        let len2 = dx * dx + dy * dy;
        if len2 < 1e-14 {
            return true;
        }
        let lo = (x.min(end_x) - radius).ceil() as usize;
        let hi = (x.max(end_x) + radius).floor() as usize;
        let work = (hi.saturating_sub(lo) + 1) * ((4.0 * radius).ceil() as usize + 2);
        if work > self.budget {
            return false;
        }
        self.budget -= work;
        for u in lo..=hi {
            let along = u as f64 - x;
            let mid = y + dy * (along / dx).clamp(0.0, 1.0);
            let low = (mid - 2.0 * radius).ceil() as usize;
            let high = (mid + 2.0 * radius).floor() as usize;
            for v in low..=high.min(self.stride - 1) {
                let across = v as f64 - y;
                let t = ((along * dx + across * dy) / len2).clamp(0.0, 1.0);
                if (along - t * dx).powi(2) + (across - t * dy).powi(2) <= radius * radius {
                    let index = if swap {
                        u * self.stride + v
                    } else {
                        v * self.stride + u
                    };
                    self.cells[index] |= bit;
                }
            }
        }
        true
    }

    pub(super) fn measure(mut self, out: &mut SpatialEvidence) {
        let mut todo = Vec::<u32>::new();
        let (mut count, mut uncovered, mut total, mut smallest) = (0, 0, 0, u32::MAX);
        for start in 0..self.cells.len() {
            if self.cells[start] & MODEL == 0 {
                continue;
            }
            let mut near = false;
            let mut size = 0;
            self.cells[start] &= !MODEL;
            todo.push(start as u32);
            while let Some(i) = todo.pop() {
                let i = i as usize;
                size += 1;
                near |= self.cells[i] & NEAR_BRIM != 0;
                for next in neighbours(i, self.stride) {
                    if self.cells[next] & MODEL != 0 {
                        self.cells[next] &= !MODEL;
                        todo.push(next as u32);
                    }
                }
            }
            count += 1;
            smallest = smallest.min(size);
            total += size;
            if !near && size >= (SCALE * SCALE) as u32 {
                uncovered += 1;
            }
        }
        if total > 0 {
            let area = |cells| f64::from(cells) / (SCALE * SCALE) as f64;
            out.first_layer_contact_mm2 = Some(area(total));
            out.smallest_island_mm2 = Some(area(smallest));
            out.first_layer_islands = Some(count);
            out.islands_without_brim = self.has_brim.then_some(uncovered);
        }
    }
}

// Track centreline connectivity at 0.5 mm pitch. Each populated cell remembers the
// most recent height of model and support independently, because support-only layers
// can intervene between two consecutive model layers. No support on this same layer
// may anchor a wall. Intentional bridge/infill paths can connect to an anchor but
// never trigger a finding on their own.
const M: usize = SIDE * 2;
const WALL: u8 = 2;
const SUPPORT: u8 = 4;
const VISITED: u8 = 8;

pub(super) struct Layers {
    cells: Vec<u8>,
    previous: Vec<[f32; 2]>,
    touched: Vec<usize>,
    stack: Vec<usize>,
    z: Option<f32>,
    support_gap: Option<f32>,
    budget: usize,
    count: u32,
    first: Option<u32>,
    assessed: bool,
}

impl Layers {
    pub(super) fn new(gap: Option<f64>) -> Self {
        Self {
            cells: vec![0; M * M],
            previous: vec![[0.0; 2]; M * M],
            touched: Vec::new(),
            stack: Vec::new(),
            z: None,
            support_gap: gap.map(|v| v as f32),
            budget: 16_000_000,
            count: 0,
            first: None,
            assessed: false,
        }
    }

    pub(super) fn line(&mut self, a: [f64; 2], b: [f64; 2], z: f64, kind: Kind) -> bool {
        if !in_map(a, b) || self.z.is_some_and(|v| (v - z as f32).abs() > 0.001) {
            return false;
        }
        self.z = Some(z as f32);
        let mark = match kind {
            Kind::Wall => MODEL | WALL,
            Kind::Support if self.support_gap.is_none() => return false,
            Kind::Support => SUPPORT,
            _ => MODEL,
        };
        let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
        let steps = (dx.abs().max(dy.abs()) * 2.0).ceil().max(1.0) as usize;
        if steps >= self.budget {
            return false;
        }
        self.budget -= steps + 1;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let x = ((a[0] + t * dx + PAD as f64) * 2.0) as usize;
            let y = ((a[1] + t * dy + PAD as f64) * 2.0) as usize;
            let index = y * M + x;
            if self.cells[index] == 0 {
                self.touched.push(index);
            }
            self.cells[index] |= mark;
        }
        true
    }

    fn anchored(&self, index: usize, z: f32) -> bool {
        let [model, support] = self.previous[index];
        // 0.35 mm is a conservative allowance for one model layer on the 0.4 mm
        // nozzle, including rounding. Be permissive for intentional support gaps.
        (model > 0.0 && z > model && z - model <= 0.35)
            || (support > 0.0
                && z > support
                && z - support <= 0.35 + self.support_gap.unwrap_or(0.0))
    }

    pub(super) fn finish_layer(&mut self, layer: u32) {
        let Some(z) = self.z.take() else { return };
        if layer > 1 {
            for &start in &self.touched {
                if self.cells[start] & (WALL | VISITED) != WALL {
                    continue;
                }
                self.assessed = true;
                if self.anchored(start, z) {
                    continue;
                }
                let mut wall_cells = 0;
                let mut anchored = false;
                self.cells[start] |= VISITED;
                self.stack.push(start);
                while let Some(i) = self.stack.pop() {
                    if self.cells[i] & WALL != 0 {
                        wall_cells += 1;
                    }
                    for next in neighbours(i, M) {
                        anchored = anchored || self.anchored(next, z);
                        if self.cells[next] & (MODEL | VISITED) == MODEL {
                            self.cells[next] |= VISITED;
                            self.stack.push(next);
                        }
                    }
                }
                if !anchored && wall_cells >= 8 {
                    self.count += 1;
                    self.first.get_or_insert(layer);
                }
            }
        }
        for i in self.touched.drain(..) {
            if self.cells[i] & MODEL != 0 {
                self.previous[i][0] = z;
            }
            if self.cells[i] & SUPPORT != 0 {
                self.previous[i][1] = z;
            }
            self.cells[i] = 0;
        }
    }

    pub(super) fn measure(self, out: &mut SpatialEvidence) {
        out.unsupported_islands = self.assessed.then_some(self.count);
        out.first_unsupported_layer = self.first;
    }
}
