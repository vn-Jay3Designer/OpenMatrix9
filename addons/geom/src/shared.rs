// SPDX-License-Identifier: LGPL-2.1-or-later
//! Equal parts on many stones, built once: the first stone of a kind gets its parts, every
//! further one gets [`Geo::Copy`] entries. A reply for a hundred stones then stays about as
//! small as the one for a single stone, and the host makes each solid once.
use crate::gems::{Cut, Gem};
use crate::mesh::Frame;
use crate::path::frame_matrix;
use om9_addon_abi::session::Geo;

/// The parts of a reply, with the shapes already made (`K` tells shapes apart).
pub struct Shared<K> {
    pub parts: Vec<Geo>,
    made: Vec<(K, Frame, std::ops::Range<usize>)>,
}

impl<K> Default for Shared<K> {
    fn default() -> Self {
        Shared { parts: Vec::new(), made: Vec::new() }
    }
}

impl<K: PartialEq> Shared<K> {
    /// The parts of the shape `kind` standing in `frame`. `make` builds them there, and may
    /// depend on nothing but `kind`, `frame` and what is the same for the whole command.
    pub fn add(&mut self, kind: K, frame: &Frame, make: impl FnOnce() -> Vec<Geo>) {
        if let Some((_, first, parts)) = self.made.iter().find(|(k, ..)| *k == kind) {
            let place = frame_matrix(first, frame, 1.0);
            self.parts.extend(parts.clone().map(|of| Geo::Copy { of, place }));
            return;
        }
        let start = self.parts.len();
        self.parts.extend(make());
        self.made.push((kind, *frame, start..self.parts.len()));
    }
}

/// The parts with a mesh, copies written out: `(mesh, layer)` of each, for tests.
#[doc(hidden)]
pub fn written_out(parts: &[Geo]) -> Vec<(crate::mesh::Mesh, Option<String>)> {
    use om9_addon_abi::session::apply;
    let mesh = |g: &Geo| match g {
        Geo::Brep { display: Some(d), .. } | Geo::Trimmed { display: Some(d), .. } => Some(d.as_ref().clone()),
        g => Some(g.clone()),
    };
    parts
        .iter()
        .filter_map(|g| {
            let (g, place) = match g {
                Geo::Copy { of, place } => (mesh(&parts[*of])?, Some(place)),
                g => (mesh(g)?, None),
            };
            let Geo::Mesh { mut vertices, triangles, layer, .. } = g else { return None };
            if let Some(place) = place {
                vertices.iter_mut().for_each(|p| *p = apply(place, *p));
            }
            Some((crate::mesh::Mesh { vertices, triangles }, layer))
        })
        .collect()
}

/// A stone's shape as a kind for [`Shared`]: its cut and sizes, not where it stands. Sizes read
/// from placed stones differ in the last digits.
pub fn stone_kind(gem: &Gem) -> (Cut, Vec<i64>) {
    let mut all = vec![gem.length, gem.width];
    all.extend(gem.custom.iter().flatten().flatten());
    (gem.cut, sizes(&all))
}

/// Measures (mm) as a kind for [`Shared`]: equal to a millionth of a micron, so that rounding
/// in the last digits does not make two shapes of one.
pub fn sizes(all: &[f64]) -> Vec<i64> {
    all.iter().map(|v| (v * 1e9).round() as i64).collect()
}
