// SPDX-License-Identifier: LGPL-2.1-or-later
//! Matrix 9 / Rhino 5 **Transform** core menu & Top 11 commands for OM9:
//! Move, Duplicate (Copy), Rotate, Rotate 3D, Mirror, Scale 3D/2D/1D,
//! Array Polar, Array Linear, Array (Rectangular).
//!
//! Design & Performance Rules:
//! - Independent implementation aligned with Rhino 5 / Matrix 9 prompts, defaults, and options.
//! - Zero geometry rebuild on Hover: sends 4x4 `preview_transforms` + lightweight vector guides
//!   (`Geo::Line` / `Geo::Polyline`) so Hover stays < 16 ms even on 20,000-object scenes.
//! - Exact f64 affine matrices applied by OM9 in one atomic transaction (tolerance <= 0.0005 mm).

use om9_addon_abi::session::{
    self as s, Event, Geo, Input, Interactive, OptionToken, Plane, Reply, TransformOp, Vec3, Want,
    add, cross, dist, dot, fmt, norm, parse_number, scale, sub, unit,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::f64::consts::TAU;

pub const MOVE: &str = "TopIconMove";
pub const COPY: &str = "TopIconDuplicate";
pub const ROTATE: &str = "TopIconRotate";
pub const MIRROR: &str = "TopIconMirror";
pub const ROTATE3D: &str = "TransformRotate3D";
pub const SCALE3D: &str = "TransformScaleScale3D";
pub const SCALE2D: &str = "TransformScaleScale2D";
pub const SCALE1D: &str = "TransformScaleScale1D";
pub const ARRAY_POLAR: &str = "TransformArrayPolar";
pub const ARRAY_LINEAR: &str = "TransformArrayArrayLinear";
pub const ARRAY: &str = "TransformArrayRectangular";

/// Epsilon for geometric degeneracy checks (well below 0.0005 mm tolerance).
const EPS: f64 = 1e-9;

pub struct Transforms;

impl Interactive for Transforms {
    const SESSION_COMMANDS: &'static [&'static str] = &[
        MOVE,
        COPY,
        ROTATE,
        MIRROR,
        ROTATE3D,
        SCALE3D,
        SCALE2D,
        SCALE1D,
        ARRAY_POLAR,
        ARRAY_LINEAR,
        ARRAY,
    ];

    fn step(e: &Event) -> Result<Reply, String> {
        let verb = match e.command.as_str() {
            MOVE => "move",
            COPY => "copy",
            ROTATE | ROTATE3D => "rotate",
            MIRROR => "mirror",
            SCALE3D | SCALE2D | SCALE1D => "scale",
            _ => "array",
        };
        let mut st: State = load(&e.state);

        // Every command starts by ensuring at least one object is selected.
        if !st.selected {
            if e.selection.is_empty() {
                return Ok(Reply::ask(
                    format!("Select objects to {verb}. Press Enter when done"),
                    save(&st),
                )
                .want(Want::Objects)
                .refuse_if(matches!(e.input, Input::Enter), "Nothing is selected"));
            }
            st.selected = true;
            st.center = Some(selection_center(e));
            if matches!(e.input, Input::Start | Input::Selection | Input::Enter) {
                return Ok(step_command(e, st, None));
            }
        }

        if matches!(e.input, Input::Selection) {
            return Ok(step_command(e, st, None));
        }
        Ok(step_command(e, st, Some(&e.input)))
    }
}

#[cfg(feature = "export")]
om9_addon_abi::export_interactive!(Transforms);

trait RefuseIf {
    fn refuse_if(self, cond: bool, why: &str) -> Self;
}

impl RefuseIf for Reply {
    fn refuse_if(self, cond: bool, why: &str) -> Self {
        if cond { self.refuse(why) } else { self }
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct State {
    #[serde(default)]
    selected: bool,
    #[serde(default)]
    center: Option<Vec3>,
    #[serde(default)]
    points: Vec<Vec3>,
    #[serde(default)]
    copy: Option<bool>,
    #[serde(default)]
    vertical: bool,
    #[serde(default)]
    from_last_point: bool,
    #[serde(default)]
    use_last_distance: bool,
    #[serde(default)]
    last_distance: Option<f64>,
    #[serde(default)]
    placed_points: Vec<Vec3>,
    #[serde(default)]
    three_point_mirror: bool,
    /// Matrices of copies placed so far (Copy / Rotate with Copy=Yes).
    #[serde(default)]
    placed: Vec<[f64; 16]>,
    #[serde(default)]
    count: Option<usize>,
    #[serde(default)]
    counts: Vec<usize>,
    #[serde(default)]
    spacings: Vec<f64>,
    #[serde(default)]
    angle: Option<f64>,
    #[serde(default)]
    step_angle: Option<f64>,
    #[serde(default)]
    z_offset: f64,
    #[serde(default)]
    rotate_items: Option<bool>,
}

fn load<T: DeserializeOwned + Default>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_default()
}

fn save<T: Serialize>(t: &T) -> Value {
    serde_json::to_value(t).unwrap_or(Value::Null)
}

fn selection_center(e: &Event) -> Vec3 {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for o in &e.selection {
        for i in 0..3 {
            lo[i] = lo[i].min(o.bbox[0][i]);
            hi[i] = hi[i].max(o.bbox[1][i]);
        }
    }
    if lo[0].is_finite() {
        scale(add(lo, hi), 0.5)
    } else {
        e.plane.origin
    }
}

fn yes(v: &Option<String>, current: bool) -> bool {
    match v.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("yes" | "y" | "true" | "1") => true,
        Some("no" | "n" | "false" | "0") => false,
        _ => !current,
    }
}

/// Row-major 4x4 matrix multiplication (matches `om9_addon_abi::session::apply`).
fn mul4(a: &[f64; 16], b: &[f64; 16]) -> [f64; 16] {
    let mut out = [0.0; 16];
    for r in 0..4 {
        for c in 0..4 {
            out[r * 4 + c] = a[r * 4] * b[c]
                + a[r * 4 + 1] * b[4 + c]
                + a[r * 4 + 2] * b[8 + c]
                + a[r * 4 + 3] * b[12 + c];
        }
    }
    out
}

/// Validates a 4x4 transform before sending to preview/commit.
fn is_valid_matrix(m: &[f64; 16]) -> bool {
    if !m.iter().all(|v| v.is_finite()) {
        return false;
    }
    let det = m[0] * (m[5] * m[10] - m[6] * m[9])
        - m[1] * (m[4] * m[10] - m[6] * m[8])
        + m[2] * (m[4] * m[9] - m[5] * m[8]);
    det.abs() > 1e-12
}

/// Signed angle at `c` from `a` to `b`, measured around `axis`.
fn angle_between(c: Vec3, a: Vec3, b: Vec3, axis: Vec3) -> Option<f64> {
    let n = unit(axis);
    let pa = sub(a, c);
    let pb = sub(b, c);
    let pa = sub(pa, scale(n, dot(pa, n)));
    let pb = sub(pb, scale(n, dot(pb, n)));
    if norm(pa) < EPS || norm(pb) < EPS {
        return None;
    }
    Some(dot(cross(pa, pb), n).atan2(dot(pa, pb)))
}

/// Projection of `p` on the line through `a` along `d`, as a signed distance from `a`.
fn along(a: Vec3, d: Vec3, p: Vec3) -> f64 {
    dot(sub(p, a), unit(d))
}

/// Projects `target` onto the vertical line through `base` along CPlane normal.
fn project_vertical(base: Vec3, target: Vec3, plane: &Plane) -> Vec3 {
    let n = unit(plane.normal());
    add(base, scale(n, dot(sub(target, base), n)))
}

/// Lightweight direction arrow guide (shaft + 2 chevron wings) for viewport feedback.
fn vector_guide(a: Vec3, b: Vec3, normal: Vec3) -> Vec<Geo> {
    let d = sub(b, a);
    let len = norm(d);
    if len < EPS {
        return Vec::new();
    }
    let dir = scale(d, 1.0 / len);
    let mut side = cross(normal, dir);
    if norm(side) < 1e-6 {
        side = cross([0.0, 0.0, 1.0], dir);
        if norm(side) < 1e-6 {
            side = cross([1.0, 0.0, 0.0], dir);
        }
    }
    let side = unit(side);
    let head = (len * 0.12).clamp(0.15, 2.0).min(len * 0.45);
    let back = sub(b, scale(dir, head));
    let left = add(back, scale(side, head * 0.45));
    let right = sub(back, scale(side, head * 0.45));
    vec![
        Geo::Line { start: a, end: b },
        Geo::Polyline {
            points: vec![left, b, right],
            closed: false,
        },
    ]
}

/// Lightweight circular arc guide for Rotate / ArrayPolar preview (24 segments max).
fn arc_guide(center: Vec3, axis: Vec3, start_pt: Vec3, angle_rad: f64) -> Vec<Geo> {
    let n = unit(axis);
    let radial = sub(start_pt, center);
    let radial = sub(radial, scale(n, dot(radial, n)));
    let r = norm(radial);
    if r < EPS || angle_rad.abs() < 1e-6 {
        return Vec::new();
    }
    let steps = ((angle_rad.abs() / TAU) * 48.0).ceil().clamp(6.0, 48.0) as usize;
    let pts: Vec<Vec3> = (0..=steps)
        .map(|i| {
            let t = angle_rad * (i as f64 / steps as f64);
            let m = s::rotation(center, n, t);
            s::apply(&m, add(center, radial))
        })
        .collect();
    let closed = (angle_rad.abs() - TAU).abs() < 1e-6;
    vec![Geo::Polyline {
        points: pts,
        closed,
    }]
}

fn finish_move(m: [f64; 16], copy: bool, msg: String) -> Reply {
    Reply::finish_transform(TransformOp {
        matrices: vec![m],
        keep_original: copy,
        per_object: Vec::new(),
    })
    .say(msg)
}

fn step_command(e: &Event, mut st: State, input: Option<&Input>) -> Reply {
    match e.command.as_str() {
        MOVE | COPY => move_copy(e, &mut st, input),
        ROTATE => rotate(e, &mut st, input, false),
        ROTATE3D => rotate(e, &mut st, input, true),
        MIRROR => mirror_cmd(e, &mut st, input),
        SCALE3D | SCALE2D | SCALE1D => scale_cmd(e, &mut st, input),
        ARRAY_POLAR => array_polar(e, &mut st, input),
        ARRAY_LINEAR => array_linear(e, &mut st, input),
        _ => array_rect(e, &mut st, input),
    }
}

// ---- Move / Duplicate (Copy) ----------------------------------------------------------------

fn move_copy(e: &Event, st: &mut State, input: Option<&Input>) -> Reply {
    let duplicate = e.command == COPY;

    let active_base = |st: &State| -> Option<Vec3> {
        if duplicate && st.from_last_point {
            st.placed_points.last().copied().or_else(|| st.points.first().copied())
        } else {
            st.points.first().copied()
        }
    };

    let resolve_target = |st: &State, raw: Vec3| -> Option<(Vec3, Vec3)> {
        let base = active_base(st)?;
        let mut target = if st.vertical {
            project_vertical(base, raw, &e.plane)
        } else {
            raw
        };
        if duplicate && st.use_last_distance {
            if let Some(last_d) = st.last_distance {
                let d = sub(target, base);
                if norm(d) > EPS {
                    target = add(base, scale(unit(d), last_d));
                }
            }
        }
        Some((base, target))
    };

    let ask = |st: &State, hover: Option<Vec3>| {
        let from = st.points.first().copied();
        let base = active_base(st);
        let mut previews = st.placed.clone();
        let mut guides = Vec::new();

        if let (Some(orig), Some(h)) = (from, hover) {
            if let Some((b, target)) = resolve_target(st, h) {
                let m = s::translation(sub(target, orig));
                if is_valid_matrix(&m) {
                    previews.push(m);
                }
                guides.extend(vector_guide(b, target, e.plane.normal()));
            }
        }

        let mut opts = vec![OptionToken::toggle("Vertical", st.vertical)];
        if duplicate {
            if from.is_none() {
                opts.push(OptionToken::action("InPlace"));
            } else {
                opts.push(OptionToken::toggle("FromLastPoint", st.from_last_point));
                if st.last_distance.is_some() {
                    opts.push(OptionToken::toggle("UseLastDistance", st.use_last_distance));
                }
                if !st.placed.is_empty() {
                    opts.push(OptionToken::action("Undo"));
                }
            }
        }

        let prompt = match (from, duplicate) {
            (None, true) => "Point to copy from",
            (None, false) => "Point to move from",
            (Some(_), true) => "Point to copy to. Press Enter when done",
            (Some(_), false) => "Point to move to",
        };
        let mut r = Reply::ask(prompt, save(st))
            .with_options(opts)
            .want(Want::Point)
            .preview(guides)
            .rubber(base);
        r.preview_transforms = previews;
        r
    };

    match input {
        None => ask(st, None),
        Some(Input::Hover { point }) => ask(st, Some(*point)),
        Some(Input::Point { point }) => {
            let Some(orig) = st.points.first().copied() else {
                st.points.push(*point);
                st.placed_points.clear();
                return ask(st, None);
            };
            let (base, target) = resolve_target(st, *point).unwrap_or((orig, *point));
            let delta_from_orig = sub(target, orig);
            let step_d = dist(target, base);
            let m = s::translation(delta_from_orig);
            if duplicate {
                st.placed.push(m);
                st.placed_points.push(target);
                if step_d > EPS {
                    st.last_distance = Some(step_d);
                }
                return ask(st, None);
            }
            finish_move(m, false, format!("Moved {} mm", fmt(step_d)))
        }
        Some(Input::Text { text }) => {
            // Typed distance moves along CPlane normal if Vertical=Yes, else CPlane X.
            match (parse_number(text), st.points.first().copied()) {
                (Some(v), Some(orig)) => {
                    let axis = if st.vertical {
                        unit(e.plane.normal())
                    } else {
                        unit(e.plane.x)
                    };
                    let base = active_base(st).unwrap_or(orig);
                    let target = add(base, scale(axis, v));
                    let m = s::translation(sub(target, orig));
                    if duplicate {
                        st.placed.push(m);
                        st.placed_points.push(target);
                        if v.abs() > EPS {
                            st.last_distance = Some(v.abs());
                        }
                        return ask(st, None);
                    }
                    finish_move(m, false, format!("Moved {} mm", fmt(v)))
                }
                _ => ask(st, None).refuse(format!("Not a point or distance: {text}")),
            }
        }
        Some(Input::Option { name, value }) => match name.as_str() {
            "Vertical" => {
                st.vertical = yes(value, st.vertical);
                ask(st, None)
            }
            "FromLastPoint" if duplicate => {
                st.from_last_point = yes(value, st.from_last_point);
                ask(st, None)
            }
            "UseLastDistance" if duplicate => {
                st.use_last_distance = yes(value, st.use_last_distance);
                ask(st, None)
            }
            "InPlace" if duplicate => {
                finish_move(s::IDENTITY, true, "Duplicated in place".into())
            }
            "Undo" if duplicate => {
                st.placed.pop();
                st.placed_points.pop();
                ask(st, None)
            }
            _ => ask(st, None),
        },
        Some(Input::Undo) if duplicate => {
            st.placed.pop();
            st.placed_points.pop();
            ask(st, None)
        }
        Some(Input::Enter) => {
            if duplicate && !st.placed.is_empty() {
                let n = st.placed.len();
                Reply::finish_transform(TransformOp {
                    matrices: st.placed.clone(),
                    keep_original: true,
                    per_object: Vec::new(),
                })
                .say(format!("{n} copies"))
            } else {
                Reply::finish(vec![])
            }
        }
        _ => ask(st, None),
    }
}

// ---- Rotate / Rotate 3D ---------------------------------------------------------------------

fn rotate(e: &Event, st: &mut State, input: Option<&Input>, three_d: bool) -> Reply {
    let copy = st.copy.unwrap_or(false);
    // Points: [center] or [axis start, axis end], then optional first reference point.
    let axis_points = if three_d { 2 } else { 1 };

    let axis = |st: &State| -> Option<(Vec3, Vec3)> {
        let c = *st.points.first()?;
        if three_d {
            let b = *st.points.get(1)?;
            (dist(b, c) > EPS).then(|| (c, sub(b, c)))
        } else {
            Some((c, e.plane.normal()))
        }
    };

    let ask = |st: &State, hover: Option<Vec3>| {
        let n = st.points.len();
        let prompt = if n == 0 {
            if three_d {
                "Start of rotation axis"
            } else {
                "Center of rotation"
            }
        } else if n < axis_points {
            "End of rotation axis"
        } else if n == axis_points {
            "Angle or first reference point"
        } else if copy && !st.placed.is_empty() {
            "Second reference point or angle. Press Enter when done"
        } else {
            "Second reference point or angle"
        };

        let mut opts = vec![OptionToken::toggle("Copy", copy)];
        if copy && !st.placed.is_empty() {
            opts.push(OptionToken::action("Undo"));
        }

        let mut previews = st.placed.clone();
        let mut guides = Vec::new();

        if three_d && n >= 2 {
            guides.push(Geo::Line {
                start: st.points[0],
                end: st.points[1],
            });
        }
        if n > axis_points {
            let c = st.points[0];
            let r1 = st.points[axis_points];
            guides.push(Geo::Line { start: c, end: r1 });
            if let (Some((c, ax)), Some(h)) = (axis(st), hover) {
                if let Some(a) = angle_between(c, r1, h, ax) {
                    let m = s::rotation(c, ax, a);
                    if is_valid_matrix(&m) {
                        previews.push(m);
                    }
                    guides.push(Geo::Line { start: c, end: h });
                    guides.extend(arc_guide(c, ax, r1, a));
                }
            }
        } else if three_d && n == 1 {
            if let Some(h) = hover {
                guides.extend(vector_guide(st.points[0], h, e.plane.normal()));
            }
        }

        let want = if n >= axis_points {
            Want::Number
        } else {
            Want::Point
        };
        let mut r = Reply::ask(prompt, save(st))
            .with_options(opts)
            .want(want)
            .preview(guides)
            .rubber(st.points.first().copied());
        r.preview_transforms = previews;
        r
    };

    let apply_angle = |st: &mut State, c: Vec3, ax: Vec3, a: f64| -> Reply {
        let m = s::rotation(c, ax, a);
        if copy {
            st.placed.push(m);
            // If user typed angle directly without 1st ref point, finish immediately if single-shot,
            // or allow placing more copies if 1st ref point was picked.
            if st.points.len() == axis_points {
                return finish_move(m, true, format!("Rotated {}° (copy)", fmt(a.to_degrees())));
            }
            return ask(st, None);
        }
        finish_move(m, false, format!("Rotated {}°", fmt(a.to_degrees())))
    };

    match input {
        None => ask(st, None),
        Some(Input::Hover { point }) => ask(st, Some(*point)),
        Some(Input::Point { point }) => {
            if st.points.len() <= axis_points {
                st.points.push(*point);
                if three_d && st.points.len() == 2 && axis(st).is_none() {
                    st.points.pop();
                    return ask(st, None).refuse("The axis needs two different points");
                }
                return ask(st, None);
            }
            let (c, ax) = axis(st).expect("axis set");
            match angle_between(c, st.points[axis_points], *point, ax) {
                Some(a) => apply_angle(st, c, ax, a),
                None => ask(st, None).refuse("Reference points must not be on the axis"),
            }
        }
        Some(Input::Text { text }) => match (parse_number(text), axis(st)) {
            // Rhino 5 allows typing the rotation angle BOTH before and after picking 1st ref point.
            (Some(deg), Some((c, ax))) if st.points.len() >= axis_points => {
                apply_angle(st, c, ax, deg.to_radians())
            }
            _ => ask(st, None).refuse(format!("Not an angle: {text}")),
        },
        Some(Input::Option { name, value }) => match name.as_str() {
            "Copy" => {
                st.copy = Some(yes(value, copy));
                ask(st, None)
            }
            "Undo" if copy => {
                st.placed.pop();
                ask(st, None)
            }
            _ => ask(st, None),
        },
        Some(Input::Undo) if copy => {
            st.placed.pop();
            ask(st, None)
        }
        Some(Input::Enter) => {
            if copy && !st.placed.is_empty() {
                let n = st.placed.len();
                Reply::finish_transform(TransformOp {
                    matrices: st.placed.clone(),
                    keep_original: true,
                    per_object: Vec::new(),
                })
                .say(format!("Rotated: {n} copies"))
            } else {
                Reply::finish(vec![])
            }
        }
        _ => ask(st, None),
    }
}

// ---- Mirror ---------------------------------------------------------------------------------

fn mirror_cmd(e: &Event, st: &mut State, input: Option<&Input>) -> Reply {
    // Rhino 5 / Matrix 9 default: Mirror keeps the original (Copy=Yes).
    let copy = st.copy.unwrap_or(true);
    let n = e.plane.normal();

    let plane_of_2pt = |a: Vec3, b: Vec3| -> Option<([f64; 16], Vec3)> {
        let d = sub(b, a);
        let d = sub(d, scale(n, dot(d, n)));
        if norm(d) <= EPS {
            return None;
        }
        let pn = unit(cross(d, n));
        Some((s::mirror(a, pn), pn))
    };

    let plane_of_3pt = |a: Vec3, b: Vec3, c: Vec3| -> Option<([f64; 16], Vec3)> {
        let pn = cross(sub(b, a), sub(c, a));
        if norm(pn) <= EPS {
            return None;
        }
        let pn = unit(pn);
        Some((s::mirror(a, pn), pn))
    };

    let ask = |st: &State, hover: Option<Vec3>| {
        let k = st.points.len();
        let prompt = if st.three_point_mirror {
            match k {
                0 => "First point on mirror plane",
                1 => "Second point on mirror plane",
                _ => "Third point on mirror plane",
            }
        } else if k == 0 {
            "Start of mirror plane"
        } else {
            "End of mirror plane"
        };

        let mut opts = vec![OptionToken::toggle("Copy", copy)];
        if k == 0 && !st.three_point_mirror {
            opts.extend([
                OptionToken::action("3Point"),
                OptionToken::action("XAxis"),
                OptionToken::action("YAxis"),
            ]);
        }

        let mut previews = Vec::new();
        let mut guides = Vec::new();

        if !st.three_point_mirror && k == 1 {
            if let Some(h) = hover {
                let a = st.points[0];
                if let Some((m, _)) = plane_of_2pt(a, h) {
                    previews.push(m);
                    // Extended mirror line guide for clear visual feedback
                    let dir = sub(h, a);
                    let start = sub(a, scale(dir, 0.25));
                    let end = add(h, scale(dir, 0.25));
                    guides.push(Geo::Line { start, end });
                }
            }
        } else if st.three_point_mirror {
            if k == 1 {
                if let Some(h) = hover {
                    guides.push(Geo::Line {
                        start: st.points[0],
                        end: h,
                    });
                }
            } else if k == 2 {
                let (a, b) = (st.points[0], st.points[1]);
                guides.push(Geo::Line { start: a, end: b });
                if let Some(h) = hover {
                    if let Some((m, _)) = plane_of_3pt(a, b, h) {
                        previews.push(m);
                        guides.push(Geo::Polyline {
                            points: vec![a, b, h],
                            closed: true,
                        });
                    }
                }
            }
        }

        let mut r = Reply::ask(prompt, save(st))
            .with_options(opts)
            .want(Want::Point)
            .preview(guides)
            .rubber(st.points.last().copied());
        r.preview_transforms = previews;
        r
    };

    match input {
        None => ask(st, None),
        Some(Input::Hover { point }) => ask(st, Some(*point)),
        Some(Input::Point { point }) => {
            if st.three_point_mirror {
                if st.points.len() < 2 {
                    if st.points.len() == 1 && dist(st.points[0], *point) <= EPS {
                        return ask(st, None).refuse("Pick a second point away from the first");
                    }
                    st.points.push(*point);
                    return ask(st, None);
                }
                match plane_of_3pt(st.points[0], st.points[1], *point) {
                    Some((m, _)) => finish_move(m, copy, "Mirrored (3Point)".into()),
                    None => ask(st, None).refuse("Three points must not be collinear"),
                }
            } else {
                match st.points.first().copied() {
                    None => {
                        st.points.push(*point);
                        ask(st, None)
                    }
                    Some(a) => match plane_of_2pt(a, *point) {
                        Some((m, _)) => finish_move(m, copy, "Mirrored".into()),
                        None => ask(st, None).refuse("Pick a second point away from the first"),
                    },
                }
            }
        }
        Some(Input::Option { name, value }) => match name.as_str() {
            "Copy" => {
                st.copy = Some(yes(value, copy));
                ask(st, None)
            }
            "3Point" => {
                st.three_point_mirror = true;
                st.points.clear();
                ask(st, None)
            }
            "XAxis" => finish_move(
                s::mirror(e.plane.origin, e.plane.y),
                copy,
                "Mirrored across X".into(),
            ),
            "YAxis" => finish_move(
                s::mirror(e.plane.origin, e.plane.x),
                copy,
                "Mirrored across Y".into(),
            ),
            _ => ask(st, None),
        },
        Some(Input::Enter) => Reply::finish(vec![]),
        _ => ask(st, None),
    }
}

// ---- Scale 3D / 2D / 1D ---------------------------------------------------------------------

fn scale_cmd(e: &Event, st: &mut State, input: Option<&Input>) -> Reply {
    let copy = st.copy.unwrap_or(false);
    let kind = e.command.as_str();

    let matrix = |o: Vec3, f: f64, dir: Option<Vec3>| -> [f64; 16] {
        match kind {
            SCALE3D => s::scale_about(o, &e.plane, [f, f, f]),
            SCALE2D => s::scale_about(o, &e.plane, [f, f, 1.0]),
            _ => {
                let x = unit(dir.unwrap_or(e.plane.x));
                let helper = if dot(x, e.plane.normal()).abs() < 0.9 {
                    e.plane.normal()
                } else {
                    e.plane.y
                };
                let y = unit(cross(helper, x));
                s::scale_about(o, &Plane { origin: o, x, y }, [f, 1.0, 1.0])
            }
        }
    };

    let ask = |st: &State, hover: Option<Vec3>| {
        let n = st.points.len();
        let prompt = match n {
            0 => "Origin point",
            1 => "Scale factor or first reference point",
            _ => "Second reference point or target length",
        };
        let mut guides = Vec::new();
        let mut previews = Vec::new();

        if n == 2 {
            let (o, r1) = (st.points[0], st.points[1]);
            guides.push(Geo::Line { start: o, end: r1 });
            if let Some(h) = hover {
                let d = sub(r1, o);
                let base_len = norm(d);
                if base_len > EPS {
                    let f = if kind == SCALE1D {
                        along(o, d, h) / base_len
                    } else {
                        dist(o, h) / base_len
                    };
                    if f.is_finite() && f.abs() > EPS {
                        let m = matrix(o, f, Some(d));
                        if is_valid_matrix(&m) {
                            previews.push(m);
                        }
                        let tip = if kind == SCALE1D {
                            add(o, scale(d, f))
                        } else {
                            h
                        };
                        guides.extend(vector_guide(o, tip, e.plane.normal()));
                    }
                }
            }
        }

        let mut r = Reply::ask(prompt, save(st))
            .with_options(vec![OptionToken::toggle("Copy", copy)])
            .want(if n >= 1 { Want::Number } else { Want::Point })
            .preview(guides)
            .rubber(st.points.first().copied());
        r.preview_transforms = previews;
        r
    };

    let done = |o: Vec3, f: f64, dir: Option<Vec3>| -> Option<Reply> {
        if !(f.is_finite() && f.abs() > EPS) {
            return None;
        }
        Some(finish_move(
            matrix(o, f, dir),
            copy,
            format!("Scale factor {}", fmt(f)),
        ))
    };

    match input {
        None => ask(st, None),
        Some(Input::Hover { point }) => ask(st, Some(*point)),
        Some(Input::Point { point }) => {
            if st.points.len() < 2 {
                if st.points.len() == 1 && dist(st.points[0], *point) < EPS {
                    return ask(st, None).refuse("The reference point must differ from the origin");
                }
                st.points.push(*point);
                return ask(st, None);
            }
            let (o, r1) = (st.points[0], st.points[1]);
            let d = sub(r1, o);
            let f = if kind == SCALE1D {
                along(o, d, *point) / norm(d)
            } else {
                dist(o, *point) / dist(o, r1)
            };
            done(o, f, Some(d))
                .unwrap_or_else(|| ask(st, None).refuse("Scale factor must not be 0"))
        }
        Some(Input::Text { text }) => match (parse_number(text), st.points.len()) {
            // Step 1: typed scale factor directly
            (Some(f), 1) if f > 0.0 => done(st.points[0], f, None)
                .unwrap_or_else(|| ask(st, None).refuse("Scale factor must not be 0")),
            // Step 2 (Rhino 5 parity): typed target distance in mm after picking 1st ref point
            (Some(target_len), 2) if target_len.abs() > EPS => {
                let (o, r1) = (st.points[0], st.points[1]);
                let d = sub(r1, o);
                let f = target_len / norm(d);
                done(o, f, Some(d))
                    .unwrap_or_else(|| ask(st, None).refuse("Target length must not be 0"))
            }
            _ => ask(st, None).refuse(format!("Not a scale factor or length: {text}")),
        },
        Some(Input::Option { name, value }) if name == "Copy" => {
            st.copy = Some(yes(value, copy));
            ask(st, None)
        }
        Some(Input::Enter) => Reply::finish(vec![]),
        _ => ask(st, None),
    }
}

// ---- Arrays ---------------------------------------------------------------------------------

fn polar_matrices(
    e: &Event,
    c: Vec3,
    obj_center: Vec3,
    count: usize,
    total_angle_rad: f64,
    z_offset: f64,
    rotate_items: bool,
) -> Vec<[f64; 16]> {
    let n_axis = unit(e.plane.normal());
    let full = (total_angle_rad.abs() - TAU).abs() < EPS;
    let step = if full {
        total_angle_rad / count as f64
    } else {
        total_angle_rad / (count - 1).max(1) as f64
    };
    (1..count)
        .map(|i| {
            let a = step * i as f64;
            let dz = scale(n_axis, z_offset * i as f64);
            let rot = s::rotation(c, n_axis, a);
            if rotate_items {
                if z_offset.abs() > EPS {
                    mul4(&s::translation(dz), &rot)
                } else {
                    rot
                }
            } else {
                let rotated_center = s::apply(&rot, obj_center);
                let delta = add(sub(rotated_center, obj_center), dz);
                s::translation(delta)
            }
        })
        .collect()
}

fn array_polar(e: &Event, st: &mut State, input: Option<&Input>) -> Reply {
    let rotate_items = st.rotate_items.unwrap_or(true);
    let obj_center = st.center.unwrap_or(e.plane.origin);

    let effective_angle_deg = |st: &State| -> f64 {
        if let Some(step) = st.step_angle {
            let n = st.count.unwrap_or(2);
            step * (n.saturating_sub(1)) as f64
        } else {
            st.angle.unwrap_or(360.0)
        }
    };

    let ask = |st: &State| {
        let prompt = if st.points.is_empty() {
            "Center of polar array"
        } else if st.count.is_none() {
            "Number of items"
        } else {
            "Angle to fill. Press Enter for 360"
        };

        let mut opts = vec![
            OptionToken::number("NumberOfItems", st.count.map(|c| c as f64)),
            OptionToken::number("Angle", Some(effective_angle_deg(st))),
            OptionToken::number("ZOffset", Some(st.z_offset)),
            OptionToken::toggle("Rotate", rotate_items),
        ];
        if let Some(step) = st.step_angle {
            opts.push(OptionToken::number("StepAngle", Some(step)));
        }

        let mut previews = Vec::new();
        let mut guides = Vec::new();
        if let (Some(&c), Some(n)) = (st.points.first(), st.count) {
            let ang_deg = effective_angle_deg(st);
            previews = polar_matrices(
                e,
                c,
                obj_center,
                n,
                ang_deg.to_radians(),
                st.z_offset,
                rotate_items,
            );
            guides.extend(arc_guide(c, e.plane.normal(), obj_center, ang_deg.to_radians()));
        }

        let want = if st.points.is_empty() {
            Want::Point
        } else {
            Want::Number
        };
        let mut r = Reply::ask(prompt, save(st))
            .with_options(opts)
            .want(want)
            .preview(guides);
        r.preview_transforms = previews;
        r
    };

    let finish = |st: &State| {
        let (Some(&c), Some(n)) = (st.points.first(), st.count) else {
            return ask(st).refuse("Pick the center and the number of items");
        };
        let a = effective_angle_deg(st);
        Reply::finish_transform(TransformOp {
            matrices: polar_matrices(
                e,
                c,
                obj_center,
                n,
                a.to_radians(),
                st.z_offset,
                rotate_items,
            ),
            keep_original: true,
            per_object: Vec::new(),
        })
        .say(format!("Polar array: {n} items over {}°", fmt(a)))
    };

    let set_count = |st: &mut State, v: f64| {
        if v >= 2.0 && v <= 10_000.0 && v.fract() == 0.0 {
            st.count = Some(v as usize);
            None
        } else {
            Some("The number of items must be a whole number of 2 or more")
        }
    };

    match input {
        None | Some(Input::Hover { .. }) => ask(st),
        Some(Input::Point { point }) if st.points.is_empty() => {
            st.points.push(*point);
            ask(st)
        }
        Some(Input::Text { text }) => match parse_number(text) {
            Some(v) if st.count.is_none() && !st.points.is_empty() => match set_count(st, v) {
                None => ask(st),
                Some(why) => ask(st).refuse(why),
            },
            Some(a) if st.count.is_some() && a.abs() > 0.0 && a.abs() <= 360.0 => {
                st.angle = Some(a);
                st.step_angle = None;
                finish(st)
            }
            _ => ask(st).refuse(format!("Not a valid number: {text}")),
        },
        Some(Input::Option { name, value }) => {
            let v = value.as_deref().and_then(parse_number);
            match (name.as_str(), v) {
                ("NumberOfItems", Some(v)) => {
                    if let Some(why) = set_count(st, v) {
                        return ask(st).refuse(why);
                    }
                }
                ("Angle", Some(a)) if a.abs() > 0.0 && a.abs() <= 360.0 => {
                    st.angle = Some(a);
                    st.step_angle = None;
                }
                ("Angle", _) => {
                    return ask(st).refuse("The angle is between -360 and 360, not 0");
                }
                ("StepAngle", Some(s_ang)) if s_ang.abs() > 0.0 && s_ang.abs() < 360.0 => {
                    st.step_angle = Some(s_ang);
                }
                ("ZOffset", Some(z)) => {
                    st.z_offset = z;
                }
                ("Rotate", _) => {
                    st.rotate_items = Some(yes(value, rotate_items));
                }
                _ => {}
            }
            ask(st)
        }
        Some(Input::Enter) if st.count.is_some() => finish(st),
        Some(Input::Enter) => Reply::finish(vec![]),
        _ => ask(st),
    }
}

fn array_linear(e: &Event, st: &mut State, input: Option<&Input>) -> Reply {
    let mats = |st: &State, to: Vec3| -> Vec<[f64; 16]> {
        let (Some(n), Some(&a)) = (st.count, st.points.first()) else {
            return Vec::new();
        };
        let d = sub(to, a);
        (1..n).map(|i| s::translation(scale(d, i as f64))).collect()
    };

    let ask = |st: &State, hover: Option<Vec3>| {
        let prompt = match (st.count, st.points.len()) {
            (None, _) => "Number of items",
            (Some(_), 0) => "First reference point",
            _ => "Second reference point or spacing",
        };
        let mut opts = Vec::new();
        if let Some(n) = st.count {
            opts.push(OptionToken::number("NumberOfItems", Some(n as f64)));
        }
        let mut previews = Vec::new();
        let mut guides = Vec::new();
        if let (Some(n), Some(&a), Some(h)) = (st.count, st.points.first(), hover) {
            if st.points.len() == 1 && dist(a, h) > EPS {
                previews = mats(st, h);
                let end = add(a, scale(sub(h, a), (n - 1) as f64));
                guides.extend(vector_guide(a, end, e.plane.normal()));
            }
        }
        let want = if st.count.is_none() || st.points.len() == 1 {
            Want::Number
        } else {
            Want::Point
        };
        let mut r = Reply::ask(prompt, save(st))
            .with_options(opts)
            .want(want)
            .preview(guides)
            .rubber(st.points.first().copied());
        r.preview_transforms = previews;
        r
    };

    match input {
        None => ask(st, None),
        Some(Input::Hover { point }) => ask(st, Some(*point)),
        Some(Input::Text { text }) => match (parse_number(text), st.count, st.points.first().copied())
        {
            (Some(v), None, _) if v >= 2.0 && v.fract() == 0.0 && v <= 10_000.0 => {
                st.count = Some(v as usize);
                ask(st, None)
            }
            (Some(d), Some(n), Some(a)) if d.abs() > EPS => {
                let to = add(a, scale(unit(e.plane.x), d));
                Reply::finish_transform(TransformOp {
                    matrices: mats(st, to),
                    keep_original: true,
                    per_object: Vec::new(),
                })
                .say(format!("Linear array: {n} items, spacing {} mm", fmt(d.abs())))
            }
            _ => ask(st, None).refuse(if st.count.is_none() {
                "The number of items must be a whole number of 2 or more"
            } else {
                "Spacing must be a non-zero number"
            }),
        },
        Some(Input::Option { name, value }) if name == "NumberOfItems" => {
            if let Some(v) = value.as_deref().and_then(parse_number) {
                if v >= 2.0 && v.fract() == 0.0 && v <= 10_000.0 {
                    st.count = Some(v as usize);
                    return ask(st, None);
                }
            }
            ask(st, None).refuse("The number of items must be a whole number of 2 or more")
        }
        Some(Input::Point { point }) if st.count.is_some() => {
            if st.points.is_empty() {
                st.points.push(*point);
                return ask(st, None);
            }
            if dist(*point, st.points[0]) < EPS {
                return ask(st, None).refuse("The spacing must not be 0");
            }
            let m = mats(st, *point);
            let n = st.count.unwrap_or(0);
            Reply::finish_transform(TransformOp {
                matrices: m,
                keep_original: true,
                per_object: Vec::new(),
            })
            .say(format!(
                "Linear array: {n} items, spacing {} mm",
                fmt(dist(*point, st.points[0]))
            ))
        }
        Some(Input::Enter) => Reply::finish(vec![]),
        _ => ask(st, None).refuse_if(st.count.is_none(), "Type the number of items"),
    }
}

fn array_rect(e: &Event, st: &mut State, input: Option<&Input>) -> Reply {
    // Rhino 5 Array flow:
    // 1. Number in X/Y/Z direction (Enter accepts default 1).
    // 2. Unit cell (2 points) or X/Y/Z spacing (skips axes where count == 1).
    // 3. Preview + Enter to accept (options remain editable).
    let count_labels = [
        "Number in X direction <1>",
        "Number in Y direction <1>",
        "Number in Z direction <1>",
    ];
    let spacing_labels = [
        "Unit cell or X spacing",
        "Y spacing",
        "Z spacing",
    ];

    let needed_axes = |counts: &[usize]| -> Vec<usize> {
        let mut axes = Vec::new();
        for (idx, &c) in counts.iter().enumerate() {
            if c > 1 {
                axes.push(idx);
            }
        }
        axes
    };

    let build_mats = |counts: &[usize], d: [f64; 3]| -> Vec<[f64; 16]> {
        if counts.len() < 3 {
            return Vec::new();
        }
        let n = unit(e.plane.normal());
        let ux = unit(e.plane.x);
        let uy = unit(e.plane.y);
        let mut out = Vec::new();
        for i in 0..counts[0] {
            for j in 0..counts[1] {
                for k in 0..counts[2] {
                    if i + j + k == 0 {
                        continue;
                    }
                    let v = add(
                        scale(ux, d[0] * i as f64),
                        add(scale(uy, d[1] * j as f64), scale(n, d[2] * k as f64)),
                    );
                    out.push(s::translation(v));
                }
            }
        }
        out
    };

    let current_d = |st: &State| -> [f64; 3] {
        let mut d = [0.0; 3];
        let axes = needed_axes(&st.counts);
        for (k, &axis_idx) in axes.iter().enumerate() {
            if let Some(&val) = st.spacings.get(k) {
                d[axis_idx] = val;
            }
        }
        d
    };

    let ask = |st: &State, hover: Option<Vec3>| {
        let mut previews = Vec::new();
        let mut guides = Vec::new();
        let mut opts = Vec::new();

        if st.counts.len() == 3 {
            opts.push(OptionToken::number("XNumber", Some(st.counts[0] as f64)));
            opts.push(OptionToken::number("YNumber", Some(st.counts[1] as f64)));
            opts.push(OptionToken::number("ZNumber", Some(st.counts[2] as f64)));
        }

        let axes = needed_axes(&st.counts);
        let (prompt, want) = if st.counts.len() < 3 {
            (count_labels[st.counts.len()].to_owned(), Want::Number)
        } else if st.spacings.len() < axes.len() {
            let axis_idx = axes[st.spacings.len()];
            if axis_idx == 0 && st.points.len() == 1 {
                if let Some(h) = hover {
                    let a = st.points[0];
                    let loc = sub(h, a);
                    let dx = dot(loc, unit(e.plane.x));
                    let dy = dot(loc, unit(e.plane.y));
                    let mut d = current_d(st);
                    d[0] = dx;
                    if st.counts[1] > 1 {
                        d[1] = dy;
                    }
                    previews = build_mats(&st.counts, d);
                    let p1 = add(a, scale(unit(e.plane.x), dx));
                    let p2 = add(p1, scale(unit(e.plane.y), dy));
                    let p3 = add(a, scale(unit(e.plane.y), dy));
                    guides.push(Geo::Polyline {
                        points: vec![a, p1, p2, p3],
                        closed: true,
                    });
                }
                ("Other corner of unit cell".to_owned(), Want::Point)
            } else {
                if !st.spacings.is_empty() {
                    previews = build_mats(&st.counts, current_d(st));
                }
                (spacing_labels[axis_idx].to_owned(), Want::Number)
            }
        } else {
            previews = build_mats(&st.counts, current_d(st));
            ("Press Enter to accept".to_owned(), Want::Point)
        };

        let mut r = Reply::ask(prompt, save(st))
            .with_options(opts)
            .want(want)
            .preview(guides)
            .rubber(st.points.first().copied());
        r.preview_transforms = previews;
        r
    };

    let finish = |st: &State| {
        let d = current_d(st);
        let total: usize = st.counts.iter().product();
        Reply::finish_transform(TransformOp {
            matrices: build_mats(&st.counts, d),
            keep_original: true,
            per_object: Vec::new(),
        })
        .say(format!("Array: {total} items"))
    };

    match input {
        None => ask(st, None),
        Some(Input::Hover { point }) => ask(st, Some(*point)),
        Some(Input::Point { point }) if st.counts.len() == 3 => {
            let axes = needed_axes(&st.counts);
            if st.spacings.is_empty() && axes.first() == Some(&0) {
                if st.points.is_empty() {
                    st.points.push(*point);
                    return ask(st, None);
                }
                let a = st.points[0];
                let loc = sub(*point, a);
                let dx = dot(loc, unit(e.plane.x));
                let dy = dot(loc, unit(e.plane.y));
                st.points.clear();
                st.spacings.push(dx);
                if axes.get(1) == Some(&1) {
                    st.spacings.push(dy);
                }
                if st.spacings.len() >= axes.len() {
                    return finish(st);
                }
                return ask(st, None);
            }
            ask(st, None)
        }
        Some(Input::Text { text }) => {
            let Some(v) = parse_number(text) else {
                return ask(st, None).refuse(format!("Not a number: {text}"));
            };
            if st.counts.len() < 3 {
                if v < 1.0 || v.fract() != 0.0 || v > 1000.0 {
                    return ask(st, None).refuse("Counts are whole numbers from 1");
                }
                st.counts.push(v as usize);
                if st.counts.iter().product::<usize>() > 100_000 {
                    st.counts.pop();
                    return ask(st, None).refuse("Too many copies");
                }
                if st.counts.len() == 3 && needed_axes(&st.counts).is_empty() {
                    return Reply::finish(vec![]).say("Array: 1 item (no copies)");
                }
                return ask(st, None);
            }
            let axes = needed_axes(&st.counts);
            if st.spacings.len() < axes.len() {
                st.spacings.push(v);
                if st.spacings.len() >= axes.len() {
                    return finish(st);
                }
            }
            ask(st, None)
        }
        Some(Input::Option { name, value }) if st.counts.len() == 3 => {
            let idx = match name.as_str() {
                "XNumber" => Some(0),
                "YNumber" => Some(1),
                "ZNumber" => Some(2),
                _ => None,
            };
            if let (Some(i), Some(v)) = (idx, value.as_deref().and_then(parse_number)) {
                if v >= 1.0 && v.fract() == 0.0 && v <= 1000.0 {
                    let prev = st.counts[i];
                    st.counts[i] = v as usize;
                    if st.counts.iter().product::<usize>() > 100_000 {
                        st.counts[i] = prev;
                        return ask(st, None).refuse("Too many copies");
                    }
                    return ask(st, None);
                }
                return ask(st, None).refuse("Counts are whole numbers from 1");
            }
            ask(st, None)
        }
        Some(Input::Enter) => {
            if st.counts.len() < 3 {
                // Rhino 5 default for Enter at X/Y/Z count prompt is 1.
                st.counts.push(1);
                if st.counts.len() == 3 && needed_axes(&st.counts).is_empty() {
                    return Reply::finish(vec![]).say("Array: 1 item (no copies)");
                }
                return ask(st, None);
            }
            let axes = needed_axes(&st.counts);
            if st.spacings.len() >= axes.len() {
                return finish(st);
            }
            Reply::finish(vec![])
        }
        _ => ask(st, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use om9_addon_abi::session::{Selected, apply};

    fn sel() -> Vec<Selected> {
        vec![Selected {
            id: "a".into(),
            kind: "curve".into(),
            bbox: [[0.0, 0.0, 0.0], [2.0, 2.0, 0.0]],
            ..Default::default()
        }]
    }

    fn run(command: &str, selection: Vec<Selected>, inputs: Vec<Input>) -> Vec<Reply> {
        let mut state = Value::Null;
        let mut out = Vec::new();
        for input in std::iter::once(Input::Start).chain(inputs) {
            let hover = matches!(input, Input::Hover { .. });
            let e = Event {
                command: command.into(),
                input,
                state: state.clone(),
                plane: Plane::default(),
                selection: selection.clone(),
                pick: None,
                settings: Default::default(),
            };
            let r = Transforms::step(&e).unwrap();
            if !hover {
                state = r.state.clone();
            }
            out.push(r);
        }
        out
    }

    fn pt(x: f64, y: f64, z: f64) -> Input {
        Input::Point { point: [x, y, z] }
    }
    fn txt(t: &str) -> Input {
        Input::Text { text: t.into() }
    }
    fn opt(name: &str, value: Option<&str>) -> Input {
        Input::Option {
            name: name.into(),
            value: value.map(str::to_owned),
        }
    }
    fn close(a: Vec3, b: Vec3) -> bool {
        dist(a, b) < 1e-9
    }

    #[test]
    fn nothing_selected_asks_for_objects_first() {
        let r = run(MOVE, vec![], vec![Input::Enter]);
        assert_eq!(r[0].want, Want::Objects);
        assert!(r[0].prompt.contains("Select objects to move"));
        assert!(r[1].error.is_some() && !r[1].done);
    }

    #[test]
    fn move_vertical_and_vector_preview() {
        let r = run(
            MOVE,
            sel(),
            vec![
                opt("Vertical", Some("Yes")),
                pt(1.0, 1.0, 0.0),
                Input::Hover {
                    point: [99.0, -50.0, 7.5],
                },
                pt(10.0, 20.0, 5.0),
            ],
        );
        // Hover must project vertically to Z=7.5 and draw vector guide
        assert_eq!(r[3].preview_transforms.len(), 1);
        assert!(close(
            apply(&r[3].preview_transforms[0], [0.0; 3]),
            [0.0, 0.0, 7.5]
        ));
        assert!(!r[3].preview.is_empty(), "vector guide must be shown");

        let op = r[4].transform.as_ref().unwrap();
        assert!(!op.keep_original);
        assert!(close(apply(&op.matrices[0], [0.0; 3]), [0.0, 0.0, 5.0]));
    }

    #[test]
    fn copy_from_last_point_and_undo() {
        let r = run(
            COPY,
            sel(),
            vec![
                pt(0.0, 0.0, 0.0),
                opt("FromLastPoint", Some("Yes")),
                pt(5.0, 0.0, 0.0),
                pt(12.0, 0.0, 0.0),
                opt("Undo", None),
                Input::Enter,
            ],
        );
        let op = r[6].transform.as_ref().unwrap();
        assert!(op.keep_original);
        assert_eq!(op.matrices.len(), 1, "Undo removed second copy");
        assert!(close(apply(&op.matrices[0], [0.0; 3]), [5.0, 0.0, 0.0]));
    }

    #[test]
    fn rotate_angle_after_ref_point_and_arc_preview() {
        let r = run(
            ROTATE,
            sel(),
            vec![
                pt(0.0, 0.0, 0.0),
                pt(5.0, 0.0, 0.0),
                Input::Hover {
                    point: [0.0, 5.0, 0.0],
                },
                txt("90"),
            ],
        );
        assert!(!r[3].preview.is_empty(), "arc + ray guides on hover");
        let m = r[4].transform.as_ref().unwrap().matrices[0];
        assert!(close(apply(&m, [1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]));
    }

    #[test]
    fn mirror_3point_plane() {
        // Mirror across YZ plane at X=4 defined by 3 points
        let r = run(
            MIRROR,
            sel(),
            vec![
                opt("3Point", None),
                pt(4.0, 0.0, 0.0),
                pt(4.0, 5.0, 0.0),
                pt(4.0, 0.0, 5.0),
            ],
        );
        let op = r[4].transform.as_ref().unwrap();
        assert!(op.keep_original);
        assert!(close(apply(&op.matrices[0], [1.0, 2.0, 3.0]), [7.0, 2.0, 3.0]));
    }

    #[test]
    fn scale1d_typed_target_length_after_ref_point() {
        // Origin (0,0,0), ref1 (0,2,0) => ref length = 2.0; type target length "5" => factor 2.5
        let r = run(
            SCALE1D,
            sel(),
            vec![pt(0.0, 0.0, 0.0), pt(0.0, 2.0, 0.0), txt("5")],
        );
        let m = r[3].transform.as_ref().unwrap().matrices[0];
        assert!(close(apply(&m, [1.0, 2.0, 1.0]), [1.0, 5.0, 1.0]));
    }

    #[test]
    fn array_polar_z_offset_and_no_rotate() {
        // Object bbox [0..2, 0..2, 0..0] => center [1, 1, 0]
        let r = run(
            ARRAY_POLAR,
            sel(),
            vec![
                pt(0.0, 0.0, 0.0),
                opt("Rotate", Some("No")),
                opt("ZOffset", Some("2")),
                txt("4"),
                Input::Enter,
            ],
        );
        let op = r[5].transform.as_ref().unwrap();
        assert_eq!(op.matrices.len(), 3);
        // 1st copy rotated 90 deg around origin: center [1,1,0] -> [-1,1,0], plus ZOffset=2
        // Translation delta = [-2, 0, 2]. So [0,0,0] -> [-2, 0, 2] without rotating object.
        assert!(close(apply(&op.matrices[0], [0.0, 0.0, 0.0]), [-2.0, 0.0, 2.0]));
    }

    #[test]
    fn array_rect_skips_unit_z_and_supports_enter_default() {
        // X=3, Y=2, Z=<Enter => 1>, X spacing=5, Y spacing=4 (skips Z spacing)
        let r = run(
            ARRAY,
            sel(),
            vec![txt("3"), txt("2"), Input::Enter, txt("5"), txt("4")],
        );
        let op = r[5].transform.as_ref().unwrap();
        assert_eq!(op.matrices.len(), 5);
        assert!(
            op.matrices
                .iter()
                .any(|m| close(apply(m, [0.0; 3]), [10.0, 4.0, 0.0]))
        );
    }
}
#[cfg(test)]
mod regression_tests;
