// SPDX-License-Identifier: LGPL-2.1-or-later
//! The font families installed on this computer, for the builders' Font lists (Matrix 9:
//! "the drop-down menu displays all fonts installed on your system"). The fonts are read on
//! a background thread the first time a list is asked for; until then the list is empty and
//! the panel shows the add-on's own short list.

use std::sync::OnceLock;

/// Every installed font family, sorted, without repeats; empty while still being read.
pub fn installed_families() -> &'static [String] {
    static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    if let Some(f) = FAMILIES.get() {
        return f;
    }
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("om9-fonts".into()).spawn(|| {
            let _ = FAMILIES.set(read_families());
        });
    });
    FAMILIES.get().map(Vec::as_slice).unwrap_or(&[])
}

/// Reads the font folders now (tests; the panel uses [`installed_families`]).
pub fn read_families() -> Vec<String> {
    let mut out: Vec<String> = om9_addon_geom::fonts::read_installed().into_iter().map(|face| face.family).collect();
    out.sort_by_key(|f| f.to_lowercase());
    out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    out
}
