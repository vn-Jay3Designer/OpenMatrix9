// SPDX-License-Identifier: LGPL-2.1-or-later
//! Stones on TSClay objects.
//!
//! OM9's own Gem on Surface, Gem Splop and pavé tools place stones by the UV of an exact NURBS
//! surface or B-rep face, which a TSClay object (a T-Spline cage) does not have. The OM9 Matrix
//! add-on's versions of the same commands place stones on the cage's smooth limit surface with
//! its exact normal. So when the target of one of these commands is a TSClay object, whether
//! it was selected before the command or clicked at its surface step, the command continues
//! in the add-on with the same inputs (the stones already chosen, the size of the stone).
use super::*;
use om9_addons::settings::SettingValue;
use om9_core::identity::ObjectId;

/// The built-in command (feature or typed name) and the add-on command that takes it over on a
/// TSClay object.
pub(crate) fn addon_command_for(feature: &str) -> Option<&'static str> {
    let word = feature.split_whitespace().next().unwrap_or(feature).trim_start_matches('_');
    for code in [super::settings_commands::PRONG_ON_SURFACE, super::settings_commands::BEAD_ON_SURFACE] {
        if code.eq_ignore_ascii_case(word)
            || code.trim_start_matches("Builder").eq_ignore_ascii_case(word)
            || format!("gv{}", code.trim_start_matches("Builder")).eq_ignore_ascii_case(word)
        {
            return Some(code);
        }
    }
    let placement = super::gem_placement::command_name(feature.trim().trim_start_matches('_'))
        .or_else(|| super::gem_placement::command_name(word))
        .or_else(|| {
        [super::gem_placement::ON_SURFACE, super::gem_placement::SPLOP]
            .into_iter()
            .find(|c| c.eq_ignore_ascii_case(word))
    });
    match placement {
        Some(super::gem_placement::ON_SURFACE) => return Some("BuilderGemOnSurface"),
        Some(super::gem_placement::SPLOP) => return Some("BuilderGVDGemSplop"),
        _ => {}
    }
    use super::gem_pave::PaveTool;
    let pave = PaveTool::command_name(word).or_else(|| {
        PaveTool::ALL.iter().find(|t| t.command().eq_ignore_ascii_case(word)).map(|t| t.command())
    })?;
    [PaveTool::Auto, PaveTool::Manual, PaveTool::Springs, PaveTool::Azure, PaveTool::Prong]
        .into_iter()
        .map(|t| t.command())
        .find(|c| *c == pave)
}

/// Enter presses that bring an add-on command, started with its stones and the TSClay object
/// selected, to its next real step (Gem Splop takes the stones, then the surface).
fn enters_for(code: &str) -> usize {
    if code == "BuilderGVDGemSplop" { 2 } else { 0 }
}

/// The add-on's cut key for a stone shape (its Gem on Surface "Cut" choices).
fn cut_key(shape: om9_core::gem::GemShape) -> Option<&'static str> {
    use om9_core::gem::GemShape as S;
    Some(match shape {
        S::Round => "round",
        S::Oval => "oval",
        S::Princess | S::Square => "princess",
        S::Cushion | S::CushionSquare => "cushion",
        S::Emerald | S::EmeraldSquare | S::Octagon => "emerald",
        S::Baguette => "baguette",
        S::Marquise => "marquise",
        S::Pear => "pear",
        S::Heart => "heart",
        S::Trillion | S::TrillionStraight | S::Triangle => "trillion",
        S::Radiant | S::RadiantSquare => "radiant",
        _ => return None,
    })
}

impl Controller {
    /// Whether `id` is a TSClay object (an OM9 T-Spline cage).
    pub fn is_tsclay_object(&self, id: ObjectId) -> bool {
        self.document().entities.get(&id).is_some_and(om9_core::model::is_tspline_box_cage)
    }

    /// A solid or mesh object (not a loose surface, not a TSClay object) that Pavé Builder,
    /// Auto Pavé and Gem Springs hand to the add-on's command, which paves across its faces.
    pub fn is_pave_solid(&self, id: ObjectId) -> bool {
        self.document().entities.get(&id).is_some_and(|e| {
            !om9_core::model::is_tspline_box_cage(e)
                && om9_core::gem::gem_record(e).is_none()
                && matches!(e.geometry, Geometry::Brep(_) | Geometry::NativeBrep(_) | Geometry::Mesh(_))
        })
    }

    /// A gem command that OM9's own tool can not finish runs the add-on's command at once: any of
    /// them with a TSClay object selected, a pavé tool with a solid selected (its own tools take
    /// loose surfaces only), and Pavé Azure and Pavé Prong always, which only need the stones.
    /// Auto Pavé starts there too unless a loose surface is selected, so that its panel does not
    /// change to another one when the surface is clicked.
    /// `None` when none of this applies or no enabled add-on provides the command.
    pub(super) fn dispatch_tsclay_gem(&mut self, input: &str) -> Option<Result<()>> {
        let code = addon_command_for(input)?;
        use super::gem_pave::PaveTool;
        let pave = PaveTool::ALL.into_iter().find(|t| t.command() == code);
        let loose = |id: &ObjectId| {
            self.document().entities.get(id).is_some_and(|e| matches!(e.geometry, Geometry::Surface(_)))
        };
        let wanted = self.selection.iter().any(|id| self.is_tsclay_object(*id))
            || match pave {
                Some(PaveTool::Azure | PaveTool::Prong) => true,
                Some(PaveTool::Auto) => !self.selection.iter().any(loose),
                Some(_) => self.selection.iter().any(|id| self.is_pave_solid(*id)),
                None => false,
            };
        if !wanted {
            return None;
        }
        let code = self.addon_code(code)?;
        let select = self.selected_ordered();
        Some(self.continue_gem_in_addon(&code, &select, None))
    }

    /// Continue a gem command in the add-on on TSClay object `target`, with `stones` (already
    /// chosen in OM9's own tool) selected beside it and the stone `spec` carried over.
    pub(super) fn tsclay_gem_handoff(
        &mut self,
        builtin: &str,
        target: ObjectId,
        stones: &[ObjectId],
        spec: Option<om9_core::gem::GemSpec>,
    ) -> Result<()> {
        let code = addon_command_for(builtin)
            .and_then(|c| self.addon_code(c))
            .ok_or(Error::Unsupported(
                "stones on a TSClay object need the OM9 Matrix add-on (turn it on in Add-ons)",
            ))?;
        self.gem_placement_cancel();
        self.gem_pave_cancel();
        self.settings_pending = None;
        // Closed curves picked before the surface stay picked: they are the border of the pavé.
        let mut select: Vec<ObjectId> = self.selected_ordered();
        select.retain(|id| {
            self.document().entities.get(id).is_some_and(|e| matches!(e.geometry, Geometry::Curve(_)))
        });
        select.extend_from_slice(stones);
        select.push(target);
        self.continue_gem_in_addon(&code, &select, spec)
    }

    fn continue_gem_in_addon(
        &mut self,
        code: &str,
        select: &[ObjectId],
        spec: Option<om9_core::gem::GemSpec>,
    ) -> Result<()> {
        self.select_objects(select)?;
        self.run_addon_command(code)?;
        if let Some(spec) = spec
            && code == "BuilderGemOnSurface"
            && let Some(builder) = self.addon_builder.as_mut()
            && builder.code == code
        {
            builder.values.insert("gos_size".into(), SettingValue::Float(spec.length_mm));
            if let Some(cut) = cut_key(spec.shape) {
                builder.values.insert("gos_cut".into(), SettingValue::Str(cut.into()));
                let width = if cut == "round" { 0.0 } else { spec.width_mm };
                builder.values.insert("gos_width".into(), SettingValue::Float(width));
            }
            // Show the prompt for the carried-over stone.
            self.session_step(om9_addon_abi::session::Input::Start)?;
        }
        for _ in 0..enters_for(code) {
            self.session_step(om9_addon_abi::session::Input::Enter)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gem_commands_map_to_their_addon_commands() {
        assert_eq!(addon_command_for("BuilderGemOnSurface"), Some("BuilderGemOnSurface"));
        assert_eq!(addon_command_for("gvGemOnSurface"), Some("BuilderGemOnSurface"));
        assert_eq!(addon_command_for("Gem on Surface"), Some("BuilderGemOnSurface"));
        assert_eq!(addon_command_for("gvGemSplop"), Some("BuilderGVDGemSplop"));
        assert_eq!(addon_command_for("BuilderPaveBuilder"), Some("BuilderPaveBuilder"));
        assert_eq!(addon_command_for("BuilderPaveDialog"), Some("BuilderPaveDialog"));
        assert_eq!(addon_command_for("BuilderGemSprings"), Some("BuilderGemSprings"));
        assert_eq!(addon_command_for("BuilderProngOnSurface"), Some("BuilderProngOnSurface"));
        assert_eq!(addon_command_for("gvBeadOnSurface"), Some("BuilderBeadOnSurface"));
        assert_eq!(addon_command_for("BuilderGemOnCrv"), None);
        assert_eq!(addon_command_for("BuilderPaveAzureBuilder"), Some("BuilderPaveAzureBuilder"));
    }
}
