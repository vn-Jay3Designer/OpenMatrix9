// SPDX-License-Identifier: LGPL-2.1-or-later
//! Micro prong cutter: the U shaped cuts across a row of stones that leave small prongs standing
//! between them (`BuilderMicroProngCutter`, Matrix 8 book 2, pp. 282 and 283).
//!
//! `Standard` puts one cutter under every stone and narrows its ends where the row bends, so
//! that neighbours never meet; `Basic` leaves the ends straight. The width of the cutter follows
//! from the prongs: `WidthAdjustment` is the width of metal left between two cutters, so a small
//! value makes a wide cutter. `Middle` cuts between the stones instead.

use crate::{
    Error, Result,
    cutters::{
        MIN_CUTTER_MM,
        row::{Past, RowRail, RowStone},
        sweep, volume_mm3,
    },
    gem::GemSpec,
    geometry::{Mesh, Point3},
};

/// Micro Prong Cutter modes (manual p. 282).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicroProngMode {
    /// Centred on each stone, the ends fitted to the neighbours.
    #[default]
    Standard,
    /// Between the stones.
    Middle,
    /// Centred on each stone, with straight ends.
    Basic,
}

impl MicroProngMode {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Middle, Self::Basic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Middle => "Middle",
            Self::Basic => "Basic",
        }
    }

    pub fn from_tag(tag: &str) -> Result<Self> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "standard" | "std" => Ok(Self::Standard),
            "middle" | "mid" | "gap" => Ok(Self::Middle),
            "basic" => Ok(Self::Basic),
            _ => Err(Error::Invalid("microprong mode")),
        }
    }
}

/// The typed parameters of the micro prong cutter, all in mm.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MicroProngParams {
    pub mode: MicroProngMode,
    /// Lowers the cutter below the stone centre.
    pub drop_mm: f64,
    /// Width of the cutter at its middle; 0 keeps it as wide as its ends.
    pub middle_width_mm: f64,
    /// Width of the prong left between two cutters.
    pub width_adjustment_mm: f64,
    /// Depth of the U below the stone centre.
    pub height_mm: f64,
    /// How far the ends of the cutter bend down.
    pub bend_mm: f64,
    /// How far the cutter goes past the stone on each side.
    pub length_mm: f64,
    /// Extra width of the first and the last cutter, on the outer side.
    pub start_mm: f64,
    pub end_mm: f64,
    /// Both ends of the row take the Start value.
    pub mirror: bool,
    /// Start and End change places.
    pub flip: bool,
}

impl Default for MicroProngParams {
    fn default() -> Self {
        Self {
            mode: MicroProngMode::Standard,
            drop_mm: 0.0,
            middle_width_mm: 0.0,
            width_adjustment_mm: 0.35,
            height_mm: 0.6,
            bend_mm: 0.0,
            length_mm: 0.5,
            start_mm: 0.0,
            end_mm: 0.0,
            mirror: true,
            flip: false,
        }
    }
}

impl MicroProngParams {
    /// Defaults measured from the row: a prong a fifth of the stone wide, a U as deep as six
    /// tenths of the pavilion.
    pub fn for_row(stones: &[GemSpec]) -> Result<Self> {
        let widest = stones.iter().map(|spec| spec.width_mm).fold(0.0, f64::max);
        let deepest = stones.iter().map(|spec| spec.pavilion_depth_mm).fold(0.0, f64::max);
        if widest <= 0.0 || deepest <= 0.0 {
            return Err(Error::Invalid("microprong gems"));
        }
        let neat = |value: f64| (value * 100.0).round() / 100.0;
        Ok(Self {
            width_adjustment_mm: neat((widest * 0.2).clamp(0.2, 0.8)),
            height_mm: neat((deepest * 0.6).max(0.1)),
            ..Self::default()
        })
    }

    pub fn validate(&self) -> Result<()> {
        let within = |value: f64, low: f64, high: f64, what: &'static str| {
            if value.is_finite() && (low..=high).contains(&value) { Ok(()) } else { Err(Error::Invalid(what)) }
        };
        within(self.drop_mm, -20.0, 20.0, "microprong drop")?;
        within(self.middle_width_mm, 0.0, 20.0, "microprong middle width")?;
        within(self.width_adjustment_mm, 0.0, 20.0, "microprong width adjustment")?;
        within(self.height_mm, MIN_CUTTER_MM, 50.0, "microprong height")?;
        within(self.bend_mm, -20.0, 20.0, "microprong bend")?;
        within(self.length_mm, 0.0, 50.0, "microprong length")?;
        within(self.start_mm, -20.0, 20.0, "microprong start width")?;
        within(self.end_mm, -20.0, 20.0, "microprong end width")
    }
}

/// The built micro prong set in world space.
#[derive(Debug, Clone, PartialEq)]
pub struct MicroProngCutter {
    /// The stones in row order (stable provenance).
    pub gem_ids: Vec<String>,
    pub cutters: Vec<Mesh>,
    pub total_volume_mm3: f64,
    pub summary: String,
}

/// Build the cutters along a row of stones.
pub fn build_row(stones: &[RowStone], params: &MicroProngParams) -> Result<MicroProngCutter> {
    params.validate()?;
    let rail = RowRail::new(stones, false, 0.0)?;
    let count = rail.len();
    // Half the way to the neighbour before and after stone `k`.
    let half_gap = |k: usize, after: bool| -> f64 {
        if count < 2 {
            return rail.ends_mm[0] + params.width_adjustment_mm * 0.5;
        }
        let gaps = if rail.closed { count } else { count - 1 };
        let gap = if after { k.min(gaps - 1) } else { (k + gaps - 1) % gaps };
        // The outer side of an end stone is as wide as its inner side.
        let gap = if !rail.closed && k == 0 { 0 } else { gap };
        (rail.place(gap + 1) - rail.place(gap)) * 0.5
    };
    let (start, end) = if params.mirror {
        (params.start_mm, params.start_mm)
    } else if params.flip {
        (params.end_mm, params.start_mm)
    } else {
        (params.start_mm, params.end_mm)
    };
    // Centre of each cutter on the row, and its reach before and behind it.
    let mut places: Vec<(f64, f64, f64)> = Vec::new();
    if params.mode == MicroProngMode::Middle {
        if count < 2 {
            return Err(Error::Missing("a second stone: Middle cuts between the stones"));
        }
        let gaps = if rail.closed { count } else { count - 1 };
        for k in 0..gaps {
            let half = (rail.place(k + 1) - rail.place(k)) * 0.5;
            places.push((rail.place(k) + half, half * 0.35, half * 0.35));
        }
    } else {
        for k in 0..count {
            let edge = params.width_adjustment_mm * 0.5;
            let mut before = half_gap(k, false) - edge;
            let mut after = half_gap(k, true) - edge;
            if !rail.closed {
                before += if k == 0 { start } else { 0.0 };
                after += if k + 1 == count { end } else { 0.0 };
            }
            places.push((rail.place(k), before, after));
        }
    }
    if places.iter().any(|(_, a, b)| a + b < MIN_CUTTER_MM * 2.0) {
        return Err(Error::Invalid("microprong width adjustment: the prongs fill the space between the stones"));
    }

    let fan = params.mode == MicroProngMode::Standard;
    let plain = params.middle_width_mm == 0.0 && params.bend_mm == 0.0;
    let mut cutters = Vec::with_capacity(places.len());
    let mut total = 0.0;
    for (place, before, after) in places {
        let middle = rail.station(place, Past::Arc)?;
        let reach = middle.half_mm + params.length_mm;
        let top = middle.crown_mm + middle.half_mm * 0.2 - params.drop_mm;
        let bottom = -params.height_mm - params.drop_mm;
        let half = (before + after) * 0.5;
        let shift = (after - before) * 0.5;
        let rows: i32 = if plain { 1 } else { 8 };
        let mut sections = Vec::new();
        for row in -rows..=rows {
            if plain && row == 0 {
                continue;
            }
            let t = f64::from(row) / f64::from(rows);
            let blend = t * t;
            let (wide, off) = if params.middle_width_mm > 0.0 {
                let inner = params.middle_width_mm * 0.5;
                (inner + (half - inner) * blend, shift * blend)
            } else {
                (half, shift)
            };
            let sag = -params.bend_mm * blend;
            // The U: a flat mouth, straight walls and a round floor.
            // (every section keeps its walls, so the sections of one cutter match).
            let round = wide.min((top - bottom) * 0.98);
            let mut outline = vec![(off + wide, top), (off - wide, top)];
            for i in 0..=16 {
                let (sin, cos) = (std::f64::consts::PI * f64::from(i) / 16.0).sin_cos();
                outline.push((off - wide * cos, bottom + round * (1.0 - sin)));
            }
            let mut section: Vec<Point3> = Vec::with_capacity(outline.len());
            for (along, up) in outline {
                let base = if fan {
                    rail.station(place + along, Past::Arc)?.point(0.0, t * reach, up + sag)
                } else {
                    middle.point(along, t * reach, up + sag)
                };
                section.push(base);
            }
            sections.push(section);
        }
        let mesh = sweep(&sections)?;
        total += volume_mm3(&mesh)?;
        cutters.push(mesh);
    }
    let summary = format!(
        "Micro Prong {} · {} cutter{} on {count} stone{} · {total:.3} mm³",
        params.mode.label(),
        cutters.len(),
        if cutters.len() == 1 { "" } else { "s" },
        if count == 1 { "" } else { "s" },
    );
    Ok(MicroProngCutter {
        gem_ids: rail.order.iter().map(|&i| stones[i].0.clone()).collect(),
        cutters,
        total_volume_mm3: total,
        summary,
    })
}
