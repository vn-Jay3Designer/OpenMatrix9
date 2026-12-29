// SPDX-License-Identifier: LGPL-2.1-or-later
//! The edges of surfaces, polysurfaces and solids: which are open, splitting one, merging
//! neighbours and taking a polysurface apart along chosen edges.
use crate::exact::Nc;
use crate::nurbs::Srf;
use om9_addon_abi::session::{Geo, Vec3, cross, dist, dot, norm, sub, unit};

const SAME: f64 = 2e-3;

/// One edge: its curve and every place in the faces' outlines that runs along it.
#[derive(Debug, Clone)]
pub struct Edge {
    pub curve: Nc,
    /// Face, outline of the face, curve of the outline.
    pub uses: Vec<[usize; 3]>,
}

/// The faces with their outlines written out, also those that are whole surfaces.
pub fn faces(g: &Geo) -> Option<Vec<Geo>> {
    match g {
        Geo::Brep { faces: f, .. } => f.iter().map(|f| faces(f)?.pop()).collect(),
        Geo::Trimmed { surface, loops, .. } if !loops.is_empty() =>
            Some(vec![Geo::Trimmed { surface: surface.clone(), loops: loops.clone(), display: None }]),
        Geo::Trimmed { surface, .. } => faces(surface),
        Geo::Surface { .. } => {
            let s = Srf::of(g)?;
            Some(vec![Geo::Trimmed { loops: vec![crate::pocket::boundary(&s)], surface: Box::new(g.clone()), display: None }])
        }
        _ => None,
    }
}

fn same(a: &Nc, b: &Nc) -> bool {
    let ends = |p: Vec3, q: Vec3| dist(a.start(), p) < SAME && dist(a.end(), q) < SAME;
    if !(ends(b.start(), b.end()) || ends(b.end(), b.start())) { return false; }
    [0.25, 0.5, 0.75].iter().all(|k| {
        let (lo, hi) = domain(a);
        let p = a.eval(lo + (hi - lo) * k);
        dist(p, b.eval(b.closest(p))) < SAME
    })
}

pub fn domain(c: &Nc) -> (f64, f64) {
    (c.knots[c.degree], c.knots[c.knots.len() - c.degree - 1])
}

/// Every edge of faces from [`faces`].
pub fn edges(faces: &[Geo]) -> Vec<Edge> {
    let mut out: Vec<Edge> = Vec::new();
    for (i, f) in faces.iter().enumerate() {
        let Geo::Trimmed { loops, .. } = f else { continue };
        for (j, l) in loops.iter().enumerate() {
            for (k, g) in l.iter().enumerate() {
                let Some(curve) = Nc::from_geo(g) else { continue };
                match out.iter_mut().find(|e| same(&e.curve, &curve)) {
                    Some(e) => e.uses.push([i, j, k]),
                    None => out.push(Edge { curve, uses: vec![[i, j, k]] }),
                }
            }
        }
    }
    out
}

/// The edge a click at `at` means.
pub fn nearest(edges: &[Edge], at: Vec3) -> Option<usize> {
    (0..edges.len()).min_by(|a, b| {
        let far = |i: usize| { let c = &edges[i].curve; dist(c.eval(c.closest(at)), at) };
        far(*a).total_cmp(&far(*b))
    })
}

/// The edge cut at the points of it nearest to `at`; how many cuts were made.
pub fn split(faces: &mut [Geo], edge: &Edge, at: &[Vec3]) -> usize {
    let mut made = 0;
    let cuts: Vec<Vec3> = at.iter().map(|p| edge.curve.eval(edge.curve.closest(*p)))
        .filter(|p| dist(*p, edge.curve.start()) > SAME && dist(*p, edge.curve.end()) > SAME).collect();
    let mut uses = edge.uses.clone();
    // From the last curve of an outline to the first: the places of the others stay.
    uses.sort_by(|a, b| b[2].cmp(&a[2]));
    for [i, j, k] in uses {
        let Geo::Trimmed { loops, .. } = &mut faces[i] else { continue };
        let Some(c) = Nc::from_geo(&loops[j][k]) else { continue };
        let (lo, hi) = domain(&c);
        let mut t: Vec<f64> = cuts.iter().map(|p| c.closest(*p)).filter(|t| *t > lo && *t < hi).collect();
        t.sort_by(f64::total_cmp);
        t.dedup_by(|a, b| (*a - *b).abs() < 1e-9 * (hi - lo));
        made = made.max(t.len());
        let stops: Vec<f64> = std::iter::once(lo).chain(t).chain(std::iter::once(hi)).collect();
        let parts: Option<Vec<Geo>> = stops.windows(2).map(|w| c.part(w[0], w[1]).map(|p| p.to_geo())).collect();
        if let Some(parts) = parts { loops[j].splice(k..=k, parts); }
    }
    made
}

/// `a` and then `b` as one curve.
fn joined(a: &Nc, b: &Nc) -> Nc {
    let d = a.degree.max(b.degree);
    let up = |c: &Nc| if c.degree < d { c.elevate(d - c.degree) } else { c.clone() };
    let (a, mut b) = (up(a), up(b));
    // The second runs on from the first at the first one's speed.
    let speed = |c: &Nc, end: bool| {
        let (lo, hi) = domain(c);
        let h = (hi - lo) * 1e-5;
        if end { dist(c.eval(hi), c.eval(hi - h)) / h } else { dist(c.eval(lo + h), c.eval(lo)) / h }
    };
    let k = speed(&b, false) / speed(&a, true).max(1e-12);
    let (lo, end) = (domain(&b).0, domain(&a).1);
    for t in &mut b.knots { *t = end + (*t - lo) * k; }
    let w = a.points[a.points.len() - 1][3] / b.points[0][3];
    let mut points = a.points.clone();
    points.extend(b.points.iter().skip(1).map(|p| p.map(|v| v * w)));
    let mut knots = a.knots[..a.knots.len() - 1].to_vec();
    knots.extend(&b.knots[d + 1..]);
    let last = *knots.last().unwrap();
    for t in &mut knots { *t /= last; }
    Nc { degree: d, points, knots }
}

/// Merge the open edge with the neighbours it meets smoothly on the same face; how many edges
/// became one.
pub fn merge(faces: &mut [Geo], edge: &Edge) -> usize {
    let [i, j, _] = edge.uses[0];
    let mut count = 1;
    let mut open: Edge = edge.clone();
    loop {
        let all = edges(faces);
        let Geo::Trimmed { loops, .. } = &faces[i] else { return count };
        let l = &loops[j];
        let Some(k) = l.iter().position(|g| Nc::from_geo(g).is_some_and(|c| same(&c, &open.curve))) else { return count };
        let naked = |k: usize| all.iter().any(|e| e.uses.len() == 1 && e.uses[0] == [i, j, k]);
        let way = |c: &Nc, end: bool| {
            let (lo, hi) = domain(c);
            let h = (hi - lo) * 1e-4;
            unit(if end { sub(c.eval(hi), c.eval(hi - h)) } else { sub(c.eval(lo + h), c.eval(lo)) })
        };
        let n = l.len();
        if n < 2 { return count; }
        let found = [(k, (k + 1) % n), ((k + n - 1) % n, k)].into_iter().find_map(|(x, y)| {
            if x == y || !naked(x) || !naked(y) { return None; }
            let (a, b) = (Nc::from_geo(&l[x])?, Nc::from_geo(&l[y])?);
            (dist(a.end(), b.start()) < SAME && dot(way(&a, true), way(&b, false)) > 0.9998).then(|| (x, y, joined(&a, &b)))
        });
        let Some((x, y, one)) = found else { return count };
        let Geo::Trimmed { loops, .. } = &mut faces[i] else { return count };
        loops[j][x] = one.to_geo();
        loops[j].remove(y);
        open.curve = one;
        count += 1;
    }
}

/// The groups of faces left when the chosen edges no longer join them.
pub fn apart(faces: &[Geo], edges: &[Edge], cut: &[usize]) -> Vec<Vec<usize>> {
    let mut group: Vec<usize> = (0..faces.len()).collect();
    fn root(g: &mut [usize], mut i: usize) -> usize { while g[i] != i { g[i] = g[g[i]]; i = g[i]; } i }
    for (n, e) in edges.iter().enumerate() {
        if cut.contains(&n) { continue; }
        for w in e.uses.windows(2) {
            let (a, b) = (root(&mut group, w[0][0]), root(&mut group, w[1][0]));
            group[a.max(b)] = a.min(b);
        }
    }
    let mut out: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..faces.len() { out.entry(root(&mut group, i)).or_default().push(i); }
    out.into_values().collect()
}

/// How far apart two edges run: the largest distance from one to the other. `None` when they
/// do not run beside each other.
pub fn gap(a: &Nc, b: &Nc) -> Option<f64> {
    let far = |a: &Nc, b: &Nc| (0..=32).map(|i| {
        let (lo, hi) = domain(a);
        let p = a.eval(lo + (hi - lo) * i as f64 / 32.0);
        dist(p, b.eval(b.closest(p)))
    }).fold(0.0, f64::max);
    let long = |c: &Nc| { let (lo, hi) = domain(c); (0..32).map(|i| dist(c.eval(lo + (hi - lo) * i as f64 / 32.0), c.eval(lo + (hi - lo) * (i + 1) as f64 / 32.0))).sum::<f64>() };
    let way = |c: &Nc| { let (lo, hi) = domain(c); unit(sub(c.eval(lo + (hi - lo) * 0.51), c.eval(lo + (hi - lo) * 0.49))) };
    let g = far(a, b).max(far(b, a));
    let beside = norm(cross(way(a), way(b))) < 0.5;
    (beside && g < 0.5 * long(a).min(long(b))).then_some(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(p: [Vec3; 4]) -> Geo {
        Geo::Surface { degree: [1, 1], size: [2, 2], weights: Vec::new(), points: p.to_vec(), knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]] }
    }
    fn two() -> Vec<Geo> {
        let a = flat([[0.0; 3], [0.0, 4.0, 0.0], [10.0, 0.0, 0.0], [10.0, 4.0, 0.0]]);
        let b = flat([[10.0, 0.0, 0.0], [10.0, 4.0, 0.0], [10.0, 0.0, 5.0], [10.0, 4.0, 5.0]]);
        faces(&Geo::Brep { faces: vec![a, b], solid: false, display: None }).unwrap()
    }

    #[test]
    fn an_edge_is_split_on_both_faces_and_merged_again() {
        let mut f = two();
        let e = edges(&f);
        assert_eq!((e.len(), e.iter().filter(|e| e.uses.len() == 1).count()), (7, 6));
        let shared = nearest(&e, [10.0, 2.0, 0.0]).unwrap();
        assert_eq!(e[shared].uses.len(), 2);
        assert_eq!(split(&mut f, &e[shared], &[[10.0, 1.0, 0.0], [10.0, 3.0, 0.1]]), 2);
        assert_eq!(edges(&f).len(), 9);
        let mut f = two();
        let e = edges(&f);
        let open = nearest(&e, [5.0, 0.0, 0.0]).unwrap();
        split(&mut f, &e[open], &[[3.0, 0.0, 0.0], [7.0, 0.0, 0.0]]);
        let e = edges(&f);
        assert_eq!(e.len(), 9);
        let part = nearest(&e, [5.0, 0.0, 0.0]).unwrap();
        assert_eq!(merge(&mut f, &e[part]), 3);
        let e = edges(&f);
        assert_eq!(e.len(), 7);
        let one = &e[nearest(&e, [5.0, 0.0, 0.0]).unwrap()].curve;
        assert!((dist(one.start(), one.end()) - 10.0).abs() < 1e-9 && dist(one.eval(one.closest([4.0, 0.0, 0.0])), [4.0, 0.0, 0.0]) < 1e-6);
    }

    #[test]
    fn faces_come_apart_along_the_chosen_edge() {
        let f = two();
        let e = edges(&f);
        let shared = nearest(&e, [10.0, 2.0, 0.0]).unwrap();
        assert_eq!(apart(&f, &e, &[]).len(), 1);
        assert_eq!(apart(&f, &e, &[shared]).len(), 2);
    }
}
