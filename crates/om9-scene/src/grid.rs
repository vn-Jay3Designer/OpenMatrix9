// SPDX-License-Identifier: LGPL-2.1-or-later
use crate::camera::CPlane;
use om9_core::{Result, geometry::Point3};
#[derive(Debug, Clone, PartialEq)]
pub struct GridLine {
    pub start: Point3,
    pub end: Point3,
    pub color: [u8; 4],
    pub major: bool,
    pub axis: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    pub lines: Vec<GridLine>,
}
/// Size and colours of the construction grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSpec {
    /// Lines on each side of the origin.
    pub count: u32,
    pub spacing_mm: f64,
    /// Every how many lines a major one is drawn.
    pub major_every: u32,
    pub minor: [u8; 3],
    pub major: [u8; 3],
    pub x: [u8; 3],
    pub y: [u8; 3],
    pub z: [u8; 3],
}
impl Default for GridSpec {
    fn default() -> Self {
        Self {
            count: 20,
            spacing_mm: 1.,
            major_every: 5,
            minor: [48; 3],
            major: [97; 3],
            x: [210, 35, 35],
            y: [0, 200, 220],
            z: [235, 180, 50],
        }
    }
}
impl Grid {
    pub fn new(plane: CPlane) -> Result<Self> {
        Self::with_spec(plane, &GridSpec::default())
    }
    pub fn with_spec(plane: CPlane, spec: &GridSpec) -> Result<Self> {
        plane.validate()?;
        // Side View's local X/Y are world Y/Z. Keep the existing local colours
        // for other planes, while matching the world-axis colours in this view.
        let side = plane.x == [0., 1., 0.] && plane.y == [0., 0., 1.];
        let (x_axis, y_axis) = if side { (spec.y, spec.z) } else { (spec.x, spec.y) };
        let count = i64::from(spec.count);
        let extent = spec.count as f64 * spec.spacing_mm;
        let mut lines = Vec::with_capacity(spec.count as usize * 4 + 2);
        for i in -count..=count {
            let major = i % i64::from(spec.major_every.max(1)) == 0;
            let at = i as f64 * spec.spacing_mm;
            let shade = if major { spec.major } else { spec.minor };
            for (start, end, axis_colour) in [
                ([at, -extent, 0.], [at, extent, 0.], y_axis),
                ([-extent, at, 0.], [extent, at, 0.], x_axis),
            ] {
                let [r, g, b] = if i == 0 { axis_colour } else { shade };
                lines.push(GridLine {
                    start: plane.point(start)?,
                    end: plane.point(end)?,
                    color: [r, g, b, 255],
                    major,
                    axis: i == 0,
                });
            }
        }
        Ok(Self { lines })
    }
}
