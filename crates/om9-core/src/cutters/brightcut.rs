// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bright cutters (Matrix 8 book 2, pp. 283 to 286): the trough with sloping walls along a row of
//! stones (`BuilderBrightCutChannel`) and the same cut round a single stone
//! (`BuilderBrightCutter`).
//!
//! The floor of both is flush with the girdle of the stone until `Depth` says otherwise.

use crate::{
    Error, Result,
    cutters::{
        MIN_CUTTER_MM, place,
        row::{Past, RowRail, RowStone, Station},
        solid, sweep, sweep_closed, volume_mm3,
    },
    gem::GemSpec,
    geometry::{Mesh, Point3, Transform},
};

/// Which bright cutter is being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BrightMode {
    /// One cutter for each stone.
    Single,
    /// One trough along the row.
    Channel,
}

impl BrightMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Single => "Single",
            Self::Channel => "Channel",
        }
    }
}

/// The typed parameters of both bright cutters.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BrightParams {
    /// How far the cutter rises above the stone, mm.
    pub height_mm: f64,
    /// How far the cutter goes below the girdle, mm; negative stops above it.
    pub depth_mm: f64,
    /// Channel: width outside the girdle on each side, mm.
    pub outside_mm: f64,
    /// Channel: distance between the cutters of the two sides, mm; 0 makes one trough.
    pub spacing_mm: f64,
    /// Channel: how far below the girdle the walls would meet, mm. The further, the steeper the
    /// walls; 0 makes them upright.
    pub taper_mm: f64,
    /// Channel: extra width on each side at the start and the end of the row, mm.
    pub start_mm: f64,
    pub end_mm: f64,
    /// Channel: the end takes the Start value.
    pub mirror: bool,
    /// Channel: Start and End change places.
    pub flip: bool,
    /// Single: turn about the stone axis, degrees (`Angle`).
    pub rotation_deg: f64,
    /// Single: angle of the walls from the girdle plane, degrees; 90 is upright (`Cut Angle`).
    pub cut_angle_deg: f64,
    /// Single: from the middle of the stone to the wall at the girdle, mm.
    pub length_mm: f64,
    /// Single: scale of the cutter in both directions of the girdle plane, percent.
    pub scale_2d_percent: f64,
}

impl Default for BrightParams {
    fn default() -> Self {
        Self {
            height_mm: 0.7,
            depth_mm: 0.0,
            outside_mm: 0.4,
            spacing_mm: 0.1,
            taper_mm: 3.5,
            start_mm: 0.0,
            end_mm: 0.0,
            mirror: true,
            flip: false,
            rotation_deg: 0.0,
            cut_angle_deg: 72.5,
            length_mm: 1.0,
            scale_2d_percent: 100.0,
        }
    }
}

impl BrightParams {
    /// Defaults measured from the stone.
    pub fn for_gem(spec: &GemSpec, mode: BrightMode) -> Result<Self> {
        if spec.width_mm.max(spec.length_mm) <= 0.0 {
            return Err(Error::Invalid("bright cutter gem"));
        }
        let neat = |value: f64| (value * 100.0).round() / 100.0;
        Ok(Self {
            length_mm: neat(spec.length_mm * 0.6),
            height_mm: if mode == BrightMode::Single { 1.5 } else { Self::default().height_mm },
            ..Self::default()
        })
    }

    pub fn validate(&self) -> Result<()> {
        let within = |value: f64, low: f64, high: f64, what: &'static str| {
            if value.is_finite() && (low..=high).contains(&value) { Ok(()) } else { Err(Error::Invalid(what)) }
        };
        within(self.height_mm, 0.0, 50.0, "bright cutter height")?;
        within(self.depth_mm, -20.0, 20.0, "bright cutter depth")?;
        within(self.outside_mm, -20.0, 20.0, "bright cutter outside")?;
        within(self.spacing_mm, 0.0, 50.0, "bright cutter spacing")?;
        within(self.taper_mm, 0.0, 1000.0, "bright cutter taper")?;
        within(self.start_mm, -20.0, 20.0, "bright cutter start")?;
        within(self.end_mm, -20.0, 20.0, "bright cutter end")?;
        within(self.rotation_deg, -360.0, 360.0, "bright cutter angle")?;
        within(self.cut_angle_deg, 10.0, 90.0, "bright cutter cut angle (10 to 90 degrees)")?;
        within(self.length_mm, MIN_CUTTER_MM, 50.0, "bright cutter length")?;
        within(self.scale_2d_percent, 1.0, 1000.0, "bright cutter 2D scale")
    }
}

/// The built bright cutter in world space.
#[derive(Debug, Clone, PartialEq)]
pub struct BrightCutter {
    pub mode: BrightMode,
    /// The stones in row order (stable provenance).
    pub gem_ids: Vec<String>,
    pub bodies: Vec<Mesh>,
    pub total_volume_mm3: f64,
    pub summary: String,
}

fn finish(mode: BrightMode, gem_ids: Vec<String>, bodies: Vec<Mesh>) -> Result<BrightCutter> {
    let mut total = 0.0;
    for body in &bodies {
        total += volume_mm3(body)?;
    }
    let summary = format!(
        "Bright cut {} · {} cutter{} on {} stone{} · {total:.3} mm³",
        mode.label().to_lowercase(),
        bodies.len(),
        if bodies.len() == 1 { "" } else { "s" },
        gem_ids.len(),
        if gem_ids.len() == 1 { "" } else { "s" },
    );
    Ok(BrightCutter { mode, gem_ids, bodies, total_volume_mm3: total, summary })
}

/// Build the bright cutter of one stone: a block with four sloping walls, square to the stone.
pub fn build_single(
    spec: &GemSpec,
    placement: &Transform,
    gem_id: &str,
    params: &BrightParams,
) -> Result<BrightCutter> {
    params.validate()?;
    placement.validate()?;
    let scale = params.scale_2d_percent / 100.0;
    let x = params.length_mm * scale;
    let y = x * (spec.width_mm / spec.length_mm);
    let low = -params.depth_mm;
    let high = spec.girdle_mm * 0.5 + spec.crown_height_mm + params.height_mm;
    if high - low < MIN_CUTTER_MM {
        return Err(Error::Invalid("bright cutter depth: nothing is left between the floor and the top"));
    }
    let slope = (90.0 - params.cut_angle_deg).to_radians().tan();
    let (sin, cos) = params.rotation_deg.to_radians().sin_cos();
    let mut vertices = Vec::with_capacity(8);
    for z in [low, high] {
        let (x, y) = (x + slope * z, y + slope * z);
        if x < MIN_CUTTER_MM || y < MIN_CUTTER_MM {
            return Err(Error::Invalid("bright cutter depth: the walls meet above the floor"));
        }
        for (a, b) in [(-x, -y), (x, -y), (x, y), (-x, y)] {
            vertices.push([a * cos - b * sin, a * sin + b * cos, z]);
        }
    }
    let faces = vec![
        vec![0, 3, 2, 1],
        vec![4, 5, 6, 7],
        vec![0, 1, 5, 4],
        vec![1, 2, 6, 5],
        vec![2, 3, 7, 6],
        vec![3, 0, 4, 7],
    ];
    let body = place(&solid(vertices, faces)?, placement)?;
    finish(BrightMode::Single, vec![gem_id.to_owned()], vec![body])
}

/// Build the bright cut channel along a row of stones.
pub fn build_channel(stones: &[RowStone], params: &BrightParams) -> Result<BrightCutter> {
    params.validate()?;
    let rail = RowRail::new(stones, false, 0.0)?;
    let (start, end) = if params.mirror {
        (params.start_mm, params.start_mm)
    } else if params.flip {
        (params.end_mm, params.start_mm)
    } else {
        (params.start_mm, params.end_mm)
    };
    let total = rail.length();
    let mut places = rail.places()?;
    if !rail.closed {
        // The trough ends as far outside the end stones as it lies outside their sides.
        let first = -(rail.ends_mm[0] + params.outside_mm.max(0.0));
        let last = total + rail.ends_mm[1] + params.outside_mm.max(0.0);
        if rail.is_plain() {
            places.clear();
        }
        places.insert(0, first);
        places.push(last);
    }
    let gap = params.spacing_mm * 0.5;
    let sides: &[f64] = if gap > 1.0e-6 { &[1.0, -1.0] } else { &[0.0] };
    let mut bodies = Vec::new();
    for side in sides {
        let mut sections: Vec<Vec<Point3>> = Vec::with_capacity(places.len());
        for s in &places {
            let station: Station = rail.station(*s, Past::Line)?;
            let t = if total > 0.0 { (s / total).clamp(0.0, 1.0) } else { 0.5 };
            let extra = if rail.closed { 0.0 } else { start + (end - start) * t };
            let outer = station.half_mm + params.outside_mm + extra;
            let low = -params.depth_mm;
            let high = station.crown_mm + params.height_mm;
            let spread = |z: f64| if params.taper_mm > 0.0 { 1.0 + z / params.taper_mm } else { 1.0 };
            if high - low < MIN_CUTTER_MM {
                return Err(Error::Invalid("bright cutter depth: nothing is left between the floor and the top"));
            }
            if spread(low) < 0.02 {
                return Err(Error::Invalid("bright cutter taper: the walls meet above the floor"));
            }
            if outer - gap < MIN_CUTTER_MM {
                return Err(Error::Invalid("bright cutter spacing: wider than the channel"));
            }
            let (a, b) = if *side == 0.0 { (-outer, outer) } else { (side * gap, side * outer) };
            sections.push(vec![
                station.point(0.0, b * spread(high), high),
                station.point(0.0, a * spread(high), high),
                station.point(0.0, a * spread(low), low),
                station.point(0.0, b * spread(low), low),
            ]);
        }
        bodies.push(if rail.closed { sweep_closed(&sections)? } else { sweep(&sections)? });
    }
    let ids = rail.order.iter().map(|&i| stones[i].0.clone()).collect();
    finish(BrightMode::Channel, ids, bodies)
}
