// SPDX-License-Identifier: LGPL-2.1-or-later
//! ExtractIsocurve as in Rhino, on surfaces and on the faces of polysurfaces and solids:
//! `Select surface for isocurve extraction`, then `Select isocurve location on surface
//! ( Direction=U Toggle ExtractAll )` again and again, Enter. On a trimmed face the curve
//! stops at the edges and at the holes.
use om9_addon_abi::session::{Event, Geo, Input, OptionToken, Reply, SelectedMesh, Vec3, Want, dist};
use om9_addon_geom::cmd::{load, save};
use om9_addon_geom::exact::Nc;
use om9_addon_geom::nurbs::Srf;
use om9_addon_geom::section::closest_on_mesh;
use om9_addon_geom::subd::limit::PickedSurface;
use serde::{Deserialize, Serialize};

const SURFACE: &str = "Select surface for isocurve extraction";
const PLACE: &str = "Select isocurve location on surface. Press Enter when done";
/// Points taken on each edge to follow it in (u, v).
const STEPS: usize = 32;

#[derive(Default, Serialize, Deserialize)]
struct Iso {
    surface: Option<String>,
    dir: String,
    made: Vec<Geo>,
}

/// One face: its whole surface and the edges that trim it (none: the whole surface).
struct Face<'a> {
    surface: Srf<'a>,
    edges: Vec<Nc>,
}

fn faces(g: &Geo) -> Vec<Face<'_>> {
    match g {
        Geo::Brep { faces: all, .. } => all.iter().flat_map(faces).collect(),
        Geo::Trimmed { surface, loops, .. } => Srf::of(surface)
            .map(|surface| Face { surface, edges: loops.iter().flatten().filter_map(Nc::from_geo).collect() })
            .into_iter()
            .collect(),
        g => Srf::of(g).map(|surface| Face { surface, edges: Vec::new() }).into_iter().collect(),
    }
}

/// An edge in the (u, v) of its face.
type Trail = Vec<(f64, f64)>;

impl Face<'_> {
    fn trails(&self) -> Vec<Trail> {
        self.edges
            .iter()
            .map(|e| (0..=STEPS).map(|i| self.surface.closest_st(e.eval(i as f64 / STEPS as f64))).collect())
            .collect()
    }

    /// An edge runs along the seam of a closed surface, where one point has two places.
    fn over_seam(trails: &[Trail]) -> bool {
        trails.iter().flat_map(|t| t.windows(2)).any(|w| (w[0].0 - w[1].0).abs() > 0.5 || (w[0].1 - w[1].1).abs() > 0.5)
            || trails.iter().any(|t| {
                let side = |v: f64| v < 1e-7 || v > 1.0 - 1e-7;
                t.iter().all(|p| side(p.0)) || t.iter().all(|p| side(p.1))
            })
    }

    /// The isocurve at `at` (`dir` 0: u fixed, 1: v fixed), cut to the face.
    fn isocurve(&self, dir: usize, at: f64, mesh: Option<&SelectedMesh>) -> Vec<Geo> {
        let whole = self.surface.isocurve(dir, at);
        if self.edges.is_empty() {
            return vec![whole];
        }
        let Some(curve) = Nc::from_geo(&whole) else { return Vec::new() };
        let trails = self.trails();
        // A side of the surface counts as just inside it.
        let at = at.clamp(1e-6, 1.0 - 1e-6);
        let split = |p: (f64, f64)| if dir == 0 { p } else { (p.1, p.0) };
        // Where the edges cross the isocurve, by its own parameter.
        let mut cuts = vec![0.0, 1.0];
        let mut before = 0;
        for (edge, trail) in self.edges.iter().zip(&trails) {
            for (i, w) in trail.windows(2).enumerate() {
                let ((a, sa), (b, sb)) = (split(w[0]), split(w[1]));
                if (a > at) == (b > at) || (a - b).abs() > 0.5 {
                    continue;
                }
                let (mut lo, mut hi) = (i as f64 / STEPS as f64, (i + 1) as f64 / STEPS as f64);
                let mut s = (sa + sb) / 2.0;
                for _ in 0..40 {
                    let mid = (lo + hi) / 2.0;
                    let (m, sm) = split(self.surface.closest_st(edge.eval(mid)));
                    s = sm;
                    if (m > at) == (a > at) { lo = mid } else { hi = mid }
                }
                before += 1;
                cuts.push(s.clamp(0.0, 1.0));
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let plain = !Self::over_seam(&trails) && before % 2 == 0;
        let on = |s: f64| {
            if plain {
                self.holds(&trails, if dir == 0 { (at, s) } else { (s, at) })
            } else {
                mesh.and_then(|m| closest_on_mesh(m, curve.eval(s))).is_none_or(|q| dist(q, curve.eval(s)) < 0.05)
            }
        };
        let mut runs: Vec<[f64; 2]> = Vec::new();
        for w in cuts.windows(2).filter(|w| on((w[0] + w[1]) / 2.0)) {
            match runs.last_mut() {
                Some(last) if last[1] == w[0] => last[1] = w[1],
                _ => runs.push([w[0], w[1]]),
            }
        }
        runs.into_iter()
            .filter_map(|[a, b]| if a <= 0.0 && b >= 1.0 { Some(whole.clone()) } else { curve.part(a, b).map(|c| c.to_geo()) })
            .collect()
    }

    /// `p` lies inside the edges.
    fn holds(&self, trails: &[Trail], p: (f64, f64)) -> bool {
        trails.iter().flat_map(|t| t.windows(2)).fold(false, |odd, w| {
            let (a, b) = (w[0], w[1]);
            let hit = (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1);
            odd != hit
        })
    }
}

/// The face under a point of the object, and the place on it.
fn under(all: &[Face], p: Vec3) -> Option<(usize, (f64, f64))> {
    let mut near: Vec<(f64, usize, (f64, f64))> = all
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let at = f.surface.closest_st(p);
            (dist(f.surface.at_st(at.0, at.1), p), i, at)
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let least = near.first()?.0;
    // Surfaces run on past their edges: of those that pass here, the one that holds the spot.
    let holds = |&&(_, i, at): &&(f64, usize, (f64, f64))| {
        let trails = all[i].trails();
        trails.is_empty() || Face::over_seam(&trails) || all[i].holds(&trails, at)
    };
    let found = near.iter().take_while(|n| n.0 <= least + 0.02).find(holds).or(near.first())?;
    Some((found.1, found.2))
}

pub(crate) fn run(e: &Event) -> Reply {
    let mut st: Iso = load(e);
    if st.dir.is_empty() {
        st.dir = "U".into();
    }
    let choose = |st: &Iso| Reply::ask(SURFACE, save(st)).want(Want::Objects);
    let chosen = |st: &Iso| e.selection.iter().find(|s| Some(&s.id) == st.surface.as_ref());
    if chosen(&st).is_none() {
        st.surface = e
            .selection
            .iter()
            .find(|s| s.exact.as_ref().is_some_and(|g| !faces(g).is_empty()))
            .map(|s| s.id.clone());
    }
    let Some(sel) = chosen(&st) else { return choose(&st) };
    let Some(all) = sel.exact.as_ref().map(faces) else { return choose(&st) };
    let mesh = sel.mesh.as_ref();
    let dirs = |st: &Iso| match st.dir.as_str() {
        "V" => vec![1],
        "Both" => vec![0, 1],
        _ => vec![0],
    };
    let iso = |st: &Iso, p: Vec3| -> Vec<Geo> {
        // The spot under the cursor in this view; a typed point goes to the closest one.
        let p = PickedSurface::of(sel).and_then(|s| s.view_hit(e)).map_or(p, |h| h.0);
        let Some((i, at)) = under(&all, p) else { return Vec::new() };
        dirs(st).into_iter().flat_map(|d| all[i].isocurve(d, if d == 0 { at.0 } else { at.1 }, mesh)).collect()
    };
    let ask = |st: &Iso, hover: Vec<Geo>| {
        let mut preview = st.made.clone();
        preview.extend(hover);
        Reply::ask(PLACE, save(st))
            .with_options(vec![
                OptionToken::choice("Direction", &st.dir, &["U", "V", "Both"]),
                OptionToken::action("Toggle"),
                OptionToken::action("ExtractAll"),
            ])
            .want(Want::Point)
            .preview(preview)
    };
    match &e.input {
        Input::Hover { point } => ask(&st, iso(&st, *point)),
        Input::Point { point } => {
            let found = iso(&st, *point);
            if found.is_empty() {
                return ask(&st, Vec::new()).refuse("No isocurve there");
            }
            st.made.extend(found);
            ask(&st, Vec::new())
        }
        Input::Option { name, value } => {
            match name.as_str() {
                "Direction" => {
                    let options = ["U", "V", "Both"];
                    let now = options.iter().position(|d| *d == st.dir).unwrap_or(0);
                    st.dir = match value.as_deref() {
                        Some(v) => options.iter().find(|d| d.eq_ignore_ascii_case(v)).unwrap_or(&"U"),
                        None => options[(now + 1) % 3],
                    }
                    .to_string();
                }
                "Toggle" => {
                    st.dir = match st.dir.as_str() {
                        "U" => "V",
                        "V" => "U",
                        d => d,
                    }
                    .into();
                }
                "ExtractAll" => {
                    // Every knot line (and the sides) in the chosen direction(s).
                    for f in &all {
                        for d in dirs(&st) {
                            let [lo, hi] = f.surface.domain(d);
                            let mut at: Vec<f64> = f.surface.knots[d]
                                .iter()
                                .filter(|x| **x >= lo && **x <= hi)
                                .map(|x| (x - lo) / (hi - lo))
                                .collect();
                            at.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
                            st.made.extend(at.into_iter().flat_map(|t| f.isocurve(d, t, mesh)));
                        }
                    }
                }
                other => return ask(&st, Vec::new()).refuse(format!("Unknown option {other}")),
            }
            ask(&st, Vec::new())
        }
        Input::Undo => {
            st.made.pop();
            ask(&st, Vec::new())
        }
        Input::Enter => {
            let n = st.made.len();
            if n == 0 {
                return Reply::finish(Vec::new()).say("Extract Isocurve: nothing made");
            }
            Reply::finish(st.made).say(format!("Extract Isocurve: {n} curves"))
        }
        _ => ask(&st, Vec::new()),
    }
}
