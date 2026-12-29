// SPDX-License-Identifier: LGPL-2.1-or-later
//! Move UVN with the steps of Matrix and Rhino 5: control points of a surface move along its U
//! and V directions and its normal, point by point or by whole rows, on both sides of a
//! symmetrical surface at once, and can be evened out.
use super::*;
use om9_addon_abi::session::{OptionToken, parse_number};
use om9_addon_geom::nurbs::Srf;
use serde::{Deserialize, Serialize};

const MODES: [&str; 3] = ["AlongTangent", "AlongControlPolygon", "AlongExtensions"];
const PICKS: [&str; 4] = ["Point", "URow", "VRow", "All"];

#[derive(Default, Clone, Serialize, Deserialize)]
struct State {
    id: String,
    /// The control points before the present U, V and N.
    base: Vec<Vec3>,
    picked: Vec<usize>,
    by: Vec3,
    mode: usize,
    pick: usize,
    symmetry: [bool; 2],
    /// U, V or N waiting for its number.
    #[serde(default)]
    pending: Option<usize>,
    #[serde(default)]
    changed: bool,
}

fn surface_with(g: &Geo, pts: &[Vec3]) -> Geo {
    let mut g = g.clone();
    if let Geo::Surface { points, .. } = &mut g { points.copy_from_slice(pts); }
    g
}

/// Where each control point sits on the surface, 0..1 both ways.
fn greville(g: &Geo) -> Option<[Vec<f64>; 2]> {
    let Geo::Surface { degree, size, knots, .. } = g else { return None };
    Some(std::array::from_fn(|d| {
        let (p, n, k) = (degree[d], size[d], &knots[d]);
        // Knots with or without the two extra end ones.
        let skip = usize::from(k.len() == n + p + 1);
        let at: Vec<f64> = (0..n).map(|i| k[i + skip..i + skip + p].iter().sum::<f64>() / p as f64).collect();
        let (a, b) = (k[p - 1 + skip], k[n - 1 + skip]);
        at.into_iter().map(|t| ((t - a) / (b - a)).clamp(0.0, 1.0)).collect()
    }))
}

fn moved(st: &State, g: &Geo) -> Option<Vec<Vec3>> {
    let Geo::Surface { size: [nu, nv], .. } = g else { return None };
    let (nu, nv) = (*nu, *nv);
    let mut out = st.base.clone();
    if st.by == [0.0; 3] { return Some(out); }
    let shaped = surface_with(g, &st.base);
    let srf = Srf::of(&shaped)?;
    let at = greville(g)?;
    let mut all: std::collections::BTreeMap<usize, [f64; 2]> = st.picked.iter().map(|&k| (k, [1.0, 1.0])).collect();
    // The other side moves as a mirror image: the same way outward, along V and along N.
    for d in 0..2 {
        if !st.symmetry[d] { continue; }
        for (k, mut s) in all.clone() {
            let (i, j) = (k / nv, k % nv);
            let other = if d == 0 { (nu - 1 - i) * nv + j } else { i * nv + nv - 1 - j };
            s[d] = -s[d];
            all.entry(other).or_insert(s);
        }
    }
    for (k, s) in all {
        let (i, j) = (k / nv, k % nv);
        let (u, v) = (at[0][i], at[1][j]);
        const H: f64 = 1e-4;
        let along = |a: Vec3, b: Vec3| { let d = sub(b, a); if norm(d) > 1e-12 { unit(d) } else { [0.0; 3] } };
        let (tu, tv) = (along(srf.at_st((u - H).max(0.0), v), srf.at_st((u + H).min(1.0), v)), along(srf.at_st(u, (v - H).max(0.0)), srf.at_st(u, (v + H).min(1.0))));
        let n = srf.normal_st(u, v);
        let mut p = st.base[k];
        for d in 0..2 {
            let by = st.by[d] * s[d];
            if by == 0.0 { continue; }
            let (here, count, step) = if d == 0 { (i, nu, nv) } else { (j, nv, 1) };
            let tangent = if d == 0 { tu } else { tv };
            let beside = |up: bool| if up { (here + 1 < count).then(|| st.base[k + step]) } else { here.checked_sub(1).map(|_| st.base[k - step]) };
            let dir = match st.mode {
                0 => tangent,
                // Toward the neighbour, on past the end along the last leg.
                1 => beside(by > 0.0).map(|q| scale(along(st.base[k], q), by.signum()))
                    .or_else(|| beside(by < 0.0).map(|q| scale(along(q, st.base[k]), by.signum()))).unwrap_or(tangent),
                // On along the leg that arrives here.
                _ => beside(by < 0.0).map(|q| scale(along(q, st.base[k]), by.signum()))
                    .or_else(|| beside(by > 0.0).map(|q| scale(along(st.base[k], q), by.signum()))).unwrap_or(tangent),
            };
            p = add(p, scale(dir, by));
        }
        out[k] = add(p, scale(n, st.by[2]));
    }
    Some(out)
}

/// Each picked point half way to the middle of its neighbours.
fn smooth(st: &mut State, nu: usize, nv: usize) {
    let old = st.base.clone();
    for &k in &st.picked {
        let (i, j) = (k / nv, k % nv);
        let mut pairs = Vec::new();
        if i > 0 && i + 1 < nu { pairs.push(scale(add(old[k - nv], old[k + nv]), 0.5)); }
        if j > 0 && j + 1 < nv { pairs.push(scale(add(old[k - 1], old[k + 1]), 0.5)); }
        if pairs.is_empty() { continue; }
        let mid = scale(pairs.iter().fold([0.0; 3], |a, p| add(a, *p)), 1.0 / pairs.len() as f64);
        st.base[k] = scale(add(old[k], mid), 0.5);
    }
}

pub fn move_uvn(e: &Event) -> Reply {
    const LABEL: &str = "Move UVN";
    let editable = |s: &&Selected| matches!(s.exact, Some(Geo::Surface { .. }));
    let mut st: State = serde_json::from_value(e.state.clone()).unwrap_or_default();
    if st.id.is_empty() {
        let found = e.selection.iter().find(editable).filter(|_| matches!(e.input, Input::Start | Input::Enter | Input::Selection));
        let Some(s) = found else {
            let r = Reply::ask("Select a surface to edit", json!({})).want(Want::Objects).pick(&["surface"]);
            return if matches!(e.input, Input::Enter) || !e.selection.is_empty() {
                r.refuse(format!("{LABEL}: select an untrimmed surface (Extract Surface takes one from a solid, Untrim removes trims)"))
            } else { r };
        };
        let Some(Geo::Surface { points, .. }) = &s.exact else { return Reply::finish(Vec::new()) };
        st = State { id: s.id.clone(), base: points.clone(), ..Default::default() };
        return show(e, st, None, LABEL);
    }
    let Some(g) = e.selection.iter().find(|s| s.id == st.id).and_then(|s| s.exact.as_ref()) else {
        return Reply::finish(Vec::new()).say(format!("{LABEL}: the surface is gone"));
    };
    let Geo::Surface { size: [nu, nv], .. } = g else { return Reply::finish(Vec::new()) };
    let (nu, nv) = (*nu, *nv);
    // The next pick starts from where the points are now.
    let settle = |st: &mut State| if st.by != [0.0; 3] {
        if let Some(p) = moved(st, g) { st.base = p; st.changed = true; }
        st.by = [0.0; 3];
    };
    let mut error = None;
    let point = |st: &mut State, p: Vec3, sight: Option<(Vec3, Vec3)>| {
        settle(st);
        let (o, d) = sight.unwrap_or((p, unit(e.plane.normal())));
        let away = |q: Vec3| { let off = sub(q, o); norm(sub(off, scale(d, dot(off, d)))) + 1e-9 * dot(off, d).abs() };
        let k = (0..st.base.len()).min_by(|&a, &b| away(st.base[a]).total_cmp(&away(st.base[b]))).unwrap_or(0);
        let row: Vec<usize> = match st.pick {
            1 => (0..nu).map(|i| i * nv + k % nv).collect(),
            2 => (0..nv).map(|j| k / nv * nv + j).collect(),
            3 => (0..nu * nv).collect(),
            _ => vec![k],
        };
        // A second click lets the point go.
        if row.iter().all(|k| st.picked.contains(k)) { st.picked.retain(|k| !row.contains(k)); }
        else { for k in row { if !st.picked.contains(&k) { st.picked.push(k); } } }
    };
    if let Some(d) = st.pending.take() && let Input::Text { text } = &e.input {
        match parse_number(text) { Some(v) => st.by[d] = v, None => { st.pending = Some(d); error = Some(format!("{text}: type a number")); } }
        return show(e, st, error, LABEL);
    }
    match &e.input {
        Input::Point { point: p } => point(&mut st, *p, e.view_ray()),
        Input::Text { text } => match om9_addon_abi::session::parse_point(text, &e.plane, None) {
            Some(p) => {
                // Typed in space: the control point nearest to it, not under it.
                settle(&mut st);
                let k = (0..st.base.len()).min_by(|&a, &b| dist(st.base[a], p).total_cmp(&dist(st.base[b], p))).unwrap_or(0);
                let to = st.base[k];
                point(&mut st, to, None);
            }
            None => error = Some(format!("{text}: type a point, or U=, V=, N=")),
        },
        Input::Option { name, value } => {
            let turn = |now: usize, all: &[&str]| match value {
                Some(v) => all.iter().position(|x| x.eq_ignore_ascii_case(v)).ok_or(format!("{name}: one of {}", all.join(", "))),
                None => Ok((now + 1) % all.len()),
            };
            match name.to_ascii_lowercase().as_str() {
                "u" | "v" | "n" => {
                    let d = ["u", "v", "n"].iter().position(|x| x.eq_ignore_ascii_case(name)).unwrap_or(0);
                    match value.as_deref().map(parse_number) {
                        Some(Some(v)) => st.by[d] = v,
                        Some(None) => error = Some(format!("{name}: type {name}=number")),
                        None => st.pending = Some(d),
                    }
                }
                "mode" => match turn(st.mode, &MODES) { Ok(i) => { settle(&mut st); st.mode = i; } Err(w) => error = Some(w) },
                "pick" => match turn(st.pick, &PICKS) {
                    Ok(i) => {
                        st.pick = i;
                        if i == 3 { settle(&mut st); st.picked = (0..nu * nv).collect(); }
                    }
                    Err(w) => error = Some(w),
                },
                "usymmetry" | "vsymmetry" => {
                    let d = usize::from(name.eq_ignore_ascii_case("vsymmetry"));
                    settle(&mut st);
                    st.symmetry[d] = value.as_ref().map_or(!st.symmetry[d], |v| v.eq_ignore_ascii_case("yes"));
                }
                "smooth" if st.picked.is_empty() => error = Some("Smooth: select control points first".into()),
                "smooth" => { settle(&mut st); smooth(&mut st, nu, nv); st.changed = true; }
                "clear" => { settle(&mut st); st.picked.clear(); }
                _ => error = Some(format!("{name}: unknown option")),
            }
            if st.by != [0.0; 3] && st.picked.is_empty() { st.by = [0.0; 3]; error = Some(format!("{LABEL}: select control points first")); }
        }
        Input::Enter => {
            settle(&mut st);
            if !st.changed {
                return show(e, st, Some(format!("{LABEL}: nothing was moved: select control points, then set U, V or N")), LABEL);
            }
            let mut r = Reply::finish(Vec::new()).say(format!("{LABEL}: done"));
            r.replace.push(Replacement { id: st.id.clone(), geo: surface_with(g, &st.base) });
            return r;
        }
        _ => {}
    }
    show(e, st, error, LABEL)
}

fn show(e: &Event, st: State, error: Option<String>, label: &str) -> Reply {
    let mut geo = Vec::new();
    if let Some(g @ Geo::Surface { size: [_, nv], .. }) = e.selection.iter().find(|s| s.id == st.id).and_then(|s| s.exact.as_ref())
        && let Some(pts) = moved(&st, g) {
        geo.push(surface_with(g, &pts));
        geo.extend(pts.chunks(*nv).map(|r| Geo::Polyline { points: r.to_vec(), closed: false }));
        geo.extend((0..*nv).map(|j| Geo::Polyline { points: pts.iter().skip(j).step_by(*nv).copied().collect(), closed: false }));
        geo.extend(st.picked.iter().take(400).map(|&k| Geo::Point { point: pts[k] }));
    }
    let _ = label;
    let yes = |b: bool| if b { "Yes" } else { "No" };
    let (prompt, want) = match st.pending {
        Some(d) => (format!("{} <{}>", ["U", "V", "N"][d], fmt(st.by[d])), Want::Number),
        None if st.picked.is_empty() => ("Select control points to move. Press Enter when done".into(), Want::Point),
        None => (format!("{} control points: set U, V or N, or select more. Press Enter when done", st.picked.len()), Want::Point),
    };
    let options = vec![
        OptionToken::number("U", Some(st.by[0])), OptionToken::number("V", Some(st.by[1])), OptionToken::number("N", Some(st.by[2])),
        OptionToken::choice("Mode", MODES[st.mode], &MODES), OptionToken::choice("Pick", PICKS[st.pick], &PICKS),
        OptionToken::choice("USymmetry", yes(st.symmetry[0]), &["Yes", "No"]), OptionToken::choice("VSymmetry", yes(st.symmetry[1]), &["Yes", "No"]),
        OptionToken::action("Smooth"), OptionToken::action("Clear"),
    ];
    let r = Reply::ask(prompt, serde_json::to_value(&st).unwrap_or_default()).with_options(options).want(want).preview(geo);
    match error { Some(w) => r.refuse(w), None => r }
}
