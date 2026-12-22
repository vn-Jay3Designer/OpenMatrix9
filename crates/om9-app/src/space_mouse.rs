// SPDX-License-Identifier: LGPL-2.1-or-later
//! 3Dconnexion 3D mouse: report decoding and motion integration.
//!
//! The device sends the current deflection of its cap about 60 to 125 times a second. Deflection is
//! a speed, so it is integrated over the time between reports and the camera takes the whole sum
//! once per rendered frame. The travelled angle therefore does not depend on the frame rate.
//!
//! Only the Fit key (the right key of the two-key models) acts here, as in Blender. The others
//! are left to the 3Dconnexion software: the user assigns keystrokes or a radial menu there, and
//! those arrive as ordinary keyboard input. Handling them here too would run both.
use crate::camera_rig::CameraRig;
use om9_core::geometry::Point3;
use om9_scene::{
    camera::{Camera, Viewport},
    scene::{RenderBuffers, Scene},
};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// Nominal full travel. Some models go further, and then simply move faster.
const FULL_SCALE: f64 = 350.;
/// Raw counts of sensor noise around rest; ignoring them lets the window sleep.
const NOISE: i16 = 4;
/// A held cap keeps reporting. Silence for this long means that the device is gone.
const HOLD: Duration = Duration::from_millis(250);
/// Longest motion one frame may apply, so that a stalled frame cannot throw the view away.
const MAX_STEP: f64 = 0.15;
/// The 3Dconnexion driver scrolls in applications that it does not know. Those wheel events
/// arrive around the reports, so the wheel is ignored for this long after the last deflection.
const WHEEL_GUARD: Duration = Duration::from_millis(150);

/// Cap motion since the previous frame, in seconds at full deflection. Axes are those of the
/// screen: right, up and towards the user; rotations follow the right-hand rule about them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub shift: [f64; 3],
    pub turn: [f64; 3],
    /// The cap is still deflected, so another frame is needed.
    pub active: bool,
}

#[derive(Default)]
struct State {
    axes: [f64; 6],
    travelled: [f64; 6],
    reported: Option<Instant>,
    integrated: Option<Instant>,
    deflected: Option<Instant>,
    fit_down: bool,
    fit: bool,
}

/// Whether a key report holds the Fit key down; `None` for reports without keys.
fn fit_key(product: u32, id: u8, body: &[u8]) -> Option<bool> {
    match id {
        // One bit per key. The SpacePilot and SpaceExplorer order their keys differently, and
        // the Spaceball 5000 and SpaceTraveler have no Fit key.
        3 => {
            let bit = match product {
                0xc625 => 14,
                0xc627 => 10,
                0xc621 | 0xc623 => return None,
                _ => 1,
            };
            Some(body.get(bit / 8).is_some_and(|keys| keys >> (bit % 8) & 1 == 1))
        }
        // Newer devices list the numbers of all keys that are down; Fit is 2.
        0x1c => Some(body.chunks_exact(2).any(|key| key == [2, 0])),
        _ => None,
    }
}

fn axis(bytes: &[u8], index: usize) -> f64 {
    let raw = i16::from_le_bytes([bytes[index * 2], bytes[index * 2 + 1]]);
    if raw.unsigned_abs() < NOISE.unsigned_abs() { 0. } else { (f64::from(raw) / FULL_SCALE).clamp(-2., 2.) }
}

/// Device axes (right, towards the user, down) to screen axes (right, up, towards the user).
fn screen(bytes: &[u8]) -> [f64; 3] {
    [axis(bytes, 0), -axis(bytes, 2), axis(bytes, 1)]
}

impl State {
    fn moving(&self) -> bool {
        self.axes.iter().any(|v| *v != 0.)
    }

    fn advance(&mut self, now: Instant) {
        if let (Some(from), Some(reported)) = (self.integrated, self.reported) {
            let held = now.min(reported + HOLD).saturating_duration_since(from).as_secs_f64();
            for (sum, axis) in self.travelled.iter_mut().zip(self.axes) {
                *sum = (*sum + axis * held).clamp(-MAX_STEP, MAX_STEP);
            }
            if now > reported + HOLD {
                self.axes = [0.; 6];
            }
        }
        self.integrated = Some(now);
    }

    /// Returns whether the window must be woken: the cap left its rest position or Fit went down.
    fn report(&mut self, product: u32, data: &[u8], now: Instant) -> bool {
        let Some((&id, body)) = data.split_first() else { return false };
        if let Some(down) = fit_key(product, id, body) {
            let pressed = down && !self.fit_down;
            self.fit_down = down;
            self.fit |= pressed;
            return pressed;
        }
        if !matches!(id, 1 | 2) || body.len() < 6 {
            return false;
        }
        self.advance(now);
        let rested = !self.moving();
        if id == 1 {
            self.axes[..3].copy_from_slice(&screen(body));
            // Newer devices send the rotation in the same report.
            if body.len() >= 12 {
                self.axes[3..].copy_from_slice(&screen(&body[6..]));
            }
        } else {
            self.axes[3..].copy_from_slice(&screen(body));
        }
        self.reported = Some(now);
        if self.moving() {
            self.deflected = Some(now);
        }
        rested && self.moving()
    }

    fn rest(&mut self) {
        self.axes = [0.; 6];
        self.travelled = [0.; 6];
        self.fit_down = false;
        self.fit = false;
    }

    fn take(&mut self, now: Instant) -> Motion {
        self.advance(now);
        let [a, b, c, d, e, f] = std::mem::take(&mut self.travelled);
        Motion { shift: [a, b, c], turn: [d, e, f], active: self.moving() }
    }
}

/// State shared by the reader thread and the window. Locks are held for a few arithmetic steps.
#[derive(Clone, Default)]
pub struct SpaceMouse(Arc<Mutex<State>>);

impl SpaceMouse {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Decodes one HID report. `true` asks the caller to wake the window.
    pub fn report(&self, product: u32, data: &[u8], now: Instant) -> bool {
        self.state().report(product, data, now)
    }
    /// Forgets the deflection, travel and key, as when another application comes to the front.
    pub fn rest(&self) {
        self.state().rest();
    }
    pub fn take(&self, now: Instant) -> Motion {
        self.state().take(now)
    }
    /// Whether Fit was pressed since the last call.
    pub fn take_fit(&self) -> bool {
        std::mem::take(&mut self.state().fit)
    }
    /// Whether a wheel event at `now` may be the driver's emulation of the cap.
    pub fn owns_wheel(&self, now: Instant) -> bool {
        self.state()
            .deflected
            .is_some_and(|last| now.saturating_duration_since(last) < WHEEL_GUARD)
    }

    /// Starts listening to the device. Only Windows delivers its reports to applications.
    #[cfg(windows)]
    pub fn listen(&self, context: eframe::egui::Context) -> std::io::Result<Listener> {
        use om9_native_owner::space_mouse::{Packet, Reader};
        let mouse = self.clone();
        Reader::start(move |packet| match packet {
            Packet::Report { product, data } => {
                if mouse.report(product, data, Instant::now()) {
                    context.request_repaint();
                }
            }
            Packet::Background => mouse.rest(),
        })
    }
}

#[cfg(windows)]
pub type Listener = om9_native_owner::space_mouse::Reader;

/// The surface search reads every triangle of the objects under the middle of the view. Above this
/// many the nearest object's box is used, so that starting a motion never stalls a frame.
const SEARCH_TRIANGLES: usize = 1_000_000;

/// Where a motion that starts now should orbit, as Blender's automatic orbit center: the middle of
/// the model while it is in view, otherwise the surface in the middle of a close-up.
pub fn orbit_center(scene: &Scene, camera: &Camera, viewport: Viewport) -> Option<Point3> {
    let middle = [0, 1].map(|a| viewport.origin[a] + viewport.size[a] * 0.5);
    let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let mut triangles = 0;
    let mut meshes = Vec::new();
    let mut nearest: Option<(f64, Point3)> = None;
    for object in scene.objects.iter().filter(|object| object.visible) {
        let Ok(Some(corners)) = object.display_bounds_corners() else { continue };
        let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        let mut center = [0.; 3];
        for corner in corners {
            for axis in 0..3 {
                min[axis] = min[axis].min(corner[axis]);
                max[axis] = max[axis].max(corner[axis]);
                center[axis] += corner[axis] / 8.;
            }
            // A corner behind the eye leaves the box open on every side.
            let screen = camera.project(corner, viewport).ok().flatten().map(|p| p.screen);
            for axis in 0..2 {
                low[axis] = low[axis].min(screen.map_or(f64::NEG_INFINITY, |s| s[axis]));
                high[axis] = high[axis].max(screen.map_or(f64::INFINITY, |s| s[axis]));
            }
        }
        if (0..2).all(|a| low[a] <= middle[a] && middle[a] <= high[a]) {
            if let RenderBuffers::Mesh { vertices, triangles: faces, .. } = object.buffers.as_ref()
                && let Ok(transform) = object.display_transform()
                && let Ok(to_local) = om9_core::top11::inverse_affine(transform)
            {
                triangles += faces.len();
                meshes.push((vertices, faces, to_local));
            }
            if let Ok(Some(projected)) = camera.project(center, viewport)
                && nearest.is_none_or(|(depth, _)| projected.depth < depth)
            {
                nearest = Some((projected.depth, center));
            }
        }
    }
    if min[0] > max[0] {
        return None;
    }
    let center: Point3 = std::array::from_fn(|a| (min[a] + max[a]) * 0.5);
    let in_view = (0..8).all(|corner| {
        // Four fifths of the box is enough, so a model that slightly overlaps the frame counts.
        let point = std::array::from_fn(|a| {
            center[a] + (max[a] - min[a]) * if corner >> a & 1 == 0 { -0.4 } else { 0.4 }
        });
        camera.project(point, viewport).ok().flatten().is_some_and(|p| {
            (0..2).all(|a| (0.0..=viewport.size[a]).contains(&(p.screen[a] - viewport.origin[a])))
        })
    });
    if in_view {
        return Some(center);
    }
    let surface = if triangles > SEARCH_TRIANGLES { None } else {
        camera.ray(middle, viewport).ok().and_then(|ray| {
            let ahead = std::array::from_fn(|a| ray.origin[a] + ray.direction[a]);
            meshes
                .iter()
                .filter_map(|(vertices, faces, to_local)| {
                    // An affine map keeps the ray parameter, so hits of all objects compare.
                    let origin = to_local.point(ray.origin).ok()?;
                    let direction = subtract(to_local.point(ahead).ok()?, origin);
                    faces
                        .iter()
                        .filter_map(|(face, _)| hit(origin, direction, face.map(|v| vertices[v as usize])))
                        .min_by(f64::total_cmp)
                })
                .min_by(f64::total_cmp)
                .map(|t| std::array::from_fn(|a| ray.origin[a] + ray.direction[a] * t))
        })
    };
    // Curves, points and a look through a hole have no surface in the middle.
    surface.or(nearest.map(|(_, center)| center))
}

fn subtract(a: Point3, b: Point3) -> Point3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: Point3, b: Point3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Ray parameter where the ray meets either side of the triangle.
fn hit(origin: Point3, direction: Point3, [a, b, c]: [Point3; 3]) -> Option<f64> {
    let (u_edge, v_edge) = (subtract(b, a), subtract(c, a));
    let p = cross(direction, v_edge);
    let scale = dot(u_edge, p);
    if scale == 0. {
        return None;
    }
    let from = subtract(origin, a);
    let u = dot(from, p) / scale;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(from, u_edge);
    let v = dot(direction, q) / scale;
    if v < 0. || u + v > 1. {
        return None;
    }
    let t = dot(v_edge, q) / scale;
    (t > 0.).then_some(t)
}

/// The same view with its target moved along the line of sight to the depth of `center`.
pub fn retarget(camera: &Camera, center: Point3) -> Option<Camera> {
    let mut rig = CameraRig::from_camera(camera)?;
    let forward = rig.orientation.rotate([0., 0., -1.]);
    let depth: f64 = (0..3).map(|a| (center[a] - camera.eye[a]) * forward[a]).sum();
    if !depth.is_finite() || depth <= camera.near_mm {
        return None;
    }
    rig.distance = depth;
    rig.pivot = std::array::from_fn(|a| camera.eye[a] + forward[a] * depth);
    let mut out = rig.to_camera(camera)?;
    out.far_mm = out.far_mm.max(camera.far_mm);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(id: u8, axes: &[i16]) -> Vec<u8> {
        std::iter::once(id).chain(axes.iter().flat_map(|a| a.to_le_bytes())).collect()
    }

    const COMPACT: u32 = 0xc635;

    #[test]
    fn travel_is_the_same_at_any_frame_rate() {
        let start = Instant::now();
        let travel = |frame_ms: u64| {
            let mouse = SpaceMouse::default();
            let mut sum = 0.;
            for ms in 0..=1000 {
                let now = start + Duration::from_millis(ms);
                if ms % 8 == 0 {
                    mouse.report(COMPACT, &packet(2, &[0, 0, -350]), now);
                }
                if ms % frame_ms == 0 {
                    sum += mouse.take(now).turn[1];
                }
            }
            sum
        };
        for frame in [4, 10, 40, 100] {
            assert!((travel(frame) - 1.).abs() < 1e-9, "{frame} ms: {}", travel(frame));
        }
    }

    #[test]
    fn split_and_combined_reports_agree() {
        let now = Instant::now();
        let later = now + Duration::from_millis(16);
        let (old, new) = (SpaceMouse::default(), SpaceMouse::default());
        assert!(old.report(COMPACT, &packet(1, &[350, -120, 60]), now));
        assert!(!old.report(COMPACT, &packet(2, &[-40, 200, 350]), now), "one wake per motion");
        assert!(new.report(COMPACT, &packet(1, &[350, -120, 60, -40, 200, 350]), now));
        let motion = new.take(later);
        assert_eq!(old.take(later), motion);
        assert!(motion.active);
        assert!(motion.shift[0] > 0. && motion.shift[1] < 0. && motion.shift[2] < 0.);
        assert!(motion.turn[0] < 0. && motion.turn[1] < 0. && motion.turn[2] > 0.);
    }

    #[test]
    fn wakes_once_and_stops_at_rest_or_silence() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mouse = SpaceMouse::default();
        assert!(!mouse.report(COMPACT, &packet(1, &[3, -2, 1]), at(0)), "sensor noise");
        assert!(mouse.report(COMPACT, &packet(1, &[0, 0, 200]), at(8)));
        assert!(!mouse.report(COMPACT, &packet(1, &[0, 0, 210]), at(16)));
        assert!(mouse.owns_wheel(at(100)) && !mouse.owns_wheel(at(500)));
        mouse.report(COMPACT, &packet(1, &[0, 0, 0]), at(24));
        assert!(!mouse.take(at(24)).active);
        assert_eq!(mouse.take(at(900)), Motion::default());
        // An unplugged device never reports its return to rest.
        assert!(mouse.report(COMPACT, &packet(1, &[0, 0, 350]), at(1000)));
        let motion = mouse.take(at(9000));
        assert!(!motion.active && motion.shift[1].abs() <= MAX_STEP);
        assert!(mouse.report(COMPACT, &packet(1, &[0, 0, 350]), at(9001)), "wakes again");
    }

    #[test]
    fn only_the_fit_key_acts_and_broken_reports_are_ignored() {
        let now = Instant::now();
        let mouse = SpaceMouse::default();
        for data in [&[][..], &[1], &[1, 0, 9], &[3], &[3, 0b01, 0], &[0x1c, 1], &[0x1c, 1, 0, 12, 0], &[99; 13]] {
            assert!(!mouse.report(COMPACT, data, now));
        }
        assert_eq!(mouse.take(now + Duration::from_millis(16)), Motion::default());
        assert!(!mouse.take_fit());
        for down in [&[3, 0b10, 0][..], &[0x1c, 2, 0, 0, 0]] {
            assert!(mouse.report(COMPACT, down, now));
            assert!(!mouse.report(COMPACT, down, now), "held, not pressed again");
            assert!(mouse.take_fit() && !mouse.take_fit());
            assert!(!mouse.report(COMPACT, &[down[0], 0, 0, 0, 0], now));
        }
        assert!(!mouse.report(0xc627, &[3, 0b10, 0], now), "key 2 of the SpaceExplorer");
    }
}
