// SPDX-License-Identifier: LGPL-2.1-or-later
//! The jewellery metal table behind Tools > Metal Weights.
//!
//! Every row carries two densities:
//!
//! * `mt9`: the value Matrix 9 uses. Read from the METAL WEIGHTS panel of Matrix 9
//!   ("Classic - (Fast)-Metal" library) for a 20 mm cube (8 cm³): density = grams / 8.
//!   Matrix rounds grams to 0.01 g, so each value is exact to ±0.00125 g/cm³ and matches
//!   Matrix's own SPG column.
//! * `real`: the density of the stated alloy composition, from the inverse rule of mixtures
//!   `1/ρ = Σ wᵢ/ρᵢ` (mass fractions). A linear Σ wᵢρᵢ overstates karat golds by 10–15 %,
//!   so it is never used.
//!
//! A row with no Matrix 9 counterpart (8K, Pt950/Ir, Pt950/Co…) has `mt9: None` and uses its
//! computed density in both sets; [`MetalSpec::matrix`] says so to the panel.
use crate::{Error, Result};

/// Which density column the registry is built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DensitySet {
    /// Matrix 9 numbers (the default, so weights match what users know from Matrix).
    #[default]
    Matrix9,
    /// Densities computed from the alloy composition.
    RealAlloy,
}

/// The colour family a row is listed under in the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetalGroup {
    Yellow,
    White,
    Rose,
    Green,
    Silver,
    Platinum,
    Palladium,
    Other,
}

impl MetalGroup {
    pub fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Yellow, true) => "Vàng vàng",
            (Self::Yellow, false) => "Yellow gold",
            (Self::White, true) => "Vàng trắng",
            (Self::White, false) => "White gold",
            (Self::Rose, true) => "Vàng hồng",
            (Self::Rose, false) => "Rose gold",
            (Self::Green, true) => "Vàng xanh",
            (Self::Green, false) => "Green gold",
            (Self::Silver, true) => "Bạc",
            (Self::Silver, false) => "Silver",
            (Self::Platinum, true) => "Platin",
            (Self::Platinum, false) => "Platinum",
            (Self::Palladium, true) => "Palladium",
            (Self::Palladium, false) => "Palladium",
            (Self::Other, true) => "Khác",
            (Self::Other, false) => "Other",
        }
    }
}

/// Pure-metal densities (g/cm³) used by [`alloy_density`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Element {
    Au,
    Ag,
    Cu,
    Zn,
    Ni,
    Pd,
    Pt,
    Ir,
    Ru,
    Co,
}

impl Element {
    pub fn density(self) -> f64 {
        match self {
            Self::Au => 19.32,
            Self::Ag => 10.49,
            Self::Cu => 8.96,
            Self::Zn => 7.14,
            Self::Ni => 8.90,
            Self::Pd => 12.02,
            Self::Pt => 21.45,
            Self::Ir => 22.56,
            Self::Ru => 12.45,
            Self::Co => 8.90,
        }
    }

    pub fn parse(symbol: &str) -> Option<Self> {
        Some(match symbol.trim().to_ascii_lowercase().as_str() {
            "au" => Self::Au,
            "ag" => Self::Ag,
            "cu" => Self::Cu,
            "zn" => Self::Zn,
            "ni" => Self::Ni,
            "pd" => Self::Pd,
            "pt" => Self::Pt,
            "ir" => Self::Ir,
            "ru" => Self::Ru,
            "co" => Self::Co,
            _ => return None,
        })
    }
}

/// Density of an alloy from mass percentages (any positive total; they are normalised).
/// A missing, negative or non-finite share is a typed refusal.
pub fn alloy_density(composition: &[(Element, f64)]) -> Result<f64> {
    let total: f64 = composition.iter().map(|(_, w)| *w).sum();
    if composition.is_empty()
        || !total.is_finite()
        || total <= 0.0
        || composition.iter().any(|(_, w)| !w.is_finite() || *w < 0.0)
    {
        return Err(Error::Invalid("alloy composition"));
    }
    let specific_volume: f64 = composition.iter().map(|(e, w)| w / total / e.density()).sum();
    let density = 1.0 / specific_volume;
    if !density.is_finite() || density <= 0.0 {
        return Err(Error::Invalid("alloy composition"));
    }
    Ok(density)
}

/// One row of the metal table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetalSpec {
    /// Registry id (stable; bindings and saved catalogs refer to it).
    pub id: &'static str,
    /// Matrix 9 library name, or "" when Matrix 9 has no such row.
    pub mt9_name: &'static str,
    pub name_vi: &'static str,
    pub name_en: &'static str,
    pub group: MetalGroup,
    /// Gold fineness in parts per thousand (750 = 18K), when it is a karat gold.
    pub fineness: Option<u16>,
    pub mt9: Option<f64>,
    pub composition: &'static [(Element, f64)],
}

impl MetalSpec {
    /// True when the row has a Matrix 9 density.
    pub fn matrix(&self) -> bool {
        self.mt9.is_some()
    }

    /// Density from the alloy composition, when the row states one.
    pub fn real(&self) -> Option<f64> {
        (!self.composition.is_empty()).then(|| alloy_density(self.composition).ok()).flatten()
    }

    /// The density used for `set`. A row without a value in that column falls back to the other.
    pub fn density(&self, set: DensitySet) -> f64 {
        let fallback = || self.mt9.or_else(|| self.real()).unwrap_or(1.0);
        match set {
            DensitySet::Matrix9 => self.mt9.unwrap_or_else(fallback),
            DensitySet::RealAlloy => self.real().unwrap_or_else(fallback),
        }
    }

    pub fn name(&self, vi: bool) -> &'static str {
        if vi { self.name_vi } else { self.name_en }
    }
}

use Element::*;
use MetalGroup::*;

macro_rules! spec {
    ($id:literal, $mt9_name:literal, $vi:literal, $en:literal, $group:expr, $fine:expr, $mt9:expr, [$(($e:expr, $w:expr)),*]) => {
        MetalSpec { id: $id, mt9_name: $mt9_name, name_vi: $vi, name_en: $en, group: $group,
            fineness: $fine, mt9: $mt9, composition: &[$(($e, $w)),*] }
    };
}

/// The built-in rows, in panel order.
pub const METAL_TABLE: &[MetalSpec] = &[
    spec!("gold_8k_yellow", "", "Vàng vàng 8K", "8K yellow gold", Yellow, Some(333), None,
        [(Au, 33.3), (Ag, 13.0), (Cu, 49.0), (Zn, 4.7)]),
    spec!("gold_9k_yellow", "Yellow Gold:9KY", "Vàng vàng 9K", "9K yellow gold", Yellow, Some(375), Some(11.08), []),
    spec!("gold_10k_yellow", "Yellow Gold:10KY", "Vàng vàng 10K", "10K yellow gold", Yellow, Some(417), Some(11.45),
        [(Au, 41.7), (Ag, 11.7), (Cu, 42.6), (Zn, 4.0)]),
    spec!("gold_14k_yellow", "Yellow Gold:14KY", "Vàng vàng 14K", "14K yellow gold", Yellow, Some(585), Some(12.88),
        [(Au, 58.5), (Ag, 9.0), (Cu, 29.5), (Zn, 3.0)]),
    spec!("gold_18k_yellow", "Yellow Gold:18KY", "Vàng vàng 18K", "18K yellow gold", Yellow, Some(750), Some(15.41),
        [(Au, 75.0), (Ag, 12.5), (Cu, 12.5)]),
    spec!("gold_22k_yellow", "Yellow Gold:22KY", "Vàng vàng 22K", "22K yellow gold", Yellow, Some(917), Some(17.89),
        [(Au, 91.7), (Ag, 5.0), (Cu, 3.3)]),
    spec!("gold_24k", "", "Vàng 24K (999)", "24K fine gold (999)", Yellow, Some(999), None, [(Au, 100.0)]),
    spec!("gold_8k_white", "", "Vàng trắng 8K", "8K white gold", White, Some(333), None,
        [(Au, 33.3), (Cu, 38.0), (Ni, 16.0), (Zn, 12.7)]),
    spec!("gold_9k_white_pd", "White Gold:9K PdW", "Vàng trắng 9K (Pd)", "9K palladium white gold", White, Some(375), Some(12.59), []),
    spec!("gold_10k_white", "White Gold:10KW", "Vàng trắng 10K", "10K white gold", White, Some(417), Some(10.99),
        [(Au, 41.7), (Cu, 33.0), (Ni, 15.0), (Zn, 10.3)]),
    spec!("gold_10k_white_x1", "White Gold:10KX1", "Vàng trắng 10K (X1)", "10K X1 white gold", White, Some(417), Some(11.18), []),
    spec!("gold_14k_white", "White Gold:14KW", "Vàng trắng 14K", "14K white gold", White, Some(585), Some(12.59),
        [(Au, 58.5), (Cu, 23.0), (Ni, 12.0), (Zn, 6.5)]),
    spec!("gold_14k_white_x1", "White Gold:14KX1", "Vàng trắng 14K (X1)", "14K X1 white gold", White, Some(585), Some(12.61), []),
    spec!("gold_14k_white_pd", "White Gold:14K PdW", "Vàng trắng 14K (Pd)", "14K palladium white gold", White, Some(585), Some(14.37), []),
    spec!("gold_18k_white", "White Gold:18KW", "Vàng trắng 18K", "18K white gold", White, Some(750), Some(14.66),
        [(Au, 75.0), (Cu, 10.0), (Ni, 12.0), (Zn, 3.0)]),
    spec!("gold_18k_white_pd", "White Gold:18K PdW", "Vàng trắng 18K (Pd)", "18K palladium white gold", White, Some(750), Some(15.65),
        [(Au, 75.0), (Pd, 15.0), (Ag, 10.0)]),
    spec!("gold_8k_rose", "", "Vàng hồng 8K", "8K rose gold", Rose, Some(333), None, [(Au, 33.3), (Ag, 5.0), (Cu, 61.7)]),
    spec!("gold_10k_rose", "Rose Gold:10KR", "Vàng hồng 10K", "10K rose gold", Rose, Some(417), Some(11.54),
        [(Au, 41.7), (Ag, 5.0), (Cu, 53.3)]),
    spec!("gold_14k_rose", "Rose Gold:14KR", "Vàng hồng 14K", "14K rose gold", Rose, Some(585), Some(13.03),
        [(Au, 58.5), (Ag, 5.0), (Cu, 36.5)]),
    spec!("gold_18k_rose", "Rose Gold:18KR", "Vàng hồng 18K", "18K rose gold", Rose, Some(750), Some(15.41),
        [(Au, 75.0), (Ag, 4.5), (Cu, 20.5)]),
    spec!("gold_10k_green", "Green Gold:10KG", "Vàng xanh 10K", "10K green gold", Green, Some(417), Some(12.44), []),
    spec!("gold_14k_green", "Green Gold:14KG", "Vàng xanh 14K", "14K green gold", Green, Some(585), Some(14.17), []),
    spec!("gold_18k_green", "Green Gold:18KG", "Vàng xanh 18K", "18K green gold", Green, Some(750), Some(15.90), []),
    spec!("sterling_silver", "Silver:.925 Sterling", "Bạc 925", "Sterling silver .925", Silver, None, Some(10.36),
        [(Ag, 92.5), (Cu, 7.5)]),
    spec!("silver_continuum", "Silver:Continuum", "Bạc Continuum", "Continuum silver", Silver, None, Some(10.40), []),
    spec!("platinum_950", "Platinum:PLAT", "Platin (PLAT)", "Platinum (PLAT)", Platinum, None, Some(20.10), []),
    spec!("platinum_950_ru", "Platinum:PLAT RU", "Platin 950 Ru", "Platinum 950 Ru", Platinum, None, Some(20.66),
        [(Pt, 95.0), (Ru, 5.0)]),
    spec!("platinum_950_ir", "", "Platin 950 Ir", "Platinum 950 Ir", Platinum, None, None, [(Pt, 95.0), (Ir, 5.0)]),
    spec!("platinum_900_ir", "", "Platin 900 Ir", "Platinum 900 Ir", Platinum, None, None, [(Pt, 90.0), (Ir, 10.0)]),
    spec!("platinum_950_co", "", "Platin 950 Co", "Platinum 950 Co", Platinum, None, None, [(Pt, 95.0), (Co, 5.0)]),
    spec!("palladium_950", "Palladium:PALL .950", "Palladium 950", "Palladium 950", Palladium, None, Some(12.40), []),
    spec!("titanium", "Titanium", "Titan", "Titanium", Other, None, Some(4.50625), []),
    spec!("steel_stainless", "Steel stainless", "Thép không gỉ", "Stainless steel", Other, None, Some(7.70), []),
    spec!("tungsten_carbide", "Tungsten carbide", "Tungsten carbide", "Tungsten carbide", Other, None, Some(14.29), []),
    spec!("wax_casting", "", "Sáp đúc / nhựa in", "Casting wax / resin", Other, None, None, []),
];

/// Look a row up by id (case-insensitive).
pub fn spec(id: &str) -> Option<&'static MetalSpec> {
    METAL_TABLE.iter().find(|s| s.id.eq_ignore_ascii_case(id.trim()))
}

/// Rows pinned to the top of the panel by default.
pub const DEFAULT_PINNED: &[&str] = &["gold_18k_yellow", "gold_14k_yellow", "gold_18k_white", "platinum_950"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_values_are_the_20mm_cube_readings() {
        // 20 mm cube = 8 cm³; grams read from Matrix 9's METAL WEIGHTS panel.
        for (id, grams) in [("gold_18k_yellow", 123.28), ("gold_14k_yellow", 103.04), ("gold_14k_white", 100.72),
            ("gold_18k_white", 117.28), ("gold_14k_rose", 104.24), ("sterling_silver", 82.88),
            ("platinum_950_ru", 165.28), ("platinum_950", 160.80), ("palladium_950", 99.20)] {
            let density = spec(id).unwrap().mt9.unwrap();
            assert!((density * 8.0 - grams).abs() < 0.005, "{id}: {density}");
        }
    }

    #[test]
    fn inverse_rule_of_mixtures_matches_published_alloys() {
        let near = |id: &str, want: f64| {
            let got = spec(id).unwrap().real().unwrap();
            assert!((got - want).abs() < 0.02, "{id}: {got} vs {want}");
        };
        near("gold_18k_yellow", 15.46);
        near("sterling_silver", 10.36);
        near("platinum_950_ru", 20.70);
        near("platinum_950_ir", 21.50);
        near("gold_24k", 19.32);
    }

    #[test]
    fn every_row_has_a_density_and_unique_id() {
        let mut ids = std::collections::BTreeSet::new();
        for row in METAL_TABLE {
            assert!(ids.insert(row.id), "duplicate {}", row.id);
            for set in [DensitySet::Matrix9, DensitySet::RealAlloy] {
                let d = row.density(set);
                assert!(d.is_finite() && d > 0.5 && d < 25.0, "{} {d}", row.id);
            }
        }
    }

    #[test]
    fn a_bad_composition_is_refused() {
        assert!(alloy_density(&[]).is_err());
        assert!(alloy_density(&[(Au, -1.0)]).is_err());
        assert!(alloy_density(&[(Au, f64::NAN)]).is_err());
    }
}
