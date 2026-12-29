// SPDX-License-Identifier: LGPL-2.1-or-later
//! Head Builder (`OM9-L2-04-14`): the basket/half-bezel head around one gem, its gallery rails
//! and the per-level element edits, plus the girdle seat frames and the rebuild/validity report
//! that the Bezel Builder shares.
//!
//! The manual (`matrix_8_manual_book2.pdf`, Head Builder, printed pages 468-474) fixes the
//! controls: one gem in the builder, a **prong profile** shape with a toggle to the **half-bezel**
//! shape, a **rail profile**, a prong count that depends on the gem shape, `Height Above Girdle`,
//! `Head Drop`, `Head Angle X`, `Top Angle`, `Prong Size`, `Prong Nudge`, `Prong Angle`, rail
//! count/drop/size and four edit levels (*Overall*, grouped prongs/rails, grouped ends, individual
//! elements). Everything is expressed in the gem's girdle frame: the girdle outline is the common
//! spine for the prongs, the rails, the half-bezel band and the bezel.
//!
//! This module is portable safe Rust; it never writes the document and never assumes a kernel
//! handle. The OCCT adapter converts a [`Mesh`] to a B-Rep on the host side after
//! [`inspect_solid`] has accepted it.
use crate::{
    Error, Result,
    gem::{self, GemShape, GemSpec},
    geometry::{Mesh, Point3, Transform, finite},
    settings::{
        Frame, MAX_INSTANCES, REVOLVE_SEGMENTS, Station, inspect_solid, norm, triangulate_mesh,
        unit,
    },
};

/// The shortest head height the manual allows above the girdle.
pub const MIN_HEAD_HEIGHT_MM: f64 = 0.1;
/// A prong or rail thinner than this collapses at document tolerance.
pub const MIN_HEAD_ELEMENT_MM: f64 = 0.05;
/// The default outer overlap of a prong on the stone: the manual states 10 %.
pub const DEFAULT_HEAD_NUDGE: f64 = 0.10;
/// Upper bound of the prong count of one head.
pub const MAX_HEAD_PRONGS: u8 = 24;
/// Upper bound of the gallery rails of one head.
pub const MAX_HEAD_RAILS: u8 = 4;

/// The girdle spine of one gem, in world space: a closed outline plus the local height profile
/// the settings must stay out of.
#[derive(Debug, Clone, PartialEq)]
pub struct GemGirdle {
    pub gem_id: String,
    /// Girdle centre (mid-height), in mm.
    pub center: Point3,
    /// Girdle plane normal pointing to the table side, unit.
    pub normal: Point3,
    /// The stone's own X direction, the datum of the prong angles.
    pub east: Point3,
    /// Girdle outline in world space, closed (the first point is not repeated).
    pub outline: Vec<Point3>,
    /// Top of the girdle band above [`Self::center`], in mm (positive).
    pub girdle_top_mm: f64,
    /// Bottom of the girdle band below [`Self::center`], in mm (positive).
    pub girdle_bottom_mm: f64,
    pub crown_height_mm: f64,
    pub pavilion_depth_mm: f64,
    /// `(radius, axial)` profile in gem local coordinates, culet first and table last.
    pub profile: Vec<[f64; 2]>,
}

impl GemGirdle {
    /// Place a gem spec through its document transform.
    pub fn from_spec(spec: &GemSpec, placement: &Transform) -> Result<Self> {
        placement.validate()?;
        let mut local = gem::girdle_outline(spec)?;
        // The first brilliant facet is offset from the long axis. Keep an
        // oval head's angular datum on +X even when its facet layout changes.
        if spec.shape == GemShape::Oval
            && let Some((start, _)) = local.iter().enumerate()
                .max_by(|(_, a), (_, b)| a[0].total_cmp(&b[0]))
        {
            local.rotate_left(start);
        }
        let center = placement.point([0.0, 0.0, 0.0])?;
        let normal = unit(crate::settings::sub(placement.point([0.0, 0.0, 1.0])?, center))?;
        let east = unit(crate::settings::sub(placement.point([1.0, 0.0, 0.0])?, center))?;
        let outline = local
            .into_iter()
            .map(|point| placement.point(point))
            .collect::<Result<Vec<_>>>()?;
        let profile = gem::profile_points(spec)?;
        let girdle = Self {
            gem_id: format!("gem:{}", spec.shape.tag()),
            center,
            normal,
            east,
            outline,
            girdle_top_mm: spec.girdle_mm * 0.5,
            girdle_bottom_mm: spec.girdle_mm * 0.5,
            crown_height_mm: spec.crown_height_mm,
            pavilion_depth_mm: spec.pavilion_depth_mm,
            profile,
        };
        girdle.validate()?;
        Ok(girdle)
    }

    /// A round girdle, the shape every Head Builder mode supports.
    pub fn round(
        gem_id: impl Into<String>,
        center: Point3,
        diameter_mm: f64,
        normal: Point3,
    ) -> Result<Self> {
        if !diameter_mm.is_finite() || diameter_mm <= 0.0 {
            return Err(Error::Invalid("gem diameter"));
        }
        finite(center)?;
        let normal = unit(normal)?;
        let radius = diameter_mm * 0.5;
        let segments = 64usize;
        let frame = Frame::from_axis(center, normal, [1.0, 0.0, 0.0])?;
        let east = frame.x;
        let outline = (0..segments)
            .map(|index| {
                let theta = std::f64::consts::TAU * index as f64 / segments as f64;
                frame.point([radius * theta.cos(), radius * theta.sin(), 0.0])
            })
            .collect::<Result<Vec<_>>>()?;
        let girdle = 0.2_f64.min(radius * 0.05);
        let girdle_half = girdle * 0.5;
        let pavilion = radius * 0.8;
        let profile = vec![
            [0.0, -girdle_half - pavilion],
            [radius, -girdle_half],
            [radius, girdle_half],
            [radius * 0.55, girdle_half + radius * 0.35],
            [0.0, girdle_half + radius * 0.35],
        ];
        let girdle = Self {
            gem_id: gem_id.into(),
            center,
            normal,
            east,
            outline,
            girdle_top_mm: girdle_half,
            girdle_bottom_mm: girdle_half,
            crown_height_mm: radius * 0.35,
            pavilion_depth_mm: pavilion,
            profile,
        };
        girdle.validate()?;
        Ok(girdle)
    }

    pub fn validate(&self) -> Result<()> {
        if self.gem_id.trim().is_empty() {
            return Err(Error::Missing("gem id"));
        }
        finite(self.center)?;
        unit(self.normal)?;
        if self.outline.len() < 3 {
            return Err(Error::Invalid("gem girdle outline"));
        }
        for point in &self.outline {
            finite(*point)?;
            let plane = crate::settings::dot(crate::settings::sub(*point, self.center), self.normal);
            if plane.abs() > 1.0e-6 {
                return Err(Error::Invalid("gem girdle plane"));
            }
        }
        if !self.girdle_top_mm.is_finite()
            || !self.girdle_bottom_mm.is_finite()
            || !self.crown_height_mm.is_finite()
            || !self.pavilion_depth_mm.is_finite()
            || self.pavilion_depth_mm <= 0.0
        {
            return Err(Error::Invalid("gem girdle height"));
        }
        if self.profile.len() < 3 {
            return Err(Error::Invalid("gem profile"));
        }
        Ok(())
    }

    /// Shortest girdle half-width, measured over the outline vertices **and** the edge midpoints:
    /// a faceted outline is inscribed in its profile circle, so the metal may touch the inscribed
    /// radius but not the circumscribed one.
    pub fn radius_mm(&self) -> f64 {
        let mut smallest = f64::INFINITY;
        let count = self.outline.len();
        let radial = |point: Point3| {
            let offset = crate::settings::sub(point, self.center);
            let in_plane = crate::settings::sub(
                offset,
                crate::settings::mul(self.normal, crate::settings::dot(offset, self.normal)),
            );
            norm(in_plane)
        };
        for index in 0..count {
            let next = (index + 1) % count;
            smallest = smallest.min(radial(self.outline[index]));
            smallest = smallest.min(radial(crate::settings::lerp(
                self.outline[index],
                self.outline[next],
                0.5,
            )));
        }
        if smallest.is_finite() { smallest } else { 0.0 }
    }

    /// The factor between the gem profile's widest radius and the actual girdle outline. A
    /// faceted outline is inscribed in the profile circle, so the metal may sit on the inscribed
    /// radius without entering the stone.
    fn profile_scale(&self) -> f64 {
        let widest = self
            .profile
            .iter()
            .map(|point| point[0])
            .fold(0.0_f64, f64::max);
        let inset = self.radius_mm();
        if widest > 1.0e-9 && inset > 0.0 {
            (inset / widest).min(1.0)
        } else {
            1.0
        }
    }

    /// Radius of the gem surface at a local axial height (mm, girdle mid-plane = 0).
    pub fn surface_radius_at(&self, axial_mm: f64) -> f64 {
        self.surface_radius_raw(axial_mm) * self.profile_scale()
    }

    fn surface_radius_raw(&self, axial_mm: f64) -> f64 {
        if !axial_mm.is_finite() || self.profile.len() < 2 {
            return 0.0;
        }
        let mut sorted = self.profile.clone();
        sorted.sort_by(|a, b| a[1].partial_cmp(&b[1]).unwrap_or(std::cmp::Ordering::Equal));
        if axial_mm <= sorted[0][1] || axial_mm >= sorted[sorted.len() - 1][1] {
            return if axial_mm < sorted[0][1] { 0.0 } else { sorted[sorted.len() - 1][0] };
        }
        for pair in sorted.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if axial_mm >= a[1] && axial_mm <= b[1] {
                let span = b[1] - a[1];
                if span.abs() <= 1.0e-12 {
                    return a[0].max(b[0]);
                }
                let t = (axial_mm - a[1]) / span;
                return a[0] + (b[0] - a[0]) * t;
            }
        }
        sorted[sorted.len() - 1][0]
    }

    /// The culet height below the girdle mid-plane.
    pub fn culet_mm(&self) -> f64 {
        self.profile
            .iter()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min)
    }

    /// Total girdle outline length, in mm.
    pub fn outline_length_mm(&self) -> f64 {
        let count = self.outline.len();
        (0..count)
            .map(|index| {
                let next = (index + 1) % count;
                norm(crate::settings::sub(self.outline[next], self.outline[index]))
            })
            .sum()
    }

    /// Point at a fraction of the outline length, `0.0..1.0`.
    pub fn point_at_fraction(&self, fraction: f64) -> Result<Point3> {
        let length = self.outline_length_mm();
        if self.outline.len() < 3 || !length.is_finite() || length <= 1.0e-12 || !fraction.is_finite() {
            return Err(Error::Invalid("gem girdle outline"));
        }
        // The exact place along the outline, so that the places of a pattern are evenly spread.
        let mut left = fraction.rem_euclid(1.0) * length;
        for (index, a) in self.outline.iter().enumerate() {
            let b = self.outline[(index + 1) % self.outline.len()];
            let span = norm(crate::settings::sub(b, *a));
            if left <= span && span > 1.0e-12 {
                return Ok(crate::settings::lerp(*a, b, left / span));
            }
            left -= span;
        }
        Ok(self.outline[0])
    }

    /// Outward in-plane unit direction at an outline point.
    pub fn outward_at(&self, point: Point3) -> Result<Point3> {
        let offset = crate::settings::sub(point, self.center);
        let in_plane = crate::settings::sub(offset, crate::settings::mul(self.normal, crate::settings::dot(offset, self.normal)));
        unit(in_plane)
    }

    /// A closed ring of sweep stations around the outline at `outward_offset_mm`.
    pub fn ring_stations(&self, count: usize, outward_offset_mm: f64) -> Result<Vec<Station>> {
        if !(3..=MAX_INSTANCES).contains(&count) {
            return Err(Error::Invalid("head ring stations"));
        }
        let samples = sample_outline(&self.outline, count)?;
        samples
            .into_iter()
            .map(|point| {
                let outward = self.outward_at(point)?;
                let origin = crate::settings::add(point, crate::settings::mul(outward, outward_offset_mm));
                Station::new(origin, outward, self.normal)
            })
            .collect()
    }

    /// An open run of sweep stations between two outline fractions.
    pub fn arc_stations(
        &self,
        start: f64,
        end: f64,
        count: usize,
        outward_offset_mm: f64,
    ) -> Result<Vec<Station>> {
        if !(2..=MAX_INSTANCES).contains(&count) {
            return Err(Error::Invalid("head arc stations"));
        }
        if !start.is_finite() || !end.is_finite() || (end - start).abs() <= 1.0e-9 {
            return Err(Error::Invalid("head bezel arc"));
        }
        let samples = sample_outline(&self.outline, sample_budget(&self.outline, 256))?;
        let length = self.outline_length_mm();
        let mut stations = Vec::with_capacity(count);
        for index in 0..count {
            let t = index as f64 / (count - 1) as f64;
            let fraction = start + (end - start) * t;
            let target = fraction.rem_euclid(1.0) * length;
            let point = point_at_length(&samples, target)?;
            let outward = self.outward_at(point)?;
            let origin = crate::settings::add(point, crate::settings::mul(outward, outward_offset_mm));
            stations.push(Station::new(origin, outward, self.normal)?);
        }
        Ok(stations)
    }
}

/// The three per-module profile libraries of the manual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    Prong,
    Rail,
    Edge,
}

impl ProfileKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Prong => "Prong Profile",
            Self::Rail => "Rail Profile",
            Self::Edge => "Edge Profile",
        }
    }
}

/// One library profile: a closed section in unit coordinates, radial `0..=1` and axial `0..=1`.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub name: String,
    pub points: Vec<(f64, f64)>,
}

impl Profile {
    pub fn width(&self) -> f64 {
        self.points.iter().map(|p| p.0).fold(0.0, f64::max)
    }

    pub fn height(&self) -> f64 {
        self.points.iter().map(|p| p.1).fold(0.0, f64::max)
    }

    /// A profile is usable only when it is finite, closed as a section polygon and has a
    /// positive width and height.
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::Missing("profile name"));
        }
        if self.points.len() < 3 {
            return Err(Error::Invalid("profile points"));
        }
        for (r, z) in &self.points {
            if !r.is_finite() || !z.is_finite() || *r < -1.0e-9 {
                return Err(Error::Invalid("profile point"));
            }
        }
        if self.width() <= 1.0e-9 || self.height() <= 1.0e-9 {
            return Err(Error::Invalid("profile size"));
        }
        Ok(())
    }

    /// Scale the unit profile into millimetres.
    pub fn scaled(&self, width_mm: f64, height_mm: f64) -> Result<Vec<(f64, f64)>> {
        self.validate()?;
        if !width_mm.is_finite() || !height_mm.is_finite() || width_mm <= 0.0 || height_mm <= 0.0 {
            return Err(Error::Invalid("profile scale"));
        }
        Ok(self
            .points
            .iter()
            .map(|(r, z)| (r * width_mm, z * height_mm))
            .collect())
    }

    /// Take an explicit section as a profile. The payload carries the exact points, so a user
    /// (Bezier) profile rebuilds without needing a session library.
    pub fn from_section(name: &str, points: &[(f64, f64)]) -> Result<Profile> {
        let profile = Profile {
            name: name.trim().to_owned(),
            points: points.to_vec(),
        };
        profile.validate()?;
        Ok(profile)
    }

    /// Sample a closed cubic Bezier through `control` into a unit section. This is the data path
    /// of the manual's editable profile library: a Bezier profile editor (UI owner) writes the
    /// control polygon, and the sampled section keeps the builder deterministic and portable.
    pub fn from_bezier(name: &str, control: &[(f64, f64)], samples: usize) -> Result<Profile> {
        if !(3..=64).contains(&control.len()) {
            return Err(Error::Invalid("profile bezier control"));
        }
        if !(8..=512).contains(&samples) {
            return Err(Error::Invalid("profile bezier samples"));
        }
        if control
            .iter()
            .any(|(r, z)| !r.is_finite() || !z.is_finite() || *r < -1.0e-9)
        {
            return Err(Error::Invalid("profile bezier point"));
        }
        let count = control.len();
        let per_segment = (samples / count).max(2);
        let mut points = Vec::with_capacity(per_segment * count);
        for index in 0..count {
            let p0 = control[(index + count - 1) % count];
            let p1 = control[index];
            let p2 = control[(index + 1) % count];
            let p3 = control[(index + 2) % count];
            let b1 = (
                p1.0 + (p2.0 - p0.0) / 6.0,
                p1.1 + (p2.1 - p0.1) / 6.0,
            );
            let b2 = (
                p2.0 - (p3.0 - p1.0) / 6.0,
                p2.1 - (p3.1 - p1.1) / 6.0,
            );
            for step in 0..per_segment {
                let t = step as f64 / per_segment as f64;
                points.push(bezier_point(p1, b1, b2, p2, t));
            }
        }
        if points.len() > 512 {
            return Err(Error::Invalid("profile bezier samples"));
        }
        let min_r = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let max_r = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
        let min_z = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let max_z = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        if (max_r - min_r) <= 1.0e-9 || (max_z - min_z) <= 1.0e-9 {
            return Err(Error::Invalid("profile bezier size"));
        }
        let points: Vec<(f64, f64)> = points
            .into_iter()
            .map(|(r, z)| {
                (
                    (r - min_r) / (max_r - min_r),
                    (z - min_z) / (max_z - min_z),
                )
            })
            .collect();
        Profile::from_section(name, &points)
    }
}

fn bezier_point(
    p1: (f64, f64),
    b1: (f64, f64),
    b2: (f64, f64),
    p2: (f64, f64),
    t: f64,
) -> (f64, f64) {
    let u = 1.0 - t;
    let w0 = u * u * u;
    let w1 = 3.0 * u * u * t;
    let w2 = 3.0 * u * t * t;
    let w3 = t * t * t;
    (
        w0 * p1.0 + w1 * b1.0 + w2 * b2.0 + w3 * p2.0,
        w0 * p1.1 + w1 * b1.1 + w2 * b2.1 + w3 * p2.1,
    )
}

/// A flat inner side and a round outer side.
const HALF_ROUND: &[(f64, f64)] = &[
    (0.0, 0.0), (0.4, 0.0), (0.5553, 0.0170), (0.7, 0.0670), (0.8243, 0.1464), (0.9196, 0.25), (0.9796, 0.3706),
    (1.0, 0.5), (0.9796, 0.6294), (0.9196, 0.75), (0.8243, 0.8536), (0.7, 0.9330), (0.5553, 0.9830), (0.4, 1.0), (0.0, 1.0),
];

fn round_section() -> Vec<(f64, f64)> {
    (0..REVOLVE_SEGMENTS)
        .map(|k| {
            let (s, c) = (std::f64::consts::TAU * k as f64 / REVOLVE_SEGMENTS as f64).sin_cos();
            (0.5 + 0.5 * c, 0.5 + 0.5 * s)
        })
        .collect()
}

/// The read-only built-in profile library (the manual's "profile library" is editable; OM9
/// exposes the built-ins plus user records through the same typed list).
pub struct ProfileLibrary;

impl ProfileLibrary {
    pub fn builtin(kind: ProfileKind) -> Vec<Profile> {
        let points: &[(&str, &[(f64, f64)])] = match kind {
            // Prong and rail sections seen along the prong or rail: `1` is the outer side.
            ProfileKind::Prong => &[
                ("Round", &[]),
                ("Square", &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]),
                ("HalfRound", HALF_ROUND),
                ("Pointed", &[(0.0, 0.5), (1.0, 0.0), (1.0, 1.0)]),
                ("Knife", &[(0.0, 0.0), (0.45, 0.0), (1.0, 0.5), (0.45, 1.0), (0.0, 1.0)]),
            ],
            ProfileKind::Rail => &[
                ("Round", &[]),
                ("Square", &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]),
                ("HalfRound", HALF_ROUND),
                ("Bead", &[(0.0, 0.0), (0.6, 0.0), (1.0, 0.35), (1.0, 0.65), (0.6, 1.0), (0.0, 1.0)]),
            ],
            ProfileKind::Edge => &[
                ("Chamfer", &[(0.0, 0.0), (1.0, 0.0), (1.0, 0.3), (0.3, 1.0), (0.0, 1.0)]),
                ("Round", &[(0.0, 0.0), (1.0, 0.0), (1.0, 0.5), (0.6, 0.9), (0.0, 1.0)]),
                ("Step", &[(0.0, 0.0), (1.0, 0.0), (1.0, 0.45), (0.62, 0.45), (0.62, 1.0), (0.0, 1.0)]),
                ("Knife", &[(0.0, 0.0), (1.0, 0.5), (1.0, 0.75), (0.0, 1.0)]),
            ],
        };
        points
            .iter()
            .map(|(name, points)| Profile {
                name: (*name).to_string(),
                points: if points.is_empty() { round_section() } else { points.to_vec() },
            })
            .collect()
    }

    pub fn find(kind: ProfileKind, name: &str) -> Result<Profile> {
        let mut wanted = name.trim().to_ascii_lowercase();
        // Names of files made before the sections became cross-sections.
        if kind == ProfileKind::Prong {
            match wanted.as_str() {
                "flat" => wanted = "square".to_owned(),
                "cannon" | "dome" => wanted = "round".to_owned(),
                _ => {}
            }
        }
        Self::builtin(kind)
            .into_iter()
            .find(|profile| profile.name.to_ascii_lowercase() == wanted)
            .ok_or(Error::Invalid(match kind {
                ProfileKind::Prong => "prong profile",
                ProfileKind::Rail => "rail profile",
                ProfileKind::Edge => "edge profile",
            }))
    }
}

/// Resolve a profile by name, or take the explicit section the parameters carry. An explicit
/// section is how a user-edited (Bezier) profile reaches the builder and the payload.
pub fn profile_section(
    kind: ProfileKind,
    name: &str,
    section: Option<&[(f64, f64)]>,
) -> Result<Profile> {
    match section {
        Some(points) if !points.is_empty() => {
            let label = if name.trim().is_empty() {
                "Bezier"
            } else {
                name
            };
            Profile::from_section(label, points)
        }
        _ => ProfileLibrary::find(kind, name),
    }
}

/// The Head Builder shape: a prong basket or the half-bezel band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadMode {
    Basket,
    HalfBezel,
}

impl HeadMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Basket => "Basket",
            Self::HalfBezel => "Half Bezel",
        }
    }
}

/// Prongs that follow the edge of the stone instead of a prong profile.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HalfBezelParams {
    /// How far one prong reaches around the stone, degrees; the manual calls it the prong
    /// circumference.
    pub span_deg: f64,
}

impl Default for HalfBezelParams {
    fn default() -> Self {
        Self { span_deg: 30.0 }
    }
}

/// The typed Head Builder parameters, level 1 of the manual.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProngEnd {
    pub x_mm: Option<f64>,
    pub y_mm: Option<f64>,
    pub radial_mm: f64,
    pub angle_deg: f64,
}

impl ProngEnd {
    /// Rotate a local edit direction around the girdle normal.
    pub fn direction(&self, axis: Point3, vector: Point3) -> Point3 {
        use crate::settings::{add,cross,dot,mul};
        let (s,c)=self.angle_deg.to_radians().sin_cos();
        add(mul(vector,c),add(mul(cross(axis,vector),s),mul(axis,dot(axis,vector)*(1.-c))))
    }

    /// Position of a prong endpoint after its independent nudge and rotation.
    pub fn point(&self, g:&GemGirdle, at:Point3, radial:Point3) -> Point3 {
        use crate::settings::{add,mul,sub};
        add(g.center,self.direction(g.normal,sub(add(at,mul(radial,self.radial_mm)),g.center)))
    }
}

#[derive(Debug,Clone,Copy,Default,PartialEq,serde::Serialize,serde::Deserialize)]
pub struct RailDimensions {
    pub x_mm:Option<f64>,
    pub y_mm:Option<f64>,
    pub offset_mm:Option<f64>,
    pub drop_mm:Option<f64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HeadParams {
    #[serde(default, skip_serializing_if="std::collections::BTreeMap::is_empty")]
    pub prong_ends: std::collections::BTreeMap<usize,[ProngEnd;2]>,
    #[serde(default, skip_serializing_if="std::collections::BTreeMap::is_empty")]
    pub rail_dims: std::collections::BTreeMap<usize,RailDimensions>,
    pub mode: HeadMode,
    /// Number of prongs of the basket (ignored in half-bezel mode).
    pub prongs: u8,
    /// Built-in prong profile name (ignored in half-bezel mode).
    pub prong_profile: String,
    pub rail_profile: String,
    /// Gallery rails, `0..=4`.
    pub rail_count: u8,
    /// Prong height from the girdle to the top, before the dome.
    pub height_above_girdle_mm: f64,
    /// How far the base of the head sits below the girdle, mm (positive = down).
    pub head_drop_mm: f64,
    /// How far the prongs lean in towards their foot, degrees.
    pub head_angle_x_deg: f64,
    /// Lean of the prongs at their top, degrees; between the two angles they bend.
    pub top_angle_deg: f64,
    /// Prong diameter at the girdle, mm.
    pub prong_size_mm: f64,
    /// Share of the prong radius allowed on the stone (`0.0..=0.5`).
    pub prong_nudge: f64,
    /// Rotation of the whole prong set, degrees.
    pub prong_angle_deg: f64,
    pub dome: bool,
    /// Middle of the upper gallery rail below the girdle, mm; the lowest rail lies on the foot of
    /// the head.
    pub rail_drop_mm: f64,
    /// Radial offset of the rails from the middle of the prongs, mm.
    pub rail_x_offset_mm: f64,
    /// Radial thickness of the rails, mm.
    pub rail_size_mm: f64,
    /// Half-bezel band parameters (used when `mode == HalfBezel`).
    pub half_bezel: HalfBezelParams,
    /// An explicit prong section (unit box), e.g. a Bezier profile from the leaf editor.
    #[serde(default)]
    pub profile_section: Option<Vec<(f64, f64)>>,
    /// An explicit rail section (unit box); overrides `rail_profile` when present.
    #[serde(default)]
    pub rail_profile_section: Option<Vec<(f64, f64)>>,
    /// Shear gallery rails along head taper angle (default `true` per manual).
    #[serde(default = "default_shear_rails")]
    pub shear_rails: bool,
    /// Continuous dome ratio `0.0..=1.0` (`Some(0.0)` = flat top, `Some(1.0)` = full dome).
    #[serde(default)]
    pub dome_ratio: Option<f64>,
    /// Independent radial prong thickness, mm (`None` falls back to `prong_size_mm`).
    #[serde(default)]
    pub prong_x_size_mm: Option<f64>,
    /// Independent tangential prong thickness, mm (`None` falls back to `prong_size_mm`).
    #[serde(default)]
    pub prong_y_size_mm: Option<f64>,
    /// Independent vertical rail thickness, mm (`None` falls back to `rail_size_mm`).
    #[serde(default)]
    pub rail_y_size_mm: Option<f64>,
}

impl Default for HeadParams {
    fn default() -> Self {
        Self::sized(6.0, 2.6)
    }
}

fn default_shear_rails() -> bool { true }

impl HeadParams {
    pub fn basket(prongs: u8) -> Self {
        Self {
            prongs,
            ..Self::default()
        }
    }

    /// The head a stone of this size starts with: prongs, rails and lean grow with the stone.
    pub fn for_gem(girdle: &GemGirdle, prongs: u8) -> Self {
        Self {
            prongs,
            ..Self::sized(girdle.radius_mm() * 2.0, girdle.pavilion_depth_mm)
        }
    }

    fn sized(diameter: f64, pavilion: f64) -> Self {
        let neat = |value: f64| (value * 100.0).round() / 100.0;
        // Straight lines through the start values of round stones from 1.4 to 10 mm.
        let size = neat((0.292 + 0.1244 * diameter).max(0.3));
        let drop = neat((0.898 + 0.5232 * diameter).max(pavilion + 0.15 + size * 0.5));
        Self {
            mode: HeadMode::Basket,
            prongs: 4,
            prong_profile: "Round".to_string(),
            prong_ends: Default::default(),
            rail_dims: Default::default(),
            rail_profile: "Round".to_string(),
            rail_count: 2,
            height_above_girdle_mm: neat(0.41 + 0.0907 * diameter).max(MIN_HEAD_HEIGHT_MM),
            head_drop_mm: drop,
            head_angle_x_deg: ((5.0 + 0.75 * diameter) * 2.0 + 0.01).round().min(40.0) / 2.0,
            top_angle_deg: 0.0,
            prong_size_mm: size,
            prong_nudge: neat((0.036 + 0.0094 * diameter) / size),
            prong_angle_deg: 0.0,
            dome: true,
            rail_drop_mm: neat(drop * 0.42),
            rail_x_offset_mm: 0.0,
            rail_size_mm: size,
            half_bezel: HalfBezelParams::default(),
            profile_section: None,
            rail_profile_section: None,
            shear_rails: true,
            dome_ratio: Some(0.8),
            prong_x_size_mm: None,
            prong_y_size_mm: None,
            rail_y_size_mm: None,
        }
    }

    pub fn half_bezel(span_deg: f64) -> Self {
        Self {
            mode: HeadMode::HalfBezel,
            half_bezel: HalfBezelParams { span_deg },
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !(3..=MAX_HEAD_PRONGS).contains(&self.prongs) {
            return Err(Error::Invalid("head prong count"));
        }
        if self.mode == HeadMode::Basket {
            profile_section(
                ProfileKind::Prong,
                &self.prong_profile,
                self.profile_section.as_deref(),
            )?;
        }
        if self.rail_count > MAX_HEAD_RAILS {
            return Err(Error::Invalid("head rail count"));
        }
        if self.rail_count > 0 {
            profile_section(
                ProfileKind::Rail,
                &self.rail_profile,
                self.rail_profile_section.as_deref(),
            )?;
        }
        if !self.height_above_girdle_mm.is_finite() || self.height_above_girdle_mm < MIN_HEAD_HEIGHT_MM {
            return Err(Error::Invalid("head height above girdle"));
        }
        if !self.head_drop_mm.is_finite() || self.head_drop_mm < 0.0 {
            return Err(Error::Invalid("head drop"));
        }
        if !self.head_angle_x_deg.is_finite() || !(-45.0..=60.0).contains(&self.head_angle_x_deg) {
            return Err(Error::Invalid("head angle x"));
        }
        if !self.top_angle_deg.is_finite() || !(-60.0..=80.0).contains(&self.top_angle_deg) {
            return Err(Error::Invalid("head top angle"));
        }
        if !self.prong_size_mm.is_finite() || self.prong_size_mm < MIN_HEAD_ELEMENT_MM {
            return Err(Error::Invalid("head prong size"));
        }
        if !self.prong_nudge.is_finite() || !(0.0..=0.5).contains(&self.prong_nudge) {
            return Err(Error::Invalid("head prong nudge"));
        }
        if !self.prong_angle_deg.is_finite() {
            return Err(Error::Invalid("head prong angle"));
        }
        if !self.rail_drop_mm.is_finite() || self.rail_drop_mm < 0.0 {
            return Err(Error::Invalid("head rail drop"));
        }
        if !self.rail_x_offset_mm.is_finite() {
            return Err(Error::Invalid("head rail offset"));
        }
        if !self.rail_size_mm.is_finite() || self.rail_size_mm < MIN_HEAD_ELEMENT_MM {
            return Err(Error::Invalid("head rail size"));
        }
        if let Some(ratio) = self.dome_ratio
            && (!ratio.is_finite() || !(0.0..=1.0).contains(&ratio))
        {
            return Err(Error::Invalid("head prong dome"));
        }
        if let Some(px) = self.prong_x_size_mm
            && (!px.is_finite() || px < MIN_HEAD_ELEMENT_MM)
        {
            return Err(Error::Invalid("head prong x size"));
        }
        if let Some(py) = self.prong_y_size_mm
            && (!py.is_finite() || py < MIN_HEAD_ELEMENT_MM)
        {
            return Err(Error::Invalid("head prong y size"));
        }
        if let Some(ry) = self.rail_y_size_mm
            && (!ry.is_finite() || ry < MIN_HEAD_ELEMENT_MM)
        {
            return Err(Error::Invalid("head rail y size"));
        }
        if self.mode == HeadMode::HalfBezel {
            let span = self.half_bezel.span_deg;
            if !span.is_finite() || span <= 0.0 || span > 360.0 / f64::from(self.prongs) {
                return Err(Error::Invalid("half bezel span"));
            }
        }
        Ok(())
    }
}

/// One prong of a basket head.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadProng {
    pub id: String,
    /// 0-based position around the outline.
    pub index: usize,
    /// The middle of the foot, with X straight out from the stone and Z towards the tip.
    pub frame: Frame,
    /// The middle of the prong at its height, below the dome.
    pub tip: Point3,
    /// Where it stands around the stone, degrees.
    pub place_deg: f64,
    pub height_mm: f64,
    pub diameter_mm: f64,
    pub mesh: Mesh,
    pub volume_mm3: f64,
}

/// One gallery rail of a head.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadRail {
    pub id: String,
    pub index: usize,
    /// Middle of the rail below the girdle.
    pub drop_mm: f64,
    pub size_mm: f64,
    /// Middle of the rail outside the girdle outline.
    pub middle_mm: f64,
    pub mesh: Mesh,
    pub volume_mm3: f64,
}

/// A built head: prongs and rails, all measured.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadSetting {
    pub gem_id: String,
    pub mode: HeadMode,
    pub prongs: Vec<HeadProng>,
    pub rails: Vec<HeadRail>,
    /// True when the prong profile was ignored because the half-bezel shape overrides it.
    pub prong_profile_ignored: bool,
    pub volume_mm3: f64,
}

impl HeadSetting {
    pub fn bodies(&self) -> impl Iterator<Item = &Mesh> {
        self.prongs
            .iter()
            .map(|p| &p.mesh)
            .chain(self.rails.iter().map(|r| &r.mesh))
    }

    /// The name of a prong in the document.
    pub fn prong_label(&self) -> &'static str {
        match self.mode {
            HeadMode::Basket => "Prong",
            HeadMode::HalfBezel => "Half Bezel",
        }
    }

    /// The prong ids in order; the document payload keeps them stable across an edit.
    pub fn prong_ids(&self) -> Vec<&str> {
        self.prongs.iter().map(|p| p.id.as_str()).collect()
    }

    pub fn summary(&self) -> String {
        match self.mode {
            HeadMode::Basket => format!(
                "Head basket: {} prongs, {} rail{}",
                self.prongs.len(),
                self.rails.len(),
                if self.rails.len() == 1 { "" } else { "s" }
            ),
            HeadMode::HalfBezel => format!(
                "Head half bezel: {} prongs, {} rail{}",
                self.prongs.len(),
                self.rails.len(),
                if self.rails.len() == 1 { "" } else { "s" }
            ),
        }
    }
}

/// Build the head around one girdle.
pub fn build(girdle: &GemGirdle, params: &HeadParams) -> Result<HeadSetting> {
    girdle.validate()?;
    params.validate()?;
    let rim = Rim::new(girdle)?;
    let prongs = build_prongs(&rim, &girdle.gem_id, params)?;
    let rails = build_rails(&rim, &girdle.gem_id, params)?;
    Ok(HeadSetting {
        gem_id: girdle.gem_id.clone(),
        mode: params.mode,
        volume_mm3: prongs.iter().map(|p| p.volume_mm3).chain(rails.iter().map(|r| r.volume_mm3)).sum(),
        prongs,
        rails,
        prong_profile_ignored: params.mode == HeadMode::HalfBezel,
    })
}

/// The girdle outline seen from above in the gem's own axes, smooth between its corners.
struct Rim {
    /// Points from the middle of the outline's box, counter-clockwise.
    points: Vec<[f64; 2]>,
    /// Unit outward directions at the points; the bisector at a corner.
    normals: Vec<[f64; 2]>,
    corners: Vec<usize>,
    half: [f64; 2],
    origin: Point3,
    axes: [Point3; 3],
}

/// Steps around a rail; a stone with more facets on its girdle keeps them all.
const RIM_STEPS: usize = 96;
/// An outline that turns more than this at a point has a corner there.
const CORNER_DEG: f64 = 35.0;

impl Rim {
    fn new(girdle: &GemGirdle) -> Result<Self> {
        use crate::settings::{add, cross, dot, mul, sub};
        let normal = girdle.normal;
        let x = unit(sub(girdle.east, mul(normal, dot(girdle.east, normal))))?;
        let y = cross(normal, x);
        let mut points: Vec<[f64; 2]> = Vec::with_capacity(girdle.outline.len());
        for point in &girdle.outline {
            let v = sub(*point, girdle.center);
            let p = [dot(v, x), dot(v, y)];
            if points.last().is_none_or(|q| (q[0] - p[0]).hypot(q[1] - p[1]) > 1.0e-9) {
                points.push(p);
            }
        }
        while points.len() > 3 && (points[0][0] - points[points.len() - 1][0]).hypot(points[0][1] - points[points.len() - 1][1]) <= 1.0e-9 {
            points.pop();
        }
        let area: f64 = (0..points.len()).map(|k| {
            let (a, b) = (points[k], points[(k + 1) % points.len()]);
            a[0] * b[1] - a[1] * b[0]
        }).sum();
        if points.len() < 3 || area.abs() <= 1.0e-12 {
            return Err(Error::Invalid("gem girdle outline"));
        }
        if area < 0.0 { points.reverse(); }
        let range = |k: usize| points.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], p| [low.min(p[k]), high.max(p[k])]);
        let (u, v) = (range(0), range(1));
        let middle = [(u[0] + u[1]) * 0.5, (v[0] + v[1]) * 0.5];
        for p in &mut points { *p = [p[0] - middle[0], p[1] - middle[1]]; }
        let (points, normals, corners) = smooth_loop(&points);
        Ok(Self {
            points,
            normals,
            corners,
            half: [(u[1] - u[0]) * 0.5, (v[1] - v[0]) * 0.5],
            origin: add(girdle.center, add(mul(x, middle[0]), mul(y, middle[1]))),
            axes: [x, y, normal],
        })
    }

    /// An outline point moved out by `distance` (in when negative). Straight sides stay straight
    /// and parallel and a round stays round, and the ends of a long stone can not fold over.
    fn shift(&self, p: [f64; 2], distance: f64) -> [f64; 2] {
        std::array::from_fn(|k| p[k] * (1.0 + distance / self.half[k]).max(0.02))
    }

    fn world(&self, p: [f64; 2], height: f64) -> Point3 {
        use crate::settings::{add, mul};
        let [x, y, z] = self.axes;
        add(self.origin, add(add(mul(x, p[0]), mul(y, p[1])), mul(z, height)))
    }

    /// The outline point and its outward direction at an angle measured in the outline's box, so
    /// that 45 degrees is the corner of any rectangle.
    fn at(&self, angle_deg: f64) -> ([f64; 2], [f64; 2]) {
        let (s, c) = angle_deg.to_radians().sin_cos();
        let d = [self.half[0] * c, self.half[1] * s];
        let n = self.points.len();
        let side = |p: [f64; 2]| d[0] * p[1] - d[1] * p[0];
        for k in 0..n {
            let (a, b) = (self.points[k], self.points[(k + 1) % n]);
            let (sa, sb) = (side(a), side(b));
            if !(sa <= 0.0 && sb > 0.0) { continue; }
            let t = sa / (sa - sb);
            let p: [f64; 2] = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
            if p[0] * d[0] + p[1] * d[1] <= 0.0 { continue; }
            let m: [f64; 2] = std::array::from_fn(|i| self.normals[k][i] * (1.0 - t) + self.normals[(k + 1) % n][i] * t);
            let length = m[0].hypot(m[1]).max(1.0e-12);
            return (p, [m[0] / length, m[1] / length]);
        }
        (self.points[0], self.normals[0])
    }

    /// Whether a corner is a tip and not the notch of a heart.
    fn points_out(&self, k: usize) -> bool {
        let n = self.points.len();
        let [a, b, c] = [k + n - 1, k, k + 1].map(|k| self.points[k % n]);
        (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]) > 0.0
    }

    /// Where the prongs stand: on the corners of a cornered stone, else evenly with a pair on
    /// each side of the long axis (45 degrees for four).
    fn places(&self, count: usize, turn_deg: f64) -> Vec<f64> {
        let angle = |k: usize| {
            let p = self.points[k];
            (p[1] / self.half[1]).atan2(p[0] / self.half[0]).to_degrees()
        };
        let step = 360.0 / count as f64;
        let mut corners: Vec<f64> = self.corners.iter().filter(|k| self.points_out(**k)).map(|k| angle(*k).rem_euclid(360.0)).collect();
        corners.sort_by(f64::total_cmp);
        if corners.len() == count {
            return corners.iter().map(|a| a + turn_deg).collect();
        }
        let start = match corners.first() {
            Some(first) if corners.len() < 4 => *first,
            _ if count % 2 == 0 => step * 0.5,
            _ => 90.0,
        };
        (0..count).map(|k| start + step * k as f64 + turn_deg).collect()
    }
}

/// Subdivides a loop with cubic arcs that pass through its points; corners stay sharp.
#[allow(clippy::type_complexity)]
fn smooth_loop(points: &[[f64; 2]]) -> (Vec<[f64; 2]>, Vec<[f64; 2]>, Vec<usize>) {
    let n = points.len();
    let sub = |a: [f64; 2], b: [f64; 2]| [a[0] - b[0], a[1] - b[1]];
    let len = |a: [f64; 2]| a[0].hypot(a[1]);
    let sides: Vec<[f64; 2]> = (0..n).map(|k| sub(points[(k + 1) % n], points[k])).collect();
    // Unit tangents before and after each point, equal where the outline is smooth.
    let mut corner = vec![false; n];
    let tangents: Vec<[[f64; 2]; 2]> = (0..n).map(|k| {
        let (a, b) = (sides[(k + n - 1) % n], sides[k]);
        let (la, lb) = (len(a), len(b));
        let (a, b) = ([a[0] / la, a[1] / la], [b[0] / lb, b[1] / lb]);
        let turn = (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]).to_degrees();
        // A side much longer than its neighbour is a straight that runs into an arc.
        corner[k] = turn.abs() > CORNER_DEG;
        if corner[k] { return [a, b]; }
        let m = [a[0] * lb + b[0] * la, a[1] * lb + b[1] * la];
        let l = len(m).max(1.0e-12);
        [[m[0] / l, m[1] / l]; 2]
    }).collect();
    let steps = RIM_STEPS.div_ceil(n);
    let mut out = Vec::with_capacity(n * steps);
    let mut normals = Vec::with_capacity(n * steps);
    let mut corners = Vec::new();
    for k in 0..n {
        let (p, q) = (points[k], points[(k + 1) % n]);
        let (chord, next) = (len(sides[k]), (k + 1) % n);
        // Between two corners the side is straight; beside one corner it bends to the other end.
        let unit = [sides[k][0] / chord, sides[k][1] / chord];
        let (a, b) = (if corner[k] { unit } else { tangents[k][1] }, if corner[next] { unit } else { tangents[next][0] });
        let turn = (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]).abs().max(1.0e-9);
        let reach = 2.0 * chord * (turn / 4.0).tan() / (turn / 2.0).sin();
        for i in 0..steps {
            let t = i as f64 / steps as f64;
            let (t2, t3) = (t * t, t * t * t);
            let h = [2.0 * t3 - 3.0 * t2 + 1.0, t3 - 2.0 * t2 + t, 3.0 * t2 - 2.0 * t3, t3 - t2];
            let g = [6.0 * t2 - 6.0 * t, 3.0 * t2 - 4.0 * t + 1.0, 6.0 * t - 6.0 * t2, 3.0 * t2 - 2.0 * t];
            let mut d: [f64; 2] = std::array::from_fn(|c| g[0] * p[c] + g[1] * a[c] * reach + g[2] * q[c] + g[3] * b[c] * reach);
            if i == 0 {
                if corner[k] { corners.push(out.len()); }
                d = std::array::from_fn(|c| tangents[k][0][c] + tangents[k][1][c]);
            }
            let l = len(d).max(1.0e-12);
            normals.push([d[1] / l, -d[0] / l]);
            out.push(std::array::from_fn(|c| h[0] * p[c] + h[1] * a[c] * reach + h[2] * q[c] + h[3] * b[c] * reach));
        }
    }
    (out, normals, corners)
}

/// Steps that move every side of a loop out by one: longer at a corner, where two sides meet.
fn mitres(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let n = points.len();
    let out = |k: usize| {
        let (a, b) = (points[k % n], points[(k + 1) % n]);
        let d = [b[0] - a[0], b[1] - a[1]];
        let l = d[0].hypot(d[1]).max(1.0e-12);
        [d[1] / l, -d[0] / l]
    };
    (0..n).map(|k| {
        let (a, b) = (out(k + n - 1), out(k));
        let share = (1.0 + a[0] * b[0] + a[1] * b[1]).max(0.3);
        [(a[0] + b[0]) / share, (a[1] + b[1]) / share]
    }).collect()
}

/// The lean of the prongs: how far their middle line stands outside the girdle at each height.
/// The line is a parabola whose chord leans by the head angle and whose top leans by the top
/// angle; at the girdle the prong laps over the stone by the nudge.
struct Lean { base: f64, control: f64, top: f64, bottom: f64, height: f64 }

impl Lean {
    fn new(params: &HeadParams) -> Self {
        let height = params.height_above_girdle_mm + params.head_drop_mm;
        let chord = height * params.head_angle_x_deg.to_radians().tan();
        let (base, top) = (-chord, 0.0);
        let control = top - height * 0.5 * params.top_angle_deg.to_radians().tan();
        let mut lean = Self { base, control, top, bottom: -params.head_drop_mm, height };
        let size = params.prong_x_size_mm.unwrap_or(params.prong_size_mm);
        let shift = size * (0.5 - params.prong_nudge) - lean.at(0.0);
        lean.base += shift;
        lean.control += shift;
        lean.top += shift;
        lean
    }

    fn at(&self, z: f64) -> f64 {
        let t = (z - self.bottom) / self.height;
        let s = 1.0 - t;
        self.base * s * s + 2.0 * self.control * s * t + self.top * t * t
    }

    /// Outward run per millimetre up.
    fn slope(&self, z: f64) -> f64 {
        let t = ((z - self.bottom) / self.height).clamp(0.0, 1.0);
        2.0 * ((self.control - self.base) * (1.0 - t) + (self.top - self.control) * t) / self.height
    }
}

/// A library section turned counter-clockwise and centred in a box one wide and one high.
fn centred_section(profile: &Profile) -> Result<Vec<[f64; 2]>> {
    profile.validate()?;
    let range = |f: fn(&(f64, f64)) -> f64| profile.points.iter().map(f).fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], v| [a.min(v), b.max(v)]);
    let (x, y) = (range(|p| p.0), range(|p| p.1));
    let mut points: Vec<[f64; 2]> = profile.points.iter().map(|p| {
        [(p.0 - x[0]) / (x[1] - x[0]) - 0.5, (p.1 - y[0]) / (y[1] - y[0]) - 0.5]
    }).collect();
    points.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1.0e-9);
    let area: f64 = (0..points.len()).map(|k| {
        let (a, b) = (points[k], points[(k + 1) % points.len()]);
        a[0] * b[1] - a[1] * b[0]
    }).sum();
    if points.len() < 3 || area.abs() < 1.0e-6 {
        return Err(Error::Invalid("profile size"));
    }
    if area < 0.0 { points.reverse(); }
    Ok(points)
}

/// Rows of closed sections joined into a solid with flat ends, or with a top that ends in `apex`.
/// `strip_caps` closes the ends of a bent section, whose second half runs back along the first.
fn rows_to_solid(rows: &[Vec<Point3>], strip_caps: bool, apex: Option<Point3>) -> Mesh {
    let n = rows[0].len();
    let mut mesh = Mesh {
        vertices: rows.iter().flatten().copied().collect(),
        faces: Vec::with_capacity(rows.len() * n + 2),
        normals: Vec::new(),
        colors: Vec::new(),
        corner_uvs: Vec::new(),
    };
    let at = |row: usize, k: usize| (row * n + k % n) as u32;
    for row in 1..rows.len() {
        for k in 0..n {
            mesh.faces.push(vec![at(row - 1, k), at(row - 1, k + 1), at(row, k + 1), at(row, k)]);
        }
    }
    let last = rows.len() - 1;
    let mut cap = |row: usize, up: bool| {
        let middle = mesh.vertices.len() as u32;
        if !strip_caps {
            mesh.vertices.push(std::array::from_fn(|i| rows[row].iter().map(|p| p[i]).sum::<f64>() / n as f64));
        }
        let mut push = |mut face: Vec<u32>| {
            if !up { face.reverse(); }
            mesh.faces.push(face);
        };
        if strip_caps {
            for k in 0..n / 2 - 1 { push(vec![at(row, k), at(row, k + 1), at(row, n - 2 - k), at(row, n - 1 - k)]); }
        } else {
            for k in 0..n { push(vec![at(row, k), at(row, k + 1), middle]); }
        }
    };
    cap(0, false);
    if apex.is_none() { cap(last, true); }
    if let Some(apex) = apex {
        let tip = mesh.vertices.len() as u32;
        mesh.vertices.push(apex);
        for k in 0..n { mesh.faces.push(vec![at(last, k), at(last, k + 1), tip]); }
    }
    mesh
}

/// Heights along a prong and rows over its rounded top.
const PRONG_ROWS: usize = 12;
const DOME_ROWS: usize = 6;
/// Steps along the inside of a half-bezel prong.
const HALF_BEZEL_STEPS: usize = 12;

impl HeadProng {
    /// The outer end of a half-bezel prong at its top.
    pub fn half_bezel_end(&self) -> Option<Point3> {
        let around = 2 * (HALF_BEZEL_STEPS + 1);
        (self.mesh.vertices.len() == around * (PRONG_ROWS + 1))
            .then(|| self.mesh.vertices[around * PRONG_ROWS + HALF_BEZEL_STEPS])
    }
}

fn build_prongs(rim: &Rim, gem_id: &str, params: &HeadParams) -> Result<Vec<HeadProng>> {
    let half_bezel = params.mode == HeadMode::HalfBezel;
    let section = if half_bezel { Vec::new() } else {
        centred_section(&profile_section(ProfileKind::Prong, &params.prong_profile, params.profile_section.as_deref())?)?
    };
    let lean = Lean::new(params);
    let (bottom, top) = (-params.head_drop_mm, params.height_above_girdle_mm);
    let size = [
        params.prong_x_size_mm.unwrap_or(params.prong_size_mm),
        params.prong_y_size_mm.unwrap_or(params.prong_size_mm),
    ];
    let dome = if half_bezel { 0.0 } else { params.dome_ratio.unwrap_or(if params.dome { 1.0 } else { 0.0 }) };
    let mut prongs = Vec::with_capacity(params.prongs as usize);
    for (index, place) in rim.places(params.prongs as usize, params.prong_angle_deg).into_iter().enumerate() {
        let ends = params.prong_ends.get(&index).copied().unwrap_or_default();
        let sizes = ends.map(|end| [end.x_mm.unwrap_or(size[0]), end.y_mm.unwrap_or(size[1])]);
        if sizes.iter().flatten().any(|v| !v.is_finite() || *v < MIN_HEAD_ELEMENT_MM) {
            return Err(Error::Invalid("prong end size"));
        }
        let blend = |t: f64, a: f64, b: f64| a + (b - a) * t;
        // One closed section at a height, `rise` above it and drawn together to `share` of its size.
        let row = |z: f64, rise: f64, share: f64| -> Vec<Point3> {
            let t = (z - bottom) / (top - bottom);
            let width: [f64; 2] = std::array::from_fn(|k| blend(t, sizes[0][k], sizes[1][k]));
            let slope = lean.slope(z);
            // A section square to the prong is wider where it is cut level.
            let x = width[0] * (1.0 + slope * slope).sqrt() * share;
            let y = width[1] * share;
            let place = place + blend(t, ends[0].angle_deg, ends[1].angle_deg);
            let out = blend(t, ends[0].radial_mm, ends[1].radial_mm) + slope * rise;
            if half_bezel {
                let span = params.half_bezel.span_deg * width[1] / size[1];
                let arc = |k: usize, d: f64| {
                    let (p, _) = rim.at(place + span * (k as f64 / HALF_BEZEL_STEPS as f64 - 0.5));
                    rim.world(rim.shift(p, lean.at(z) + out + d), z + rise)
                };
                return (0..=HALF_BEZEL_STEPS).map(|k| arc(k, x * 0.5))
                    .chain((0..=HALF_BEZEL_STEPS).rev().map(|k| arc(k, -x * 0.5)))
                    .collect();
            }
            let (p, n) = rim.at(place);
            // The nudge is measured straight out from the stone; the lean follows its shape.
            let foot = rim.shift(p, lean.at(z) - lean.at(0.0));
            let out = out + lean.at(0.0);
            section.iter().map(|[u, v]| {
                let (a, b) = (out + u * x, v * y);
                rim.world([foot[0] + n[0] * a - n[1] * b, foot[1] + n[1] * a + n[0] * b], z + rise)
            }).collect()
        };
        let mut rows: Vec<Vec<Point3>> = (0..=PRONG_ROWS)
            .map(|k| row(blend(k as f64 / PRONG_ROWS as f64, bottom, top), 0.0, 1.0))
            .collect();
        let mut apex = None;
        if dome > 1.0e-6 {
            let round = sizes[1][0].min(sizes[1][1]) * 0.5 * dome;
            for k in 1..=DOME_ROWS {
                let (s, c) = (std::f64::consts::FRAC_PI_2 * k as f64 / DOME_ROWS as f64).sin_cos();
                if k == DOME_ROWS && dome > 1.0 - 1.0e-9 {
                    let loop_ = row(top, round, 0.0);
                    apex = Some(loop_[0]);
                } else {
                    rows.push(row(top, round * s, 1.0 - dome * (1.0 - c)));
                }
            }
        }
        let middle = |row: &[Point3]| -> Point3 { std::array::from_fn(|i| row.iter().map(|p| p[i]).sum::<f64>() / row.len() as f64) };
        let (base, tip) = (middle(&rows[0]), middle(&rows[PRONG_ROWS]));
        let (_, n) = rim.at(place);
        let outward = crate::settings::add(crate::settings::mul(rim.axes[0], n[0]), crate::settings::mul(rim.axes[1], n[1]));
        let frame = Frame::from_axis(base, unit(crate::settings::sub(tip, base))?, outward)?;
        let mesh = rows_to_solid(&rows, half_bezel, apex);
        let report = inspect_solid(&mesh)?;
        prongs.push(HeadProng {
            id: prong_id(gem_id, index),
            index,
            frame,
            tip,
            place_deg: place,
            height_mm: params.height_above_girdle_mm,
            diameter_mm: sizes[1][0],
            mesh,
            volume_mm3: report.volume_mm3,
        });
    }
    Ok(prongs)
}

fn build_rails(rim: &Rim, gem_id: &str, params: &HeadParams) -> Result<Vec<HeadRail>> {
    let count = params.rail_count as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    let section = centred_section(&profile_section(
        ProfileKind::Rail,
        &params.rail_profile,
        params.rail_profile_section.as_deref(),
    )?)?;
    let lean = Lean::new(params);
    let mut rails = Vec::with_capacity(count);
    for index in 0..count {
        let dims = params.rail_dims.get(&index).copied().unwrap_or_default();
        let width = dims.x_mm.unwrap_or(params.rail_size_mm);
        let height = dims.y_mm.or(params.rail_y_size_mm).unwrap_or(width);
        // The first rail hangs below the girdle, the last one lies on the foot of the head and
        // the others are spread between them.
        let foot = params.head_drop_mm - height * 0.5;
        let spread = if count > 1 { index as f64 / (count - 1) as f64 } else { 0.0 };
        let drop = dims.drop_mm.unwrap_or(params.rail_drop_mm + (foot - params.rail_drop_mm) * spread);
        let offset = dims.offset_mm.unwrap_or(params.rail_x_offset_mm);
        let slope = if params.shear_rails { lean.slope(-drop) } else { 0.0 };
        let middle = lean.at(-drop) + offset;
        let spine: Vec<[f64; 2]> = rim.points.iter().map(|p| rim.shift(*p, middle)).collect();
        let across = mitres(&spine);
        let rows: Vec<Vec<Point3>> = section.iter().map(|[u, v]| {
            let out = u * width + slope * v * height;
            spine.iter().zip(&across)
                .map(|(p, m)| rim.world([p[0] + m[0] * out, p[1] + m[1] * out], v * height - drop))
                .collect()
        }).collect();
        // The section runs along the rows here, so that the loop is the long way round.
        let (m, n) = (rows.len(), rim.points.len());
        let mut mesh = Mesh {
            vertices: Vec::with_capacity(m * n), faces: Vec::with_capacity(m * n),
            normals: Vec::new(), colors: Vec::new(), corner_uvs: Vec::new(),
        };
        for k in 0..n { mesh.vertices.extend(rows.iter().map(|row| row[k])); }
        let at = |k: usize, i: usize| ((k % n) * m + i % m) as u32;
        for k in 0..n {
            for i in 0..m { mesh.faces.push(vec![at(k, i), at(k + 1, i), at(k + 1, i + 1), at(k, i + 1)]); }
        }
        let report = inspect_solid(&mesh)?;
        rails.push(HeadRail {
            id: rail_id(gem_id, index),
            index,
            drop_mm: drop,
            size_mm: width,
            middle_mm: middle,
            mesh,
            volume_mm3: report.volume_mm3,
        });
    }
    Ok(rails)
}

fn prong_id(gem_id: &str, index: usize) -> String {
    format!("{gem_id}:prong:{:02}", index + 1)
}

fn rail_id(gem_id: &str, index: usize) -> String {
    format!("{gem_id}:rail:{:02}", index + 1)
}

/// The four edit levels of the manual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadLevel {
    /// Overall control: prongs and rails together.
    Overall,
    /// Grouped prongs/rails.
    Grouped,
    /// Grouped ends.
    Ends,
    /// Individual elements.
    Individual,
}

impl HeadLevel {
    pub fn number(self) -> u8 {
        match self {
            Self::Overall => 1,
            Self::Grouped => 2,
            Self::Ends => 3,
            Self::Individual => 4,
        }
    }

    pub fn from_number(number: u8) -> Result<Self> {
        match number {
            1 => Ok(Self::Overall),
            2 => Ok(Self::Grouped),
            3 => Ok(Self::Ends),
            4 => Ok(Self::Individual),
            _ => Err(Error::Invalid("head level")),
        }
    }
}

/// A settable field of one element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadField {
    HeightAboveGirdle,
    HeadDrop,
    ProngSize,
    ProngAngle,
    RailDrop,
    RailSize,
    RailOffset,
}

/// One element edit at a level.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HeadEdit {
    pub level: HeadLevel,
    /// The edited element at level 4; ignored at the other levels.
    pub element: Option<HeadElement>,
    pub field: HeadField,
    pub value: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadElement {
    Prong(usize),
    ProngBase(usize),
    Rail(usize),
}

/// Apply one level edit. At level 4 it touches the picked prong or rail alone; the rest of the head
/// keeps its ids and its shape.
pub fn apply_edit(
    setting: &mut HeadSetting,
    girdle: &GemGirdle,
    params: &mut HeadParams,
    edit: &HeadEdit,
) -> Result<()> {
    let value = edit.value;
    if !value.is_finite() {
        return Err(Error::Invalid("head edit value"));
    }
    let single = if edit.level == HeadLevel::Individual { edit.element } else { None };
    let mut next = params.clone();
    match (edit.field, single) {
        (HeadField::HeightAboveGirdle, _) => next.height_above_girdle_mm = value,
        (HeadField::HeadDrop, _) => next.head_drop_mm = value,
        (HeadField::ProngSize, Some(HeadElement::Prong(index) | HeadElement::ProngBase(index))) => {
            for end in next.prong_ends.entry(index).or_default() {
                (end.x_mm, end.y_mm) = (Some(value), Some(value));
            }
        }
        (HeadField::ProngSize, _) => {
            next.prong_size_mm = value;
            (next.prong_x_size_mm, next.prong_y_size_mm) = (None, None);
            for end in next.prong_ends.values_mut().flatten() {
                (end.x_mm, end.y_mm) = (None, None);
            }
        }
        (HeadField::ProngAngle, Some(HeadElement::Prong(index) | HeadElement::ProngBase(index))) => {
            for end in next.prong_ends.entry(index).or_default() { end.angle_deg = value; }
        }
        (HeadField::ProngAngle, _) => next.prong_angle_deg = value,
        (HeadField::RailDrop, Some(HeadElement::Rail(index))) => {
            next.rail_dims.entry(index).or_default().drop_mm = Some(value);
        }
        (HeadField::RailDrop, _) => next.rail_drop_mm = value,
        (HeadField::RailSize, Some(HeadElement::Rail(index))) => {
            next.rail_dims.entry(index).or_default().x_mm = Some(value);
        }
        (HeadField::RailSize, _) => next.rail_size_mm = value,
        (HeadField::RailOffset, Some(HeadElement::Rail(index))) => {
            next.rail_dims.entry(index).or_default().offset_mm = Some(value);
        }
        (HeadField::RailOffset, _) => next.rail_x_offset_mm = value,
    }
    *setting = build(girdle, &next)?;
    *params = next;
    Ok(())
}

/// Seat frame attached to the girdle (the Bezel Builder and the seat owner share it).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SeatFrame {
    pub id: String,
    pub gem_id: String,
    pub angle_deg: f64,
    pub origin: Point3,
    /// Girdle plane normal, unit; stays stable across a rebuild.
    pub normal: Point3,
    pub tangent: Point3,
    pub seat_angle_deg: f64,
    pub depth_mm: f64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SeatParams {
    pub count: u8,
    pub seat_angle_deg: f64,
    pub depth_mm: f64,
    pub offset_mm: f64,
}

impl Default for SeatParams {
    fn default() -> Self {
        Self {
            count: 4,
            seat_angle_deg: 15.0,
            // The stone stays whole until a seat is asked for.
            depth_mm: 0.0,
            offset_mm: 0.0,
        }
    }
}

impl SeatParams {
    pub fn validate(&self) -> Result<()> {
        if !(3..=MAX_HEAD_PRONGS).contains(&self.count) {
            return Err(Error::Invalid("seat count"));
        }
        if !self.seat_angle_deg.is_finite() || !(0.0..=89.0).contains(&self.seat_angle_deg) {
            return Err(Error::Invalid("seat angle"));
        }
        if !self.depth_mm.is_finite() || self.depth_mm < 0.0 {
            return Err(Error::Invalid("seat depth"));
        }
        if !self.offset_mm.is_finite() {
            return Err(Error::Invalid("seat offset"));
        }
        Ok(())
    }
}

/// One frame per prong position, stable ids and units (mm).
pub fn seat_frames(girdle: &GemGirdle, params: &SeatParams) -> Result<Vec<SeatFrame>> {
    girdle.validate()?;
    params.validate()?;
    let count = params.count as usize;
    let rim = Rim::new(girdle)?;
    let mut frames = Vec::with_capacity(count);
    for (index, place) in rim.places(count, 0.0).into_iter().enumerate() {
        let point = rim.world(rim.at(place).0, 0.0);
        let outward = girdle.outward_at(point)?;
        let origin = crate::settings::add(
            point,
            crate::settings::add(
                crate::settings::mul(outward, params.offset_mm),
                crate::settings::mul(girdle.normal, -params.depth_mm),
            ),
        );
        let tangent = unit(crate::settings::cross(girdle.normal, outward))?;
        frames.push(SeatFrame {
            id: format!("{}:seat:{:02}", girdle.gem_id, index + 1),
            gem_id: girdle.gem_id.clone(),
            angle_deg: place,
            origin,
            normal: girdle.normal,
            tangent,
            seat_angle_deg: params.seat_angle_deg,
            depth_mm: params.depth_mm,
        });
    }
    Ok(frames)
}

/// The document feature that owns a head and can rebuild it from a changed gem.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HeadFeature {
    pub feature_id: String,
    pub gem_id: String,
    pub params: HeadParams,
    pub revision: u64,
}

impl HeadFeature {
    pub fn new(feature_id: impl Into<String>, gem_id: impl Into<String>, params: HeadParams) -> Self {
        Self {
            feature_id: feature_id.into(),
            gem_id: gem_id.into(),
            params,
            revision: 1,
        }
    }
}

/// A validity report of a built head; `closed`/`positive_volume` are measured, not assumed.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadValidity {
    pub bodies: usize,
    pub closed: bool,
    pub positive_volume: bool,
    pub deterministic: bool,
    /// The gem the head depends on; an update may preserve or replace this id.
    pub dependencies: Vec<String>,
}

pub fn check(setting: &HeadSetting) -> Result<HeadValidity> {
    let bodies: Vec<&Mesh> = setting.bodies().collect();
    if bodies.is_empty() {
        return Err(Error::Invalid("head solid empty"));
    }
    let mut closed = true;
    let mut positive = true;
    for mesh in &bodies {
        let report = inspect_solid(mesh)?;
        closed &= report.closed;
        positive &= report.volume_mm3 > 0.0;
    }
    let mut ids: Vec<&str> = setting.prong_ids();
    ids.extend(setting.rails.iter().map(|rail| rail.id.as_str()));
    ids.sort_unstable();
    ids.dedup();
    let deterministic = ids.len() == setting.prongs.len() + setting.rails.len();
    Ok(HeadValidity {
        bodies: bodies.len(),
        closed,
        positive_volume: positive,
        deterministic,
        dependencies: vec![setting.gem_id.clone()],
    })
}

/// Rebuild the head from its own parameters; identical inputs reproduce identical bodies.
pub fn rebuild(feature: &HeadFeature, girdle: &GemGirdle) -> Result<HeadSetting> {
    if feature.gem_id != girdle.gem_id {
        return Err(Error::Invalid("head gem dependency"));
    }
    build(girdle, &feature.params)
}

/// How an update of the gem dependency affects the head identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadUpdate {
    /// Same gem: stable ids, geometry rebuilt.
    Preserved,
    /// Different gem: the head is replaced and its ids change.
    Replaced,
}

/// Update the head from a changed girdle, preserving ids when the gem did not change.
pub fn update(
    feature: &HeadFeature,
    girdle: &GemGirdle,
) -> Result<(HeadSetting, HeadUpdate)> {
    let preserved = feature.gem_id == girdle.gem_id;
    let mut next = feature.clone();
    next.revision = next.revision.saturating_add(1);
    if !preserved {
        next.gem_id = girdle.gem_id.clone();
    }
    let setting = build(girdle, &next.params)?;
    Ok((setting, if preserved { HeadUpdate::Preserved } else { HeadUpdate::Replaced }))
}

fn sample_budget(outline: &[Point3], max: usize) -> usize {
    outline.len().min(max).max(3)
}

fn sample_outline(outline: &[Point3], count: usize) -> Result<Vec<Point3>> {
    if outline.len() < 3 {
        return Err(Error::Invalid("gem girdle outline"));
    }
    let count = count.max(3);
    let loop_points: Vec<Point3> = outline.to_vec();
    let length = loop_points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let next = (index + 1) % loop_points.len();
            norm(crate::settings::sub(loop_points[next], *point))
        })
        .sum::<f64>();
    if !length.is_finite() || length <= 1.0e-12 {
        return Err(Error::Invalid("gem girdle length"));
    }
    let mut samples = Vec::with_capacity(count);
    let mut segment = 0usize;
    let mut walked = 0.0;
    for index in 0..count {
        let target = length * index as f64 / count as f64;
        while segment + 1 < loop_points.len() {
            let next = segment + 1;
            let span = norm(crate::settings::sub(loop_points[next], loop_points[segment]));
            if walked + span >= target {
                break;
            }
            walked += span;
            segment = next;
        }
        let next = (segment + 1) % loop_points.len();
        let span = norm(crate::settings::sub(loop_points[next], loop_points[segment]));
        let t = if span <= 1.0e-12 { 0.0 } else { (target - walked) / span };
        samples.push(crate::settings::lerp(
            loop_points[segment],
            loop_points[next],
            t.clamp(0.0, 1.0),
        ));
    }
    Ok(samples)
}

fn point_at_length(samples: &[Point3], target: f64) -> Result<Point3> {
    if samples.len() < 2 {
        return Err(Error::Invalid("gem girdle samples"));
    }
    let mut walked = 0.0;
    for index in 0..samples.len() - 1 {
        let span = norm(crate::settings::sub(samples[index + 1], samples[index]));
        if walked + span >= target {
            let t = if span <= 1.0e-12 { 0.0 } else { (target - walked) / span };
            return Ok(crate::settings::lerp(samples[index], samples[index + 1], t.clamp(0.0, 1.0)));
        }
        walked += span;
    }
    Ok(samples[samples.len() - 1])
}

/// A seat cut: one closed cutter per seat frame plus the gem mesh after the cut.
#[derive(Debug, Clone, PartialEq)]
pub struct SeatCut {
    pub gem_id: String,
    pub cutters: Vec<Mesh>,
    pub volumes_mm3: Vec<f64>,
    pub total_volume_mm3: f64,
    /// The stone with every seat cut applied; the caller replaces the gem body with it.
    pub seated: Mesh,
    pub removed_mm3: f64,
}

impl SeatCut {
    pub fn count(&self) -> usize {
        self.cutters.len()
    }

    pub fn summary(&self) -> String {
        format!(
            "Seat cut: {} seats, {:.3} mm³ removed",
            self.cutters.len(),
            self.removed_mm3
        )
    }
}

/// The closed cutter bodies of the girdle seats. Each seat is a wedge under the girdle, angled by
/// `seat_angle_deg` and `depth_mm` deep, so the prong base sits in the stone instead of on it.
pub fn seat_cutters(girdle: &GemGirdle, params: &SeatParams) -> Result<Vec<Mesh>> {
    girdle.validate()?;
    params.validate()?;
    if params.depth_mm <= 0.0 {
        return Ok(Vec::new());
    }
    let depth = params.depth_mm;
    let length = (depth * 1.5).clamp(0.08, 0.8);
    let shear = params.seat_angle_deg.to_radians().tan() * depth;
    let lip = 0.06;
    let section = vec![
        (lip, lip),
        (lip, -depth),
        (-length - shear, -depth),
        (-length, lip),
    ];
    let width = (depth * 2.0).clamp(0.12, 1.2);
    let count = params.count as usize;
    let rim = Rim::new(girdle)?;
    let mut cutters = Vec::with_capacity(count);
    for place in rim.places(count, 0.0) {
        let point = rim.world(rim.at(place + params.offset_mm).0, 0.0);
        let outward = girdle.outward_at(point)?;
        let tangent = unit(crate::settings::cross(girdle.normal, outward))?;
        let start = crate::settings::sub(point, crate::settings::mul(tangent, width * 0.5));
        let end = crate::settings::add(start, crate::settings::mul(tangent, width));
        let stations = [
            Station::new(start, outward, girdle.normal)?,
            Station::new(end, outward, girdle.normal)?,
        ];
        let mesh = crate::settings::sweep_section(&stations, &section, false)?;
        inspect_solid(&mesh).map_err(|_| Error::Invalid("seat cutter solid"))?;
        cutters.push(mesh);
    }
    Ok(cutters)
}

/// Cut the seats into the stone: subtract every seat cutter from the gem mesh.
pub fn cut_seats(gem: &Mesh, girdle: &GemGirdle, params: &SeatParams) -> Result<SeatCut> {
    let cutters = seat_cutters(girdle, params)?;
    let before = inspect_solid(gem).map_err(|_| Error::Invalid("seat cut gem"))?;
    if cutters.is_empty() {
        return Ok(SeatCut {
            gem_id: girdle.gem_id.clone(),
            cutters,
            volumes_mm3: Vec::new(),
            total_volume_mm3: 0.0,
            seated: gem.clone(),
            removed_mm3: 0.0,
        });
    }
    let mut seated = triangulate_mesh(gem)?;
    let mut volumes = Vec::with_capacity(cutters.len());
    for cutter in &cutters {
        let cutter_volume =
            inspect_solid(cutter).map_err(|_| Error::Invalid("seat cutter solid"))?;
        let cutter_mesh = triangulate_mesh(cutter)?;
        let (cut, _report) = crate::mesh_csg::mesh_boolean(
            &seated,
            &cutter_mesh,
            crate::mesh_csg::BooleanOp::Difference,
            crate::mesh_csg::CsgOptions {
                tolerance: 1.0e-6,
                ..crate::mesh_csg::CsgOptions::default()
            },
        )?;
        let report = inspect_solid(&cut).map_err(|_| Error::Invalid("seat cut result"))?;
        if report.volume_mm3 <= 0.0 {
            return Err(Error::Invalid("seat cut result"));
        }
        seated = cut;
        volumes.push(cutter_volume.volume_mm3);
    }
    let after = inspect_solid(&seated).map_err(|_| Error::Invalid("seat cut result"))?;
    Ok(SeatCut {
        gem_id: girdle.gem_id.clone(),
        total_volume_mm3: volumes.iter().sum(),
        volumes_mm3: volumes,
        seated,
        removed_mm3: (before.volume_mm3 - after.volume_mm3).max(0.0),
        cutters,
    })
}

/// A short human label for the gem shape a head was built on.
pub fn shape_label(shape: GemShape) -> &'static str {
    shape.label()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_gem() -> GemGirdle {
        GemGirdle::round("gem:r1", [0.0, 0.0, 0.0], 6.0, [0.0, 0.0, 1.0]).expect("gem")
    }

    #[test]
    fn a_basket_head_builds_closed_prongs_and_rails() {
        let girdle = round_gem();
        let params = HeadParams::basket(4);
        let head = build(&girdle, &params).expect("head");
        assert_eq!(head.prongs.len(), 4);
        assert_eq!(head.rails.len(), 2);
        assert!(head.prongs.iter().all(|p| p.volume_mm3 > 0.0));
        assert!(head.rails.iter().all(|r| r.volume_mm3 > 0.0));
        assert!(head.summary().contains("4 prongs"));
        let validity = check(&head).expect("validity");
        assert!(validity.closed && validity.positive_volume && validity.deterministic);
    }

    /// The picture of the manual (Book 2 p. 249): prongs on the diagonals that lean in towards the
    /// foot, the upper rail under the girdle, the lower one on the foot, all of it joined.
    #[test]
    fn a_head_stands_like_the_one_in_the_manual() {
        let girdle = round_gem();
        let params = HeadParams::for_gem(&girdle, 4);
        let head = build(&girdle, &params).expect("head");
        let size = params.prong_size_mm;
        for (index, prong) in head.prongs.iter().enumerate() {
            assert!((prong.place_deg - 45.0 - 90.0 * index as f64).abs() < 1.0e-9);
            let radius = |z: f64| prong.mesh.vertices.iter().filter(|p| (p[2] - z).abs() < 0.21)
                .map(|p| p[0].hypot(p[1])).fold([f64::INFINITY, 0.0_f64], |[a, b], r| [a.min(r), b.max(r)]);
            let girdle_ring = radius(0.0);
            assert!((girdle_ring[0] - (3.0 - params.prong_nudge * size)).abs() < 0.08, "laps over the stone: {girdle_ring:?}");
            let foot = radius(-params.head_drop_mm);
            assert!(foot[1] < girdle_ring[1] - 0.3 && foot[0] > 0.8, "{foot:?}");
            assert!((prong.tip[2] - params.height_above_girdle_mm).abs() < 1.0e-9);
        }
        let heights = |mesh: &Mesh| mesh.vertices.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], p| [a.min(p[2]), b.max(p[2])]);
        let (upper, lower) = (heights(&head.rails[0].mesh), heights(&head.rails[1].mesh));
        assert!((upper[0] + upper[1] + 2.0 * params.rail_drop_mm).abs() < 0.02, "the rail hangs by its middle: {upper:?}");
        assert!(upper[1] < 0.0 && lower[1] < upper[0]);
        assert!((lower[0] + params.head_drop_mm).abs() < 0.01);
        assert!(-lower[1] > girdle.pavilion_depth_mm, "the culet is free");
        // Every rail runs through every prong.
        for rail in &head.rails {
            let ring = rail.mesh.vertices.iter().map(|p| p[0].hypot(p[1])).fold([f64::INFINITY, 0.0_f64], |[a, b], r| [a.min(r), b.max(r)]);
            assert!((ring[1] - ring[0] - params.rail_size_mm).abs() < 0.25);
        }
    }

    /// The numbers read from Matrix 9 on round stones.
    #[test]
    fn a_head_starts_with_the_values_of_matrix() {
        for (d, wanted) in [
            (1.4, [6.0, 0.47, 1.63, 0.68, 0.54, 0.05]),
            (1.7, [6.5, 0.50, 1.79, 0.75, 0.57, 0.05]),
            (2.4, [7.0, 0.59, 2.16, 0.90, 0.63, 0.06]),
            (3.0, [7.5, 0.66, 2.47, 1.03, 0.68, 0.07]),
            (5.0, [9.0, 0.91, 3.52, 1.47, 0.86, 0.09]),
            (6.5, [10.0, 1.10, 4.30, 1.80, 1.00, 0.10]),
            (8.0, [11.0, 1.29, 5.08, 2.13, 1.14, 0.11]),
            (10.0, [12.5, 1.54, 6.13, 2.57, 1.32, 0.13]),
        ] {
            let gem = GemGirdle::round("gem:m", [0.0; 3], d, [0.0, 0.0, 1.0]).expect("gem");
            let p = HeadParams::for_gem(&gem, 4);
            assert!(checked_closed(&build(&gem, &p).expect("head")), "{d}");
            assert_eq!((p.top_angle_deg, p.dome_ratio, p.rail_count), (0.0, Some(0.8), 2));
            let start = [p.head_angle_x_deg, p.prong_size_mm, p.head_drop_mm, p.rail_drop_mm, p.height_above_girdle_mm, p.prong_nudge * p.prong_size_mm];
            for (a, b) in start.iter().zip(wanted) {
                assert!((a - b).abs() < 0.0151, "{d} mm: {a} is not {b}");
            }
        }
        for d in [0.8, 1.0, 15.0] {
            let gem = GemGirdle::round("gem:m", [0.0; 3], d, [0.0, 0.0, 1.0]).expect("gem");
            assert!(checked_closed(&build(&gem, &HeadParams::for_gem(&gem, 4)).expect("head")), "{d}");
        }
    }

    #[test]
    fn the_prongs_stand_on_the_corners_of_a_cornered_stone() {
        let spec = GemSpec { shape: GemShape::Princess, length_mm: 7.0, width_mm: 5.0, ..GemSpec::round(5.0, 3.0).unwrap() };
        let girdle = GemGirdle::from_spec(&spec, &Transform::identity()).expect("girdle");
        let head = build(&girdle, &HeadParams::for_gem(&girdle, 4)).expect("head");
        for prong in &head.prongs {
            let ratio = prong.frame.x[1].abs() / prong.frame.x[0].abs();
            assert!((ratio - 1.0).abs() < 0.2, "a corner prong stands on the bisector: {ratio}");
            assert!(prong.tip[0].abs() > 3.4 && prong.tip[1].abs() > 2.4, "{:?}", prong.tip);
        }
        assert!(checked_closed(&head));
    }

    #[test]
    fn half_bezel_prongs_follow_the_stone_and_ignore_the_profile() {
        let girdle = round_gem();
        let head = build(&girdle, &HeadParams::half_bezel(40.0)).expect("head");
        assert_eq!(head.prongs.len(), 4);
        assert!(head.prong_profile_ignored && checked_closed(&head));
        let (size, height) = (HeadParams::default().prong_size_mm, HeadParams::default().height_above_girdle_mm);
        for p in head.prongs[0].mesh.vertices.iter().filter(|p| p[2] == height) {
            let (r, a) = (p[0].hypot(p[1]), p[1].atan2(p[0]).to_degrees());
            assert!((25.0 - 0.01..=65.01).contains(&a) && r > 2.9 && r < 3.2 + size, "{r} {a}");
        }
        assert!(head.summary().contains("half bezel"));
    }

    #[test]
    fn the_seat_cut_removes_stone_under_the_girdle() {
        let spec = GemSpec::round(6.0, 3.72).expect("spec");
        let entity = crate::gem::gem_entity("Gem", &spec, None).expect("gem entity");
        let mesh = match &entity.geometry {
            crate::geometry::Geometry::Mesh(mesh) => mesh.clone(),
            _ => panic!("gem mesh"),
        };
        let girdle =
            GemGirdle::from_spec(&spec, &crate::geometry::Transform::identity()).expect("girdle");
        let mut params = SeatParams::default();
        params.count = 4;
        params.depth_mm = 0.15;
        let cutters = seat_cutters(&girdle, &params).expect("cutters");
        assert_eq!(cutters.len(), 4);
        assert!(cutters.iter().all(|cutter| inspect_solid(cutter).is_ok()));
        let cut = cut_seats(&mesh, &girdle, &params).expect("seat cut");
        let before = inspect_solid(&mesh).expect("before");
        let after = inspect_solid(&cut.seated).expect("after");
        assert!(cut.removed_mm3 > 0.0);
        assert!(after.volume_mm3 < before.volume_mm3);
        assert!((after.volume_mm3 - (before.volume_mm3 - cut.removed_mm3)).abs() < 1.0e-6);
        assert!(cut.summary().contains("4 seats"));
        params.depth_mm = 0.0;
        let none = cut_seats(&mesh, &girdle, &params).expect("no seat cut");
        assert_eq!(none.count(), 0);
        assert_eq!(none.removed_mm3, 0.0);
    }

    #[test]
    fn a_user_bezier_section_drives_the_prongs() {
        let girdle = round_gem();
        let section = Profile::from_bezier(
            "Bezier",
            &[(0.0, 0.0), (0.5, 0.1), (0.55, 0.8), (0.0, 1.0)],
            40,
        );
        let bezier = section.expect("bezier profile");
        let mut params = HeadParams::basket(4);
        let plain = build(&girdle, &params).expect("plain head");
        params.profile_section = Some(bezier.points.clone());
        let custom = build(&girdle, &params).expect("bezier head");
        assert_eq!(custom.prongs.len(), plain.prongs.len());
        assert!((custom.volume_mm3 - plain.volume_mm3).abs() > 1.0e-6);
        assert!(custom.prongs.iter().all(|p| inspect_solid(&p.mesh).is_ok()));
        params.profile_section = Some(vec![(0.0, 0.0), (0.0, 0.0)]);
        assert!(build(&girdle, &params).is_err());
    }

    #[test]
    fn an_unknown_profile_is_a_typed_error() {
        let girdle = round_gem();
        let mut params = HeadParams::basket(4);
        params.prong_profile = "Unobtainium".to_string();
        let error = build(&girdle, &params).expect_err("profile");
        assert!(format!("{error:?}").contains("prong profile"));
        assert_eq!(ProfileLibrary::builtin(ProfileKind::Prong).len(), 5);
        assert!(ProfileLibrary::find(ProfileKind::Rail, "bead").is_ok());
        assert!(ProfileLibrary::find(ProfileKind::Edge, "chamfer").is_ok());
    }

    #[test]
    fn a_level_four_edit_touches_only_the_selected_prong() {
        let girdle = round_gem();
        let mut params = HeadParams::basket(6);
        let mut head = build(&girdle, &params).expect("head");
        let before: Vec<Point3> = head.prongs[0].mesh.vertices.clone();
        let rail_before = head.rails[0].mesh.vertices.clone();
        let edit = HeadEdit {
            level: HeadLevel::Individual,
            element: Some(HeadElement::Prong(2)),
            field: HeadField::ProngSize,
            value: 1.2,
        };
        apply_edit(&mut head, &girdle, &mut params, &edit).expect("edit");
        assert_eq!(head.prongs[0].mesh.vertices, before);
        assert_eq!(head.rails[0].mesh.vertices, rail_before);
        assert_eq!(head.prongs[2].diameter_mm, 1.2);
        assert!(head.prongs[2].volume_mm3 > 0.0);
    }

    #[test]
    fn an_overall_edit_rebuilds_every_prong() {
        let girdle = round_gem();
        let mut params = HeadParams::basket(4);
        let mut head = build(&girdle, &params).expect("head");
        let edit = HeadEdit {
            level: HeadLevel::Overall,
            element: None,
            field: HeadField::HeightAboveGirdle,
            value: 2.2,
        };
        apply_edit(&mut head, &girdle, &mut params, &edit).expect("edit");
        assert!(head.prongs.iter().all(|p| (p.height_mm - 2.2).abs() < 1.0e-9));
        let refused = HeadEdit { value: -1.0, ..edit };
        let kept = head.clone();
        assert!(apply_edit(&mut head, &girdle, &mut params, &refused).is_err());
        assert_eq!(head, kept);
    }

    #[test]
    fn seat_frames_are_stable_and_on_the_girdle() {
        let girdle = round_gem();
        let params = SeatParams::default();
        let first = seat_frames(&girdle, &params).expect("seats");
        let second = seat_frames(&girdle, &params).expect("seats");
        assert_eq!(first, second);
        assert_eq!(first.len(), 4);
        for frame in &first {
            let offset = crate::settings::sub(frame.origin, girdle.center);
            let axial = crate::settings::dot(offset, girdle.normal);
            assert!((axial + params.depth_mm).abs() < 1.0e-6);
            assert!((norm(frame.normal) - 1.0).abs() < 1.0e-9);
        }
        assert!(first[0].id.ends_with("seat:01"));
    }

    #[test]
    fn a_rebuild_is_deterministic_and_a_new_gem_replaces_the_ids() {
        let girdle = round_gem();
        let feature = HeadFeature::new("head:1", "gem:r1", HeadParams::basket(4));
        let first = rebuild(&feature, &girdle).expect("first");
        let second = rebuild(&feature, &girdle).expect("second");
        assert_eq!(first, second);
        let other = GemGirdle::round("gem:r2", [0.0, 0.0, 0.0], 6.0, [0.0, 0.0, 1.0]).expect("gem");
        let (updated, action) = update(&feature, &other).expect("update");
        assert_eq!(action, HeadUpdate::Replaced);
        assert!(updated.prong_ids()[0].starts_with("gem:r2"));
        let (preserved, action) = update(&feature, &girdle).expect("update");
        assert_eq!(action, HeadUpdate::Preserved);
        assert_eq!(preserved.prong_ids(), first.prong_ids());
    }

    #[test]
    fn non_round_girdles_build_and_keep_prong_symmetry() {
        let spec = GemSpec {
            shape: GemShape::Oval,
            cut: crate::gem::GemCut::Diamond,
            length_mm: 8.0,
            width_mm: 6.0,
            girdle_mm: 0.2,
            crown_height_mm: 1.6,
            pavilion_depth_mm: 3.2,
            crown_angle_deg: 34.0,
            facet_count: 8,
            pavilion_rows: 1,
            bulge: 0.0,
            corner_mm: 0.0,
            profile: None,
        };
        let girdle = GemGirdle::from_spec(&spec, &Transform::identity()).expect("girdle");
        let params = HeadParams::basket(8);
        let head = build(&girdle, &params).expect("head");
        assert_eq!(head.prongs.len(), 8);
        let center = girdle.center;
        // Every prong stands on the oval outline: the in-plane distance to the nearest outline
        // sample is zero, and the gem's long/short axes are both represented.
        let samples = sample_outline(&girdle.outline, 512).expect("samples");
        let mut longest = 0.0_f64;
        let mut shortest = f64::INFINITY;
        for prong in &head.prongs {
            let offset = crate::settings::sub(prong.tip, center);
            let axial = crate::settings::dot(offset, girdle.normal);
            let in_plane = crate::settings::sub(offset, crate::settings::mul(girdle.normal, axial));
            let world = crate::settings::add(center, in_plane);
            let nearest = samples
                .iter()
                .map(|point| norm(crate::settings::sub(*point, world)))
                .fold(f64::INFINITY, f64::min);
            assert!(
                (0.35..0.8).contains(&(nearest / params.prong_size_mm)),
                "prong sits {nearest} mm from the outline"
            );
            let radial = norm(in_plane);
            longest = longest.max(radial);
            shortest = shortest.min(radial);
        }
        assert!(longest > shortest + 0.5, "oval should not look round: {shortest}..{longest}");
        assert!(checked_closed(&head));
    }

    fn checked_closed(head: &HeadSetting) -> bool {
        head.bodies().all(|mesh| {
            crate::settings::inspect_oriented_solid(mesh).is_ok()
                && crate::settings::signed_volume(&mesh.vertices, &mesh.faces) > 0.0
        })
    }

    #[test]
    fn phase1_head_controls_alter_prong_and_rail_geometry() {
        let girdle = round_gem();
        let base = build(&girdle, &HeadParams::basket(4)).expect("base");

        let mut steep = HeadParams::basket(4);
        steep.top_angle_deg = 75.0;
        steep.dome_ratio = Some(0.4);
        steep.prong_x_size_mm = Some(1.1);
        steep.prong_y_size_mm = Some(0.7);
        steep.rail_y_size_mm = Some(0.35);
        let edited = build(&girdle, &steep).expect("edited");
        assert!(checked_closed(&edited));
        assert!((edited.volume_mm3 - base.volume_mm3).abs() > 1.0e-3);

        let mut unsheared = steep.clone();
        unsheared.shear_rails = false;
        let plain_rails = build(&girdle, &unsheared).expect("unsheared");
        assert!(checked_closed(&plain_rails));
        assert_ne!(
            edited.rails[0].mesh.vertices,
            plain_rails.rails[0].mesh.vertices
        );
    }
}
