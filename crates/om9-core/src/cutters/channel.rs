// SPDX-License-Identifier: LGPL-2.1-or-later
//! Channel cutter: one trench swept through a row of stones (`BuilderChannelBuilder`).
//!
//! As in the manual (Matrix 8 book 2, pp. 280 to 282), Width and Height are percentages of the
//! stones, so a row of graduated stones gets a graduated channel. At the default width of 90 %
//! every stone keeps a ledge of 5 % on each side. The channel follows the row and stands square
//! to the stones, goes on past the end stones by the Extension, and may end in a cap.

use crate::{
    Error, Result,
    cutters::{
        MIN_CUTTER_MM,
        row::{Past, RowRail, RowStone, Station},
        sweep, sweep_closed, volume_mm3,
    },
    gem::GemSpec,
    geometry::{Mesh, Point3},
};

/// The end cap of the channel (`Cap A`/`Cap B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ChannelEnd {
    /// A square cap, tapered by the cap scale.
    #[default]
    Square,
    /// A half round cap.
    Round,
    /// A cap that runs to a point.
    Sharp,
    /// No cap: the channel ends where the extension ends.
    Flat,
}

impl ChannelEnd {
    pub const ALL: [Self; 4] = [Self::Round, Self::Square, Self::Sharp, Self::Flat];

    pub fn label(self) -> &'static str {
        match self {
            Self::Square => "Square",
            Self::Round => "Round",
            Self::Sharp => "Sharp",
            Self::Flat => "Flat",
        }
    }

    pub fn from_tag(tag: &str) -> Result<Self> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "square" => Ok(Self::Square),
            "flat" | "none" => Ok(Self::Flat),
            "round" => Ok(Self::Round),
            "sharp" | "triangle" | "point" => Ok(Self::Sharp),
            _ => Err(Error::Invalid("channel end profile")),
        }
    }
}

/// Extension path past the end stones (`ExtTypeA`/`ExtTypeB`, manual p. 281).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ChannelExtType {
    /// Straight on from the last stone.
    #[default]
    Line,
    /// Round the arc the last stones lie on.
    Arc,
    /// The curvature of the row, fading into a straight line.
    Smooth,
}

impl ChannelExtType {
    pub const ALL: [Self; 3] = [Self::Line, Self::Arc, Self::Smooth];

    pub fn label(self) -> &'static str {
        match self {
            Self::Line => "Line",
            Self::Arc => "Arc",
            Self::Smooth => "Smooth",
        }
    }

    pub fn from_tag(tag: &str) -> Result<Self> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "line" | "straight" => Ok(Self::Line),
            "arc" => Ok(Self::Arc),
            "smooth" => Ok(Self::Smooth),
            _ => Err(Error::Invalid("channel extension type")),
        }
    }
}

/// The typed parameters of the channel cutter.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ChannelParams {
    /// Channel width, percent of the stone width.
    pub width_percent: f64,
    /// Channel depth below the girdle, percent of the pavilion.
    pub height_percent: f64,
    /// Moves the whole cutter up (positive) or down, mm.
    pub z_offset_mm: f64,
    /// How far the channel goes past the edge of the end stones, without the cap, mm.
    pub extension_a_mm: f64,
    pub extension_b_mm: f64,
    /// Length of the cap past the extension, mm. A round or sharp cap of length 0 takes half the
    /// channel width.
    pub cap_length_a_mm: f64,
    pub cap_length_b_mm: f64,
    /// Size of the channel at the end of the cap, percent.
    pub cap_scale_a_percent: f64,
    pub cap_scale_b_percent: f64,
    pub cap_a: ChannelEnd,
    pub cap_b: ChannelEnd,
    pub ext_type_a: ChannelExtType,
    pub ext_type_b: ChannelExtType,
    /// End B takes the settings of end A.
    pub mirror: bool,
    /// Ends A and B change places.
    pub flip: bool,
    /// 0 rounds the corners of the row, 1 keeps them sharp.
    pub corner_angle: f64,
    /// Widen the channel at a sharp corner so that it does not pinch.
    pub tweak_corners: bool,
    /// An additional profile half way between two stones.
    pub middle_profile: bool,
    /// Join the ends of a row that is almost closed.
    pub closed: bool,
}

impl Default for ChannelParams {
    fn default() -> Self {
        Self {
            width_percent: 90.0,
            height_percent: 100.0,
            z_offset_mm: 0.0,
            extension_a_mm: 0.1,
            extension_b_mm: 0.1,
            cap_length_a_mm: 0.0,
            cap_length_b_mm: 0.0,
            cap_scale_a_percent: 100.0,
            cap_scale_b_percent: 100.0,
            cap_a: ChannelEnd::Square,
            cap_b: ChannelEnd::Square,
            ext_type_a: ChannelExtType::Line,
            ext_type_b: ChannelExtType::Line,
            mirror: true,
            flip: false,
            corner_angle: 0.0,
            tweak_corners: false,
            middle_profile: false,
            closed: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct End {
    extension: f64,
    cap_length: f64,
    cap_scale: f64,
    cap: ChannelEnd,
    kind: ChannelExtType,
}

impl ChannelParams {
    /// The defaults are percentages, so they suit every row.
    pub fn for_row(_stones: &[GemSpec]) -> Result<Self> {
        Ok(Self::default())
    }

    pub fn validate(&self) -> Result<()> {
        let within = |value: f64, low: f64, high: f64, what: &'static str| {
            if value.is_finite() && (low..=high).contains(&value) { Ok(()) } else { Err(Error::Invalid(what)) }
        };
        within(self.width_percent, 5.0, 300.0, "channel width (5 to 300 percent of the stone)")?;
        within(self.height_percent, 5.0, 500.0, "channel height (5 to 500 percent of the stone)")?;
        within(self.z_offset_mm, -50.0, 50.0, "channel z offset")?;
        for value in [self.extension_a_mm, self.extension_b_mm] {
            within(value, 0.0, 50.0, "channel extension")?;
        }
        for value in [self.cap_length_a_mm, self.cap_length_b_mm] {
            within(value, 0.0, 50.0, "channel cap length")?;
        }
        for value in [self.cap_scale_a_percent, self.cap_scale_b_percent] {
            within(value, 5.0, 200.0, "channel cap scale (5 to 200 percent)")?;
        }
        within(self.corner_angle, 0.0, 1.0, "channel corner angle (0 to 1)")
    }

    /// Ends A and B after Mirror and Flip.
    fn ends(&self) -> [End; 2] {
        let a = End {
            extension: self.extension_a_mm,
            cap_length: self.cap_length_a_mm,
            cap_scale: self.cap_scale_a_percent / 100.0,
            cap: self.cap_a,
            kind: self.ext_type_a,
        };
        let b = End {
            extension: self.extension_b_mm,
            cap_length: self.cap_length_b_mm,
            cap_scale: self.cap_scale_b_percent / 100.0,
            cap: self.cap_b,
            kind: self.ext_type_b,
        };
        if self.mirror { [a, a] } else if self.flip { [b, a] } else { [a, b] }
    }
}

/// One built channel cutter in world space.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelCutter {
    /// The stones in row order (stable provenance).
    pub gem_ids: Vec<String>,
    pub mesh: Mesh,
    pub volume_mm3: f64,
    pub closed: bool,
    pub summary: String,
}

/// The four corners of the channel at one station, its floor `depth` below the girdle.
fn section(station: &Station, half: f64, depth: f64, lift: f64) -> Vec<Point3> {
    // The mouth stays clear of the table of the stone.
    let top = station.crown_mm + station.half_mm * 0.2;
    vec![
        station.point(0.0, half, top + lift),
        station.point(0.0, -half, top + lift),
        station.point(0.0, -half, lift - depth),
        station.point(0.0, half, lift - depth),
    ]
}

/// Build the channel cutter through a row of stones.
pub fn build_row(stones: &[RowStone], params: &ChannelParams) -> Result<ChannelCutter> {
    params.validate()?;
    let rail = RowRail::new(stones, params.closed, params.corner_angle)?;
    let (width, height) = (params.width_percent / 100.0, params.height_percent / 100.0);
    let size = |s: &Station| (s.half_mm * width, s.pavilion_mm * height);
    let smallest = |half: f64| half * 0.02 + MIN_CUTTER_MM * 0.5;

    let mut places = rail.places()?;
    if params.middle_profile {
        let mut more = places.clone();
        more.extend((1..rail.len()).map(|k| (rail.place(k - 1) + rail.place(k)) * 0.5));
        if rail.closed {
            more.push((rail.place(rail.len() - 1) + rail.length()) * 0.5);
        }
        more.sort_by(f64::total_cmp);
        more.dedup_by(|a, b| (*a - *b).abs() < 1.0e-6);
        places = more;
    }
    let mut sections = Vec::new();
    for s in &places {
        let station = rail.station(*s, Past::Line)?;
        let (mut half, depth) = size(&station);
        if params.tweak_corners {
            let at_stone = (0..rail.len()).find(|&k| (rail.place(k) - s).abs() < 1.0e-9);
            if let Some(turn) = at_stone.map(|k| rail.turn_at(k)).filter(|turn| turn.to_degrees() > 20.0) {
                // Sharp corners need the full mitre, rounded ones none.
                let mitre = 1.0 / (turn * 0.5).cos().max(0.35);
                half *= 1.0 + (mitre - 1.0) * params.corner_angle;
            }
        }
        sections.push(section(&station, half, depth, params.z_offset_mm));
    }
    let mesh = if rail.closed {
        sweep_closed(&sections)?
    } else {
        if rail.is_plain() && !params.middle_profile {
            // A straight row of equal stones is one piece from end to end.
            sections.clear();
        }
        for (last, end) in params.ends().into_iter().enumerate() {
            let way = if last == 1 { 1.0 } else { -1.0 };
            let base = if last == 1 { rail.length() } else { 0.0 };
            let reach = rail.ends_mm[last] + end.extension;
            let past = match end.kind {
                ChannelExtType::Line => Past::Line,
                ChannelExtType::Arc => Past::Arc,
                ChannelExtType::Smooth => Past::Smooth(reach),
            };
            let mut tail = Vec::new();
            let steps = if past == Past::Line { 1 } else { 6 };
            for i in 1..=steps {
                let station = rail.station(base + way * reach * i as f64 / steps as f64, past)?;
                let (half, depth) = size(&station);
                tail.push(section(&station, half, depth, params.z_offset_mm));
            }
            let mouth = rail.station(base + way * reach, past)?;
            let (half, depth) = size(&mouth);
            let length = match end.cap {
                ChannelEnd::Flat => 0.0,
                ChannelEnd::Square => end.cap_length,
                _ if end.cap_length > MIN_CUTTER_MM => end.cap_length,
                _ => half,
            };
            if length > MIN_CUTTER_MM {
                let mut cap = |along: f64, across: f64| {
                    let taper = 1.0 + (end.cap_scale - 1.0) * along;
                    let station = Station { origin: mouth.point(way * length * along, 0.0, 0.0), ..mouth };
                    tail.push(section(
                        &station,
                        (half * taper * across).max(smallest(half)),
                        depth * taper,
                        params.z_offset_mm,
                    ));
                };
                match end.cap {
                    ChannelEnd::Round => {
                        for i in 1..=12 {
                            let (sin, cos) = (std::f64::consts::FRAC_PI_2 * i as f64 / 12.0).sin_cos();
                            cap(sin, cos);
                        }
                    }
                    ChannelEnd::Sharp => cap(1.0, 0.0),
                    _ => cap(1.0, 1.0),
                }
            }
            if last == 1 {
                sections.extend(tail);
            } else {
                tail.reverse();
                tail.append(&mut sections);
                sections = tail;
            }
        }
        sweep(&sections)?
    };
    let volume_mm3 = volume_mm3(&mesh)?;
    let summary = format!(
        "Channel {:.0} % of {} stone{}{} · {volume_mm3:.3} mm³",
        params.width_percent,
        rail.len(),
        if rail.len() == 1 { "" } else { "s" },
        if rail.closed { ", closed" } else { "" },
    );
    Ok(ChannelCutter {
        gem_ids: rail.order.iter().map(|&i| stones[i].0.clone()).collect(),
        mesh,
        volume_mm3,
        closed: rail.closed,
        summary,
    })
}
