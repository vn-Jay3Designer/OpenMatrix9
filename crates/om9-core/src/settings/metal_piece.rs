// SPDX-License-Identifier: LGPL-2.1-or-later
//! Metal from Gems (`OM9-L3-04-15-004`): a metal profile swept along the shared gem row.
//!
//! An open row has six modes: Outside, Round Corners and Pinched Ends are one rim round the whole
//! row, Outside Center is that rim with a floor, Inside is a bar the stones sit in and Top is the
//! cutter for metal they are already in. A closed row has its outer and inner rim (Closed
//! Outside), its bar and its cutter. `Curve` follows a picked curve instead of the row.
//!
//! The metal follows the smooth rail through the stones ([`RowRail`]); its sections stand square
//! to the rail, so the swept faces are smooth from stone to stone. The builder never mixes a cutter (`Top`) into the metal body: the
//! mode records `is_cutter` and the caller decides which output slot it lands in.
use crate::{
    Error, Result,
    budget::Limits,
    curve_ops,
    geometry::{Curve, Mesh, Point3},
    settings::{
        MAX_INSTANCES, Station, add, cross, inspect_solid, mul, norm, sub, unit,
    },
    cutters::row::{Past, RowRail},
    settings::{channel_border::{ChannelBorder, ChannelExtension}, gems::GemRow},
};

/// One Metal from Gems mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetalPieceMode {
    Outside,
    Inside,
    Curve,
    Top,
    RoundCorners,
    PinchedEnds,
    OutsideCenter,
    ClosedOutside,
    ClosedInside,
    ClosedTop,
}

impl MetalPieceMode {
    pub const OPEN: [Self; 7] = [
        Self::Outside,
        Self::Inside,
        Self::Curve,
        Self::Top,
        Self::RoundCorners,
        Self::PinchedEnds,
        Self::OutsideCenter,
    ];
    pub const CLOSED: [Self; 3] = [Self::ClosedOutside, Self::ClosedInside, Self::ClosedTop];

    pub fn name(self) -> &'static str {
        match self {
            Self::Outside => "Outside",
            Self::Inside => "Inside",
            Self::Curve => "Curve",
            Self::Top => "Top",
            Self::RoundCorners => "Round Corners",
            Self::PinchedEnds => "Pinched Ends",
            Self::OutsideCenter => "Outside Center",
            Self::ClosedOutside => "Closed Outside",
            Self::ClosedInside => "Closed Inside",
            Self::ClosedTop => "Closed Top",
        }
    }

    pub fn from_name(text: &str) -> Option<Self> {
        let wanted = text.trim().to_ascii_lowercase().replace(['_', '-'], " ");
        let compact: String = wanted.chars().filter(|c| !c.is_whitespace()).collect();
        Self::OPEN
            .into_iter()
            .chain(Self::CLOSED)
            .find(|mode| {
                let candidate: String = mode
                    .name()
                    .to_ascii_lowercase()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                candidate == compact
            })
    }

    /// Closed-loop modes are only valid on a closed row, and vice versa.
    pub fn wants_closed_row(self) -> bool {
        Self::CLOSED.contains(&self)
    }

    /// `Top` builds the channel cutter, not a metal body.
    pub fn is_cutter(self) -> bool {
        matches!(self, Self::Top | Self::ClosedTop)
    }
}

/// Cross section of the cap above the side wall.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum MetalCap {
    Flat,
    Round,
    Bevel,
}

impl MetalCap {
    pub const CHOICES: [(Self, &'static str); 3] = [(Self::Flat, "Flat"), (Self::Round, "Round"), (Self::Bevel, "Bevel")];
}

/// Typed parameters of one metal piece.
#[derive(Debug, Clone, PartialEq)]
pub struct MetalPieceParams {
    /// Local radial and vertical offsets, including intermediate vertices of a crowned cap.
    pub profile_edits: [[f64; 2]; 16],
    /// End, wall, corner, then radial/vertical/along-row displacement in mm.
    pub end_edits: Box<[[[[f64; 3]; 16]; 2]; 2]>,
    pub mode: MetalPieceMode,
    /// Offset of the profile from the girdle: positive moves away from the stone, negative
    /// overlaps the girdle.
    pub gem_offset_mm: f64,
    /// End-only offset, applied to the terminal stations of an open row.
    pub gem_end_offset_mm: f64,
    /// Side wall thickness.
    pub wall_mm: f64,
    /// Wall height above the girdle.
    pub height_mm: f64,
    /// Metal depth beneath the girdle.
    pub depth_mm: f64,
    /// Floor thickness of the Inside/Outside Center modes.
    pub floor_mm: f64,
    /// Thickness of the wall across the ends of the row; 0 is as thick as the side walls.
    pub profile_end_width_mm: f64,
    pub top_profile: MetalCap,
    pub profile_offset_mm: f64,
    /// How far a rounded or pinched end bends out past its half circle.
    pub end_curvature_mm: f64,
    /// How the metal goes on past the end stones of a bent row.
    pub extension: ChannelExtension,
    /// Emit the second side wall for callers constructing a single-sided sweep.
    pub mirror: bool,
    /// Apply the first end edits symmetrically to the far end of an open row.
    pub mirror_ends:bool,
    /// Thicken a sharp corner so the sweep does not pinch.
    pub tweak_corners: bool,
    /// The sheet's optional channel border input: build the walls on the committed border
    /// curves instead of the row offset. Resolved by [`build_with_border`].
    pub use_border: bool,
}

impl Default for MetalPieceParams {
    fn default() -> Self {
        Self {
            mode: MetalPieceMode::Outside,
            profile_edits: Default::default(),
            end_edits: Default::default(),
            gem_offset_mm: 0.0,
            gem_end_offset_mm: 0.0,
            wall_mm: 1.2,
            height_mm: 1.0,
            depth_mm: 1.5,
            floor_mm: 0.6,
            profile_end_width_mm: 0.0,
            mirror: true,
            mirror_ends:true,
            top_profile: MetalCap::Flat,
            profile_offset_mm: 0.,
            end_curvature_mm: 0.,
            extension: ChannelExtension::Line,
            tweak_corners: false,
            use_border: false,
        }
    }
}

impl MetalPieceParams {
    pub fn validate(&self) -> Result<()> {
        if !self.gem_offset_mm.is_finite() || !(-5.0..=20.0).contains(&self.gem_offset_mm) {
            return Err(Error::Invalid("metal piece gem offset"));
        }
        if !self.gem_end_offset_mm.is_finite() || !(-20.0..=20.0).contains(&self.gem_end_offset_mm)
        {
            return Err(Error::Invalid("metal piece end offset"));
        }
        if !self.wall_mm.is_finite() || self.wall_mm <= 0.0 || self.wall_mm > 10.0 {
            return Err(Error::Invalid("metal piece wall"));
        }
        if !self.height_mm.is_finite() || !(0.0..=20.0).contains(&self.height_mm) {
            return Err(Error::Invalid("metal piece height"));
        }
        if !self.depth_mm.is_finite() || self.depth_mm < 0.0 || self.depth_mm > 20.0 {
            return Err(Error::Invalid("metal piece depth"));
        }
        if !self.floor_mm.is_finite() || self.floor_mm < 0.0 {
            return Err(Error::Invalid("metal piece floor"));
        }
        if self.floor_mm >= self.depth_mm && !matches!(self.mode, MetalPieceMode::Outside) {
            return Err(Error::Invalid("metal piece floor"));
        }
        if !self.profile_offset_mm.is_finite() || !self.end_curvature_mm.is_finite() {return Err(Error::Invalid("metal profile position"));}
        if !self.profile_end_width_mm.is_finite()
            || !(0.0..=10.0).contains(&self.profile_end_width_mm)
        {
            return Err(Error::Invalid("metal piece end width"));
        }
        Ok(())
    }
}

/// A built metal piece.
#[derive(Debug, Clone, PartialEq)]
pub struct MetalPiece {
    pub section_vertices: usize,
    pub mode: MetalPieceMode,
    pub bodies: Vec<Mesh>,
    pub volume_mm3: f64,
    pub is_cutter: bool,
    pub closed_row: bool,
    /// The walls were built on a channel border curve rather than the row offset.
    pub on_border: bool,
    /// The walls were built on a picked curve (the sheet's `Curve` mode, no border needed).
    pub on_curve: bool,
    /// Outside Center: the floor that closes the rim. It runs into the walls, to be joined.
    pub floor: Option<Mesh>,
    /// Per side of the row, where in the bodies the sections the handles sit on begin: the one
    /// in the middle and the two at the ends, as `(body, first vertex)`.
    pub handles: Vec<[(usize, usize); 3]>,
}

impl MetalPiece {
    /// Corner `k` of the section in the middle of the wall on side `side`.
    pub fn middle_corner(&self, side: usize, k: usize) -> Option<Point3> {
        self.corner(self.handles.get(side)?[0], k)
    }

    /// Corner `k` of the section at one end of the wall on side `side`.
    pub fn end_corner(&self, side: usize, end: usize, k: usize) -> Option<Point3> {
        self.corner(*self.handles.get(side)?.get(1 + end)?, k)
    }

    fn corner(&self, (body, first): (usize, usize), k: usize) -> Option<Point3> {
        self.bodies.get(body)?.vertices.get(first + k).copied()
    }

    /// The sections the handles sit on when each wall is a body of its own.
    fn wall_handles(bodies: &[Mesh], ring: usize) -> Vec<[(usize, usize); 3]> {
        bodies
            .iter()
            .enumerate()
            .map(|(body, mesh)| {
                let count = mesh.vertices.len() / ring;
                [(body, count / 2 * ring), (body, 0), (body, (count - 1) * ring)]
            })
            .collect()
    }

    pub fn summary(&self) -> String {
        format!(
            "{} {} bodies, {:.3} mm3{}{}",
            self.mode.name(),
            self.bodies.len(),
            self.volume_mm3,
            if self.is_cutter { " (cutter)" } else { "" },
            if self.on_border {
                " on channel border"
            } else if self.on_curve {
                " on picked curve"
            } else {
                ""
            }
        )
    }
}

/// The closed 2D section of a mode that runs along the row, in `(across, up)` coordinates about
/// the rail, `half` being half the stone with its offset.
fn section(mode: MetalPieceMode, params: &MetalPieceParams, half: f64) -> Vec<(f64, f64)> {
    let wall = params.wall_mm;
    let height = params.height_mm;
    let depth = params.depth_mm;
    let floor = params.floor_mm.min(depth * 0.9);
    let outline = match mode {
        // The stones sit in a bar; its walls end at the girdle.
        MetalPieceMode::Inside | MetalPieceMode::ClosedInside => vec![
            (-(half + wall), -depth),
            (half + wall, -depth),
            (half + wall, 0.0),
            (half, 0.0),
            (half, -depth + floor),
            (-half, -depth + floor),
            (-half, 0.0),
            (-(half + wall), 0.0),
        ],
        // The cutter: as wide as the stones below the girdle, wider above it.
        MetalPieceMode::Top | MetalPieceMode::ClosedTop => {
            return [
                (-half, -depth),
                (half, -depth),
                (half, 0.0),
                (half + wall, 0.0),
                (half + wall, height),
                (-(half + wall), height),
                (-(half + wall), 0.0),
                (-half, 0.0),
            ]
            .map(|(x, z)| (x, z - params.profile_offset_mm))
            .to_vec();
        }
        _ => vec![
            (half, -depth),
            (half + wall, -depth),
            (half + wall, height),
            (half, height),
        ],
    };
    cap_section(&outline, params)
}

/// Insert the top contour on each wall before sweeping. U sections have two top edges.
fn cap_section(outline: &[(f64, f64)], params: &MetalPieceParams) -> Vec<(f64, f64)> {
    let mut result = Vec::new();
    for (i, &(x, z)) in outline.iter().enumerate() {
        result.push((x,z-params.profile_offset_mm));
        if i != 2 && !(i == 6 && outline.len() == 8) {continue;}
        let (next, _) = outline[(i+1)%outline.len()];
        let samples: &[(f64,f64)]=match params.top_profile {
            MetalCap::Flat=>&[],
            MetalCap::Round=>&[(0.14645,0.35355),(0.5,0.5),(0.85355,0.35355)],
            MetalCap::Bevel=>&[(0.25,0.25),(0.75,0.25)],
        };
        result.extend(samples.iter().map(|&(t,h)| (x+(next-x)*t,z-params.profile_offset_mm+(next-x).abs()*h)));
    }
    result
}

/// One place of a rim that runs round the row: where its inner and its outer face stand, as
/// `(along, across)` on the rail, and how much of each end edit it takes.
#[derive(Clone)]
struct RimPlace {
    inner: [f64; 2],
    outer: [f64; 2],
    ends: [[f64; 2]; 2],
}

/// Segments of a rounded end.
const END_SEGMENTS: usize = 24;

fn past(params: &MetalPieceParams, length: f64) -> Past {
    match params.extension {
        ChannelExtension::Line => Past::Line,
        ChannelExtension::Arc => Past::Arc,
        ChannelExtension::Smooth => Past::Smooth(length),
    }
}

/// A place on the rail mapped into space: `along` mm from the first stone, `across` to its left.
fn on_rail(rail: &RowRail, params: &MetalPieceParams, along: f64, across: f64, up: f64) -> Result<Point3> {
    let reach = rail.ends_mm[0].max(rail.ends_mm[1]) + params.wall_mm;
    Ok(rail.station(along, past(params, reach))?.point(0.0, across, up))
}

/// How much wider the metal is at `s` when Tweak Corners is on: up to a tenth at a right angle,
/// so that a sharp turn does not pinch it.
fn corner_room(rail: &RowRail, params: &MetalPieceParams, s: f64) -> f64 {
    if !params.tweak_corners {
        return 1.0;
    }
    let turn = (0..rail.len())
        .filter(|&k| (rail.place(k) - s).abs() < 1.0e-9)
        .map(|k| rail.turn_at(k).to_degrees())
        .fold(0.0, f64::max);
    if turn > 15.0 { 1.0 + 0.1 * (turn / 90.0).min(1.0) } else { 1.0 }
}

/// The rim round an open row: along one side, across the end, back along the other side.
fn rim_places(rail: &RowRail, params: &MetalPieceParams) -> Result<(Vec<RimPlace>, [[usize; 3]; 2])> {
    let round = matches!(params.mode, MetalPieceMode::RoundCorners | MetalPieceMode::PinchedEnds);
    let pinched = params.mode == MetalPieceMode::PinchedEnds;
    let end_wall = if params.profile_end_width_mm > 0.0 { params.profile_end_width_mm } else { params.wall_mm };
    let length = rail.length();
    let reach = rail.ends_mm.map(|end| end + params.gem_end_offset_mm);
    let last = rail.len() - 1;
    // Between an end stone and its neighbour a pinched wall leans in, clear of both stones.
    let gaps: Vec<(f64, f64)> = if pinched {
        let mut gaps = vec![(rail.place(0), rail.place(1))];
        if last > 1 {
            gaps.push((rail.place(last - 1), rail.place(last)));
        }
        gaps
    } else {
        Vec::new()
    };
    let half_at = |s: f64| -> Result<f64> {
        let room = corner_room(rail, params, s);
        let half = (rail.station(s, Past::Line)?.half_mm + params.gem_offset_mm) * room;
        let mut lean = 0.0;
        for &(a, b) in &gaps {
            if s > a && s < b {
                let step = b - a;
                let deep = (step * step / (20.0 * half.max(0.05))).min(0.3 * half);
                lean = deep * (std::f64::consts::PI * (s - a) / step).sin().powi(2);
            }
        }
        Ok(half - lean)
    };
    let mut along = rail.places()?;
    for &(a, b) in &gaps {
        along.extend((1..12).map(|i| a + (b - a) * i as f64 / 12.0));
    }
    along.sort_by(f64::total_cmp);
    along.dedup_by(|a, b| (*a - *b).abs() < 1.0e-6);
    if !round {
        // The corners of the rim take the place of its first and last side sections.
        along.retain(|s| *s > -reach[0] + 1.0e-6 && *s < length + reach[1] - 1.0e-6);
        if rail.is_plain() {
            along = vec![length * 0.5];
        }
    }
    let side = |s: f64, sign: f64| -> Result<RimPlace> {
        let half = half_at(s)?;
        Ok(RimPlace {
            inner: [s, sign * half],
            outer: [s, sign * (half + params.wall_mm * corner_room(rail, params, s))],
            ends: [[0.0; 2]; 2],
        })
    };
    let end = |which: usize| -> Result<Vec<RimPlace>> {
        // Walked from the left side to the right at the far end, the other way at the near one.
        let (place, way) = if which == 1 { (length, 1.0) } else { (0.0, -1.0) };
        let half = half_at(place)?;
        if !round {
            return Ok([way, -way]
                .map(|sign| {
                    let mut ends = [[0.0; 2]; 2];
                    ends[which][usize::from(sign < 0.0)] = 1.0;
                    RimPlace {
                        inner: [place + way * reach[which], sign * half],
                        outer: [place + way * (reach[which] + end_wall), sign * (half + params.wall_mm)],
                        ends,
                    }
                })
                .to_vec());
        }
        let deep = (reach[which] + params.end_curvature_mm).max(0.05);
        Ok((1..END_SEGMENTS)
            .map(|i| {
                let (sin, cos) = (std::f64::consts::PI * i as f64 / END_SEGMENTS as f64).sin_cos();
                let across = way * cos;
                let mut ends = [[0.0; 2]; 2];
                ends[which] = [sin * (1.0 + across) * 0.5, sin * (1.0 - across) * 0.5];
                RimPlace {
                    inner: [place + way * deep * sin, across * half],
                    outer: [place + way * (deep + end_wall) * sin, across * (half + params.wall_mm)],
                    ends,
                }
            })
            .collect())
    };
    if reach[0] + reach[1] + length < 0.1 {
        return Err(Error::Invalid("metal piece end offset"));
    }
    let mut places: Vec<RimPlace> = along.iter().map(|&s| side(s, 1.0)).collect::<Result<_>>()?;
    let left = places.len();
    let far = end(1)?;
    let spread = far.len();
    places.extend(far);
    for &s in along.iter().rev() {
        places.push(side(s, -1.0)?);
    }
    let near = places.len();
    places.extend(end(0)?);
    let quarter = if round { spread / 4 } else { 0 };
    // Sides are 0, left, and 1, right; the near end is walked from right to left.
    let handles = [
        [left / 2, near + spread - 1 - quarter, left + quarter],
        [left + spread + left / 2, near + quarter, left + spread - 1 - quarter],
    ];
    Ok((places, handles))
}

/// The rim of Outside, Round Corners, Pinched Ends and Outside Center: one wall all the way round.
fn rim(rail: &RowRail, params: &MetalPieceParams) -> Result<(Mesh, Vec<[(usize, usize); 3]>)> {
    let profile = section(params.mode, params, 0.0);
    let ring = profile.len();
    let (places, handles) = rim_places(rail, params)?;
    let mut vertices = Vec::with_capacity(places.len() * ring);
    for place in &places {
        for (k, &(x, z)) in profile.iter().enumerate() {
            let [edit_x, edit_z] = params.profile_edits[k];
            let (mut x, mut z, mut out) = (x + edit_x, z + edit_z, 0.0);
            for (end, sides) in place.ends.iter().enumerate() {
                let from = if params.mirror_ends { 0 } else { end };
                for (side, share) in sides.iter().enumerate() {
                    let edit = params.end_edits[from][side][k];
                    x += edit[0] * share;
                    z += edit[1] * share;
                    out += edit[2] * share * if end == 0 { -1.0 } else { 1.0 };
                }
            }
            let t = x / params.wall_mm;
            let at = |i: usize| place.inner[i] + (place.outer[i] - place.inner[i]) * t;
            vertices.push(on_rail(rail, params, at(0) + out, at(1), z)?);
        }
    }
    let handles = handles.map(|of| of.map(|place| (0, place * ring))).to_vec();
    Ok((outward(vertices, places.len(), ring, true), handles))
}

/// A bar along the row, square at both ends of an open row.
fn bar(rail: &RowRail, params: &MetalPieceParams, sign: f64, side: usize) -> Result<Mesh> {
    let reach = rail.ends_mm.map(|end| end + params.gem_end_offset_mm);
    let mut along = rail.places()?;
    if !rail.closed {
        along.retain(|s| *s > -reach[0] + 1.0e-6 && *s < rail.length() + reach[1] - 1.0e-6);
        if rail.is_plain() {
            along.clear();
        }
        along.insert(0, -reach[0]);
        along.push(rail.length() + reach[1]);
        if along[along.len() - 1] - along[0] < 0.1 {
            return Err(Error::Invalid("metal piece end offset"));
        }
    }
    let count = along.len();
    let mut ring = 0;
    let mut vertices = Vec::new();
    for (i, &s) in along.iter().enumerate() {
        let room = corner_room(rail, params, s);
        let half = rail.station(s, Past::Line)?.half_mm + params.gem_offset_mm;
        let profile = section(params.mode, params, half);
        ring = profile.len();
        for (k, &(x, z)) in profile.iter().enumerate() {
            let [mut dx, mut dz] = params.profile_edits[k];
            let mut out = 0.0;
            if !rail.closed && (i == 0 || i + 1 == count) {
                let end = usize::from(i != 0);
                let edit = params.end_edits[if params.mirror_ends { 0 } else { end }][side][k];
                dx += edit[0];
                dz += edit[1];
                out = if end == 0 { -edit[2] } else { edit[2] };
            }
            vertices.push(on_rail(rail, params, s + out, sign * (x * room + dx), z + dz)?);
        }
    }
    Ok(outward(vertices, count, ring, rail.closed))
}

/// The floor of Outside Center, from wall to wall; `into` is how far it runs into them.
fn floor(rail: &RowRail, params: &MetalPieceParams, into: f64) -> Result<Mesh> {
    let end_wall = if params.profile_end_width_mm > 0.0 { params.profile_end_width_mm } else { params.wall_mm };
    let bottom = -params.depth_mm - params.profile_offset_mm;
    let top = bottom + params.floor_mm.min(params.depth_mm * 0.9);
    let reach = rail.ends_mm.map(|end| end + params.gem_end_offset_mm + end_wall * into);
    let mut along = rail.places()?;
    along.retain(|s| *s > -reach[0] + 1.0e-6 && *s < rail.length() + reach[1] - 1.0e-6);
    if rail.is_plain() {
        along.clear();
    }
    along.insert(0, -reach[0]);
    along.push(rail.length() + reach[1]);
    let mut vertices = Vec::with_capacity(along.len() * 4);
    for &s in &along {
        let half = rail.station(s, Past::Line)?.half_mm + params.gem_offset_mm + params.wall_mm * into;
        for (x, z) in [(-half, bottom), (half, bottom), (half, top), (-half, top)] {
            vertices.push(on_rail(rail, params, s, x, z)?);
        }
    }
    Ok(outward(vertices, along.len(), 4, false))
}

/// The closed mesh of sections that follow one another, its faces looking out.
fn outward(vertices: Vec<Point3>, count: usize, ring: usize, closed: bool) -> Mesh {
    let mut faces: Vec<Vec<u32>> = Vec::with_capacity(count * ring + 2);
    for station in 0..if closed { count } else { count - 1 } {
        let next = (station + 1) % count;
        for k in 0..ring {
            let following = (k + 1) % ring;
            faces.push(
                [station * ring + k, station * ring + following, next * ring + following, next * ring + k]
                    .map(|index| index as u32)
                    .to_vec(),
            );
        }
    }
    if !closed {
        faces.push((0..ring as u32).rev().collect());
        faces.push((((count - 1) * ring) as u32..(count * ring) as u32).collect());
    }
    if crate::settings::signed_volume(&vertices, &faces) < 0.0 {
        for face in &mut faces {
            face.reverse();
        }
    }
    Mesh { vertices, faces, normals: Vec::new(), colors: Vec::new(), corner_uvs: Vec::new() }
}

/// Build the metal piece of a row.
pub fn build(row: &GemRow, params: &MetalPieceParams) -> Result<MetalPiece> {
    params.validate()?;
    row.validate()?;
    if row.len() < 2 {
        return Err(Error::Invalid("metal piece gem row"));
    }
    if params.mode == MetalPieceMode::Curve {
        return Err(Error::Unsupported("metal piece curve mode"));
    }
    if row.is_closed() != params.mode.wants_closed_row() {
        return Err(Error::Invalid("metal piece mode on row shape"));
    }
    let rail = RowRail::along(row, 0.0)?;
    let ring = section(params.mode, params, 1.0).len();
    let mut floor_body = None;
    let (bodies, handles) = match params.mode {
        MetalPieceMode::Outside
        | MetalPieceMode::RoundCorners
        | MetalPieceMode::PinchedEnds
        | MetalPieceMode::OutsideCenter => {
            let (body, handles) = rim(&rail, params)?;
            if params.mode == MetalPieceMode::OutsideCenter && params.floor_mm > 0.0 {
                floor_body = Some((floor(&rail, params, 0.5)?, floor(&rail, params, 0.0)?));
            }
            (vec![body], handles)
        }
        MetalPieceMode::ClosedOutside => {
            let mut bodies = vec![bar(&rail, params, 1.0, 0)?];
            if params.mirror {
                bodies.push(bar(&rail, params, -1.0, 1)?);
            }
            let handles = MetalPiece::wall_handles(&bodies, ring);
            (bodies, handles)
        }
        _ => {
            let bodies = vec![bar(&rail, params, 1.0, 0)?];
            let handles = MetalPiece::wall_handles(&bodies, ring);
            (bodies, handles)
        }
    };
    let mut volume = 0.0;
    for body in &bodies {
        volume += inspect_solid(body)?.volume_mm3;
    }
    if let Some((_, between)) = &floor_body {
        volume += inspect_solid(between)?.volume_mm3;
    }
    Ok(MetalPiece {
        section_vertices: ring,
        mode: params.mode,
        bodies,
        volume_mm3: volume,
        is_cutter: params.mode.is_cutter(),
        closed_row: row.is_closed(),
        on_border: false,
        on_curve: false,
        floor: floor_body.map(|(whole, _)| whole),
        handles,
    })
}

/// Build the metal piece so its walls follow a committed channel border instead of the
/// row offset.
///
/// The sheet's Metal Piece takes an optional channel border input; using the border the user
/// already sees keeps the metal and the shared border curve coincident. Each wall is the wall
/// section swept along its own border polyline, with the inner face exactly on the curve.
pub fn build_with_border(
    row: &GemRow,
    border: &ChannelBorder,
    params: &MetalPieceParams,
) -> Result<MetalPiece> {
    params.validate()?;
    row.validate()?;
    if row.len() < 2 {
        return Err(Error::Invalid("metal piece gem row"));
    }
    // `Curve` is exactly the border-driven build: the sheet orients the metal to a picked
    // curve, and the channel border is that curve here. Without a curve, `build` refuses it.
    if params.mode != MetalPieceMode::Curve
        && row.is_closed() != params.mode.wants_closed_row()
    {
        return Err(Error::Invalid("metal piece mode on row shape"));
    }
    if border.closed != row.is_closed() {
        return Err(Error::Invalid("metal piece border row shape"));
    }
    let normal = row.normal_at(0)?;
    let section = cap_section(&[
        (0.0, -params.depth_mm),
        (params.wall_mm, -params.depth_mm),
        (params.wall_mm, params.height_mm),
        (0.0, params.height_mm),
    ], params);
    let mut bodies = Vec::new();
    let mut volume = 0.0;
    for (sign, points) in [(1.0, &border.left_points), (-1.0, &border.right_points)] {
        let stations = border_stations(points, sign, normal, border.closed)?;
        let sections = vec![section.clone(); stations.len()];
        let body = sweep_section_varying(&stations, &sections, border.closed, params, bodies.len(), 1.)?;
        volume += inspect_solid(&body)?.volume_mm3;
        bodies.push(body);
    }
    Ok(MetalPiece {
        mode: params.mode,
        handles: MetalPiece::wall_handles(&bodies, section.len()),
        floor: None,
        bodies,
        volume_mm3: volume,
        is_cutter: params.mode.is_cutter(),
        closed_row: row.is_closed(),
        on_border: true,
        section_vertices: section.len(),
        on_curve: false,
    })
}

/// Build the sheet's `Curve` mode on a picked curve instead of a committed border.
///
/// The sheet: "When you select this option you are prompted to select a curve on the target
/// surface. This restrains the orientation of the objects to both the surface and the curve."
/// The walls therefore follow the picked curve, oriented by the row normal, with the same
/// section as [`build_with_border`]. The curve is sampled by arc length so a long picked curve
/// gets one station per gem, not one per control point.
pub fn build_along_curve(
    row: &GemRow,
    curve: &Curve,
    params: &MetalPieceParams,
    limits: &Limits,
) -> Result<MetalPiece> {
    params.validate()?;
    row.validate()?;
    if row.len() < 2 {
        return Err(Error::Invalid("metal piece gem row"));
    }
    if params.mode != MetalPieceMode::Curve {
        return Err(Error::Invalid("metal piece curve mode option"));
    }
    let normal = row.normal_at(0)?;
    let closed = curve_ops::is_closed(curve, 1.0e-9, limits)?;
    let length = curve_ops::arc_length(curve, limits)?;
    if !length.is_finite() || length <= 1.0e-9 {
        return Err(Error::Invalid("metal piece curve length"));
    }
    let step = row
        .stones
        .iter()
        .map(|stone| stone.diameter_mm)
        .fold(0.0_f64, f64::max)
        .max(0.2)
        * 0.5;
    let count = ((length / step).ceil() as usize).clamp(2, MAX_INSTANCES);
    let section = cap_section(&[
        (0.0, -params.depth_mm),
        (params.wall_mm, -params.depth_mm),
        (params.wall_mm, params.height_mm),
        (0.0, params.height_mm),
    ], params);
    let mut left = Vec::with_capacity(count);
    let mut right = Vec::with_capacity(count);
    for index in 0..count {
        // A closed curve wraps, so its last sample must not repeat the first one.
        let target = if closed {
            length * index as f64 / count as f64
        } else {
            length * index as f64 / (count - 1) as f64
        };
        let fraction = curve_ops::parameter_at_length(curve, target, limits)?;
        let point = curve_ops::point_at(curve, fraction, limits)?;
        let tangent = curve_ops::tangent_at(curve, fraction, limits)?;
        let side = unit(cross(normal, unit(tangent)?))?;
        left.push(Station::new(point, side, normal)?);
        right.push(Station::new(point, mul(side, -1.0), normal)?);
    }
    let mut bodies = Vec::with_capacity(2);
    let mut volume = 0.0;
    for stations in [left, right] {
        let sections = vec![section.clone(); stations.len()];
        let body = sweep_section_varying(&stations, &sections, closed, params, bodies.len(), 1.)?;
        volume += inspect_solid(&body)?.volume_mm3;
        bodies.push(body);
    }
    Ok(MetalPiece {
        mode: params.mode,
        handles: MetalPiece::wall_handles(&bodies, section.len()),
        floor: None,
        bodies,
        volume_mm3: volume,
        is_cutter: false,
        closed_row: row.is_closed(),
        on_border: false,
        on_curve: true,
        section_vertices: section.len(),
    })
}

/// Stations along a border polyline: origin on the curve, `x` pointing away from the stones.
fn border_stations(
    points: &[Point3],
    sign: f64,
    normal: Point3,
    closed: bool,
) -> Result<Vec<Station>> {
    if points.len() < 2 {
        return Err(Error::Invalid("metal piece border points"));
    }
    if points.len() > MAX_INSTANCES {
        return Err(Error::Budget("metal piece border stations"));
    }
    let mut stations = Vec::with_capacity(points.len());
    for (index, point) in points.iter().enumerate() {
        let previous = if index > 0 {
            Some(points[index - 1])
        } else if closed {
            points.last().copied()
        } else {
            None
        };
        let next = if index + 1 < points.len() {
            Some(points[index + 1])
        } else if closed {
            points.first().copied()
        } else {
            None
        };
        let tangent = match (previous, next) {
            (Some(previous), Some(next)) => sub(next, previous),
            (None, Some(next)) => sub(next, *point),
            (Some(previous), None) => sub(*point, previous),
            (None, None) => return Err(Error::Invalid("metal piece border tangent")),
        };
        let side = unit(cross(normal, unit(tangent)?))?;
        if !side.iter().all(|value| value.is_finite()) {
            return Err(Error::Invalid("metal piece border tangent"));
        }
        stations.push(Station::new(*point, mul(side, sign), normal)?);
    }
    Ok(stations)
}

/// Sweep a section that may change per station (end tapering). Same topology as
/// [`crate::settings::sweep_section`], with one section per station.
fn sweep_section_varying(
    stations: &[Station],
    sections: &[Vec<(f64, f64)>],
    closed_path: bool,
    params: &MetalPieceParams,
    wall: usize,
    sign: f64,
) -> Result<Mesh> {
    if stations.len() != sections.len() || stations.len() < 2 {
        return Err(Error::Invalid("metal piece sweep"));
    }
    let ring = sections[0].len();
    if ring < 3 || sections.iter().any(|section| section.len() != ring) {
        return Err(Error::Invalid("metal piece sweep section"));
    }
    let mut vertices: Vec<Point3> = Vec::with_capacity(stations.len() * ring);
    for (i,(station, section)) in stations.iter().zip(sections).enumerate() {
        let last=i+1==stations.len();
        let end=usize::from(last && !params.mirror_ends);
        let neighbor=if last {i-1} else {i+1};
        let along=unit(sub(station.origin,stations[neighbor].origin))?;
        for (corner, point) in section.iter().enumerate() {
            let [r,z]=params.profile_edits[corner];
            let [er,ez,mut et]=if !closed_path && (i==0 || last) {
                params.end_edits[end][wall][corner]
            } else {[0.;3]};
            if !closed_path && (last || i==0) && params.mode==MetalPieceMode::RoundCorners {
                let local_width=section.iter().map(|v|v.0).fold((f64::INFINITY,f64::NEG_INFINITY),|(lo,hi),x|(lo.min(x),hi.max(x)));
                let u=(point.0-local_width.0)/(local_width.1-local_width.0).max(1e-9);
                et+=params.end_curvature_mm*(2.*u-1.);
            }
            vertices.push(add(
                add(station.origin,mul(along,et)),
                add(mul(station.x, point.0+sign*(r+er)), mul(station.y, point.1+z+ez)),
            ));
        }
    }
    Ok(outward(vertices, stations.len(), ring, closed_path))
}

/// The wall offset from the row centre, exposed for the viewport handle position.
pub fn wall_offset_mm(row: &GemRow, index: usize, params: &MetalPieceParams) -> Result<f64> {
    let radius = row.stone(index)?.radius_mm();
    let half = radius + params.gem_offset_mm;
    Ok(half + params.wall_mm * 0.5)
}

/// The unit side direction of the wall at a stone.
pub fn wall_side(row: &GemRow, index: usize) -> Result<Point3> {
    unit(row.side_at(index)?)
}

/// Whether the row is continuous enough for a sweep: adjacent stones must not jump more than
/// 1.5 diameters, which the sheet calls a row discontinuity.
pub fn check_row_continuity(row: &GemRow) -> Result<()> {
    for (a, b) in row.pairs() {
        let left = row.stone(a)?;
        let right = row.stone(b)?;
        let distance = norm(sub(right.center, left.center));
        let limit = (left.diameter_mm + right.diameter_mm) * 1.5;
        if distance > limit {
            return Err(Error::Invalid("gem row discontinuity"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::Limits;
    use crate::settings::channel_border::{ChannelBorderParams, build_border};
    use crate::settings::gems::{GemStone, RowShape, straight_row};

    fn open_row() -> GemRow {
        straight_row(&[2.0, 2.0, 2.0], 0.0, [0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap()
    }

    fn closed_row() -> GemRow {
        let stones = (0..8)
            .map(|index| {
                let angle = std::f64::consts::TAU * index as f64 / 8.0;
                GemStone::round(
                    format!("g{index}"),
                    [10.0 * angle.cos(), 10.0 * angle.sin(), 0.0],
                    2.0,
                    [0.0, 0.0, 1.0],
                )
                .unwrap()
            })
            .collect();
        GemRow::new(stones, RowShape::Closed).unwrap()
    }

    #[test]
    fn every_open_mode_builds_a_closed_body_or_a_typed_refusal() {
        for mode in MetalPieceMode::OPEN {
            let params = MetalPieceParams {
                mode,
                ..MetalPieceParams::default()
            };
            if mode == MetalPieceMode::Curve {
                assert_eq!(
                    build(&open_row(), &params).err(),
                    Some(Error::Unsupported("metal piece curve mode"))
                );
                continue;
            }
            let piece = build(&open_row(), &params).unwrap();
            assert!(!piece.bodies.is_empty());
            assert!(piece.volume_mm3 > 0.0);
            for body in &piece.bodies {
                inspect_solid(body).unwrap();
            }
        }
    }

    #[test]
    fn curve_mode_follows_the_picked_curve() {
        let limits = Limits::default();
        let curve = crate::curve_ops::line_to_nurbs([0.0, 0.0, 0.0], [6.0, 0.0, 0.0], &limits)
            .expect("picked line");
        let params = MetalPieceParams {
            mode: MetalPieceMode::Curve,
            wall_mm: 0.8,
            ..MetalPieceParams::default()
        };
        let piece = build_along_curve(&open_row(), &curve, &params, &limits).expect("curve piece");
        assert!(piece.on_curve);
        assert!(!piece.on_border);
        assert_eq!(piece.mode, MetalPieceMode::Curve);
        assert_eq!(piece.bodies.len(), 2);
        assert!(piece.summary().contains("picked curve"), "{}", piece.summary());
        for (index, body) in piece.bodies.iter().enumerate() {
            assert!(inspect_solid(body).expect("closed wall").closed);
            // The wall follows the picked line: the inner face sits on it (y == 0) and the wall
            // body stays on its own side, spanning the sampled curve length.
            let side = if index == 0 { 1.0 } else { -1.0 };
            assert!(
                body.vertices.iter().all(|vertex| vertex[1] * side >= -1.0e-9),
                "body {index} crossed the picked curve"
            );
            assert!(body.vertices.iter().any(|vertex| vertex[1] * side > 0.0));
            assert!(body.vertices.iter().any(|vertex| vertex[0] >= 5.9));
        }
        // A mode that does not follow a curve cannot be built from one.
        let outside = MetalPieceParams::default();
        assert_eq!(
            build_along_curve(&open_row(), &curve, &outside, &limits).err(),
            Some(Error::Invalid("metal piece curve mode option"))
        );
    }

    fn piece(row: &GemRow, mode: MetalPieceMode) -> MetalPiece {
        build(row, &MetalPieceParams { mode, wall_mm: 0.8, depth_mm: 1.2, ..MetalPieceParams::default() }).unwrap()
    }

    fn span(mesh: &Mesh, axis: usize) -> [f64; 2] {
        mesh.vertices.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], p| [lo.min(p[axis]), hi.max(p[axis])])
    }

    #[test]
    fn outside_is_one_rim_that_holds_the_whole_end_stones() {
        // Three 2 mm stones side by side: the opening is 6 by 2 mm, the wall 0.8 mm.
        let outside = piece(&open_row(), MetalPieceMode::Outside);
        assert_eq!(outside.bodies.len(), 1);
        let x = span(&outside.bodies[0], 0);
        assert!((x[1] - x[0] - 7.6).abs() < 1.0e-9, "{x:?}");
        assert!((outside.volume_mm3 - (7.6 * 3.6 - 6.0 * 2.0) * 2.2).abs() < 1.0e-9);
        let center = piece(&open_row(), MetalPieceMode::OutsideCenter);
        assert!((center.volume_mm3 - outside.volume_mm3 - 6.0 * 2.0 * 0.6).abs() < 1.0e-9);
        assert!(center.floor.is_some());
        let inside = piece(&open_row(), MetalPieceMode::Inside);
        assert_eq!(inside.bodies.len(), 1);
        assert!(!inside.is_cutter);
        assert!((inside.volume_mm3 - 6.0 * (3.6 * 1.2 - 2.0 * 0.6)).abs() < 1.0e-9);
    }

    #[test]
    fn rounded_and_pinched_ends_go_round_the_end_stones() {
        use std::f64::consts::PI;
        let round = piece(&open_row(), MetalPieceMode::RoundCorners);
        let expected = (4.0 * 1.6 + PI * (1.8 * 1.8 - 1.0)) * 2.2;
        assert!((round.volume_mm3 - expected).abs() < expected * 0.01, "{} {expected}", round.volume_mm3);
        let pinched = piece(&open_row(), MetalPieceMode::PinchedEnds);
        // The wall leans in between the stones and never touches one.
        let near = pinched.bodies[0].vertices.iter().map(|p| {
            [0.0, 2.0, 4.0].map(|x: f64| (p[0] - x).hypot(p[1])).into_iter().fold(f64::INFINITY, f64::min)
        }).fold(f64::INFINITY, f64::min);
        assert!((0.999..1.001).contains(&near), "{near}");
        let waist = pinched.bodies[0].vertices.iter().map(|p| p[1].abs()).fold(f64::INFINITY, f64::min);
        assert!(waist < 0.85 || pinched.bodies[0].vertices.iter().any(|p| (p[0] - 1.0).abs() < 0.01 && p[1].abs() < 0.85));
        let longer = build(&open_row(), &MetalPieceParams { mode: MetalPieceMode::RoundCorners, end_curvature_mm: 0.5, wall_mm: 0.8, depth_mm: 1.2, ..Default::default() }).unwrap();
        let (a, b) = (span(&round.bodies[0], 0), span(&longer.bodies[0], 0));
        assert!((b[1] - a[1] - 0.5).abs() < 1.0e-9 && (a[0] - b[0] - 0.5).abs() < 1.0e-9);
    }

    #[test]
    fn a_closed_row_gives_smooth_round_walls() {
        let outside = piece(&closed_row(), MetalPieceMode::ClosedOutside);
        assert_eq!(outside.bodies.len(), 2);
        // Eight stones only, yet the walls are circles: the inner face of the outer one is at 11.
        let reach = |mesh: &Mesh| mesh.vertices.iter().map(|p| p[0].hypot(p[1])).fold([f64::INFINITY, 0.0_f64], |[lo, hi], r| [lo.min(r), hi.max(r)]);
        let mut walls = [reach(&outside.bodies[0]), reach(&outside.bodies[1])];
        walls.sort_by(|a, b| a[0].total_cmp(&b[0]));
        for (have, want) in walls.iter().flatten().zip([8.2, 9.0, 11.0, 11.8]) {
            assert!((have - want).abs() < 0.03, "{walls:?}");
        }
        assert!(outside.bodies[0].vertices.len() > 8 * 4 * 4);
    }

    #[test]
    fn top_mode_is_a_cutter_and_is_never_reported_as_metal() {
        let piece = build(
            &open_row(),
            &MetalPieceParams {
                mode: MetalPieceMode::Top,
                ..MetalPieceParams::default()
            },
        )
        .unwrap();
        assert!(piece.is_cutter);
        assert!(piece.summary().contains("cutter"));
    }

    #[test]
    fn a_closed_mode_requires_a_closed_row() {
        assert_eq!(
            build(
                &open_row(),
                &MetalPieceParams {
                    mode: MetalPieceMode::ClosedOutside,
                    ..MetalPieceParams::default()
                }
            )
            .err(),
            Some(Error::Invalid("metal piece mode on row shape"))
        );
        assert_eq!(
            build(
                &closed_row(),
                &MetalPieceParams {
                    mode: MetalPieceMode::Outside,
                    ..MetalPieceParams::default()
                }
            )
            .err(),
            Some(Error::Invalid("metal piece mode on row shape"))
        );
        let piece = build(
            &closed_row(),
            &MetalPieceParams {
                mode: MetalPieceMode::ClosedOutside,
                ..MetalPieceParams::default()
            },
        )
        .unwrap();
        assert!(piece.closed_row);
        for body in &piece.bodies {
            inspect_solid(body).unwrap();
        }
    }

    #[test]
    fn a_border_driven_piece_follows_the_border_curve() {
        let row = open_row();
        let border = build_border(&row, &ChannelBorderParams::default(), &Limits::default())
            .expect("border");
        let params = MetalPieceParams::default();
        let piece = build_with_border(&row, &border, &params).expect("border piece");
        assert!(piece.on_border);
        assert_eq!(piece.bodies.len(), 2, "{}", piece.summary());
        let normal = row.normal_at(0).unwrap();
        for (points, body) in [(&border.left_points, &piece.bodies[0]), (&border.right_points, &piece.bodies[1])] {
            let report = inspect_solid(body).expect("closed wall");
            assert!(report.closed);
            assert!(report.volume_mm3 > 0.0);
            // The inner face sits exactly on the shared border curve: each border point has a
            // vertex one wall height above it and one metal depth below it.
            for point in points {
                let top = add(*point, mul(normal, params.height_mm));
                let bottom = add(*point, mul(normal, -params.depth_mm));
                assert!(
                    body.vertices.iter().any(|vertex| norm(sub(*vertex, top)) < 1.0e-9),
                    "missing top vertex at {point:?}"
                );
                assert!(
                    body.vertices.iter().any(|vertex| norm(sub(*vertex, bottom)) < 1.0e-9),
                    "missing bottom vertex at {point:?}"
                );
            }
        }
    }

    #[test]
    fn curve_mode_follows_the_border_it_is_given() {
        let row = open_row();
        let border = build_border(&row, &ChannelBorderParams::default(), &Limits::default())
            .expect("border");
        let params = MetalPieceParams {
            mode: MetalPieceMode::Curve,
            wall_mm: 0.8,
            ..MetalPieceParams::default()
        };
        // Without a picked curve the row-offset build still refuses the mode.
        assert_eq!(
            build(&row, &params).err(),
            Some(Error::Unsupported("metal piece curve mode"))
        );
        let piece = build_with_border(&row, &border, &params).expect("curve on border");
        assert!(piece.on_border);
        assert_eq!(piece.mode, MetalPieceMode::Curve);
        assert_eq!(piece.bodies.len(), 2, "{}", piece.summary());
        for body in &piece.bodies {
            assert!(inspect_solid(body).expect("closed wall").closed);
        }
    }

    #[test]
    fn a_border_for_another_row_shape_is_refused() {
        let row = open_row();
        let border = build_border(&row, &ChannelBorderParams::default(), &Limits::default())
            .expect("border");
        let closed = closed_row();
        let closed_params = MetalPieceParams {
            mode: MetalPieceMode::ClosedOutside,
            ..MetalPieceParams::default()
        };
        assert_eq!(
            build_with_border(&closed, &border, &closed_params).err(),
            Some(Error::Invalid("metal piece border row shape"))
        );
    }

    #[test]
    fn a_zero_wall_is_refused() {
        assert_eq!(
            MetalPieceParams {
                wall_mm: 0.0,
                ..MetalPieceParams::default()
            }
            .validate()
            .err(),
            Some(Error::Invalid("metal piece wall"))
        );
    }

    #[test]
    fn the_end_wall_has_its_own_thickness() {
        let pinched = build(
            &open_row(),
            &MetalPieceParams {
                mode: MetalPieceMode::PinchedEnds,
                profile_end_width_mm: 0.4,
                ..MetalPieceParams::default()
            },
        )
        .unwrap();
        let plain = build(
            &open_row(),
            &MetalPieceParams {
                mode: MetalPieceMode::Outside,
                ..MetalPieceParams::default()
            },
        )
        .unwrap();
        assert!(pinched.volume_mm3 < plain.volume_mm3);
    }

    #[test]
    fn an_end_offset_extends_the_wall_past_the_last_stone() {
        let plain = build(&open_row(), &MetalPieceParams::default()).unwrap();
        let extended = build(
            &open_row(),
            &MetalPieceParams {
                gem_end_offset_mm: 1.0,
                ..MetalPieceParams::default()
            },
        )
        .unwrap();
        let extent = |mesh: &Mesh| {
            mesh.vertices
                .iter()
                .map(|point| point[0])
                .fold(f64::NEG_INFINITY, f64::max)
        };
        assert!(extent(&extended.bodies[0]) > extent(&plain.bodies[0]));
    }

    #[test]
    fn a_row_jump_is_a_typed_discontinuity() {
        let mut stones = open_row().stones;
        stones[2].center[0] = 50.0;
        let row = GemRow::open(stones).unwrap();
        assert_eq!(
            check_row_continuity(&row).err(),
            Some(Error::Invalid("gem row discontinuity"))
        );
    }

    #[test]
    fn the_wall_handle_sits_one_half_wall_outside_the_offset() {
        let row = open_row();
        let params = MetalPieceParams::default();
        let offset = wall_offset_mm(&row, 0, &params).unwrap();
        assert!((offset - (1.0 + params.wall_mm * 0.5)).abs() < 1.0e-9);
        assert!((norm(wall_side(&row, 0).unwrap()) - 1.0).abs() < 1.0e-9);
    }

    #[test]
    fn phase1_tapered_row_varies_wall_offset_per_stone() {
        let row = GemRow::open(vec![
            GemStone::round("s0", [0.0, 0.0, 0.0], 4.0, [0.0, 0.0, 1.0]).unwrap(),
            GemStone::round("s1", [3.0, 0.0, 0.0], 2.0, [0.0, 0.0, 1.0]).unwrap(),
            GemStone::round("s2", [5.2, 0.0, 0.0], 1.2, [0.0, 0.0, 1.0]).unwrap(),
        ])
        .unwrap();
        let mut params = MetalPieceParams::default();
        params.mode = MetalPieceMode::Inside;
        params.gem_end_offset_mm = 0.0;
        let piece = build(&row, &params).unwrap();
        let large_y = piece.bodies[0]
            .vertices
            .iter()
            .filter(|v| v[0] < 0.5)
            .map(|v| v[1].abs())
            .fold(0.0_f64, f64::max);
        let small_y = piece.bodies[0]
            .vertices
            .iter()
            .filter(|v| v[0] > 4.7)
            .map(|v| v[1].abs())
            .fold(0.0_f64, f64::max);
        assert!(large_y > small_y + 0.8, "large={large_y} small={small_y}");
    }
}
