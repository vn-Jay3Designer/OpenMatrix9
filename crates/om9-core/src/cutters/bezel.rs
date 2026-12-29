// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bezel Cutter Builder (`gvBezelCutter`, `OM9-L3-04-16-004`, manual book 2 pages 286-288).
//!
//! A ring of cutters round the stone that scallop a bezel. Each cutter runs outward from the
//! girdle: its section is the Edge Profile, as wide and high as the X/Y Inside sizes at the end
//! closest to the stone and the X/Y Outside sizes at the far end. Cutter Length is its length,
//! Cutter Angle tilts the far end up, X Offset turns the cutters round the stone, Y Offset moves
//! them away from it and Z Offset up or down. At offset 0 a cutter starts at the girdle outline,
//! centred on the girdle plane (the top edge of a default bezel).
use crate::{
    Error, Result,
    cutters::{MAX_CUTTERS, MIN_CUTTER_MM, volume_mm3},
    geometry::{Mesh, Point3},
    settings::{
        add, cross, head::GemGirdle, mul, unit,
    },
};

/// Where the first cutter sits around the girdle (manual: "Position Even/Odd").
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutterPosition {
    /// The metal left standing sits at the top and bottom of the stone.
    Odd,
    /// The metal is offset from the top and bottom: a cutter sits there.
    Even,
}

impl CutterPosition {
    pub const ALL: [Self; 2] = [Self::Odd, Self::Even];

    pub fn label(self) -> &'static str {
        match self {
            Self::Odd => "Odd",
            Self::Even => "Even",
        }
    }

    pub fn from_tag(tag: &str) -> Result<Self> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "odd" => Ok(Self::Odd),
            "even" => Ok(Self::Even),
            _ => Err(Error::Invalid("bezel cutter position")),
        }
    }

    /// Steps from the top of the stone to the first cutter.
    pub fn start_steps(self) -> f64 {
        match self {
            Self::Odd => 0.5,
            Self::Even => 0.0,
        }
    }
}

/// The Bezel Cutter controls of the Cutters chapter.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BezelCutterDims {
    /// Length of the cutter, mm.
    pub cutter_length_mm: f64,
    /// Width of the end closest to the stone, mm.
    pub x_inside_mm: f64,
    /// Width of the end farthest from the stone, mm.
    pub x_outside_mm: f64,
    /// Height of the end closest to the stone, mm.
    pub y_inside_mm: f64,
    /// Height of the end farthest from the stone, mm.
    pub y_outside_mm: f64,
    /// Tilt of the cutter, degrees: positive lifts the far end.
    pub cutter_angle_deg: f64,
    /// Turns the cutters around the stone, mm along the girdle.
    pub x_offset_mm: f64,
    /// Moves the cutters away from the stone, mm.
    pub y_offset_mm: f64,
    /// Moves the cutters up or down, mm.
    pub z_offset_mm: f64,
    /// Number of cutters around the stone.
    pub count: u8,
    pub position: CutterPosition,
}

impl Default for BezelCutterDims {
    fn default() -> Self {
        Self {
            cutter_length_mm: 1.50,
            x_inside_mm: 0.90,
            x_outside_mm: 1.30,
            y_inside_mm: 0.90,
            y_outside_mm: 1.30,
            cutter_angle_deg: 0.0,
            x_offset_mm: 0.0,
            y_offset_mm: -0.30,
            z_offset_mm: 0.0,
            count: 12,
            position: CutterPosition::Odd,
        }
    }
}

impl BezelCutterDims {
    /// Round cutters that leave a little under half of the bezel standing between them.
    pub fn for_girdle(girdle: &GemGirdle) -> Self {
        let plain = Self::default();
        let neat = |value: f64| (value * 100.0).round() / 100.0;
        let length = girdle.outline_length_mm();
        let step = length / f64::from(plain.count);
        let radius = length / std::f64::consts::TAU;
        if !step.is_finite() || step <= 0.0 {
            return plain;
        }
        let inside = neat((step * 0.55).max(0.1));
        let outside = neat(inside * (radius + plain.cutter_length_mm + plain.y_offset_mm) / radius);
        Self { x_inside_mm: inside, y_inside_mm: inside, x_outside_mm: outside, y_outside_mm: outside, ..plain }
    }

    pub fn validate(&self) -> Result<()> {
        let within = |value: f64, low: f64, high: f64, what: &'static str| {
            if value.is_finite() && (low..=high).contains(&value) { Ok(()) } else { Err(Error::Invalid(what)) }
        };
        if !(3..=(MAX_CUTTERS.min(u8::MAX as usize) as u8)).contains(&self.count) {
            return Err(Error::Invalid("bezel cutter count"));
        }
        within(self.cutter_length_mm, MIN_CUTTER_MM, 50.0, "bezel cutter cutter length")?;
        within(self.x_inside_mm, MIN_CUTTER_MM, 50.0, "bezel cutter x inside")?;
        within(self.x_outside_mm, MIN_CUTTER_MM, 50.0, "bezel cutter x outside")?;
        within(self.y_inside_mm, MIN_CUTTER_MM, 50.0, "bezel cutter y inside")?;
        within(self.y_outside_mm, MIN_CUTTER_MM, 50.0, "bezel cutter y outside")?;
        within(self.cutter_angle_deg, -85.0, 85.0, "bezel cutter angle")?;
        within(self.x_offset_mm, -50.0, 50.0, "bezel cutter x offset")?;
        within(self.y_offset_mm, -20.0, 20.0, "bezel cutter y offset")?;
        within(self.z_offset_mm, -20.0, 20.0, "bezel cutter z offset")
    }

    /// Where cutter `index` stands around the outline, as a fraction from its +X end.
    pub fn fraction(&self, index: usize, outline_mm: f64) -> f64 {
        0.25 + (index as f64 + self.position.start_steps()) / f64::from(self.count)
            + self.x_offset_mm / outline_mm.max(1.0e-6)
    }

    /// Both ends in the cutter's own frame: distance beyond the girdle, width, lowest point and
    /// height, mm.
    pub fn ends(&self) -> ((f64, f64, f64, f64), (f64, f64, f64, f64)) {
        let (sin, cos) = self.cutter_angle_deg.to_radians().sin_cos();
        (
            (0.0, self.x_inside_mm, self.z_offset_mm - self.y_inside_mm * 0.5, self.y_inside_mm),
            (
                self.cutter_length_mm * cos,
                self.x_outside_mm,
                self.z_offset_mm + self.cutter_length_mm * sin - self.y_outside_mm * 0.5,
                self.y_outside_mm,
            ),
        )
    }
}

/// The built bezel cutters.
#[derive(Debug, Clone, PartialEq)]
pub struct BezelCutterSet {
    pub gem_id: String,
    pub cutters: Vec<Mesh>,
    pub volumes_mm3: Vec<f64>,
    pub total_volume_mm3: f64,
    pub summary: String,
}

impl BezelCutterSet {
    pub fn count(&self) -> usize {
        self.cutters.len()
    }

    pub fn is_cutter(&self) -> bool {
        true
    }
}

/// Build the dimensional bezel cutters around the gem's girdle.
pub fn build(girdle: &GemGirdle, dims: &BezelCutterDims) -> Result<BezelCutterSet> {
    build_with_profile(girdle, dims, None)
}

/// Build the dimensional bezel cutters around the gem's girdle, optionally shaping the block's
/// `(t, n)` cross-section with a built-in/custom edge profile (`pts` in `[0..=1, 0..=1]`).
pub fn build_with_profile(
    girdle: &GemGirdle,
    dims: &BezelCutterDims,
    profile: Option<&[(f64, f64)]>,
) -> Result<BezelCutterSet> {
    girdle.validate()?;
    dims.validate()?;
    let ((r0, x_in, n0, y_in), (r1, x_out, n1, y_out)) = dims.ends();
    let count = dims.count as usize;
    let perimeter = girdle.outline_length_mm();
    // A true round section: the library's rounded corner is meant for a bezel's edge.
    let round: Vec<(f64, f64)> = (0..32)
        .map(|k| {
            let (sin, cos) = (std::f64::consts::TAU * f64::from(k) / 32.0).sin_cos();
            (cos * 0.5, 0.5 + sin * 0.5)
        })
        .collect();
    let section = match profile {
        Some(points) => symmetric_edge_polygon(points).ok_or(Error::Invalid("bezel cutter edge profile"))?,
        None => round,
    };
    let mut cutters = Vec::with_capacity(count);
    let mut volumes = Vec::with_capacity(count);
    for index in 0..count {
        let point = girdle.point_at_fraction(dims.fraction(index, perimeter))?;
        let outward = girdle.outward_at(point)?;
        let tangent = unit(cross(girdle.normal, outward))?;
        let centre = add(point, mul(outward, dims.y_offset_mm));
        let place = |radius: f64, side: f64, axial: f64| -> Point3 {
            add(add(add(centre, mul(outward, radius)), mul(tangent, side)), mul(girdle.normal, axial))
        };
        let k = section.len() as u32;
        let mut corners: Vec<Point3> = section.iter().map(|&(u, v)| place(r0, u * x_in, n0 + v * y_in)).collect();
        corners.extend(section.iter().map(|&(u, v)| place(r1, u * x_out, n1 + v * y_out)));
        let mut faces: Vec<Vec<u32>> = (0..k).map(|j| {
            let next = (j + 1) % k;
            vec![j, next, k + next, k + j]
        }).collect();
        faces.push((0..k).rev().collect());
        faces.push((k..2 * k).collect());
        let mesh = crate::cutters::solid(corners, faces)?;
        let volume = volume_mm3(&mesh)?;
        if volume <= 1.0e-9 {
            return Err(Error::Invalid("bezel cutter volume"));
        }
        cutters.push(mesh);
        volumes.push(volume);
    }
    let total = volumes.iter().sum::<f64>();
    let summary = format!(
        "Bezel cutters: {} x {:.2} mm ({} position)",
        cutters.len(),
        dims.cutter_length_mm,
        dims.position.label()
    );
    Ok(BezelCutterSet {
        gem_id: girdle.gem_id.clone(),
        cutters,
        volumes_mm3: volumes,
        total_volume_mm3: total,
        summary,
    })
}

fn symmetric_edge_polygon(pts: &[(f64, f64)]) -> Option<Vec<(f64, f64)>> {
    if pts.len() < 3 {
        return None;
    }
    let mut ring: Vec<(f64, f64)> = Vec::with_capacity(pts.len() * 2);
    for &(r, z) in pts {
        let pt = (r * 0.5, z);
        if ring.last().is_none_or(|prev| (prev.0 - pt.0).abs() > 1.0e-9 || (prev.1 - pt.1).abs() > 1.0e-9) {
            ring.push(pt);
        }
    }
    for &(r, z) in pts.iter().rev() {
        if r.abs() <= 1.0e-9 {
            continue;
        }
        let pt = (-r * 0.5, z);
        if ring.last().is_none_or(|prev| (prev.0 - pt.0).abs() > 1.0e-9 || (prev.1 - pt.1).abs() > 1.0e-9) {
            ring.push(pt);
        }
    }
    if ring.len() >= 3 && (ring[0].0 - ring[ring.len() - 1].0).abs() <= 1.0e-9 && (ring[0].1 - ring[ring.len() - 1].1).abs() <= 1.0e-9 {
        ring.pop();
    }
    if ring.len() < 3 {
        return None;
    }
    let area: f64 = ring
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let q = ring[(i + 1) % ring.len()];
            p.0 * q.1 - q.0 * p.1
        })
        .sum();
    if area.abs() <= 1.0e-9 {
        return None;
    }
    if area < 0.0 {
        ring.reverse();
    }
    Some(ring)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_gem() -> GemGirdle {
        GemGirdle::round("gem:b1", [0.0, 0.0, 0.0], 6.5, [0.0, 0.0, 1.0]).expect("girdle")
    }

    #[test]
    fn the_dimensional_builder_makes_one_closed_block_per_cutter() {
        let girdle = round_gem();
        let dims = BezelCutterDims::default();
        let set = build(&girdle, &dims).expect("bezel cutters");
        assert_eq!(set.count(), dims.count as usize);
        for cutter in &set.cutters {
            assert!(crate::settings::inspect_solid(cutter).expect("closed").closed);
        }
        assert!(set.total_volume_mm3 > 0.0);
        assert!(set.summary.contains("Odd"));
    }

    #[test]
    fn odd_leaves_metal_and_even_cuts_at_the_top_of_the_stone() {
        let girdle = round_gem();
        let nearest_top = |position| {
            let dims = BezelCutterDims { position, ..BezelCutterDims::for_girdle(&girdle) };
            build(&girdle, &dims).unwrap().cutters.iter().map(|mesh| {
                let n = mesh.vertices.len() as f64;
                let (x, y) = mesh.vertices.iter().fold((0.0, 0.0), |c, v| (c.0 + v[0] / n, c.1 + v[1] / n));
                x.atan2(y).to_degrees().abs()
            }).fold(f64::INFINITY, f64::min)
        };
        assert!((nearest_top(CutterPosition::Odd) - 15.0).abs() < 0.05);
        assert!(nearest_top(CutterPosition::Even) < 0.05);
    }

    #[test]
    fn the_cutters_reach_through_a_default_bezel() {
        use crate::settings::bezel::{BezelParams, build as build_bezel};
        let girdle = round_gem();
        let bezel = build_bezel(&girdle, &BezelParams::default()).unwrap();
        let reach = bezel.mesh.vertices.iter().map(|v| v[0].hypot(v[1])).fold(0.0, f64::max);
        for mesh in build(&girdle, &BezelCutterDims::for_girdle(&girdle)).unwrap().cutters {
            let radii = mesh.vertices.iter().map(|v| v[0].hypot(v[1]));
            let (low, high) = radii.fold((f64::INFINITY, 0.0_f64), |b, r| (b.0.min(r), b.1.max(r)));
            assert!(low < girdle.radius_mm() && high > reach, "{low} {high} {reach}");
            assert!(crate::smooth_solid::smooth_faces(&mesh).unwrap().len() <= 4);
        }
    }

    #[test]
    fn an_impossible_block_is_refused() {
        let girdle = round_gem();
        for (dims, what) in [
            (BezelCutterDims { cutter_length_mm: 0.0, ..Default::default() }, "bezel cutter cutter length"),
            (BezelCutterDims { count: 0, ..Default::default() }, "bezel cutter count"),
        ] {
            assert_eq!(build(&girdle, &dims).err(), Some(Error::Invalid(what)));
        }
    }

    #[test]
    fn phase1_bezel_cutter_profiles_and_single_y_offset() {
        let girdle = round_gem();
        let mut d0 = BezelCutterDims::default();
        d0.y_offset_mm = 0.0;
        let mut d1 = d0.clone();
        d1.y_offset_mm = 0.4;
        // Single y_offset application keeps radial span equal to cutter_length_mm.
        let ((r0, _, _, _), (r1, _, _, _)) = d1.ends();
        assert!((r1 - r0 - d1.cutter_length_mm).abs() < 1.0e-9);
        let set0 = build(&girdle, &d0).expect("set0");
        let set1 = build(&girdle, &d1).expect("set1");
        assert!((set0.total_volume_mm3 - set1.total_volume_mm3).abs() < 0.2);

        for profile in crate::settings::head::ProfileLibrary::builtin(
            crate::settings::head::ProfileKind::Edge,
        ) {
            let shaped = build_with_profile(&girdle, &d0, Some(&profile.points)).expect("profiled");
            assert_eq!(shaped.count(), d0.count as usize);
            for mesh in &shaped.cutters {
                assert!(crate::settings::inspect_solid(mesh).expect("closed").closed);
            }
        }
    }
}
