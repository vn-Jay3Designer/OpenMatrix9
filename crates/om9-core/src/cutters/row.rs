// SPDX-License-Identifier: LGPL-2.1-or-later
//! The rail through a row of stones that the channel, micro prong and bright cut builders follow.
//!
//! The rail runs through the stone centres as one smooth curve. Its "up" is the axis of the
//! stones, so a row round a finger, or on a sloped face, is cut square to the stones and not
//! square to the world. A row whose ends meet is recognised as closed.

use crate::{
    Error, Result,
    cutters::{MAX_CUTTERS, MIN_CUTTER_MM},
    gem::GemSpec,
    geometry::{Point3, Transform},
    settings::{add, cross, mul, norm, sub, unit},
};

/// One stone of the row: its label, its cut and where it sits.
pub type RowStone = (String, GemSpec, Transform);

/// How the rail goes on past the last stone (`ExtType`, manual p. 281).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Past {
    /// Straight on.
    Line,
    /// Round the arc the last stones lie on.
    Arc,
    /// From that arc gently into a straight line over the given length.
    Smooth(f64),
}

/// The frame of the rail at one place. `half_mm` is half the stone width across the row,
/// `pavilion_mm` its depth below the girdle and `crown_mm` its height above it; between two
/// stones they are blended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Station {
    pub origin: Point3,
    pub tangent: Point3,
    pub across: Point3,
    pub up: Point3,
    pub half_mm: f64,
    pub pavilion_mm: f64,
    pub crown_mm: f64,
}

impl Station {
    pub fn point(&self, along: f64, across: f64, up: f64) -> Point3 {
        add(
            add(add(self.origin, mul(self.tangent, along)), mul(self.across, across)),
            mul(self.up, up),
        )
    }
}

type Value = [f64; 9];

/// The rail through the row. Places on it are lengths in mm from the first stone.
#[derive(Debug, Clone)]
pub struct RowRail {
    /// The stones in the order of the row, as indices of the list the rail was made from.
    pub order: Vec<usize>,
    pub closed: bool,
    /// Half the length along the row of the first and the last stone, mm.
    pub ends_mm: [f64; 2],
    at: Vec<f64>,
    values: Vec<Value>,
    slopes: Vec<Value>,
    corner: f64,
}

fn dot(a: Point3, b: Point3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn angle(a: Point3, b: Point3) -> f64 {
    norm(cross(a, b)).atan2(dot(a, b))
}

/// `v` turned round the unit `axis`.
fn turned(v: Point3, axis: Point3, radians: f64) -> Point3 {
    let (sin, cos) = radians.sin_cos();
    add(
        add(mul(v, cos), mul(cross(axis, v), sin)),
        mul(axis, dot(axis, v) * (1.0 - cos)),
    )
}

/// Half the size of the stone in one direction of its girdle plane.
fn half_extent(spec: &GemSpec, placement: &Transform, direction: Point3) -> Result<f64> {
    let origin = placement.point([0.0; 3])?;
    let x = unit(sub(placement.point([1.0, 0.0, 0.0])?, origin))?;
    let y = unit(sub(placement.point([0.0, 1.0, 0.0])?, origin))?;
    Ok((dot(x, direction) * spec.length_mm * 0.5).hypot(dot(y, direction) * spec.width_mm * 0.5))
}

/// The stones from one end of the row to the other, whatever order they were picked in, and
/// whether the ends meet.
fn chain(points: &[Point3]) -> (Vec<usize>, bool) {
    let n = points.len();
    let gap = |a: usize, b: usize| norm(sub(points[a], points[b]));
    let from = |first: usize| {
        let mut order = vec![first];
        let mut left: Vec<usize> = (0..n).filter(|&i| i != first).collect();
        while !left.is_empty() {
            let last = order[order.len() - 1];
            let next = (0..left.len())
                .min_by(|&a, &b| gap(last, left[a]).total_cmp(&gap(last, left[b])))
                .unwrap_or(0);
            order.push(left.remove(next));
        }
        order
    };
    let longest = |order: &[usize]| order.windows(2).map(|w| gap(w[0], w[1])).fold(0.0, f64::max);
    if n < 3 {
        return ((0..n).collect(), false);
    }
    // Walking from any stone ends at one end of an open row; walking back from there orders it.
    let mut order = from(from(0)[n - 1]);
    if gap(order[0], order[n - 1]) <= longest(&order) * 1.35 {
        return (from(0), true);
    }
    if order[0] > order[n - 1] {
        order.reverse();
    }
    (order, false)
}

impl RowRail {
    /// `corner` runs from 0, a smooth curve, to 1, straight stretches that meet at the stones.
    pub fn new(stones: &[RowStone], closed: bool, corner: f64) -> Result<Self> {
        if stones.is_empty() {
            return Err(Error::Missing("cutter gems"));
        }
        if stones.len() > MAX_CUTTERS {
            return Err(Error::Invalid("cutter row"));
        }
        let mut centres = Vec::with_capacity(stones.len());
        let mut ups = Vec::with_capacity(stones.len());
        for (_, _, placement) in stones {
            let origin = placement.point([0.0; 3])?;
            centres.push(origin);
            ups.push(unit(sub(placement.point([0.0, 0.0, 1.0])?, origin))?);
        }
        let (order, meets) = chain(&centres);
        let closed = (closed || meets) && order.len() >= 3;
        // One stone gives no direction: the row runs along the stone.
        let along = sub(stones[0].2.point([1.0, 0.0, 0.0])?, centres[0]);
        Self::through(&centres, &ups, order, closed, corner, along, |i, direction| {
            let (_, spec, placement) = &stones[i];
            Ok((
                half_extent(spec, placement, direction)?,
                spec.pavilion_depth_mm + spec.girdle_mm * 0.5,
                spec.crown_height_mm + spec.girdle_mm * 0.5,
            ))
        })
    }

    /// The rail through a row that is already in order, open or closed as the row says.
    pub fn along(row: &crate::settings::gems::GemRow, corner: f64) -> Result<Self> {
        let centres: Vec<Point3> = row.stones.iter().map(|stone| stone.center).collect();
        let ups: Vec<Point3> = row.stones.iter().map(|stone| stone.axis).collect();
        let first = row.stone(0)?;
        let along = first.north.map_or([1.0, 0.0, 0.0], |north| cross(north, first.axis));
        Self::through(&centres, &ups, (0..row.len()).collect(), row.is_closed(), corner, along, |i, direction| {
            Ok((row.stones[i].reach_mm(direction), 0.0, 0.0))
        })
    }

    fn through(
        centres: &[Point3],
        ups: &[Point3],
        order: Vec<usize>,
        closed: bool,
        corner: f64,
        alone: Point3,
        size: impl Fn(usize, Point3) -> Result<(f64, f64, f64)>,
    ) -> Result<Self> {
        let n = order.len();
        let mut at = vec![0.0];
        for k in 1..n + usize::from(closed) {
            let step = norm(sub(centres[order[k % n]], centres[order[k - 1]]));
            if step < MIN_CUTTER_MM {
                return Err(Error::Invalid("cutter row"));
            }
            at.push(at[k - 1] + step);
        }
        let mut rail = Self {
            order,
            closed,
            ends_mm: [0.0; 2],
            at,
            values: Vec::new(),
            slopes: Vec::new(),
            corner: corner.clamp(0.0, 1.0),
        };
        for &i in &rail.order {
            let (c, u) = (centres[i], ups[i]);
            rail.values.push([c[0], c[1], c[2], u[0], u[1], u[2], 0.0, 0.0, 0.0]);
        }
        rail.slopes = rail.solve();
        if n == 1 {
            rail.slopes = vec![[alone[0], alone[1], alone[2], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]];
        }
        for k in 0..n {
            let station = rail.station(rail.at[k], Past::Line)?;
            let (half, pavilion, crown) = size(rail.order[k], station.across)?;
            rail.values[k][6] = half;
            rail.values[k][7] = pavilion;
            rail.values[k][8] = crown;
            let along = size(rail.order[k], station.tangent)?.0;
            if k == 0 {
                rail.ends_mm[0] = along;
            }
            if k + 1 == n {
                rail.ends_mm[1] = along;
            }
        }
        let first = rail.slopes[0];
        rail.slopes = rail.solve();
        if n == 1 {
            rail.slopes = vec![first];
        }
        Ok(rail)
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// 0 for a smooth curve, 1 for straight stretches.
    pub fn corner(&self) -> f64 {
        self.corner
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Where stone `k` of the row sits. A closed row has one more: the first stone again.
    pub fn place(&self, k: usize) -> f64 {
        self.at[k]
    }

    pub fn length(&self) -> f64 {
        self.at[self.at.len() - 1]
    }

    /// Slopes of the twice differentiable cubic through the values.
    fn solve(&self) -> Vec<Value> {
        let n = self.values.len();
        if n < 2 {
            return vec![[0.0; 9]; n];
        }
        let spans: Vec<f64> = self.at.windows(2).map(|w| w[1] - w[0]).collect();
        let chord = |k: usize, c: usize| (self.values[(k + 1) % n][c] - self.values[k][c]) / spans[k];
        let mut m = vec![[0.0; 9]; n];
        for (k, slope) in m.iter_mut().enumerate() {
            for (c, s) in slope.iter_mut().enumerate() {
                *s = chord(k.min(spans.len() - 1), c);
            }
        }
        if !self.closed && n > 2 {
            for c in 0..9 {
                let (a, b) = (chord(0, c), chord(1, c));
                m[0][c] = a + (a - b) * spans[0] / (spans[0] + spans[1]);
                let (a, b) = (chord(n - 2, c), chord(n - 3, c));
                m[n - 1][c] = a + (a - b) * spans[n - 2] / (spans[n - 2] + spans[n - 3]);
            }
        }
        // The system is diagonally dominant: each sweep at least halves what is left.
        let inner = if self.closed { 0..n } else { 1..n - 1 };
        for _ in 0..60 {
            for k in inner.clone() {
                let before = (k + n - 1) % n;
                let (h0, h1) = (spans[before.min(spans.len() - 1)], spans[k]);
                for c in 0..9 {
                    m[k][c] = (3.0 * (h1 * chord(before, c) + h0 * chord(k, c))
                        - h1 * m[before][c]
                        - h0 * m[(k + 1) % n][c])
                        / (2.0 * (h0 + h1));
                }
            }
        }
        m
    }

    fn framed(origin: Point3, tangent: Point3, up: Point3, sizes: [f64; 3]) -> Result<Station> {
        let tangent = unit(tangent)?;
        let mut up = sub(up, mul(tangent, dot(up, tangent)));
        if norm(up) < 1.0e-6 {
            // The stones look along the row: any square direction will do.
            let spare = if tangent[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
            up = sub(spare, mul(tangent, dot(spare, tangent)));
        }
        let up = unit(up)?;
        Ok(Station {
            origin,
            tangent,
            across: cross(up, tangent),
            up,
            half_mm: sizes[0],
            pavilion_mm: sizes[1],
            crown_mm: sizes[2],
        })
    }

    /// The frame at stone `k`.
    pub fn node(&self, k: usize) -> Result<Station> {
        let n = self.values.len();
        let (v, m) = (&self.values[k % n], &self.slopes[k % n]);
        let mut tangent = [m[0], m[1], m[2]];
        if n == 2 {
            // Two stones on a bend: the rail leaves each of them square to its axis.
            let up = [v[3], v[4], v[5]];
            let flat = sub(tangent, mul(up, dot(up, tangent)));
            if norm(flat) > 0.5 * norm(tangent) {
                tangent = flat;
            }
        }
        Self::framed([v[0], v[1], v[2]], tangent, [v[3], v[4], v[5]], [v[6], v[7], v[8]])
    }

    /// The frame `s` mm from the first stone; before the first and past the last stone of an open
    /// row the rail goes on as `past` says.
    pub fn station(&self, s: f64, past: Past) -> Result<Station> {
        let total = self.length();
        if self.closed {
            let s = s.rem_euclid(total);
            return self.inner(s);
        }
        if s < 0.0 {
            return self.beyond(false, -s, past);
        }
        if s > total {
            return self.beyond(true, s - total, past);
        }
        self.inner(s)
    }

    fn inner(&self, s: f64) -> Result<Station> {
        let n = self.values.len();
        for k in 0..self.at.len() {
            if (s - self.at[k]).abs() < 1.0e-9 {
                return self.node(k);
            }
        }
        let k = self.at.partition_point(|a| *a <= s).clamp(1, self.at.len() - 1) - 1;
        let h = self.at[k + 1] - self.at[k];
        let t = (s - self.at[k]) / h;
        let (a, b) = (&self.values[k], &self.values[(k + 1) % n]);
        let (ma, mb) = (&self.slopes[k], &self.slopes[(k + 1) % n]);
        let (t2, t3) = (t * t, t * t * t);
        let mut value = [0.0; 9];
        let mut slope = [0.0; 3];
        for c in 0..9 {
            // The rail itself straightens as the corners get sharper.
            let keep = if c < 3 { 1.0 - self.corner } else { 1.0 };
            let (pa, pb) = (ma[c] * keep * h, mb[c] * keep * h);
            value[c] = a[c] * (2.0 * t3 - 3.0 * t2 + 1.0)
                + pa * (t3 - 2.0 * t2 + t)
                + b[c] * (3.0 * t2 - 2.0 * t3)
                + pb * (t3 - t2);
            if c < 3 {
                slope[c] = (b[c] - a[c]) * 6.0 * (t - t2)
                    + pa * (3.0 * t2 - 4.0 * t + 1.0)
                    + pb * (3.0 * t2 - 2.0 * t);
            }
        }
        Self::framed(
            [value[0], value[1], value[2]],
            slope,
            [value[3], value[4], value[5]],
            [value[6], value[7], value[8]],
        )
    }

    /// The bend of the row at one end, as a turn per mm about an axis.
    fn bend(&self, last: bool) -> Result<Point3> {
        let n = self.values.len();
        if n < 2 {
            return Ok([0.0; 3]);
        }
        let (a, b, h) = if last {
            (self.node(n - 2)?, self.node(n - 1)?, self.at[n - 1] - self.at[n - 2])
        } else {
            (self.node(0)?, self.node(1)?, self.at[1])
        };
        let axis = cross(a.tangent, b.tangent);
        let size = norm(axis);
        if size < 1.0e-9 {
            return Ok([0.0; 3]);
        }
        Ok(mul(axis, angle(a.tangent, b.tangent) / (size * h)))
    }

    fn beyond(&self, last: bool, distance: f64, past: Past) -> Result<Station> {
        let end = self.node(if last { self.values.len() - 1 } else { 0 })?;
        let way = if last { 1.0 } else { -1.0 };
        let bend = self.bend(last)?;
        let rate = norm(bend);
        if past == Past::Line || rate < 1.0e-9 {
            return Ok(Station { origin: end.point(way * distance, 0.0, 0.0), ..end });
        }
        let axis = mul(bend, way / rate);
        let turn = |d: f64| match past {
            Past::Smooth(length) if length > 0.0 => {
                let d = d.min(length);
                rate * (d - d * d / (2.0 * length))
            }
            _ => rate * d,
        };
        let steps = 32;
        let mut origin = end.origin;
        for i in 0..steps {
            let d = distance * (i as f64 + 0.5) / steps as f64;
            let ahead = turned(end.tangent, axis, turn(d));
            origin = add(origin, mul(ahead, way * distance / steps as f64));
        }
        let angle = turn(distance);
        Self::framed(
            origin,
            turned(end.tangent, axis, angle),
            turned(end.up, axis, angle),
            [end.half_mm, end.pavilion_mm, end.crown_mm],
        )
    }

    /// The turn of the row at stone `k`, radians: the angle between the straight lines to its
    /// neighbours. Zero at the ends of an open row.
    pub fn turn_at(&self, k: usize) -> f64 {
        let n = self.values.len();
        if n < 3 || (!self.closed && (k == 0 || k + 1 >= n)) {
            return 0.0;
        }
        let p = |i: usize| [self.values[i % n][0], self.values[i % n][1], self.values[i % n][2]];
        angle(sub(p(k), p(k + n - 1)), sub(p(k + 1), p(k)))
    }

    /// Whether the row is straight and its stones are alike, so that its two ends describe it.
    pub fn is_plain(&self) -> bool {
        let n = self.values.len();
        !self.closed
            && (1..n).all(|k| {
                let (a, b) = (&self.values[0], &self.values[k]);
                (3..9).all(|c| (a[c] - b[c]).abs() < 1.0e-6) && self.turn_at(k) < 1.0e-5
            })
    }

    /// The places, stones included, where sections describe the rail well.
    pub fn places(&self) -> Result<Vec<f64>> {
        if self.is_plain() {
            let mut ends = vec![0.0];
            if self.length() > 0.0 {
                ends.push(self.length());
            }
            return Ok(ends);
        }
        let gaps = self.at.len() - 1;
        let sharp = self.corner > 0.999;
        let mut pieces = 1;
        for k in 0..gaps {
            let (a, b) = (self.node(k)?, self.node(k + 1)?);
            let bend = angle(a.tangent, b.tangent).max(angle(a.up, b.up));
            pieces = pieces.max((bend.to_degrees() / 7.5).ceil() as usize);
        }
        let pieces = if sharp { 1 } else { pieces.clamp(1, 24) };
        let mut places = vec![0.0];
        for k in 0..gaps {
            for i in 1..=pieces {
                places.push(self.at[k] + (self.at[k + 1] - self.at[k]) * i as f64 / pieces as f64);
            }
        }
        if self.closed {
            places.pop();
        }
        Ok(places)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn ring_row(count: usize, radius: f64, whole: bool) -> Vec<RowStone> {
        (0..count)
            .map(|i| {
                let step = if whole { std::f64::consts::TAU / count as f64 } else { 0.2 };
                let (sin, cos) = (i as f64 * step).sin_cos();
                // The stone looks away from the finger, whose axis is world Y.
                let placement = Transform([
                    [cos, 0.0, sin, radius * sin],
                    [0.0, 1.0, 0.0, 0.0],
                    [-sin, 0.0, cos, radius * cos],
                    [0.0, 0.0, 0.0, 1.0],
                ]);
                (format!("G{i}"), GemSpec::round(1.8, 1.1).unwrap(), placement)
            })
            .collect()
    }

    #[test]
    fn an_eternity_row_closes_by_itself_and_follows_the_finger() {
        let stones = ring_row(30, 9.5, true);
        let rail = RowRail::new(&stones, false, 0.0).unwrap();
        assert!(rail.closed);
        for i in 0..200 {
            let station = rail.station(rail.length() * i as f64 / 200.0, Past::Line).unwrap();
            let r = station.origin[0].hypot(station.origin[2]);
            assert!((r - 9.5).abs() < 2.0e-3, "{r}");
            let out = [station.origin[0] / r, 0.0, station.origin[2] / r];
            assert!(dot(out, station.up) > 0.9999);
            assert!((station.half_mm - 0.9).abs() < 1.0e-9);
        }
    }

    #[test]
    fn a_picked_order_does_not_matter_and_arcs_go_on_round_the_finger() {
        let mut stones = ring_row(7, 9.5, false);
        stones.swap(1, 5);
        stones.swap(0, 3);
        let rail = RowRail::new(&stones, false, 0.0).unwrap();
        assert!(!rail.closed);
        for pair in rail.order.windows(2) {
            let gap = norm(sub(
                stones[pair[0]].2.point([0.0; 3]).unwrap(),
                stones[pair[1]].2.point([0.0; 3]).unwrap(),
            ));
            assert!(gap < 2.0, "{gap}");
        }
        let past = rail.station(rail.length() + 2.0, Past::Arc).unwrap();
        assert!((past.origin[0].hypot(past.origin[2]) - 9.5).abs() < 0.03);
        let line = rail.station(rail.length() + 2.0, Past::Line).unwrap();
        assert!(line.origin[0].hypot(line.origin[2]) > 9.65);
    }
}
