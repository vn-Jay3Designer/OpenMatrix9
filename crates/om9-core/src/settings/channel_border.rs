// SPDX-License-Identifier: LGPL-2.1-or-later
//! Channel Border Curve (`OM9-L3-04-15-005`): the offset guide curve around a gem group.
//!
//! The result is a **curve**, never a solid: the sheet calls it a guide curve and the contract
//! says "guide curve là curve có topology hợp lệ, không giả vờ là solid". An open row gets one closed
//! curve round all its stones, a closed row a loop on each side. The sides follow the smooth rail
//! through the stones, `side_offset_mm` off the girdle, raised by `v_offset_mm`; the ends stand
//! `end_offset_mm` past the end stones, with the Line/Arc/Smooth extension type.
//!
//! Corner handling follows the two documented controls: `corner_angle` (0 smooth … 1 sharp) and
//! `tweak_corners` (a slightly larger channel at the corner), plus `snap_to_corners` for a
//! square input where the sharp vertex must survive.
use crate::{
    Error, Result,
    budget::Limits,
    cutters::row::{Past, RowRail},
    geometry::{Curve, NurbsCurve, Point3},
    settings::{add, cross, mul, norm, sub},
    settings::gems::GemRow,
};

/// How a border extends past the end of an open gem row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelExtension {
    Line,
    Arc,
    Smooth,
}

impl ChannelExtension {
    pub fn name(self) -> &'static str {
        match self {
            Self::Line => "Line",
            Self::Arc => "Arc",
            Self::Smooth => "Smooth",
        }
    }

    pub fn from_name(text: &str) -> Option<Self> {
        let wanted = text.trim().to_ascii_lowercase();
        [Self::Line, Self::Arc, Self::Smooth]
            .into_iter()
            .find(|mode| mode.name().to_ascii_lowercase() == wanted)
    }
}

/// Typed parameters of one channel border.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelBorderParams {
    /// Distance from the girdle to the border, positive moves away from the stones.
    pub side_offset_mm: f64,
    /// How far the border runs past the end of an open row.
    pub end_offset_mm: f64,
    /// Vertical offset from the girdle plane, positive is up.
    pub v_offset_mm: f64,
    /// 0 = smooth corner, 1 = sharp corner.
    pub corner_angle: f64,
    pub extension: ChannelExtension,
    pub tweak_corners: bool,
    /// Keep a square input's sharp vertices instead of rounding them.
    pub snap_to_corners: bool,
    /// The sheet's Show Prongs option: the caller previews prongs through the prong owner.
    pub show_prongs: bool,
}

impl Default for ChannelBorderParams {
    fn default() -> Self {
        Self {
            side_offset_mm: 0.0,
            end_offset_mm: 0.0,
            v_offset_mm: 0.0,
            corner_angle: 0.0,
            extension: ChannelExtension::Line,
            tweak_corners: false,
            snap_to_corners: false,
            show_prongs: false,
        }
    }
}

impl ChannelBorderParams {
    pub fn validate(&self) -> Result<()> {
        if !self.side_offset_mm.is_finite() || !(-10.0..=10.0).contains(&self.side_offset_mm) {
            return Err(Error::Invalid("channel border side offset"));
        }
        if !self.end_offset_mm.is_finite() || !(0.0..=50.0).contains(&self.end_offset_mm) {
            return Err(Error::Invalid("channel border end offset"));
        }
        if !self.v_offset_mm.is_finite() || !(-10.0..=10.0).contains(&self.v_offset_mm) {
            return Err(Error::Invalid("channel border v offset"));
        }
        if !self.corner_angle.is_finite() || !(0.0..=1.0).contains(&self.corner_angle) {
            return Err(Error::Invalid("channel border corner angle"));
        }
        Ok(())
    }
}

/// A built channel border.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelBorder {
    /// One closed curve round an open row; the left and the right loop of a closed one.
    pub curves: Vec<Curve>,
    /// The two sides from the first stone to the last, close enough together to follow a bend.
    pub left_points: Vec<Point3>,
    pub right_points: Vec<Point3>,
    pub closed: bool,
}

impl ChannelBorder {
    pub fn summary(&self) -> String {
        format!(
            "{} row, {} closed curve{}",
            if self.closed { "closed" } else { "open" },
            self.curves.len(),
            if self.curves.len() == 1 { "" } else { "s" },
        )
    }
}

/// One side of the border as a function of the place on the rail.
struct Side<'a> {
    rail: &'a RowRail,
    params: &'a ChannelBorderParams,
    sign: f64,
    past: Past,
}

impl Side<'_> {
    fn point(&self, s: f64) -> Result<Point3> {
        let station = self.rail.station(s, self.past)?;
        let mut half = station.half_mm + self.params.side_offset_mm;
        if half <= 1.0e-6 {
            return Err(Error::Invalid("channel border side offset"));
        }
        if self.rail.corner() > 0.999 {
            // Straight stretches meet at the stones: the corner of the offset lines.
            for k in 0..self.rail.len() {
                if (s - self.rail.place(k)).abs() < 1.0e-9 {
                    half /= (self.rail.turn_at(k) * 0.5).cos().max(0.25);
                }
            }
        }
        if self.params.tweak_corners {
            // Up to a twentieth wider at a right angle, fading out half way to the next stone.
            for k in 0..self.rail.len() {
                let turn = self.rail.turn_at(k).to_degrees();
                if turn > 15.0 {
                    let mut away = (s - self.rail.place(k)).abs();
                    if self.rail.closed {
                        away = away.min((self.rail.length() - away).abs());
                    }
                    let near = (1.0 - away / half).max(0.0);
                    half *= 1.0 + 0.1 * (turn / 90.0).min(1.0) * near * near;
                }
            }
        }
        Ok(station.point(0.0, self.sign * half, self.params.v_offset_mm))
    }

    /// The slope at `s`, taken inside the span that lies `way` of it.
    fn slope(&self, s: f64, way: f64) -> Result<Point3> {
        let h = 1.0e-4;
        let (p, a, b) = (self.point(s)?, self.point(s + way * h)?, self.point(s + 2.0 * way * h)?);
        Ok(std::array::from_fn(|i| way * (4.0 * a[i] - 3.0 * p[i] - b[i]) / (2.0 * h)))
    }

    /// Smooth curves through the places, a new one wherever the side has a corner.
    fn curves(&self, places: &[f64], limits: &Limits) -> Result<Vec<Curve>> {
        let mut out: Vec<Curve> = Vec::new();
        if self.rail.corner() > 0.999 {
            for pair in places.windows(2) {
                out.push(Curve::Line { start: self.point(pair[0])?, end: self.point(pair[1])?, domain: [0.0, 1.0] });
            }
            return Ok(out);
        }
        let mut poles: Vec<Point3> = Vec::new();
        let mut breaks: Vec<f64> = Vec::new();
        let mut before: Option<Point3> = None;
        let finish = |poles: &mut Vec<Point3>, breaks: &mut Vec<f64>| -> Result<Option<Curve>> {
            if breaks.len() < 2 {
                return Ok(None);
            }
            let (poles, breaks) = (std::mem::take(poles), std::mem::take(breaks));
            let straight = |p: &Point3| {
                let (a, b) = (poles[0], poles[poles.len() - 1]);
                norm(cross(sub(*p, a), sub(b, a))) <= 1.0e-7 * norm(sub(b, a))
            };
            if norm(sub(poles[poles.len() - 1], poles[0])) > 1.0e-6 && poles.iter().all(straight) {
                return Ok(Some(Curve::Line { start: poles[0], end: poles[poles.len() - 1], domain: [0.0, 1.0] }));
            }
            let mut knots = vec![breaks[0]; 4];
            for s in &breaks[1..breaks.len() - 1] {
                knots.extend([*s; 2]);
            }
            knots.extend([breaks[breaks.len() - 1]; 4]);
            let curve = Curve::Nurbs(NurbsCurve {
                degree: 3,
                weights: vec![1.0; poles.len()],
                poles,
                knots,
                domain: [breaks[0], breaks[breaks.len() - 1]],
                periodic: false,
                reversed: false,
                seam: None,
            });
            curve.validate(limits)?;
            Ok(Some(curve))
        };
        for pair in places.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (start, end) = (self.point(a)?, self.point(b)?);
            let (from, to) = (self.slope(a, 1.0)?, self.slope(b, -1.0)?);
            let bent = before.is_some_and(|before| norm(sub(before, from)) > 0.02 * norm(from));
            if bent {
                out.extend(finish(&mut poles, &mut breaks)?);
            }
            if breaks.is_empty() {
                poles.push(start);
                breaks.push(a);
            } else {
                // The shared point follows from its neighbours on both sides.
                poles.pop();
            }
            let third = (b - a) / 3.0;
            poles.extend([add(start, mul(from, third)), sub(end, mul(to, third)), end]);
            breaks.push(b);
            before = Some(to);
        }
        out.extend(finish(&mut poles, &mut breaks)?);
        Ok(out)
    }
}

fn joined(mut segments: Vec<Curve>, limits: &Limits) -> Result<Curve> {
    if segments.len() == 1
        && let Some(only) = segments.pop()
    {
        return Ok(only);
    }
    let curve = Curve::Polycurve { segments, reversed: false };
    curve.validate(limits)?;
    Ok(curve)
}

fn turned(curve: Curve) -> Curve {
    match curve {
        Curve::Line { start, end, domain } => Curve::Line { start: end, end: start, domain },
        Curve::Nurbs(mut n) => {
            n.poles.reverse();
            n.weights.reverse();
            let sum = n.domain[0] + n.domain[1];
            n.knots = n.knots.iter().rev().map(|k| sum - k).collect();
            Curve::Nurbs(n)
        }
        other => other,
    }
}

/// Build the border of a gem row.
pub fn build_border(
    row: &GemRow,
    params: &ChannelBorderParams,
    limits: &Limits,
) -> Result<ChannelBorder> {
    params.validate()?;
    row.validate()?;
    if row.is_empty() {
        return Err(Error::Missing("channel border gem row"));
    }
    let corner = if params.snap_to_corners { 1.0 } else { params.corner_angle };
    let rail = RowRail::along(row, corner)?;
    let reach = rail.ends_mm.map(|end| end + params.end_offset_mm);
    let past = match params.extension {
        ChannelExtension::Line => Past::Line,
        ChannelExtension::Arc => Past::Arc,
        ChannelExtension::Smooth => Past::Smooth(reach[0].max(reach[1])),
    };
    let mut places = rail.places()?;
    if rail.closed {
        places.push(rail.length());
    } else {
        // An extension on an arc needs places of its own.
        let steps = if past == Past::Line || rail.is_plain() { 1 } else { 6 };
        for i in 1..=steps {
            let share = i as f64 / steps as f64;
            places.insert(0, -reach[0] * share);
            places.push(rail.length() + reach[1] * share);
        }
    }
    let sides = [1.0, -1.0].map(|sign| Side { rail: &rail, params, sign, past });
    let points = |side: &Side| -> Result<Vec<Point3>> {
        let count = places.len() - usize::from(rail.closed);
        places[..count].iter().map(|s| side.point(*s)).collect()
    };
    let (left_points, right_points) = (points(&sides[0])?, points(&sides[1])?);
    let left = sides[0].curves(&places, limits)?;
    let right = sides[1].curves(&places, limits)?;
    let curves = if rail.closed {
        vec![joined(left, limits)?, joined(right, limits)?]
    } else {
        let line = |start: Point3, end: Point3| Curve::Line { start, end, domain: [0.0, 1.0] };
        let (l, r) = (&left_points, &right_points);
        let mut segments = left;
        segments.push(line(l[l.len() - 1], r[r.len() - 1]));
        segments.extend(right.into_iter().rev().map(turned));
        segments.push(line(r[0], l[0]));
        vec![joined(segments, limits)?]
    };
    Ok(ChannelBorder { curves, left_points, right_points, closed: rail.closed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve_ops::{arc_length, is_closed, point_at};
    use crate::settings::gems::{GemStone, RowShape, straight_row};

    fn open_row() -> GemRow {
        straight_row(&[2.0, 2.0, 2.0], 0.0, [0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap()
    }

    fn arc_row(shape: RowShape) -> GemRow {
        let stones = (0..8)
            .map(|index| {
                let angle = std::f64::consts::TAU * index as f64 / if shape == RowShape::Closed { 8.0 } else { 24.0 };
                GemStone::round(
                    format!("g{index}"),
                    [10.0 * angle.cos(), 10.0 * angle.sin(), 0.0],
                    2.0,
                    [0.0, 0.0, 1.0],
                )
                .unwrap()
            })
            .collect();
        GemRow::new(stones, shape).unwrap()
    }

    fn border(row: &GemRow, params: ChannelBorderParams) -> ChannelBorder {
        build_border(row, &params, &Limits::default()).unwrap()
    }

    #[test]
    fn an_open_row_gets_one_closed_curve_round_its_stones() {
        let limits = Limits::default();
        // Three stones of 2 mm side by side: 6 by 2 mm.
        let plain = border(&open_row(), ChannelBorderParams::default());
        assert_eq!(plain.curves.len(), 1);
        assert!(is_closed(&plain.curves[0], 1.0e-9, &limits).unwrap());
        assert!((arc_length(&plain.curves[0], &limits).unwrap() - 16.0).abs() < 1.0e-6);
        let wide = border(&open_row(), ChannelBorderParams { side_offset_mm: 0.5, end_offset_mm: 1.0, v_offset_mm: 0.25, ..Default::default() });
        assert!((arc_length(&wide.curves[0], &limits).unwrap() - 22.0).abs() < 1.0e-6);
        assert!(wide.left_points.iter().all(|p| (p[1] - 1.5).abs() < 1.0e-9 && (p[2] - 0.25).abs() < 1.0e-9));
    }

    #[test]
    fn the_sides_of_a_bent_row_are_smooth() {
        let limits = Limits::default();
        let ring = border(&arc_row(RowShape::Closed), ChannelBorderParams::default());
        assert_eq!(ring.curves.len(), 2);
        for (curve, radius) in ring.curves.iter().zip([9.0, 11.0]) {
            assert!(matches!(curve, Curve::Nurbs(_)));
            for i in 0..200 {
                let p = point_at(curve, i as f64 / 200.0, &limits).unwrap();
                assert!((p[0].hypot(p[1]) - radius).abs() < 0.03, "{p:?}");
            }
        }
        // Past the last stone an arc keeps to the bend and a line leaves it.
        let far = |extension| {
            let b = border(&arc_row(RowShape::Open), ChannelBorderParams { end_offset_mm: 2.0, extension, ..Default::default() });
            let p = b.right_points[b.right_points.len() - 1];
            p[0].hypot(p[1])
        };
        assert!((far(ChannelExtension::Arc) - 11.0).abs() < 0.03);
        assert!(far(ChannelExtension::Line) > 11.3);
        let between = far(ChannelExtension::Smooth);
        assert!(between > 11.05 && between < far(ChannelExtension::Line));
    }

    #[test]
    fn corner_angle_one_runs_straight_from_stone_to_stone() {
        let sharp = border(&arc_row(RowShape::Closed), ChannelBorderParams { corner_angle: 1.0, ..Default::default() });
        let Curve::Polycurve { segments, .. } = &sharp.curves[0] else { panic!() };
        assert_eq!(segments.len(), 8);
        let snapped = border(&arc_row(RowShape::Closed), ChannelBorderParams { snap_to_corners: true, ..Default::default() });
        assert_eq!(snapped, sharp);
    }

    #[test]
    fn an_invalid_corner_angle_is_refused() {
        assert_eq!(
            ChannelBorderParams {
                corner_angle: 1.5,
                ..ChannelBorderParams::default()
            }
            .validate()
            .err(),
            Some(Error::Invalid("channel border corner angle"))
        );
    }

    #[test]
    fn an_extension_name_round_trips() {
        assert_eq!(ChannelExtension::from_name("arc"), Some(ChannelExtension::Arc));
        assert_eq!(ChannelExtension::from_name("nope"), None);
    }
}
