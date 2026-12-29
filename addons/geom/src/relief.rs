// SPDX-License-Identifier: LGPL-2.1-or-later
//! Reliefs over a plane from closed curves (Emboss, Matrix Art). Every operation raises the
//! inside of its curves by a profile that runs from the curve to the middle of the shape, and
//! joins what the operations before it made. The mesh follows the curves exactly: its nodes near
//! a curve lie on it, a step in height is an upright wall, and a capped relief is watertight.
use crate::mesh::Mesh;
use om9_addon_abi::session::{Geo, Vec3};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

type P2 = [f64; 2];

/// How an operation meets the relief below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// Builds up on it.
    Add,
    /// Is taken from it.
    Subtract,
    /// The taller one shows.
    Highest,
    /// The lower one shows.
    Lowest,
    /// Takes its place, whatever is below.
    Absolute,
}

/// The rise from the curve (0) to the middle (1).
#[derive(Debug, Clone, PartialEq)]
pub enum Profile {
    Round,
    Flat,
    Peak,
    Soft,
    Cove,
    /// A drawn profile: heights (0..1) at equal steps from the curve to the middle.
    Drawn(Vec<f64>),
}

pub const PROFILES: [&str; 5] = ["Round", "Flat", "Peak", "Soft", "Cove"];
pub const JOINS: [&str; 5] = ["Add", "Subtract", "Highest", "Lowest", "Absolute"];

impl Profile {
    pub fn named(name: &str) -> Profile {
        match name {
            "Flat" => Profile::Flat,
            "Peak" => Profile::Peak,
            "Soft" => Profile::Soft,
            "Cove" => Profile::Cove,
            _ => Profile::Round,
        }
    }
    pub fn rise(&self, t: f64) -> f64 { self.at(t) }
    fn at(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Profile::Round => (1.0 - (1.0 - t) * (1.0 - t)).max(0.0).sqrt(),
            Profile::Flat => 1.0,
            Profile::Peak => t,
            Profile::Soft => t * t * (3.0 - 2.0 * t),
            Profile::Drawn(v) => {
                let x = t * v.len().saturating_sub(1) as f64;
                let i = x.floor() as usize;
                let at = |i: usize| v.get(i.min(v.len().max(1) - 1)).copied().unwrap_or(0.0);
                at(i) + (at(i + 1) - at(i)) * (x - i as f64)
            }
            Profile::Cove => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
        }
    }
}

impl Join {
    pub fn named(name: &str) -> Join {
        match name {
            "Subtract" => Join::Subtract,
            "Highest" => Join::Highest,
            "Lowest" => Join::Lowest,
            "Absolute" => Join::Absolute,
            _ => Join::Add,
        }
    }
}

/// A picture laid over the curves of an operation: brightness (0..1) by rows from the top.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub size: [usize; 2],
    pub light: Vec<f64>,
    /// How many times it repeats across the shape.
    pub tiles: f64,
    lo: P2,
    span: P2,
    /// Turned about the middle of the shape, in radians.
    pub turn: f64,
    middle: P2,
}

impl Picture {
    pub fn new(size: [usize; 2], light: Vec<f64>, tiles: f64) -> Option<Picture> {
        (size[0] > 0 && size[1] > 0 && light.len() == size[0] * size[1])
            .then_some(Picture { size, light, tiles: tiles.max(0.01), lo: [0.0; 2], span: [1.0; 2], turn: 0.0, middle: [0.0; 2] })
    }
    /// Laid over the box of the shape, keeping its own proportions when it is tiled.
    pub fn over(mut self, lo: P2, hi: P2) -> Picture {
        self.lo = lo;
        self.middle = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        self.span = [(hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9)];
        if (self.tiles - 1.0).abs() > 1e-9 {
            self.span[0] /= self.tiles;
            self.span[1] = self.span[0] * self.size[1] as f64 / self.size[0] as f64;
        }
        self
    }
    pub fn at(&self, p: P2) -> f64 {
        let p = if self.turn == 0.0 { p } else {
            let ((sin, cos), q) = ((-self.turn).sin_cos(), [p[0] - self.middle[0], p[1] - self.middle[1]]);
            [self.middle[0] + q[0] * cos - q[1] * sin, self.middle[1] + q[0] * sin + q[1] * cos]
        };
        let uv = [0, 1].map(|k| {
            let t = (p[k] - self.lo[k]) / self.span[k];
            if (self.tiles - 1.0).abs() > 1e-9 { t.rem_euclid(1.0) } else { t.clamp(0.0, 1.0) }
        });
        let (w, h) = (self.size[0], self.size[1]);
        let (x, y) = (uv[0] * (w - 1) as f64, (1.0 - uv[1]) * (h - 1) as f64);
        let (i, j) = (x.floor() as usize, y.floor() as usize);
        let (a, b) = (x - i as f64, y - j as f64);
        let px = |i: usize, j: usize| self.light[j.min(h - 1) * w + i.min(w - 1)];
        (px(i, j) * (1.0 - a) + px(i + 1, j) * a) * (1.0 - b) + (px(i, j + 1) * (1.0 - a) + px(i + 1, j + 1) * a) * b
    }
}

/// The height an operation has at each place, in mm, instead of a profile rising from its curves.
#[derive(Clone)]
pub struct Given(pub Arc<dyn Fn(P2) -> f64>);

impl std::fmt::Debug for Given {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("Given") }
}
impl PartialEq for Given {
    fn eq(&self, other: &Given) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

/// Evens out the relief made by the operations before it.
#[derive(Debug, Clone, PartialEq)]
pub struct Smooth {
    /// How far the heights are evened out, in mm.
    pub radius: f64,
    /// How much of it applies at a place, 0 to 1.
    pub weight: Option<Given>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    /// Closed curves; one inside another is a hole.
    pub loops: Vec<Vec<P2>>,
    pub profile: Profile,
    pub height: f64,
    /// Where the profile starts above the plane (or above what it is added to).
    pub start: f64,
    /// Distance from the curve over which the profile rises; `None`: to the middle of the shape.
    pub width: Option<f64>,
    pub join: Join,
    /// Only where an operation before it is.
    pub trim: bool,
    pub picture: Option<Picture>,
    pub given: Option<Given>,
    /// No loops: over the whole relief below.
    pub smooth: Option<Smooth>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Back {
    /// The relief alone, an open mesh.
    Open,
    /// Closed by a flat face this far below the plane.
    Core(f64),
    /// Closed by a second skin this far from the relief.
    Thickness(f64),
    /// Closed by the same relief upside down, this far apart at the plane.
    Symmetry(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub ops: Vec<Op>,
    /// The rectangle the relief stands on; `None`: cut to the outline of the operations.
    pub base: Option<(P2, P2)>,
    /// Cells along the longer side.
    pub cells: usize,
    pub back: Back,
}

pub const MAX_CELLS: usize = 600;

/// One curve operation prepared for quick questions.
struct Field<'a> {
    op: &'a Op,
    /// Edges of the loops.
    edges: Vec<(P2, P2)>,
    /// Edges crossing each horizontal band, for the inside test.
    bands: Vec<Vec<usize>>,
    y0: f64,
    band: f64,
    picture: Option<Picture>,
}

fn d2(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}
fn foot((a, b): (P2, P2), p: P2) -> P2 {
    let v = [b[0] - a[0], b[1] - a[1]];
    let l = v[0] * v[0] + v[1] * v[1];
    let t = if l > 0.0 { (((p[0] - a[0]) * v[0] + (p[1] - a[1]) * v[1]) / l).clamp(0.0, 1.0) } else { 0.0 };
    [a[0] + v[0] * t, a[1] + v[1] * t]
}

impl<'a> Field<'a> {
    fn new(op: &'a Op) -> Option<Field<'a>> {
        let edges: Vec<(P2, P2)> = op
            .loops
            .iter()
            .flat_map(|l| (0..l.len()).map(|i| (l[i], l[(i + 1) % l.len()])))
            .filter(|(a, b)| d2(*a, *b) > 1e-18)
            .collect();
        let (lo, hi) = bounds(op.loops.iter().flatten().copied())?;
        let n = edges.len().clamp(8, 512);
        let band = ((hi[1] - lo[1]) / n as f64).max(1e-9);
        let mut bands = vec![Vec::new(); n];
        for (k, (a, b)) in edges.iter().enumerate() {
            let row = |y: f64| (((y - lo[1]) / band).floor().max(0.0) as usize).min(n - 1);
            for slot in &mut bands[row(a[1].min(b[1]))..=row(a[1].max(b[1]))] {
                slot.push(k);
            }
        }
        Some(Field { op, edges, bands, y0: lo[1], band, picture: op.picture.clone().map(|p| p.over(lo, hi)) })
    }
    fn inside(&self, p: P2) -> bool {
        let row = ((p[1] - self.y0) / self.band).floor();
        if row < 0.0 || row as usize > self.bands.len() {
            return false;
        }
        self.bands[(row as usize).min(self.bands.len() - 1)]
            .iter()
            .filter(|k| {
                let (a, b) = self.edges[**k];
                (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            })
            .count()
            % 2
            == 1
    }
}

fn bounds(points: impl Iterator<Item = P2>) -> Option<(P2, P2)> {
    let mut out: Option<(P2, P2)> = None;
    for p in points {
        let (lo, hi) = out.get_or_insert((p, p));
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    out
}

/// Heights on a regular grid.
struct Raster { lo: P2, cell: f64, size: [usize; 2], z: Vec<f64> }

impl Raster {
    /// The top of a mesh seen from above, NaN beside it.
    fn of(vertices: &[Vec3], triangles: &[[u32; 3]], cells: usize, up: bool) -> Option<Raster> {
        let (lo, hi) = bounds(triangles.iter().flatten().map(|i| { let v = vertices[*i as usize]; [v[0], v[1]] }))?;
        let long = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        if !(long > 1e-9) { return None; }
        let cell = long / cells.max(8) as f64;
        let size = [0, 1].map(|k| ((hi[k] - lo[k]) / cell).ceil() as usize + 1);
        let mut z = vec![f64::NAN; size[0] * size[1]];
        for t in triangles {
            let [a, b, c] = t.map(|i| vertices[i as usize]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-14 { continue; }
            let range = |k: usize| {
                let (l, h) = (a[k].min(b[k]).min(c[k]), a[k].max(b[k]).max(c[k]));
                (((l - lo[k]) / cell - 1e-6).ceil().max(0.0) as usize, (((h - lo[k]) / cell + 1e-6).floor().max(0.0) as usize).min(size[k] - 1))
            };
            let ((x0, x1), (y0, y1)) = (range(0), range(1));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let p = [lo[0] + x as f64 * cell, lo[1] + y as f64 * cell];
                    let u = ((p[0] - a[0]) * (c[1] - a[1]) - (p[1] - a[1]) * (c[0] - a[0])) / area;
                    let v = ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / area;
                    if u < -1e-6 || v < -1e-6 || u + v > 1.0 + 1e-6 { continue; }
                    let h = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]);
                    let slot = &mut z[y * size[0] + x];
                    if slot.is_nan() || (h > *slot) == up { *slot = h; }
                }
            }
        }
        Some(Raster { lo, cell, size, z })
    }
    /// Between the grid places that have a height; `None` where none of the four has.
    fn at(&self, p: P2) -> Option<f64> {
        let [x, y] = [0, 1].map(|k| ((p[k] - self.lo[k]) / self.cell).clamp(0.0, (self.size[k] - 1) as f64));
        let (i, j) = ((x as usize).min(self.size[0].max(2) - 2), (y as usize).min(self.size[1].max(2) - 2));
        let (a, b) = (x - i as f64, y - j as f64);
        let (mut sum, mut all) = (0.0, 0.0);
        for (di, dj, w) in [(0, 0, (1.0 - a) * (1.0 - b)), (1, 0, a * (1.0 - b)), (0, 1, (1.0 - a) * b), (1, 1, a * b)] {
            let Some(z) = self.z.get((j + dj).min(self.size[1] - 1) * self.size[0] + (i + di).min(self.size[0] - 1)) else { continue };
            if z.is_finite() { sum += z * w; all += w; }
        }
        (all > 1e-9).then(|| sum / all)
    }
    /// Evened out over `radius`, only among places that have a height.
    fn blurred(&self, radius: f64) -> Raster {
        // Three running means are close to a bell curve.
        let half = ((radius / self.cell) * 0.6).round().max(1.0) as usize;
        let mut z: Vec<f64> = self.z.iter().map(|z| if z.is_finite() { *z } else { 0.0 }).collect();
        let mut w: Vec<f64> = self.z.iter().map(|z| f64::from(u8::from(z.is_finite()))).collect();
        let [nx, ny] = self.size;
        for _ in 0..3 {
            for (count, length, step, stride) in [(ny, nx, nx, 1), (nx, ny, 1, nx)] {
                for field in [&mut z, &mut w] {
                    let mut line = vec![0.0; length + 1];
                    for row in 0..count {
                        for i in 0..length { line[i + 1] = line[i] + field[row * step + i * stride]; }
                        for i in 0..length {
                            let (a, b) = (i.saturating_sub(half), (i + half + 1).min(length));
                            field[row * step + i * stride] = (line[b] - line[a]) / (2 * half + 1) as f64;
                        }
                    }
                }
            }
        }
        let z = z.iter().zip(&w).map(|(z, w)| if *w > 1e-12 { z / w } else { f64::NAN }).collect();
        Raster { z, ..*self }
    }
}

fn smoothed(op: &Op, smooth: &Smooth, below: &Mesh, cells: usize) -> Result<Op, String> {
    let raster = Raster::of(&below.vertices, &below.triangles, cells.clamp(8, MAX_CELLS), true).ok_or("there is no relief to smooth")?;
    let (lo, hi) = bounds(below.vertices.iter().map(|v| [v[0], v[1]])).ok_or("there is no relief to smooth")?;
    let even = raster.blurred(smooth.radius.max(0.0));
    let weight = smooth.weight.clone();
    let height = move |p: P2| {
        let w = weight.as_ref().map_or(1.0, |w| w.0(p).clamp(0.0, 1.0));
        let z = raster.at(p).unwrap_or(0.0);
        z + (even.at(p).unwrap_or(z) - z) * w
    };
    let loops = if op.loops.is_empty() { vec![vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]] } else { op.loops.clone() };
    Ok(Op { loops, start: 0.0, height: 1.0, join: Join::Absolute, trim: true, picture: None, smooth: None, given: Some(Given(Arc::new(height))), ..op.clone() })
}

/// The outlines of the region where `inside` is above 0, seen on a grid between `lo` and `hi`
/// (which must hold all of it) and made exact along the grid lines.
pub fn outlines(inside: &dyn Fn(P2) -> f64, lo: P2, hi: P2, cells: usize) -> Vec<Vec<P2>> {
    let long = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    let cell = long / cells.max(8) as f64;
    if !(cell > 0.0) { return Vec::new(); }
    let lo = [lo[0] - cell * 1.37, lo[1] - cell * 1.37];
    let size = [0, 1].map(|k| ((hi[k] - lo[k]) / cell).ceil() as usize + 2);
    let place = |i: usize, j: usize| [lo[0] + i as f64 * cell, lo[1] + j as f64 * cell];
    let value: Vec<f64> = (0..size[0] * size[1]).map(|n| {
        let (i, j) = (n % size[0], n / size[0]);
        if i == 0 || j == 0 || i + 1 == size[0] || j + 1 == size[1] { -1.0 } else { inside(place(i, j)) }
    }).collect();
    let at = |i: usize, j: usize| value[j * size[0] + i] > 0.0;
    // Where the outline crosses a grid line, keyed by the line's lower end and direction.
    let cross = |(i, j, d): (usize, usize, usize)| -> P2 {
        let (mut a, mut b) = (place(i, j), if d == 0 { place(i + 1, j) } else { place(i, j + 1) });
        let first = at(i, j);
        for _ in 0..24 {
            let m = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            if (inside(m) > 0.0) == first { a = m } else { b = m }
        }
        [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
    };
    let mut next: BTreeMap<(usize, usize, usize), (usize, usize, usize)> = BTreeMap::new();
    for j in 0..size[1] - 1 {
        for i in 0..size[0] - 1 {
            // Corners and sides round the cell; the region stays on the left.
            let corner = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
            let side = [(i, j, 0), (i + 1, j, 1), (i, j + 1, 0), (i, j, 1)];
            let leaves: Vec<usize> = (0..4).filter(|k| corner[*k] && !corner[(k + 1) % 4]).collect();
            for k in leaves {
                // The outline comes in where the region begins again behind this corner.
                let mut m = k;
                while corner[m] { m = (m + 3) % 4; if m == k { break; } }
                next.insert(side[k], side[m]);
            }
        }
    }
    let mut out = Vec::new();
    while let Some((&start, _)) = next.iter().next() {
        let (mut path, mut now) = (Vec::new(), start);
        while let Some(to) = next.remove(&now) {
            path.push(cross(now));
            now = to;
        }
        if path.len() > 2 { out.push(path); }
    }
    out
}

/// The top (`up`) or underside of an object above the plane, with its outline.
pub fn geometry(vertices: &[Vec3], triangles: &[[u32; 3]], up: bool, cells: usize) -> Option<(Vec<Vec<P2>>, Given)> {
    let (lo, hi) = bounds(triangles.iter().flatten().map(|i| { let v = vertices[*i as usize]; [v[0], v[1]] }))?;
    // Triangles by cell, for exact answers at any place.
    let n = 128usize;
    let span = [0, 1].map(|k| ((hi[k] - lo[k]) / n as f64).max(1e-9));
    let slot = move |v: f64, k: usize| (((v - lo[k]) / span[k]).max(0.0) as usize).min(n - 1);
    let mut bins: Vec<Vec<u32>> = vec![Vec::new(); n * n];
    let tris: Vec<[Vec3; 3]> = triangles.iter().map(|t| t.map(|i| vertices[i as usize])).collect();
    for (m, t) in tris.iter().enumerate() {
        let r = |k: usize| (slot(t.iter().map(|v| v[k]).fold(f64::MAX, f64::min), k), slot(t.iter().map(|v| v[k]).fold(f64::MIN, f64::max), k));
        let ((x0, x1), (y0, y1)) = (r(0), r(1));
        for y in y0..=y1 { for x in x0..=x1 { bins[y * n + x].push(m as u32); } }
    }
    let hit = move |p: P2| -> Option<f64> {
        if (0..2).any(|k| p[k] < lo[k] - 1e-9 || p[k] > hi[k] + 1e-9) { return None; }
        let mut best: Option<f64> = None;
        for m in &bins[slot(p[1], 1) * n + slot(p[0], 0)] {
            let [a, b, c] = tris[*m as usize];
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-14 { continue; }
            let u = ((p[0] - a[0]) * (c[1] - a[1]) - (p[1] - a[1]) * (c[0] - a[0])) / area;
            let v = ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / area;
            if u < -1e-7 || v < -1e-7 || u + v > 1.0 + 1e-7 { continue; }
            let h = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]);
            if best.is_none_or(|z| (h > z) == up) { best = Some(h); }
        }
        best
    };
    let hit = Arc::new(hit);
    let loops = { let hit = hit.clone(); outlines(&move |p| if hit(p).is_some() { 1.0 } else { -1.0 }, lo, hi, cells) };
    // On the outline itself the height is the one just inside.
    let long = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    let given = move |p: P2| {
        for off in [0.0, 1e-6, 1e-4, 1e-2] {
            for k in 0..8 {
                let a = k as f64 * std::f64::consts::FRAC_PI_4;
                if let Some(z) = hit([p[0] + a.cos() * off * long, p[1] + a.sin() * off * long]) { return z; }
            }
        }
        0.0
    };
    (!loops.is_empty()).then(|| (loops, Given(Arc::new(given))))
}

/// An open flat curve turned about the line through its ends: a half of it lies above the plane.
pub fn revolved(curve: &[P2]) -> Option<(Vec<Vec<P2>>, Given)> {
    let (a, b) = (*curve.first()?, *curve.last()?);
    let long = d2(a, b).sqrt();
    if long < 1e-6 { return None; }
    let x = [(b[0] - a[0]) / long, (b[1] - a[1]) / long];
    let local: Vec<P2> = curve.iter().map(|p| {
        let v = [p[0] - a[0], p[1] - a[1]];
        [v[0] * x[0] + v[1] * x[1], (v[1] * x[0] - v[0] * x[1]).abs()]
    }).collect();
    let most = local.iter().map(|p| p[1]).fold(0.0, f64::max);
    if most < 1e-6 { return None; }
    let radius = {
        let local = local.clone();
        move |s: f64| local.windows(2).filter_map(|w| {
            let (l, h) = (w[0][0].min(w[1][0]), w[0][0].max(w[1][0]));
            (s >= l && s <= h).then(|| if h - l < 1e-12 { w[0][1].max(w[1][1]) } else { w[0][1] + (w[1][1] - w[0][1]) * (s - w[0][0]) / (w[1][0] - w[0][0]) })
        }).fold(-1.0, f64::max)
    };
    let to = move |p: P2| { let v = [p[0] - a[0], p[1] - a[1]]; [v[0] * x[0] + v[1] * x[1], v[1] * x[0] - v[0] * x[1]] };
    let world = |q: P2| [a[0] + q[0] * x[0] - q[1] * x[1], a[1] + q[0] * x[1] + q[1] * x[0]];
    // A curve that never turns back is its own outline; any other is traced.
    let loops = if local.windows(2).all(|w| w[1][0] >= w[0][0] - 1e-9) {
        vec![local.iter().map(|q| world([q[0], -q[1]])).chain(local.iter().rev().skip(1).take(local.len().saturating_sub(2)).map(|q| world(*q))).collect()]
    } else {
        let r = radius.clone();
        let (lo, hi) = bounds(local.iter().flat_map(|q| [world([q[0], -q[1]]), world(*q)]))?;
        outlines(&move |p| { let q = to(p); r(q[0]) - q[1].abs() }, lo, hi, 300)
    };
    let given = move |p: P2| { let q = to(p); let r = radius(q[0].clamp(0.0, long)).max(0.0); (r * r - q[1] * q[1]).max(0.0).sqrt() };
    Some((loops, Given(Arc::new(given))))
}

/// How near a place is to lines drawn with a round brush: 1 on the line, 0 at `radius` and beyond.
pub fn nearness(lines: Vec<Vec<P2>>, radius: f64) -> Given {
    let r2 = radius * radius;
    let boxes: Vec<(P2, P2)> = lines.iter().map(|l| bounds(l.iter().copied()).unwrap_or(([f64::MAX; 2], [f64::MIN; 2]))).collect();
    Given(Arc::new(move |p| {
        let mut best = r2;
        for (line, (lo, hi)) in lines.iter().zip(&boxes) {
            if (0..2).any(|k| p[k] < lo[k] - radius || p[k] > hi[k] + radius) { continue; }
            if let [only] = line.as_slice() { best = best.min(d2(*only, p)); }
            for w in line.windows(2) { best = best.min(d2(foot((w[0], w[1]), p), p)); }
        }
        1.0 - (best / r2).sqrt()
    }))
}

/// The band of a round brush along `lines`: its outline and [`nearness`].
pub fn band(lines: Vec<Vec<P2>>, radius: f64) -> Option<(Vec<Vec<P2>>, Given)> {
    let (lo, hi) = bounds(lines.iter().flatten().copied())?;
    let near = nearness(lines, radius);
    let f = near.clone();
    let loops = outlines(&move |p| f.0(p), [lo[0] - radius, lo[1] - radius], [hi[0] + radius, hi[1] + radius],
        ((((hi[0] - lo[0]).max(hi[1] - lo[1]) + 2.0 * radius) / radius * 12.0) as usize).clamp(120, 900));
    (!loops.is_empty()).then_some((loops, near))
}

/// The relief as heights (0..1 of `low`..`high`) by rows from the top, for a picture.
pub fn heightfield(m: &Mesh, cells: usize) -> Option<([usize; 2], Vec<f64>, [f64; 2])> {
    let r = Raster::of(&m.vertices, &m.triangles, cells, true)?;
    let (lo, hi) = r.z.iter().filter(|z| z.is_finite()).fold((f64::MAX, f64::MIN), |(l, h), z| (l.min(*z), h.max(*z)));
    let span = (hi - lo).max(1e-9);
    let rows = (0..r.size[1]).rev().flat_map(|j| (0..r.size[0]).map(move |i| (i, j)))
        .map(|(i, j)| { let z = r.z[j * r.size[0] + i]; if z.is_finite() { (z - lo) / span } else { 0.0 } }).collect();
    Some((r.size, rows, [lo, hi]))
}

/// One smooth surface over the rectangle of the relief, through its heights.
pub fn surface(m: &Mesh, cells: usize) -> Option<Geo> {
    let r = Raster::of(&m.vertices, &m.triangles, cells.clamp(8, 250), true)?;
    let [nx, ny] = r.size;
    if nx < 4 || ny < 4 { return None; }
    let knots = [nx, ny].map(|n| crate::clamped_uniform(n, 3));
    let place = |k: &[f64], i: usize| (k[i + 1] + k[i + 2] + k[i + 3]) / 3.0 / k[k.len() - 1];
    let spot = |i: usize, j: usize| [r.lo[0] + place(&knots[0], i) * (nx - 1) as f64 * r.cell, r.lo[1] + place(&knots[1], j) * (ny - 1) as f64 * r.cell];
    let z: Vec<f64> = (0..nx * ny).map(|n| r.at(spot(n % nx, n / nx)).unwrap_or(0.0)).collect();
    // Control heights so that the cubic surface passes through the heights and not below their tops.
    let even = |i: usize, n: usize| i >= 3 && i + 4 <= n;
    let fix = |a: f64, b: f64, c: f64| b - (a - 2.0 * b + c) / 6.0;
    let u: Vec<f64> = (0..nx * ny).map(|n| if even(n % nx, nx) { fix(z[n - 1], z[n], z[n + 1]) } else { z[n] }).collect();
    let v = |n: usize| if even(n / nx, ny) { fix(u[n - nx], u[n], u[n + nx]) } else { u[n] };
    let points = (0..nx).flat_map(|i| (0..ny).map(move |j| (i, j))).map(|(i, j)| { let p = spot(i, j); [p[0], p[1], v(j * nx + i)] }).collect();
    Some(Geo::Surface { degree: [3, 3], size: [nx, ny], points, weights: Vec::new(), knots })
}

/// What one operation knows at the nodes of the triangulation.
struct Reach {
    /// Distance to the curve, positive inside, 0 on it.
    d: Vec<f64>,
    /// The nearest edge of the curve.
    near: Vec<usize>,
    /// The greatest inner distance of the part of the shape the node lies in.
    middle: Vec<f64>,
}

/// The triangulation of the plane, divided along every curve.
struct Net {
    points: Vec<P2>,
    triangles: Vec<[u32; 3]>,
    /// The operations each triangle lies in.
    inside: Vec<u64>,
}

pub fn build(plan: &Plan) -> Result<Mesh, String> {
    if plan.ops.iter().any(|op| op.smooth.is_some()) {
        // Each smoothing is worked out from the relief of the operations before it.
        let mut ops: Vec<Op> = Vec::with_capacity(plan.ops.len());
        for op in &plan.ops {
            let Some(smooth) = &op.smooth else { ops.push(op.clone()); continue };
            if ops.is_empty() { return Err("smoothing needs an operation before it".into()); }
            let below = build(&Plan { ops: ops.clone(), back: Back::Open, ..plan.clone() })?;
            ops.push(smoothed(op, smooth, &below, plan.cells)?);
        }
        return build(&Plan { ops, ..plan.clone() });
    }
    if plan.ops.is_empty() || plan.ops.iter().all(|op| op.loops.is_empty()) {
        return Err("choose at least one closed curve".into());
    }
    if plan.ops.len() > 64 {
        return Err("a relief takes at most 64 operations".into());
    }
    let fields: Vec<Field> = plan.ops.iter().filter_map(Field::new).collect();
    let (mut lo, mut hi) = match plan.base {
        Some(base) => base,
        None => bounds(plan.ops.iter().flat_map(|op| op.loops.iter().flatten().copied())).ok_or("the curves are empty")?,
    };
    let long = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    if !(long.is_finite() && long > 1e-6 && (hi[0] - lo[0]).min(hi[1] - lo[1]) > 1e-9) {
        return Err("the relief has no size in the plane".into());
    }
    let step = long / plan.cells.clamp(8, MAX_CELLS) as f64;
    if plan.base.is_none() {
        for k in 0..2 {
            lo[k] -= step * 1.5;
            hi[k] += step * 1.5;
        }
    }
    let size = [0, 1].map(|k| ((hi[k] - lo[k]) / step).ceil().max(2.0) as usize);
    let cell = [0, 1].map(|k| (hi[k] - lo[k]) / size[k] as f64);
    let (mut net, reach) = divide(&fields, lo, cell, size, plan.base.is_some());
    let heights = Heights { fields: &fields, reach, base: plan.base.is_some() };
    let mut set: BTreeMap<u32, f64> = BTreeMap::new();
    let reach = split_crossing_steps(&mut net, heights, &mut set);
    close(plan, &net, &reach, &set)
}

/// The nodes of the grid, moved onto the curves that pass near them, and its triangles cut along
/// the curves that still cross them.
fn divide(fields: &[Field], lo: P2, cell: P2, size: [usize; 2], framed: bool) -> (Net, Vec<Reach>) {
    let (nx, ny) = (size[0] + 1, size[1] + 1);
    let at = |i: usize, j: usize| j * nx + i;
    let mut points: Vec<P2> = (0..ny)
        .flat_map(|j| (0..nx).map(move |i| [lo[0] + cell[0] * i as f64, lo[1] + cell[1] * j as f64]))
        .collect();
    let step = cell[0].min(cell[1]);
    let frame = |n: usize| framed && (n % nx == 0 || n % nx == nx - 1 || n / nx == 0 || n / nx == ny - 1);
    let mut near: Vec<Vec<usize>> = fields.iter().map(|f| nearest_edges(f, &points, lo, cell, nx, ny)).collect();
    // Corners first: the node next to a corner of a curve takes its place.
    let mut held = vec![false; points.len()];
    let mut on: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); fields.len()];
    for (k, field) in fields.iter().enumerate() {
        for path in &field.op.loops {
            for i in 0..path.len() {
                let (a, b, c) = (path[(i + path.len() - 1) % path.len()], path[i], path[(i + 1) % path.len()]);
                let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
                let turn = (u[0] * v[1] - u[1] * v[0]).atan2(u[0] * v[0] + u[1] * v[1]).abs();
                if turn < 0.5 {
                    continue;
                }
                let cell_of = |k: usize| (((b[k] - lo[k]) / cell[k]).round().max(0.0) as usize).min(size[k]);
                let n = at(cell_of(0), cell_of(1));
                if !held[n] && !frame(n) && d2(points[n], b) < step * step {
                    points[n] = b;
                    held[n] = true;
                    on[k].insert(n);
                }
            }
        }
    }
    for n in 0..points.len() {
        if held[n] || frame(n) {
            continue;
        }
        let best = (0..fields.len())
            .filter(|k| near[*k][n] != usize::MAX)
            .map(|k| (k, foot(fields[k].edges[near[k][n]], points[n])))
            .min_by(|a, b| d2(a.1, points[n]).total_cmp(&d2(b.1, points[n])));
        if let Some((k, q)) = best
            && d2(q, points[n]) < (0.3 * step).powi(2)
        {
            points[n] = q;
            on[k].insert(n);
        }
    }
    let mut triangles = Vec::with_capacity(size[0] * size[1] * 2);
    for j in 0..size[1] {
        for i in 0..size[0] {
            let q = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
            let shared = |a: usize, b: usize| on.iter().filter(|set| set.contains(&a) && set.contains(&b)).count();
            let (first, second) = (shared(q[0], q[2]), shared(q[1], q[3]));
            let shorter = d2(points[q[0]], points[q[2]]) <= d2(points[q[1]], points[q[3]]);
            // Both halves must keep their side up once nodes have moved.
            let up = |a: usize, b: usize, c: usize| cross(points[a], points[b], points[c]) > 1e-12;
            let one = up(q[0], q[1], q[2]) && up(q[0], q[2], q[3]);
            let two = up(q[0], q[1], q[3]) && up(q[1], q[2], q[3]);
            let halves = if one && (!two || first > second || (first == second && shorter)) {
                [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]
            } else {
                [[q[0], q[1], q[3]], [q[1], q[2], q[3]]]
            };
            triangles.extend(halves.map(|t| t.map(|n| n as u32)));
        }
    }
    let mut net = Net { points, inside: vec![0; triangles.len()], triangles };
    let mut reach: Vec<Reach> = Vec::new();
    for (k, field) in fields.iter().enumerate() {
        let mut side: Vec<f64> = (0..net.points.len())
            .map(|n| {
                if on[k].contains(&n) {
                    return 0.0;
                }
                let p = net.points[n];
                let gap = nearest(field, &mut near[k], n, p, nx);
                if gap < step * 1e-6 {
                    0.0
                } else if field.inside(p) {
                    gap
                } else {
                    -gap
                }
            })
            .collect();
        cut(&mut net, field, k, &mut side, &mut near, &mut reach, fields, step);
        reach.push(Reach { d: side, near: near[k].clone(), middle: Vec::new() });
    }
    for (k, r) in reach.iter_mut().enumerate() {
        r.middle = middles(&net, &fields[k], k, &r.d, step);
    }
    (net, reach)
}

fn cross(a: P2, b: P2, c: P2) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// The nearest curve edge of every grid node: exact beside the curve, handed on from node to node
/// further away.
fn nearest_edges(field: &Field, points: &[P2], lo: P2, cell: P2, nx: usize, ny: usize) -> Vec<usize> {
    let mut near = vec![usize::MAX; points.len()];
    let mut gap = vec![f64::INFINITY; points.len()];
    for (e, edge) in field.edges.iter().enumerate() {
        let range = |k: usize, n: usize| {
            let (a, b) = (edge.0[k].min(edge.1[k]), edge.0[k].max(edge.1[k]));
            let first = ((a - lo[k]) / cell[k]).floor() - 1.0;
            let last = ((b - lo[k]) / cell[k]).ceil() + 1.0;
            (first.max(0.0) as usize)..((last.max(-1.0) + 1.0) as usize).min(n)
        };
        for j in range(1, ny) {
            for i in range(0, nx) {
                let n = j * nx + i;
                let d = d2(foot(*edge, points[n]), points[n]);
                if d < gap[n] {
                    (gap[n], near[n]) = (d, e);
                }
            }
        }
    }
    if near.iter().all(|e| *e == usize::MAX) {
        // The curve lies wholly outside the base.
        return vec![0; points.len()];
    }
    for _ in 0..2 {
        for back in [false, true] {
            for n in 0..points.len() {
                let n = if back { points.len() - 1 - n } else { n };
                let (i, j) = ((n % nx) as isize, (n / nx) as isize);
                for (di, dj) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                    let (a, b) = (i + di, j + dj);
                    if a < 0 || b < 0 || a >= nx as isize || b >= ny as isize {
                        continue;
                    }
                    let e = near[b as usize * nx + a as usize];
                    if e == usize::MAX || e == near[n] {
                        continue;
                    }
                    let d = d2(foot(field.edges[e], points[n]), points[n]);
                    if d < gap[n] {
                        (gap[n], near[n]) = (d, e);
                    }
                }
            }
        }
    }
    near
}

/// The distance of a node to the curve, looking again round its nearest edge and its neighbours'
/// after nodes have moved.
fn nearest(field: &Field, near: &mut [usize], n: usize, p: P2, nx: usize) -> f64 {
    let count = field.edges.len();
    let mut best = (f64::INFINITY, 0);
    let mut look = |e: usize| {
        for e in [e, (e + 1) % count, (e + count - 1) % count] {
            let d = d2(foot(field.edges[e], p), p);
            if d < best.0 {
                best = (d, e);
            }
        }
    };
    for m in [Some(n), n.checked_sub(1), Some(n + 1), n.checked_sub(nx), Some(n + nx)] {
        if let Some(e) = m.and_then(|m| near.get(m)).filter(|e| **e != usize::MAX) {
            look(*e);
        }
    }
    near[n] = best.1;
    best.0.sqrt()
}

/// Cuts the triangles a curve crosses, and marks those inside it.
#[allow(clippy::too_many_arguments)]
fn cut(
    net: &mut Net,
    field: &Field,
    k: usize,
    side: &mut Vec<f64>,
    near: &mut [Vec<usize>],
    reach: &mut [Reach],
    fields: &[Field],
    step: f64,
) {
    let mut made: HashMap<(u32, u32), u32> = HashMap::new();
    let old = std::mem::take(&mut net.triangles);
    let marks = std::mem::take(&mut net.inside);
    let mut crossing = |net: &mut Net, side: &mut Vec<f64>, a: u32, b: u32| -> u32 {
        *made.entry((a.min(b), a.max(b))).or_insert_with(|| {
            let (a, b) = (a.min(b) as usize, a.max(b) as usize);
            let t = side[a] / (side[a] - side[b]);
            let (p, q) = (net.points[a], net.points[b]);
            let guess = [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
            let count = field.edges.len();
            let spot = [near[k][a], near[k][b]]
                .into_iter()
                .flat_map(|e| [e, (e + 1) % count, (e + count - 1) % count])
                .map(|e| foot(field.edges[e], guess))
                .min_by(|x, y| d2(*x, guess).total_cmp(&d2(*y, guess)))
                .filter(|spot| d2(*spot, guess) < (0.2 * step).powi(2))
                .unwrap_or(guess);
            let n = net.points.len() as u32;
            net.points.push(spot);
            side.push(0.0);
            // The other operations at the new node.
            for (j, other) in fields.iter().enumerate() {
                let here = near[j][a];
                let there = near[j][b];
                let count = other.edges.len();
                let (gap, e) = [here, there]
                    .into_iter()
                    .flat_map(|e| [e, (e + 1) % count, (e + count - 1) % count])
                    .map(|e| (d2(foot(other.edges[e], spot), spot), e))
                    .min_by(|x, y| x.0.total_cmp(&y.0))
                    .expect("edges");
                near[j].push(e);
                if j < k {
                    let r = &mut reach[j];
                    // Along a curve already cut in, a new node on its edge stays on it.
                    let d = if r.d[a] == 0.0 && r.d[b] == 0.0 {
                        0.0
                    } else if r.d[a] >= 0.0 && r.d[b] >= 0.0 {
                        gap.sqrt()
                    } else {
                        -gap.sqrt()
                    };
                    r.d.push(d);
                    r.near.push(e);
                }
            }
            n
        })
    };
    let bit = 1u64 << k;
    for (t, mark) in old.into_iter().zip(marks) {
        let s = t.map(|n| side[n as usize]);
        let (plus, minus) = (s.iter().filter(|x| **x > 0.0).count(), s.iter().filter(|x| **x < 0.0).count());
        if plus == 0 || minus == 0 {
            let inside = if plus + minus == 0 {
                let c = [0, 1].map(|k| t.iter().map(|n| net.points[*n as usize][k]).sum::<f64>() / 3.0);
                field.inside(c)
            } else {
                plus > 0
            };
            net.triangles.push(t);
            net.inside.push(if inside { mark | bit } else { mark });
            continue;
        }
        // The corner alone on its side first (or the one on the curve).
        let zero = s.iter().position(|x| *x == 0.0);
        let turn = |t: [u32; 3], i: usize| [t[i], t[(i + 1) % 3], t[(i + 2) % 3]];
        if let Some(i) = zero {
            let [a, b, c] = turn(t, i);
            let m = crossing(net, side, b, c);
            for (part, corner) in [([a, b, m], b), ([a, m, c], c)] {
                net.triangles.push(part);
                net.inside.push(if side[corner as usize] > 0.0 { mark | bit } else { mark });
            }
        } else {
            let lone = if plus == 1 { s.iter().position(|x| *x > 0.0) } else { s.iter().position(|x| *x < 0.0) }.unwrap_or(0);
            let [a, b, c] = turn(t, lone);
            let (m, n) = (crossing(net, side, a, b), crossing(net, side, a, c));
            let (own, rest) = if plus == 1 { (mark | bit, mark) } else { (mark, mark | bit) };
            net.triangles.extend([[a, m, n], [m, b, c], [m, c, n]]);
            net.inside.extend([own, rest, rest]);
        }
    }
}

/// The greatest inner distance of each separate part of an operation, at its nodes.
fn middles(net: &Net, field: &Field, k: usize, d: &[f64], step: f64) -> Vec<f64> {
    let mut parent: Vec<u32> = (0..net.points.len() as u32).collect();
    fn root(parent: &mut [u32], mut n: u32) -> u32 {
        while parent[n as usize] != n {
            parent[n as usize] = parent[parent[n as usize] as usize];
            n = parent[n as usize];
        }
        n
    }
    for (t, _) in net.triangles.iter().zip(&net.inside).filter(|(_, m)| **m >> k & 1 == 1) {
        for e in 1..3 {
            let (a, b) = (root(&mut parent, t[0]), root(&mut parent, t[e]));
            parent[b as usize] = a;
        }
    }
    let mut most = vec![0.0f64; net.points.len()];
    let mut top: BTreeMap<usize, usize> = BTreeMap::new();
    for n in 0..net.points.len() {
        let r = root(&mut parent, n as u32) as usize;
        if d[n] > most[r] {
            most[r] = d[n];
            top.insert(r, n);
        }
    }
    // The middle itself lies between nodes.
    let gap = |p: P2| field.edges.iter().map(|e| d2(foot(*e, p), p)).fold(f64::INFINITY, f64::min).sqrt();
    for (r, n) in top {
        let (mut p, mut reach) = (net.points[n], step / 2.0);
        while reach > step / 100.0 {
            let better = (0..8)
                .map(|i| { let a = i as f64 * std::f64::consts::FRAC_PI_4; [p[0] + reach * a.cos(), p[1] + reach * a.sin()] })
                .map(|q| (gap(q), q))
                .max_by(|x, y| x.0.total_cmp(&y.0))
                .filter(|(d, _)| *d > most[r]);
            match better {
                Some((d, q)) => (most[r], p) = (d, q),
                None => reach /= 2.0,
            }
        }
    }
    (0..net.points.len()).map(|n| most[root(&mut parent, n as u32) as usize]).collect()
}

struct Heights<'a> {
    fields: &'a [Field<'a>],
    reach: Vec<Reach>,
    base: bool,
}

impl Heights<'_> {
    /// The height at a node seen from a triangle inside the operations of `mask`; `None` where
    /// there is no relief.
    fn at(&self, points: &[P2], n: u32, mask: u64) -> Option<f64> {
        let mut z = self.base.then_some(0.0);
        for (k, (field, reach)) in self.fields.iter().zip(&self.reach).enumerate() {
            if mask >> k & 1 == 0 || (field.op.trim && z.is_none()) {
                continue;
            }
            let op = field.op;
            let d = reach.d[n as usize].max(0.0);
            let across = op.width.unwrap_or(reach.middle[n as usize]).max(1e-9);
            let mut rise = op.profile.at(d / across);
            if let Some(picture) = &field.picture {
                rise *= picture.at(points[n as usize]);
            }
            let h = op.start + match &op.given {
                Some(given) => op.height * given.0(points[n as usize]),
                None => op.height * rise,
            };
            z = Some(match (op.join, z) {
                (Join::Add, below) => below.unwrap_or(0.0) + h,
                (Join::Subtract, below) => below.unwrap_or(0.0) - h,
                (Join::Highest, Some(below)) => below.max(h),
                (Join::Lowest, Some(below)) => below.min(h),
                (_, _) => h,
            });
        }
        z
    }
}

/// Where the taller side of a step changes along one edge, both sides meet in a new node: the
/// step is then an upright wall on either side of it. The nodes and their height go to `set`.
fn split_crossing_steps<'a>(net: &mut Net, mut heights: Heights<'a>, set: &mut BTreeMap<u32, f64>) -> Heights<'a> {
    let mut edges: HashMap<(u32, u32), [usize; 2]> = HashMap::new();
    for (i, t) in net.triangles.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            edges.entry((a.min(b), a.max(b))).or_insert([usize::MAX; 2])[usize::from(a > b)] = i;
        }
    }
    let mut keys: Vec<_> = edges.into_iter().filter(|(_, two)| two.iter().all(|t| *t != usize::MAX)).collect();
    keys.sort_unstable();
    let mut used = vec![false; net.triangles.len()];
    for ((a, b), two) in keys {
        let [m, n] = two.map(|t| net.inside[t]);
        if m == n || two.iter().any(|t| used[*t]) {
            continue;
        }
        let at = |v: u32, mask: u64| heights.at(&net.points, v, mask);
        let (Some(a1), Some(a2), Some(b1), Some(b2)) = (at(a, m), at(a, n), at(b, m), at(b, n)) else { continue };
        let (da, db) = (a1 - a2, b1 - b2);
        if da * db >= 0.0 || da.abs().min(db.abs()) < 1e-6 {
            continue;
        }
        let t = da / (da - db);
        let mix = |x: f64, y: f64| x + (y - x) * t;
        let (p, q) = (net.points[a as usize], net.points[b as usize]);
        let w = net.points.len() as u32;
        net.points.push([mix(p[0], q[0]), mix(p[1], q[1])]);
        for r in &mut heights.reach {
            let (d, m) = (mix(r.d[a as usize], r.d[b as usize]), mix(r.middle[a as usize], r.middle[b as usize]));
            r.d.push(d);
            r.middle.push(m);
            let e = r.near[a as usize];
            r.near.push(e);
        }
        set.insert(w, mix(a1, b1));
        for i in two {
            used[i] = true;
            let t = net.triangles[i];
            let k = (0..3).find(|k| [t[*k], t[(*k + 1) % 3]].iter().all(|v| *v == a || *v == b)).unwrap_or(0);
            let (x, y, z) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            net.triangles[i] = [x, w, z];
            net.triangles.push([w, y, z]);
            let mark = net.inside[i];
            net.inside.push(mark);
            used.push(true);
        }
    }
    heights
}

/// The skin with its walls, and its back.
fn close(plan: &Plan, net: &Net, heights: &Heights, set: &BTreeMap<u32, f64>) -> Result<Mesh, String> {
    let level = |z: f64| (z * 1e6).round() / 1e6;
    let mut skin: Vec<([u32; 3], [f64; 3])> = Vec::with_capacity(net.triangles.len());
    for (t, mask) in net.triangles.iter().zip(&net.inside) {
        if cross(net.points[t[0] as usize], net.points[t[1] as usize], net.points[t[2] as usize]) <= 1e-13 {
            // A sliver between two curves that share a stretch still joins its neighbours.
            if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
                continue;
            }
        }
        let z = t.map(|n| set.get(&n).copied().filter(|_| *mask != 0 || heights.base).or_else(|| heights.at(&net.points, n, *mask)));
        if let [Some(a), Some(b), Some(c)] = z {
            skin.push((*t, [level(a), level(b), level(c)]));
        }
    }
    if skin.is_empty() {
        return Err("no operation covers any part of the relief: a trimmed one needs an operation below it".into());
    }
    let lowest = skin.iter().flat_map(|(_, z)| z).copied().fold(f64::INFINITY, f64::min);
    let floor: Option<Vec<f64>> = match plan.back {
        Back::Open => None,
        Back::Core(depth) | Back::Symmetry(depth) => {
            let z = level(if matches!(plan.back, Back::Symmetry(_)) { -depth.max(0.0) / 2.0 } else { -depth.max(0.0) });
            if lowest < z - 1e-9 {
                return Err(format!("the relief goes {} mm below its base; give CapDistance more than that", (-lowest * 1e3).round() / 1e3));
            }
            Some(vec![z; net.points.len()])
        }
        Back::Thickness(thick) => {
            if thick < 0.01 {
                return Err("CapDistance (the thickness) must be 0.01 mm or more".into());
            }
            Some(under(net, &skin, thick).into_iter().map(level).collect())
        }
    };
    // Every height met at a node; walls beside it share those points.
    let mut levels: Vec<Vec<f64>> = vec![Vec::new(); net.points.len()];
    let mut edges: HashMap<(u32, u32), [Option<[f64; 2]>; 2]> = HashMap::new();
    for (t, z) in &skin {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            levels[a as usize].push(z[e]);
            let (za, zb) = (z[e], z[(e + 1) % 3]);
            let (key, way, pair) = if a < b { ((a, b), 0, [za, zb]) } else { ((b, a), 1, [zb, za]) };
            edges.entry(key).or_default()[way] = Some(pair);
        }
    }
    if let Some(floor) = &floor {
        for (key, _) in edges.iter().filter(|(_, two)| two.iter().flatten().count() == 1) {
            for n in [key.0, key.1] {
                levels[n as usize].push(floor[n as usize]);
            }
        }
    }
    for list in &mut levels {
        list.sort_by(f64::total_cmp);
        list.dedup();
    }
    let mut mesh = Mesh::default();
    let mut index: HashMap<(u32, u64), u32> = HashMap::new();
    let mut vertex = |mesh: &mut Mesh, n: u32, z: f64| {
        let z = if z == 0.0 { 0.0 } else { z };
        *index.entry((n, z.to_bits())).or_insert_with(|| {
            let p = net.points[n as usize];
            mesh.vertices.push([p[0], p[1], z]);
            mesh.vertices.len() as u32 - 1
        })
    };
    for (t, z) in &skin {
        let top = [0, 1, 2].map(|i| vertex(&mut mesh, t[i], z[i]));
        match &floor {
            Some(floor) if (0..3).all(|i| z[i] <= floor[t[i] as usize]) => {}
            Some(floor) => {
                mesh.triangles.push(top);
                if !matches!(plan.back, Back::Symmetry(_)) {
                    let low = [0, 1, 2].map(|i| vertex(&mut mesh, t[i], floor[t[i] as usize]));
                    mesh.triangles.push([low[0], low[2], low[1]]);
                }
            }
            None => mesh.triangles.push(top),
        }
    }
    let mut keys: Vec<_> = edges.into_iter().collect();
    keys.sort_unstable_by_key(|(key, _)| *key);
    for ((a, b), two) in keys {
        // `under`: the lower edge of the wall; it faces the side of the lower triangle.
        let (upper, lower, flip) = match two {
            [Some(x), Some(y)] if x == y => continue,
            [Some(x), Some(y)] if x[0] >= y[0] && x[1] >= y[1] => (x, y, false),
            [Some(x), Some(y)] => (y, x, true),
            [Some(x), None] | [None, Some(x)] => match &floor {
                Some(floor) => (x, [floor[a as usize], floor[b as usize]], two[0].is_none()),
                None => continue,
            },
            [None, None] => continue,
        };
        let mut chain = |mesh: &mut Mesh, n: u32, from: f64, to: f64| -> Vec<u32> {
            levels[n as usize].iter().filter(|z| **z >= from && **z <= to).copied().collect::<Vec<_>>().into_iter()
                .map(|z| vertex(mesh, n, z)).collect()
        };
        let (left, right) = (chain(&mut mesh, a, lower[0], upper[0]), chain(&mut mesh, b, lower[1], upper[1]));
        let (mut i, mut j) = (0, 0);
        while i + 1 < left.len() || j + 1 < right.len() {
            let on_left = j + 1 >= right.len()
                || (i + 1 < left.len()
                    && mesh.vertices[left[i + 1] as usize][2] - mesh.vertices[left[0] as usize][2]
                        <= mesh.vertices[right[j + 1] as usize][2] - mesh.vertices[right[0] as usize][2]);
            // Seen from the right of a→b, where the lower side is when `flip` is false.
            let t = if on_left { [left[i], right[j], left[i + 1]] } else { [left[i], right[j], right[j + 1]] };
            mesh.triangles.push(if flip { [t[0], t[2], t[1]] } else { t });
            if on_left { i += 1 } else { j += 1 }
        }
    }
    if let (Back::Symmetry(_), Some(floor)) = (plan.back, &floor) {
        let plane = floor[0];
        let twin: Vec<u32> = (0..mesh.vertices.len())
            .map(|i| {
                let p = mesh.vertices[i];
                if p[2] == plane {
                    return i as u32;
                }
                mesh.vertices.push([p[0], p[1], 2.0 * plane - p[2]]);
                mesh.vertices.len() as u32 - 1
            })
            .collect();
        for t in mesh.triangles.clone() {
            mesh.triangles.push([twin[t[0] as usize], twin[t[2] as usize], twin[t[1] as usize]]);
        }
        // The plane between the halves lies at 0.
        for p in &mut mesh.vertices {
            p[2] -= plane;
        }
    }
    // Points used by nothing (a flat part lying on its own back).
    let mut keep = vec![u32::MAX; mesh.vertices.len()];
    let mut vertices = Vec::with_capacity(mesh.vertices.len());
    for n in mesh.triangles.iter_mut().flatten() {
        let slot = &mut keep[*n as usize];
        if *slot == u32::MAX {
            *slot = vertices.len() as u32;
            vertices.push(mesh.vertices[*n as usize]);
        }
        *n = *slot;
    }
    mesh.vertices = vertices;
    if mesh.triangles.is_empty() {
        return Err("the relief is flat: give the operations a height".into());
    }
    Ok(mesh)
}

/// The skin `thick` below the relief everywhere (measured straight away from it, not down), so a
/// wall keeps its thickness too.
fn under(net: &Net, skin: &[([u32; 3], [f64; 3])], thick: f64) -> Vec<f64> {
    let mut low = vec![f64::INFINITY; net.points.len()];
    for (t, z) in skin {
        for i in 0..3 {
            low[t[i] as usize] = low[t[i] as usize].min(z[i]);
        }
    }
    let mut buckets: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let key = |p: P2| ((p[0] / thick).floor() as i64, (p[1] / thick).floor() as i64);
    for n in (0..low.len()).filter(|n| low[*n].is_finite()) {
        buckets.entry(key(net.points[n])).or_default().push(n);
    }
    (0..low.len())
        .map(|n| {
            if !low[n].is_finite() {
                return 0.0;
            }
            let p = net.points[n];
            let (x, y) = key(p);
            let mut z = low[n] - thick;
            for cell in (x - 1..=x + 1).flat_map(|x| (y - 1..=y + 1).map(move |y| (x, y))) {
                for m in buckets.get(&cell).into_iter().flatten() {
                    let d = d2(net.points[*m], p);
                    if d < thick * thick {
                        z = z.min(low[*m] - (thick * thick - d).sqrt());
                    }
                }
            }
            z
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    fn circle(c: P2, r: f64) -> Vec<P2> {
        (0..256).map(|i| { let a = TAU * i as f64 / 256.0; [c[0] + r * a.cos(), c[1] + r * a.sin()] }).collect()
    }
    fn square(lo: P2, hi: P2) -> Vec<P2> {
        vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]
    }
    fn op(loops: Vec<Vec<P2>>, profile: Profile, height: f64) -> Op {
        Op { loops, profile, height, start: 0.0, width: None, join: Join::Add, trim: false, picture: None, given: None, smooth: None }
    }
    fn plan(ops: Vec<Op>, back: Back) -> Plan {
        Plan { ops, base: None, cells: 120, back }
    }
    fn closed(mesh: &Mesh, volume: f64, within: f64) {
        assert_eq!(mesh.open_and_nonmanifold_edges().0, 0, "open edges");
        assert!(mesh.is_closed(), "closed");
        assert!((mesh.volume() - volume).abs() < within, "{} instead of {volume}", mesh.volume());
    }

    #[test]
    fn a_flat_disc_with_a_hole_is_an_exact_closed_plate() {
        let m = build(&plan(vec![op(vec![circle([0.0; 2], 5.0), circle([1.0, 0.5], 2.0)], Profile::Flat, 1.5)], Back::Core(0.0))).unwrap();
        closed(&m, PI * 21.0 * 1.5, 0.1);
        let m = build(&plan(vec![op(vec![square([0.0; 2], [7.3, 3.1])], Profile::Flat, 1.0)], Back::Core(0.5))).unwrap();
        closed(&m, 7.3 * 3.1 * 1.5, 1e-3);
    }

    #[test]
    fn profiles_rise_from_the_curve_to_the_middle() {
        // Half an ellipsoid of revolution, a cone, and the same with a width.
        closed(&build(&plan(vec![op(vec![circle([0.0; 2], 4.0)], Profile::Round, 2.0)], Back::Core(0.0))).unwrap(), 2.0 / 3.0 * PI * 16.0 * 2.0, 0.15);
        closed(&build(&plan(vec![op(vec![circle([0.0; 2], 4.0)], Profile::Peak, 2.0)], Back::Core(0.0))).unwrap(), PI * 16.0 * 2.0 / 3.0, 0.1);
        let mut edge = op(vec![circle([0.0; 2], 4.0)], Profile::Peak, 1.0);
        edge.width = Some(1.0);
        closed(&build(&plan(vec![edge], Back::Core(1.0))).unwrap(), PI * 16.0 + PI / 3.0 * (16.0 + 12.0 + 9.0), 0.1);
    }

    #[test]
    fn overlapping_operations_join_by_their_style_and_stay_closed() {
        let (a, b) = (square([0.0; 2], [6.0, 6.0]), square([3.0, 1.0], [9.0, 5.0]));
        for (join, trim, volume) in [
            (Join::Add, false, 36.0 + 24.0 * 2.0),
            (Join::Highest, false, 36.0 + 24.0 * 2.0 - 12.0),
            (Join::Absolute, false, 36.0 - 12.0 + 48.0),
            (Join::Lowest, false, 36.0 + 12.0 * 2.0),
            (Join::Add, true, 36.0 + 24.0),
        ] {
            let mut second = op(vec![b.clone()], Profile::Flat, 2.0);
            (second.join, second.trim) = (join, trim);
            let m = build(&plan(vec![op(vec![a.clone()], Profile::Flat, 1.0), second], Back::Core(0.0))).unwrap();
            closed(&m, volume, 1e-2);
        }
        let mut pit = op(vec![circle([3.0, 3.0], 1.5)], Profile::Flat, 0.4);
        pit.join = Join::Subtract;
        closed(&build(&plan(vec![op(vec![a], Profile::Flat, 1.0), pit], Back::Core(0.0))).unwrap(), 36.0 - PI * 2.25 * 0.4, 1e-2);
    }

    #[test]
    fn a_band_a_turned_curve_and_an_object_have_their_true_volume() {
        let line = vec![vec![[0.0, 0.0], [10.0, 0.0]]];
        let (loops, near) = band(line, 1.0).unwrap();
        let mut stroke = op(loops, Profile::Flat, 2.0);
        stroke.given = Some(near);
        // A roof along the line: half of 2 × 2 × 10 and a cone of radius 1 at its ends.
        closed(&build(&plan(vec![stroke], Back::Core(0.0))).unwrap(), 20.0 + PI * 2.0 / 3.0, 0.15);
        let half: Vec<P2> = (0..=64).map(|i| { let a = PI * (1.0 - i as f64 / 64.0); [3.0 * a.cos(), 3.0 * a.sin()] }).collect();
        let (loops, given) = revolved(&half).unwrap();
        let mut ball = op(loops, Profile::Flat, 1.0);
        ball.given = Some(given);
        closed(&build(&plan(vec![ball], Back::Core(0.0))).unwrap(), 2.0 / 3.0 * PI * 27.0, 0.5);
        let cube = crate::mesh::cuboid([0.0, 0.0, -1.0], [4.0, 3.0, 2.0]);
        let (loops, given) = geometry(&cube.vertices, &cube.triangles, true, 200).unwrap();
        let mut top = op(loops, Profile::Flat, 1.0);
        top.given = Some(given);
        closed(&build(&plan(vec![top], Back::Core(0.0))).unwrap(), 24.0, 0.05);
    }

    #[test]
    fn smoothing_rounds_a_step_and_keeps_the_volume() {
        let base = op(vec![square([0.0; 2], [20.0, 20.0])], Profile::Flat, 1.0);
        let step = op(vec![square([5.0, 5.0], [15.0, 15.0])], Profile::Flat, 2.0);
        let mut soft = op(vec![], Profile::Flat, 1.0);
        soft.smooth = Some(Smooth { radius: 1.0, weight: None });
        let m = build(&plan(vec![base.clone(), step.clone(), soft.clone()], Back::Core(1.0))).unwrap();
        closed(&m, 400.0 * 2.0 + 200.0, 12.0);
        // Halfway up where the step was, and no wall there.
        let near = m.vertices.iter().filter(|v| (v[0] - 5.0).abs() < 0.05 && (v[1] - 10.0).abs() < 0.2 && v[2] > 0.0).map(|v| v[2]).collect::<Vec<_>>();
        assert!(!near.is_empty() && near.iter().all(|z| (z - 2.0).abs() < 0.2), "{near:?}");
        soft.smooth = Some(Smooth { radius: 1.0, weight: Some(nearness(vec![vec![[5.0, 10.0]]], 2.0)) });
        closed(&build(&plan(vec![base, step, soft], Back::Core(1.0))).unwrap(), 1000.0, 12.0);
    }

    /// Two domes whose heights cross along the edge of the second, over a base, in every closing.
    #[test]
    fn heights_that_cross_along_a_curve_leave_no_gap() {
        let first = op(vec![circle([0.0; 2], 4.0)], Profile::Round, 2.0);
        let mut second = op(vec![circle([3.0, 1.0], 3.0)], Profile::Round, 1.0);
        second.start = 1.2;
        for join in [Join::Absolute, Join::Highest, Join::Lowest, Join::Add] {
            second.join = join;
            for back in [Back::Core(1.0), Back::Thickness(0.6), Back::Symmetry(0.0), Back::Symmetry(1.0)] {
                for base in [None, Some(([-6.0, -6.0], [8.0, 6.0]))] {
                    if base.is_some() && back == Back::Symmetry(0.0) {
                        continue;
                    }
                    let m = build(&Plan { ops: vec![first.clone(), second.clone()], base, cells: 90, back }).unwrap();
                    assert_eq!(m.open_and_nonmanifold_edges().0, 0, "{join:?} {back:?} {base:?}");
                    assert!(m.volume() > 1.0, "{join:?} {back:?} {}", m.volume());
                }
            }
        }
    }

    #[test]
    fn a_picture_shapes_the_height_and_an_empty_trim_is_refused() {
        let mut stamp = op(vec![square([0.0; 2], [4.0, 4.0])], Profile::Flat, 1.0);
        stamp.picture = Picture::new([2, 2], vec![0.0, 1.0, 0.0, 1.0], 1.0);
        closed(&build(&plan(vec![stamp], Back::Core(1.0))).unwrap(), 16.0 * 1.5, 0.02);
        let mut alone = op(vec![circle([0.0; 2], 1.0)], Profile::Flat, 1.0);
        alone.trim = true;
        assert!(build(&plan(vec![alone], Back::Core(1.0))).unwrap_err().contains("trimmed"));
    }
}
