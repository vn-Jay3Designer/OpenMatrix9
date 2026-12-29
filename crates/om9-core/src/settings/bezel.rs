// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bezel Builder and the Scallop Bezel cutter (`OM9-L2-04-14`, manual pages 249-252 and 255).
//!
//! The Bezel Builder has the manual's three modes — `Bezel`, `Under Bezel` and `Gallery Rail` —
//! and builds a closed ring along the gem's girdle outline from one *edge profile*. The Scallop
//! Bezel (`gvBezelCutter`) builds the cutters used *with* the Bezel Builder; a cutter is committed
//! as its own body but is never counted as settings mass (the same cutter rule as the settings
//! mass owner).
//!
//! All geometry is portable safe Rust. The bezel section lives in the girdle frame: local `x` is
//! outward from the outline and local `y` is the girdle normal, so the same section sweeps the
//! whole girdle for every gem shape.
use crate::{
    Error, Result,
    geometry::{Mesh, Point3},
    settings::{
        MAX_INSTANCES, Station, add, dot, finite, inspect_solid, mul, outward,
        head::{GemGirdle, Profile, ProfileKind, profile_section},
        sub, unit,
    },
};

/// The shortest bezel height the manual allows.
pub const MIN_BEZEL_HEIGHT_MM: f64 = 0.1;
/// Minimum top/base thickness of a bezel.
pub const MIN_BEZEL_THICKNESS_MM: f64 = 0.1;
/// Minimum seat depth of the bezel seat.
pub const MIN_BEZEL_SEAT_MM: f64 = 0.02;
/// Upper bound of the scallop cutter count.
pub const MAX_SCALLOP_CUTTERS: u8 = 64;
/// Ring stations of the finger rail the boolean cuts with.

/// The finger rail the Boolean option subtracts from the bezel (manual page 251).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FingerRailParams {
    /// Rail profile name from the rail library.
    pub profile: String,
    /// Rail section size, mm.
    pub size_mm: f64,
    /// Radial offset from the bezel outer face, mm.
    pub offset_mm: f64,
    /// How far the rail descends over the bezel face, mm.
    pub height_mm: f64,
}

impl Default for FingerRailParams {
    fn default() -> Self {
        Self {
            profile: "Round".to_string(),
            size_mm: 0.35,
            offset_mm: 0.03,
            height_mm: 0.30,
        }
    }
}

impl FingerRailParams {
    pub fn validate(&self) -> Result<()> {
        profile_section(ProfileKind::Rail, &self.profile, None)?;
        if !self.size_mm.is_finite() || self.size_mm < MIN_BEZEL_THICKNESS_MM {
            return Err(Error::Invalid("finger rail size"));
        }
        if !self.offset_mm.is_finite() || self.offset_mm < 0.0 {
            return Err(Error::Invalid("finger rail offset"));
        }
        if !self.height_mm.is_finite() || self.height_mm < MIN_BEZEL_THICKNESS_MM {
            return Err(Error::Invalid("finger rail height"));
        }
        Ok(())
    }
}

/// The three Bezel Builder modes of the manual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BezelMode {
    Bezel,
    UnderBezel,
    GalleryRail,
}

impl BezelMode {
    pub const ALL: [Self; 3] = [Self::Bezel, Self::UnderBezel, Self::GalleryRail];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bezel => "Bezel",
            Self::UnderBezel => "Under Bezel",
            Self::GalleryRail => "Gallery Rail",
        }
    }

    pub fn from_tag(tag: &str) -> Result<Self> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "bezel" | "full" => Ok(Self::Bezel),
            "underbezel" | "under bezel" | "under" => Ok(Self::UnderBezel),
            "galleryrail" | "gallery rail" | "gallery" => Ok(Self::GalleryRail),
            _ => Err(Error::Invalid("bezel mode")),
        }
    }
}

/// The typed Bezel Builder parameters.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BezelParams {
    pub mode: BezelMode,
    pub edge_profile: String,
    /// Bezel height from the base to the girdle, mm.
    pub height_mm: f64,
    /// Thickness at the girdle, mm.
    pub top_mm: f64,
    /// Thickness at the base, mm.
    pub base_mm: f64,
    /// Rounded outer face bulge, mm; 0 keeps the straight edge profile.
    pub dome_mm: f64,
    /// Angle of the outer face from vertical, degrees.
    pub angle_deg: f64,
    /// Seat angle at the girdle, degrees.
    pub seat_angle_deg: f64,
    /// Depth of the seat under the girdle, mm.
    pub seat_depth_mm: f64,
    /// Radial length of the seat, mm.
    pub seat_length_mm: f64,
    /// Vertical placement of the whole bezel, mm (positive = up).
    pub placement_mm: f64,
    /// Overall scale, `0.05..=20.0`.
    pub scale: f64,
    pub chamfer_x_mm: f64,
    pub chamfer_z_mm: f64,
    /// Shear the rail/edge profile into a parallelogram (manual default ON).
    pub shear_rails: bool,
    /// Boolean away the part inside the finger rail (manual default ON).
    pub boolean: bool,
    /// The finger rail the boolean subtracts.
    #[serde(default)]
    pub finger_rail: FingerRailParams,
    /// An explicit edge section (unit box), e.g. a Bezier profile; overrides the mode section.
    #[serde(default)]
    pub section_points: Option<Vec<(f64, f64)>>,
}

impl Default for BezelParams {
    fn default() -> Self {
        Self {
            mode: BezelMode::Bezel,
            edge_profile: "Chamfer".to_string(),
            height_mm: 1.1,
            top_mm: 0.6,
            base_mm: 0.75,
            dome_mm: 0.0,
            angle_deg: 4.0,
            seat_angle_deg: 15.0,
            seat_depth_mm: 0.15,
            seat_length_mm: 0.12,
            placement_mm: 0.0,
            scale: 1.0,
            chamfer_x_mm: 0.12,
            chamfer_z_mm: 0.12,
            shear_rails: true,
            boolean: true,
            finger_rail: FingerRailParams::default(),
            section_points: None,
        }
    }
}

impl BezelParams {
    pub fn mode(mode: BezelMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        profile_section(ProfileKind::Edge, &self.edge_profile, self.section_points.as_deref())?;
        if !self.height_mm.is_finite() || self.height_mm < MIN_BEZEL_HEIGHT_MM {
            return Err(Error::Invalid("bezel height"));
        }
        if !self.top_mm.is_finite() || self.top_mm < MIN_BEZEL_THICKNESS_MM {
            return Err(Error::Invalid("bezel top thickness"));
        }
        if !self.base_mm.is_finite() || self.base_mm < MIN_BEZEL_THICKNESS_MM {
            return Err(Error::Invalid("bezel base thickness"));
        }
        if !self.dome_mm.is_finite() || self.dome_mm < 0.0 {
            return Err(Error::Invalid("bezel dome height"));
        }
        if !self.angle_deg.is_finite() || !(-45.0..=60.0).contains(&self.angle_deg) {
            return Err(Error::Invalid("bezel angle"));
        }
        if !self.seat_angle_deg.is_finite() || !(0.0..=89.0).contains(&self.seat_angle_deg) {
            return Err(Error::Invalid("bezel seat angle"));
        }
        if !self.seat_depth_mm.is_finite() || self.seat_depth_mm < 0.0 {
            return Err(Error::Invalid("bezel seat depth"));
        }
        if !self.seat_length_mm.is_finite()
            || self.seat_length_mm < 0.0
            || self.seat_length_mm > self.base_mm * 0.5
        {
            return Err(Error::Invalid("bezel seat length"));
        }
        if !self.placement_mm.is_finite() {
            return Err(Error::Invalid("bezel placement"));
        }
        if !self.scale.is_finite() || !(0.05..=20.0).contains(&self.scale) {
            return Err(Error::Invalid("bezel scale"));
        }
        if !self.chamfer_x_mm.is_finite() || !self.chamfer_z_mm.is_finite()
            || self.chamfer_x_mm < 0.0 || self.chamfer_z_mm < 0.0
        {
            return Err(Error::Invalid("bezel chamfer"));
        }
        if self.chamfer_x_mm > self.top_mm || self.chamfer_z_mm > self.height_mm {
            return Err(Error::Invalid("bezel chamfer"));
        }
        self.finger_rail.validate()?;
        if let Some(points) = &self.section_points {
            Profile::from_section("Bezier", points)?;
        }
        Ok(())
    }

    /// The effective height including scale, mm.
    pub fn effective_height_mm(&self) -> f64 {
        self.height_mm * self.scale
    }

    pub fn effective_top_mm(&self) -> f64 {
        self.top_mm * self.scale
    }

    pub fn effective_base_mm(&self) -> f64 {
        self.base_mm * self.scale
    }
}

/// A built bezel ring.
#[derive(Debug, Clone, PartialEq)]
pub struct BezelSetting {
    pub gem_id: String,
    pub mode: BezelMode,
    pub mesh: Mesh,
    pub volume_mm3: f64,
    /// The profile used, after scaling.
    pub section: Vec<(f64, f64)>,
    pub sheared: bool,
    pub summary: String,
}

/// Build the bezel ring along the girdle outline. `boolean` (on in the manual) takes away what
/// lies inside the finger rail, which is the ring's own finger size: the caller has the document
/// and does that with [`trim_to_finger_rail`]. A stone away from any ring keeps the whole bezel.
pub fn build(girdle: &GemGirdle, params: &BezelParams) -> Result<BezelSetting> {
    girdle.validate()?;
    params.validate()?;
    let section = section(girdle, params)?;
    let stations = girdle.ring_stations(BEZEL_STATIONS, 0.0)?;
    let mesh = crate::settings::sweep_section(&stations, &section, true)?;
    let report = inspect_solid(&mesh)?;
    let summary = format!(
        "Bezel {} on {}: {:.2} mm high, {:?} section",
        params.mode.label(),
        girdle.gem_id,
        params.effective_height_mm(),
        params.edge_profile
    );
    Ok(BezelSetting {
        gem_id: girdle.gem_id.clone(),
        mode: params.mode,
        mesh,
        volume_mm3: report.volume_mm3,
        section,
        sheared: params.shear_rails && params.angle_deg.abs() > 1.0e-9,
        summary,
    })
}

/// Trim an unnotched bezel ring cleanly against a circular document Ring Rail cylinder
/// (`rail_center`, `rail_axis`, `rail_radius_mm`). Returns `Ok(Some((mesh, volume_mm3)))`
/// when the cylinder actually removes metal from the bezel bottom; `Ok(None)` when they do
/// not intersect or the bezel is entirely inside the bore.
pub fn trim_to_finger_rail(
    girdle: &GemGirdle,
    params: &BezelParams,
    rail_center: Point3,
    rail_axis: Point3,
    rail_radius_mm: f64,
) -> Result<Option<(Mesh, f64)>> {
    girdle.validate()?;
    params.validate()?;
    finite(rail_center)?;
    let axis = unit(rail_axis)?;
    if !rail_radius_mm.is_finite() || rail_radius_mm <= 0.0 {
        return Err(Error::Invalid("finger rail radius"));
    }
    let plain_section = section(girdle, params)?;
    let stations = girdle.ring_stations(BEZEL_STATIONS, 0.0)?;
    let plain_mesh = crate::settings::sweep_section(&stations, &plain_section, true)?;
    let plain_vol = inspect_solid(&plain_mesh)?.volume_mm3;

    let z_top = plain_section
        .iter()
        .map(|p| p.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let z_bot = plain_section
        .iter()
        .map(|p| p.1)
        .fold(f64::INFINITY, f64::min);
    let span = z_top - z_bot;
    if !span.is_finite() || span <= 1.0e-6 {
        return Ok(None);
    }

    let perp = |v: Point3| sub(v, mul(axis, dot(v, axis)));
    let ring = plain_section.len();
    let mut vertices: Vec<Point3> = Vec::with_capacity(stations.len() * ring);
    let mut touched = false;
    for st in &stations {
        let b = perp(st.y);
        let bb = dot(b, b);
        for &(r, z) in &plain_section {
            let base_p = add(st.origin, mul(st.x, r));
            let a = perp(sub(base_p, rail_center));
            let ab = dot(a, b);
            let cc = dot(a, a) - rail_radius_mm * rail_radius_mm;
            let f_bot = bb * z_bot * z_bot + 2.0 * ab * z_bot + cc;
            let f_top = bb * z_top * z_top + 2.0 * ab * z_top + cc;
            let z_new = if bb > 1.0e-12 && f_bot < -1.0e-9 && f_top > 1.0e-9 {
                let disc = (ab * ab - bb * cc).max(0.0).sqrt();
                let z_cut = ((-ab + disc) / bb).clamp(z_bot, z_top - 0.1 * span);
                if z_cut > z_bot + 1.0e-6 {
                    touched = true;
                    z_cut + ((z - z_bot) / span) * (z_top - z_cut)
                } else {
                    z
                }
            } else {
                z
            };
            vertices.push(add(base_p, mul(st.y, z_new)));
        }
    }
    if !touched {
        return Ok(None);
    }

    let n_st = stations.len();
    let mut faces: Vec<Vec<u32>> = Vec::with_capacity(n_st * ring);
    for s in 0..n_st {
        let next_s = (s + 1) % n_st;
        for k in 0..ring {
            let next_k = (k + 1) % ring;
            faces.push(vec![
                (s * ring + k) as u32,
                (s * ring + next_k) as u32,
                (next_s * ring + next_k) as u32,
                (next_s * ring + k) as u32,
            ]);
        }
    }
    let mesh = outward(Mesh {
        vertices,
        faces,
        normals: Vec::new(),
        colors: Vec::new(),
        corner_uvs: Vec::new(),
    });
    let report = inspect_solid(&mesh)?;
    if !report.closed || report.volume_mm3 >= plain_vol - 1.0e-6 {
        return Ok(None);
    }
    Ok(Some((mesh, report.volume_mm3)))
}

/// The closed section `(radial, axial)` of the bezel, in mm, before sweeping. The finger rail of
/// the ring is cut from the swept body (`trim_to_finger_rail`), never from the section.
pub fn section(girdle: &GemGirdle, params: &BezelParams) -> Result<Vec<(f64, f64)>> {
    params.validate()?;
    let height = params.effective_height_mm();
    let top = params.effective_top_mm();
    let base = params.effective_base_mm();
    let seat = params.seat_length_mm.clamp(0.0, base * 0.5);
    let place = params.placement_mm;
    let profile_key = params.edge_profile.trim().to_ascii_lowercase();
    let seat_tilt = if params.seat_depth_mm > 1.0e-9 && params.seat_angle_deg > 1.0e-9 {
        (seat + params.seat_depth_mm * params.seat_angle_deg.to_radians().tan() * 0.25)
            .clamp(seat, base * 0.49)
    } else {
        seat
    };
    let mut points: Vec<(f64, f64)> = match &params.section_points {
        // A profile section is half-width (`0..=0.5` radial, `0..=1` axial) like the library,
        // so it scales to the full top thickness.
        Some(points) if !points.is_empty() => points
            .iter()
            .map(|(r, z)| (r * 2.0 * top, place - height + z * height))
            .collect(),
        _ => match params.mode {
            BezelMode::Bezel => {
                let slope = params.angle_deg.to_radians().tan();
                let mut points = Vec::with_capacity(12);
                match profile_key.as_str() {
                    "round" => {
                        let drop_h = (height * 0.35).min(top * 0.65);
                        let bulge = params.dome_mm * params.scale;
                        points.push((0.0, place));
                        points.push((top * 0.45, place));
                        points.push((top * 0.78, place - drop_h * 0.30));
                        points.push((top * 0.96, place - drop_h * 0.68));
                        points.push((top + bulge * 0.35, place - drop_h));
                        if bulge > 1.0e-9 {
                            points.push((top + bulge, place - height * 0.55));
                        }
                    }
                    "step" => {
                        let step_z = place - height * 0.42;
                        points.push((0.0, place));
                        points.push((top * 0.62, place));
                        points.push((top * 0.62, step_z));
                        points.push((top, step_z));
                        if params.dome_mm > 1.0e-9 {
                            points.push((top + params.dome_mm * params.scale, place - height * 0.70));
                        }
                    }
                    "knife" => {
                        points.push((0.0, place));
                        points.push((top * 0.35, place));
                        points.push((top + params.dome_mm * params.scale, place - height * 0.48));
                        points.push((top * 0.92, place - height * 0.75));
                    }
                    _ => {
                        points.push((0.0, place));
                        points.push((top - params.chamfer_x_mm * params.scale, place));
                        if params.chamfer_x_mm > 1.0e-9 || params.chamfer_z_mm > 1.0e-9 {
                            points.push((top, place - params.chamfer_z_mm * params.scale));
                        } else {
                            points.push((top, place));
                        }
                        if params.dome_mm > 1.0e-9 {
                            let d = params.dome_mm * params.scale;
                            points.push((top + d * 0.70, place - height * 0.30));
                            points.push((top + d, place - height * 0.50));
                            points.push((top + d * 0.70, place - height * 0.70));
                        }
                    }
                }
                points.push((base + slope * height, place - height));
                points.push((seat, place - height));
                if (seat_tilt - seat).abs() > 1.0e-9 {
                    points.push((seat_tilt, place - height + params.seat_depth_mm * 0.5));
                }
                points.push((0.0, place - height + params.seat_depth_mm));
                points
            }
            BezelMode::UnderBezel => {
                let shift = -girdle.girdle_bottom_mm;
                let mut points = vec![(0.0, shift + place), (top, shift + place)];
                if params.dome_mm > 1.0e-9 {
                    let d = params.dome_mm * params.scale;
                    points.push((top + d * 0.75, shift + place - height * 0.32));
                    points.push((top + d, shift + place - height * 0.52));
                    points.push((top + d * 0.75, shift + place - height * 0.72));
                }
                points.push((base, shift - height + place));
                points.push((seat, shift - height + place));
                if (seat_tilt - seat).abs() > 1.0e-9 {
                    points.push((seat_tilt, shift - height + params.seat_depth_mm * 0.5 + place));
                }
                points.push((0.0, shift - height + params.seat_depth_mm + place));
                points
            }
            BezelMode::GalleryRail => {
                // A rail band below the girdle: radial ring shaped by edge/rail profile.
                let rail = base.max(MIN_BEZEL_THICKNESS_MM);
                let shift = -girdle.girdle_bottom_mm - height + place;
                match profile_key.as_str() {
                    "round" => vec![
                        (0.0, shift),
                        (top * 0.70, shift),
                        (top, shift + rail * 0.5),
                        (top * 0.70, shift + rail),
                        (0.0, shift + rail),
                    ],
                    "step" => vec![
                        (0.0, shift),
                        (top, shift),
                        (top, shift + rail * 0.55),
                        (top * 0.65, shift + rail * 0.55),
                        (top * 0.65, shift + rail),
                        (0.0, shift + rail),
                    ],
                    "knife" => vec![
                        (0.0, shift),
                        (top * 0.65, shift + rail * 0.20),
                        (top, shift + rail * 0.50),
                        (top * 0.55, shift + rail),
                        (0.0, shift + rail),
                    ],
                    _ => vec![
                        (0.0, shift),
                        (top, shift),
                        (top, shift + rail),
                        (0.0, shift + rail),
                    ],
                }
            }
        },
    };
    if params.shear_rails && params.angle_deg.abs() > 1.0e-9 {
        let shear = params.angle_deg.to_radians().tan();
        let top_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        for point in &mut points {
            point.0 += shear * (top_y - point.1);
        }
    }
    if points.len() < 3 {
        return Err(Error::Invalid("bezel section"));
    }
    if points.iter().any(|(r, z)| !r.is_finite() || !z.is_finite() || *r < -1.0e-9) {
        return Err(Error::Invalid("bezel section"));
    }
    Ok(points)
}

/// The Scallop Bezel cutter parameters (manual page 255, `gvBezelCutter`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScallopParams {
    /// Edge profile of the cutter, from the same library as the bezel.
    pub profile: String,
    /// Number of cutters around the gem.
    pub count: u8,
    /// Pattern angle of the first cutter, degrees.
    pub angle_deg: f64,
    /// Offset of the cutter from the girdle outline, mm.
    pub offset_mm: f64,
    /// Radial depth of one cutter, mm.
    pub depth_mm: f64,
    /// An explicit cutter section (unit box), e.g. a Bezier profile.
    #[serde(default)]
    pub section_points: Option<Vec<(f64, f64)>>,
    /// The dimensional Bezel Cutter Builder (`OM9-L3-04-16-004`): when set, the cutters are the
    /// builder's tapered blocks instead of the swept edge profile. The manual documents the same
    /// `gvBezelCutter` command in the Cutters chapter, so the shared scallop owner carries both
    /// parameter contracts rather than a second command kernel.
    #[serde(default)]
    pub dims: Option<crate::cutters::bezel::BezelCutterDims>,
}

impl Default for ScallopParams {
    fn default() -> Self {
        Self {
            profile: "Round".to_string(),
            count: 12,
            angle_deg: 0.0,
            offset_mm: 0.05,
            depth_mm: 0.5,
            section_points: None,
            dims: None,
        }
    }
}

impl ScallopParams {
    /// The Bezel Cutter command's start: round cutters sized to the stone.
    pub fn for_girdle(girdle: &GemGirdle) -> Self {
        let dims = crate::cutters::bezel::BezelCutterDims::for_girdle(girdle);
        Self { count: dims.count, dims: Some(dims), ..Self::default() }
    }

    pub fn validate(&self) -> Result<()> {
        profile_section(ProfileKind::Edge, &self.profile, self.section_points.as_deref())?;
        if !(3..=MAX_SCALLOP_CUTTERS).contains(&self.count) {
            return Err(Error::Invalid("scallop count"));
        }
        if !self.angle_deg.is_finite() {
            return Err(Error::Invalid("scallop angle"));
        }
        if !self.offset_mm.is_finite() || self.offset_mm < 0.0 {
            return Err(Error::Invalid("scallop offset"));
        }
        if !self.depth_mm.is_finite() || self.depth_mm < MIN_BEZEL_THICKNESS_MM {
            return Err(Error::Invalid("scallop depth"));
        }
        if let Some(dims) = &self.dims {
            dims.validate()?;
        }
        Ok(())
    }
}

/// The built scallop cutters: one closed body per cutter, never part of the settings mass.
#[derive(Debug, Clone, PartialEq)]
pub struct ScallopSetting {
    pub gem_id: String,
    pub profile: String,
    pub offset_mm: f64,
    pub cutters: Vec<Mesh>,
    pub volumes_mm3: Vec<f64>,
    pub total_volume_mm3: f64,
}

impl ScallopSetting {
    pub fn count(&self) -> usize {
        self.cutters.len()
    }

    /// Scallop cutters are cutters: the mass owner excludes them.
    pub fn is_cutter(&self) -> bool {
        true
    }

    pub fn summary(&self) -> String {
        format!(
            "Scallop bezel cutters: {} x {:?} at {:.1} mm offset",
            self.cutters.len(),
            self.profile,
            self.offset_mm
        )
    }

}

/// Build the scallop cutters around the girdle outline.
pub fn build_scallop(girdle: &GemGirdle, params: &ScallopParams) -> Result<ScallopSetting> {
    girdle.validate()?;
    params.validate()?;
    let profile = profile_section(
        ProfileKind::Edge,
        &params.profile,
        params.section_points.as_deref(),
    )?;
    if let Some(dims) = &params.dims {
        // Dimensional Bezel Cutter Builder (`OM9-L3-04-16-004`): uses the shared Edge Profile.
        // `Round` is a round cutter; the other names give the section their edge.
        let shaped = params.section_points.is_some() || !params.profile.eq_ignore_ascii_case("Round");
        let set = crate::cutters::bezel::build_with_profile(girdle, dims, shaped.then_some(&profile.points[..]))?;
        return Ok(ScallopSetting {
            gem_id: girdle.gem_id.clone(),
            profile: format!("Bezel Cutter {} ({})", dims.position.label(), profile.name),
            offset_mm: dims.y_offset_mm,
            cutters: set.cutters,
            volumes_mm3: set.volumes_mm3,
            total_volume_mm3: set.total_volume_mm3,
        });
    }
    let count = params.count as usize;
    let mut cutters = Vec::with_capacity(count);
    let mut volumes = Vec::with_capacity(count);
    for index in 0..count {
        let fraction = index as f64 / count as f64 + params.angle_deg / 360.0;
        let point = girdle.point_at_fraction(fraction)?;
        let outward = girdle.outward_at(point)?;
        let base = crate::settings::add(point, crate::settings::mul(outward, params.offset_mm));
        let tangent = unit(crate::settings::cross(girdle.normal, outward))?;
        // The cutter is the edge profile extruded along the outline tangent: the section lives
        // in the (radial, axial) plane, so the sweep direction is perpendicular to it.
        let width = (girdle.outline_length_mm() / count as f64) * 0.6;
        let start = crate::settings::sub(base, crate::settings::mul(tangent, width * 0.5));
        let end = crate::settings::add(start, crate::settings::mul(tangent, width));
        let stations = [
            Station::new(start, outward, girdle.normal)?,
            Station::new(end, outward, girdle.normal)?,
        ];
        let section = profile.scaled(params.depth_mm, params.depth_mm)?;
        let mesh = crate::settings::sweep_section(&stations, &section, false)?;
        let report = inspect_solid(&mesh)?;
        cutters.push(mesh);
        volumes.push(report.volume_mm3);
    }
    let total = volumes.iter().sum();
    Ok(ScallopSetting {
        gem_id: girdle.gem_id.clone(),
        profile: params.profile.clone(),
        offset_mm: params.offset_mm,
        cutters,
        volumes_mm3: volumes,
        total_volume_mm3: total,
    })
}

/// The `Pull To Rail`-style clearance check shared by the bezel modes: no metal may sit inside
/// the gem surface below the girdle.
pub fn clearance(girdle: &GemGirdle, depth_mm: f64) -> f64 {
    let at_depth = girdle.surface_radius_at(-depth_mm);
    let outline = girdle.radius_mm();
    (outline - at_depth).max(0.0)
}

/// Distance from the gem axis, kept for callers that report the bezel placement.
pub fn axis_distance(girdle: &GemGirdle, point: [f64; 3]) -> f64 {
    let offset = sub(point, girdle.center);
    let axial = crate::settings::dot(offset, girdle.normal);
    crate::settings::norm(sub(offset, crate::settings::mul(girdle.normal, axial)))
}

/// The number of stations used per bezel ring; fixed so a rebuild is deterministic.
pub const BEZEL_STATIONS: usize = 128;

/// The highest number of cutters a scallop pattern may ask for.
pub fn scallop_budget(count: usize) -> Result<usize> {
    if count == 0 || count > MAX_INSTANCES {
        return Err(Error::Budget("scallop cutters"));
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_gem() -> GemGirdle {
        GemGirdle::round("gem:b1", [0.0, 0.0, 0.0], 6.0, [0.0, 0.0, 1.0]).expect("gem")
    }

    #[test]
    fn the_three_modes_build_a_closed_ring() {
        let girdle = round_gem();
        for mode in BezelMode::ALL {
            let params = BezelParams::mode(mode);
            let bezel = build(&girdle, &params).expect("bezel");
            assert_eq!(bezel.mode, mode);
            assert!(bezel.volume_mm3 > 0.0, "{mode:?} volume");
            assert!(inspect_solid(&bezel.mesh).expect("closed").closed);
            assert!(bezel.summary.contains(mode.label()));
        }
    }

    #[test]
    fn the_edge_profile_is_read_from_the_library() {
        let girdle = round_gem();
        let mut params = BezelParams::default();
        params.edge_profile = "Nonexistent".to_string();
        let error = build(&girdle, &params).expect_err("profile");
        assert!(format!("{error:?}").contains("edge profile"));
        for name in ["Chamfer", "Round", "Step", "Knife"] {
            params.edge_profile = name.to_string();
            assert!(build(&girdle, &params).is_ok(), "{name}");
        }
    }

    #[test]
    fn the_boolean_cuts_only_what_lies_inside_the_finger_rail() {
        let girdle = round_gem();
        let params = BezelParams::default();
        let plain = build(&girdle, &BezelParams { boolean: false, ..params.clone() }).expect("plain bezel");
        let bezel = build(&girdle, &params).expect("bezel");
        assert_eq!(bezel.mesh, plain.mesh, "a bezel is whole until a finger rail reaches it");
        // The finger runs under the stone, across its table axis.
        let reach = -bezel.section.iter().map(|point| point.1).fold(f64::INFINITY, f64::min);
        let cut = trim_to_finger_rail(&girdle, &params, [0.0, 0.0, -9.0 - reach * 0.5], [0.0, 1.0, 0.0], 9.0)
            .expect("trim").expect("the rail reaches the bezel");
        assert!(cut.1 < plain.volume_mm3);
        assert!(inspect_solid(&cut.0).expect("closed").closed);
        assert!(trim_to_finger_rail(&girdle, &params, [0.0, 0.0, -30.0], [0.0, 1.0, 0.0], 9.0).expect("trim").is_none());
    }

    #[test]
    fn the_finger_rail_is_validated_by_name() {
        let girdle = round_gem();
        let mut params = BezelParams::default();
        params.finger_rail.profile = "NotARail".to_string();
        let error = build(&girdle, &params).expect_err("finger rail profile");
        assert!(format!("{error:?}").contains("rail profile"));
        params.finger_rail.profile = "Square".to_string();
        params.finger_rail.size_mm = 0.01;
        assert!(format!("{:?}", build(&girdle, &params).unwrap_err()).contains("finger rail size"));
    }

    #[test]
    fn a_bezier_section_replaces_the_mode_section() {
        let girdle = round_gem();
        let mut params = BezelParams::default();
        params.boolean = false;
        let plain = build(&girdle, &params).expect("plain");
        let section = Profile::from_bezier(
            "Bezier",
            &[(0.0, 0.0), (1.0, 0.15), (1.0, 0.85), (0.55, 1.0), (0.0, 1.0)],
            40,
        )
        .expect("bezier");
        params.section_points = Some(section.points.clone());
        let bezier = build(&girdle, &params).expect("bezier bezel");
        assert_eq!(bezier.section.len(), section.points.len());
        assert!((bezier.volume_mm3 - plain.volume_mm3).abs() > 1.0e-6);
        // An explicit section is validated like a profile.
        params.section_points = Some(vec![(0.0, 0.0), (0.0, 0.0)]);
        assert!(build(&girdle, &params).is_err());
    }

    #[test]
    fn the_scallop_takes_an_explicit_section() {
        let girdle = round_gem();
        let mut params = ScallopParams::default();
        let plain = build_scallop(&girdle, &params).expect("plain scallop");
        let section = Profile::from_bezier("Bezier", &[(0.0, 0.0), (1.0, 0.5), (0.0, 1.0)], 24)
            .expect("bezier");
        params.section_points = Some(section.points.clone());
        let custom = build_scallop(&girdle, &params).expect("custom scallop");
        assert_eq!(custom.count(), plain.count());
        assert!((custom.total_volume_mm3 - plain.total_volume_mm3).abs() > 1.0e-9);
    }

    #[test]
    fn shear_turns_the_section_into_a_parallelogram() {
        let girdle = round_gem();
        let mut params = BezelParams::default();
        params.angle_deg = 15.0;
        params.shear_rails = true;
        let sheared = section(&girdle, &params).expect("section");
        params.shear_rails = false;
        let upright = section(&girdle, &params).expect("section");
        let sheared_top = sheared.iter().map(|p| p.0).fold(0.0_f64, f64::max);
        let upright_top = upright.iter().map(|p| p.0).fold(0.0_f64, f64::max);
        assert!((sheared_top - upright_top).abs() > 1.0e-6);
        let bezel = build(&girdle, &params).expect("bezel");
        assert!(!bezel.sheared);
    }

    #[test]
    fn the_under_bezel_and_gallery_rail_sit_below_the_girdle() {
        let girdle = round_gem();
        for mode in [BezelMode::UnderBezel, BezelMode::GalleryRail] {
            let params = BezelParams::mode(mode);
            let bezel = build(&girdle, &params).expect("bezel");
            let lowest = bezel.mesh.vertices.iter().map(|v| v[2]).fold(f64::INFINITY, f64::min);
            assert!(lowest < -girdle.girdle_bottom_mm, "{mode:?} sits below the girdle");
        }
    }

    #[test]
    fn scallop_builds_one_closed_cutter_per_position() {
        let girdle = round_gem();
        let params = ScallopParams::default();
        let scallop = build_scallop(&girdle, &params).expect("scallop");
        assert_eq!(scallop.count(), 12);
        assert!(scallop.is_cutter());
        assert!(scallop.total_volume_mm3 > 0.0);
        assert!(scallop.cutters.iter().all(|mesh| inspect_solid(mesh).is_ok()));
        assert!(scallop.summary().contains("Scallop bezel cutters: 12"));
        let mut bad = ScallopParams::default();
        bad.count = 200;
        assert!(build_scallop(&girdle, &bad).is_err());
        bad.count = 12;
        bad.profile = "NotAProfile".to_string();
        assert!(format!("{:?}", build_scallop(&girdle, &bad).unwrap_err()).contains("edge profile"));
    }

    #[test]
    fn the_clearance_report_measures_the_pavilion_cone() {
        let girdle = round_gem();
        let deep = clearance(&girdle, 1.0);
        let shallow = clearance(&girdle, 0.1);
        assert!(deep > shallow);
        assert!(deep > 0.5);
    }

    #[test]
    fn phase1_bezel_profiles_seat_angle_and_under_dome_shape_section() {
        let girdle = round_gem();
        let chamfer = build(&girdle, &BezelParams::default()).expect("chamfer");
        for profile in ["Round", "Step", "Knife"] {
            let mut p = BezelParams::default();
            p.edge_profile = profile.to_owned();
            p.seat_angle_deg = 45.0;
            let built = build(&girdle, &p).expect(profile);
            assert!(inspect_solid(&built.mesh).expect("closed").volume_mm3 > 0.0);
            assert!((built.volume_mm3 - chamfer.volume_mm3).abs() > 1.0e-4);

            let mut gr = BezelParams::mode(BezelMode::GalleryRail);
            gr.edge_profile = profile.to_owned();
            let gr_built = build(&girdle, &gr).expect("gallery rail");
            assert!(inspect_solid(&gr_built.mesh).expect("closed").volume_mm3 > 0.0);
        }
        let mut under = BezelParams::mode(BezelMode::UnderBezel);
        let plain_under = build(&girdle, &under).expect("plain under");
        under.dome_mm = 0.25;
        let domed_under = build(&girdle, &under).expect("domed under");
        assert!(domed_under.volume_mm3 > plain_under.volume_mm3);
    }
}
