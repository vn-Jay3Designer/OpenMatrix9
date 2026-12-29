// SPDX-License-Identifier: LGPL-2.1-or-later
//! Channel, Micro Prong and Bright Cut builders (`OM9-L2-04-17`).
//!
//! Four commands share one staged session: `BuilderChannelBuilder` sweeps a trench through a row
//! of stones, `BuilderMicroProngCutter` sinks one scallop per gap, `BuilderBrightCutChannel` lays
//! bright facets along the row and `BuilderBrightCutter` rings one stone with bright facets. The
//! Interactive Boolean cuts every selected metal body in the same transaction, and the committed
//! cutters carry `om9.cutter` with the row provenance (`row`: the stone labels in row order).
//!
//! The preview owns nothing: Enter commits one transaction, Cancel and Esc drop it.

use om9_core::{
    Error, Result,
    cutters::{
        boolean::{BooleanMode, CutterCut, CutterKeep, apply as apply_boolean},
        brightcut::{
            BrightMode, BrightParams, build_channel as build_bright_channel, build_single as build_bright_single,
        },
        channel::{ChannelEnd, ChannelExtType, ChannelParams, build_row as build_channel},
        microprong::{MicroProngMode, MicroProngParams, build_row as build_microprong},
    },
    gem::gem_record_in,
    geometry::{Geometry, Mesh, Transform},
    mesh_csg::CsgOptions,
    model::Entity,
    transaction::Mutation,
};

use super::measure::{MeasureUnit, Measurement};
use super::*;

use crate::session::gem_cutters::{CUTTER_CUT_SLOT, CUTTER_PAYLOAD_VERSION, CutterStone};

/// `BuilderChannelBuilder`: the channel cutter through a row of stones.
pub const CHANNEL_BUILDER: &str = "BuilderChannelBuilder";
/// `BuilderMicroProngCutter`: the scallop row a channel leaves between its stones.
pub const MICRO_PRONG: &str = "BuilderMicroProngCutter";
/// `BuilderBrightCutChannel`: bright facets along a stone row.
pub const BRIGHT_CUT_CHANNEL: &str = "BuilderBrightCutChannel";
/// `BuilderBrightCutter`: bright facets around one stone.
pub const BRIGHT_CUTTER: &str = "BuilderBrightCutter";

/// The four row cutter builders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum RowTool {
    ChannelBuilder,
    MicroProng,
    BrightCutChannel,
    BrightCutter,
}

impl RowTool {
    fn bright_mode(self) -> BrightMode {
        if self == Self::BrightCutter { BrightMode::Single } else { BrightMode::Channel }
    }

    pub const ALL: [Self; 4] = [
        Self::ChannelBuilder,
        Self::MicroProng,
        Self::BrightCutChannel,
        Self::BrightCutter,
    ];

    pub fn feature(self) -> &'static str {
        match self {
            Self::ChannelBuilder => CHANNEL_BUILDER,
            Self::MicroProng => MICRO_PRONG,
            Self::BrightCutChannel => BRIGHT_CUT_CHANNEL,
            Self::BrightCutter => BRIGHT_CUTTER,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ChannelBuilder => "Channel Builder",
            Self::MicroProng => "Micro Prong Cutter",
            Self::BrightCutChannel => "Bright Cut Channel",
            Self::BrightCutter => "Bright Cutter",
        }
    }

    pub fn transaction_label(self) -> &'static str {
        match self {
            Self::ChannelBuilder => "ChannelBuilder",
            Self::MicroProng => "MicroProngCutter",
            Self::BrightCutChannel => "BrightCutChannel",
            Self::BrightCutter => "BrightCutter",
        }
    }

    /// The `kind` of the `om9.cutter` record.
    pub fn kind(self) -> &'static str {
        match self {
            Self::ChannelBuilder => "channel_cutter",
            Self::MicroProng => "micro_prong_cutter",
            Self::BrightCutChannel => "bright_cut_channel",
            Self::BrightCutter => "bright_cutter",
        }
    }

    pub fn from_feature(feature: &str) -> Option<Self> {
        match feature {
            CHANNEL_BUILDER | "OM9-CUTTER-003" => Some(Self::ChannelBuilder),
            MICRO_PRONG | "OM9-CUTTER-004" => Some(Self::MicroProng),
            BRIGHT_CUT_CHANNEL | "OM9-CUTTER-005" => Some(Self::BrightCutChannel),
            BRIGHT_CUTTER | "OM9-CUTTER-006" => Some(Self::BrightCutter),
            _ => None,
        }
    }

    /// The typed command names that reach the same handler.
    pub fn command_name(text: &str) -> Option<&'static str> {
        match text
            .trim()
            .trim_start_matches('_')
            .to_ascii_lowercase()
            .replace([' ', '-', '_'], "")
            .as_str()
        {
            "builderchannelbuilder" | "channelbuilder" | "gvchannelbuilder" | "channelcutter"
            | "gvchannel" | "om9cutter003" => Some(CHANNEL_BUILDER),
            "buildermicroprongcutter" | "microprongcutter" | "gvmicroprongcutter" | "microprong"
            | "microp" | "om9cutter004" => Some(MICRO_PRONG),
            "builderbrightcutchannel" | "brightcutchannel" | "gvbrightcutchannel"
            | "brightchannel" | "om9cutter005" => Some(BRIGHT_CUT_CHANNEL),
            "builderbrightcutter" | "brightcutter" | "gvbrightcutter" | "bright"
            | "om9cutter006" => Some(BRIGHT_CUTTER),
            _ => None,
        }
    }

    pub fn handles(feature: &str) -> bool {
        Self::from_feature(feature).is_some()
    }
}

/// The staged row cutter builder.
#[derive(Debug, Clone)]
pub struct RowCutterSession {
    pub tool: RowTool,
    pub stones: Vec<CutterStone>,
    pub channel: ChannelParams,
    pub microprong: MicroProngParams,
    pub bright: BrightParams,
    pub boolean: BooleanMode,
    pub keep: CutterKeep,
    /// Every selected metal body the Interactive Boolean cuts, in selection order (`(id, mesh, placement)`).
    /// An exact solid has no mesh here: the kernel cuts it, exactly, when the command is accepted.
    pub targets: Vec<(om9_core::identity::ObjectId, Option<Mesh>, Transform)>,
    /// The cutter bodies in world space, in commit order.
    pub cutters: Vec<Mesh>,
    /// The cut preview of each target, when the Boolean is on.
    pub cuts: Vec<CutterCut>,
    pub pick_gems: bool,
    pub pick_surface: bool,
    pub message: String,
}

impl RowCutterSession {
    /// Open one builder for the current selection.
    pub fn open(controller: &Controller, tool: RowTool) -> Result<Self> {
        let selection = controller.selected_ordered();
        let mut stones = Vec::new();
        let mut targets = Vec::new();
        for id in &selection {
            let entity = controller
                .document()
                .entities
                .get(id)
                .ok_or(Error::Stale("cutter selection"))?;
            if let Some(record) = gem_record_in(controller.document(), *id) {
                stones.push(CutterStone {
                    id: *id,
                    // The document label is the row provenance a rebuilder reads; the gem asset
                    // stays in its own record and is not the user's row order.
                    label: entity.label.clone(),
                    spec: record.spec.clone(),
                    placement: entity.placement,
                });
                continue;
            }
            if let Some((mesh, _)) = super::gem_cutters::cut_target(&entity.geometry)
                && entity.extension(om9_core::model::CUTTER_EXTENSION_SLOT).is_none() {
                targets.push((*id, mesh, entity.placement));
            }
        }
        if stones.is_empty() && !selection.is_empty() {
            return Err(Error::Missing("cutter gems"));
        }
        let pick_gems = stones.is_empty();
        let (channel, microprong, bright) = if !pick_gems {
            let specs = stones
                .iter()
                .map(|stone| stone.spec.clone())
                .collect::<Vec<_>>();
            (
                ChannelParams::for_row(&specs)?,
                MicroProngParams::for_row(&specs)?,
                BrightParams::for_gem(&stones[0].spec, tool.bright_mode())?,
            )
        } else {
            (
                ChannelParams::default(),
                MicroProngParams::default(),
                BrightParams::default(),
            )
        };
        let mut session = Self {
            tool,
            stones,
            channel,
            microprong,
            bright,
            boolean: BooleanMode::Off,
            keep: CutterKeep::Preserve,
            targets,
            cutters: Vec::new(),
            cuts: Vec::new(),
            pick_gems,
            pick_surface: false,
            message: String::new(),
        };
        if !pick_gems {
            session.recompute()?;
        } else {
            session.message = format!("{}: select stone(s) in the viewport", tool.label());
        }
        Ok(session)
    }

    /// Rebuild the cutters and, when the Boolean is on, the cut preview of every target.
    pub fn recompute(&mut self) -> Result<()> {
        self.cutters.clear();
        self.cuts.clear();
        if self.stones.is_empty() {
            self.message = format!("{}: select stone(s) in the viewport", self.tool.label());
            return Ok(());
        }
        let stones = self
            .stones
            .iter()
            .map(|stone| {
                (
                    format!("{}:{}", stone.label, stone.id),
                    stone.spec.clone(),
                    stone.placement,
                )
            })
            .collect::<Vec<_>>();
        match self.tool {
            RowTool::ChannelBuilder => {
                self.cutters
                    .push(build_channel(&stones, &self.channel)?.mesh);
            }
            RowTool::MicroProng => {
                let built = build_microprong(&stones, &self.microprong)?;
                self.cutters.extend(built.cutters);
            }
            RowTool::BrightCutChannel => {
                let built = build_bright_channel(&stones, &self.bright)?;
                self.cutters.extend(built.bodies);
            }
            RowTool::BrightCutter => {
                for (label, spec, placement) in &stones {
                    let built = build_bright_single(spec, placement, label, &self.bright)?;
                    self.cutters.extend(built.bodies);
                }
            }
        }
        if self.boolean.cuts() {
            if self.targets.is_empty() {
                return Err(Error::Missing("cutter boolean surface"));
            }
            for (_, mesh, placement) in &self.targets {
                let Some(mesh) = mesh else { continue };
                let inv = om9_core::cutters::invert_transform(placement)?;
                let local_cutters: Vec<Mesh> = self
                    .cutters
                    .iter()
                    .map(|c| om9_core::cutters::place(c, &inv))
                    .collect::<Result<Vec<_>>>()?;
                let mut cut = apply_boolean(
                    mesh,
                    &local_cutters,
                    self.boolean,
                    self.keep,
                    CsgOptions::default(),
                )?;
                cut.result = om9_core::cutters::place(&cut.result, placement)?;
                self.cuts.push(cut);
            }
        }
        self.message = self.summary();
        Ok(())
    }

    pub fn total_volume_mm3(&self) -> f64 {
        self.cutters
            .iter()
            .map(|mesh| om9_core::cutters::volume_mm3(mesh).unwrap_or(0.0))
            .sum()
    }

    pub fn removed_mm3(&self) -> Option<f64> {
        if self.cuts.is_empty() {
            None
        } else {
            Some(self.cuts.iter().map(|cut| cut.removed_mm3).sum())
        }
    }

    /// The stone labels in row order: the provenance the committed payload carries.
    pub fn row(&self) -> Vec<String> {
        self.stones.iter().map(|stone| stone.label.clone()).collect()
    }

    pub fn summary(&self) -> String {
        if self.pick_surface {
            return format!("{}: select the metal to cut", self.tool.label());
        }
        let count = self.cutters.len();
        let mut text = format!(
            "{} on {} stone{} · {count} cutter{} · {:.3} mm³",
            self.tool.label(),
            self.stones.len(),
            if self.stones.len() == 1 { "" } else { "s" },
            if count == 1 { "" } else { "s" },
            self.total_volume_mm3()
        );
        if let Some(removed) = self.removed_mm3() {
            text.push_str(&format!(
                " · cut {removed:.3} mm³ on {} body{}",
                self.targets.len(),
                if self.targets.len() == 1 { "" } else { "ies" }
            ));
        } else if self.boolean.cuts() {
            text.push_str(" · no cut preview");
        }
        text
    }

    pub fn prompt(&self) -> &'static str {
        match self.tool {
            RowTool::ChannelBuilder => {
                "Width=, Height=, ZOffset=, Extension=, CapLength=, CapScale=, CapA=, ExtTypeA=, Mirror=, CornerAngle=, Closed=, Boolean=, Preserve=, or Enter"
            }
            RowTool::MicroProng => {
                "Mode=, Drop=, MiddleWidth=, WidthAdjustment=, Height=, Bend=, Length=, Start=, End=, Mirror=, Boolean=, Preserve=, or Enter"
            }
            RowTool::BrightCutChannel => {
                "Height=, Spacing=, Taper=, Depth=, Outside=, Start=, End=, Mirror=, Boolean=, Preserve=, or Enter"
            }
            RowTool::BrightCutter => {
                "Angle=, CutAngle=, Depth=, Height=, Length=, 2DScale=, Boolean=, Preserve=, or Enter"
            }
        }
    }

    pub fn options(&self) -> Vec<(&'static str, &'static str)> {
        let names: &[&'static str] = match self.tool {
            RowTool::ChannelBuilder => &[
                "Width=", "Height=", "ZOffset=", "Extension=", "CapLength=", "CapScale=", "CapA=",
                "CapB=", "ExtTypeA=", "ExtTypeB=", "Mirror=", "FlipAB=", "CornerAngle=",
                "TweakCorners=", "MiddleProfile=", "Closed=",
            ],
            RowTool::MicroProng => &[
                "Mode=", "Drop=", "MiddleWidth=", "WidthAdjustment=", "Height=", "Bend=", "Length=",
                "Start=", "End=", "Mirror=", "FlipAB=",
            ],
            RowTool::BrightCutChannel => &[
                "Height=", "Spacing=", "Taper=", "Depth=", "Outside=", "Start=", "End=", "Mirror=",
                "FlipAB=",
            ],
            RowTool::BrightCutter => &["Angle=", "CutAngle=", "Depth=", "Height=", "Length=", "2DScale="],
        };
        let mut options: Vec<_> = names.iter().map(|name| (*name, *name)).collect();
        options.extend([
            ("Boolean=", "Boolean="),
            ("Preserve=", "Preserve="),
            ("Surface", "Surface"),
            ("Reset", ""),
            ("Enter", ""),
            ("Cancel", ""),
        ]);
        options
    }

    /// Apply one typed option; a refused value keeps the previous preview alive.
    pub fn set_option(&mut self, text: &str) -> Result<()> {
        let original = self.clone();
        if let Err(error) = self.apply_option(text) {
            *self = original;
            return Err(error);
        }
        self.recompute().map_err(|error| {
            *self = original;
            error
        })
    }

    fn apply_option(&mut self, text: &str) -> Result<()> {
        let trimmed = text.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower == "reset" {
            self.reset()?;
            return Ok(());
        }
        if lower == "surface" {
            self.pick_surface = true;
            return Ok(());
        }
        let Some((name, value)) = trimmed.split_once('=') else {
            return Err(Error::Invalid("cutter option"));
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        let number = |what: &'static str| -> Result<f64> {
            value
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or(Error::Invalid(what))
        };
        let toggle = |what: &'static str| -> Result<bool> {
            match value.to_ascii_lowercase().as_str() {
                "on" | "yes" | "true" | "1" => Ok(true),
                "off" | "no" | "false" | "0" => Ok(false),
                _ => Err(Error::Invalid(what)),
            }
        };
        match name.as_str() {
            "boolean" => {
                let boolean = BooleanMode::from_tag(value)?;
                if boolean.cuts() && self.targets.is_empty() {
                    // The builder now asks for the surface; picking it turns the Boolean on.
                    self.pick_surface = true;
                } else {
                    self.boolean = boolean;
                }
            }
            "preserve" => {
                self.keep = CutterKeep::from_tag(value)?;
                if !self.keep.keeps() && !self.boolean.cuts() {
                    return Err(Error::Invalid("cutter preserve needs a boolean"));
                }
            }
            _ => {
                let known = match self.tool {
                    RowTool::ChannelBuilder => {
                        let c = &mut self.channel;
                        match name.as_str() {
                            "width" => c.width_percent = number("channel width")?,
                            "height" => c.height_percent = number("channel height")?,
                            "zoffset" => c.z_offset_mm = number("channel z offset")?,
                            "extension" => {
                                c.extension_a_mm = number("channel extension")?;
                                c.extension_b_mm = c.extension_a_mm;
                            }
                            "extensiona" => c.extension_a_mm = number("channel extension")?,
                            "extensionb" => c.extension_b_mm = number("channel extension")?,
                            "caplength" => {
                                c.cap_length_a_mm = number("channel cap length")?;
                                c.cap_length_b_mm = c.cap_length_a_mm;
                            }
                            "caplengtha" => c.cap_length_a_mm = number("channel cap length")?,
                            "caplengthb" => c.cap_length_b_mm = number("channel cap length")?,
                            "capscale" => {
                                c.cap_scale_a_percent = number("channel cap scale")?;
                                c.cap_scale_b_percent = c.cap_scale_a_percent;
                            }
                            "capscalea" => c.cap_scale_a_percent = number("channel cap scale")?,
                            "capscaleb" => c.cap_scale_b_percent = number("channel cap scale")?,
                            "cap" => {
                                c.cap_a = ChannelEnd::from_tag(value)?;
                                c.cap_b = c.cap_a;
                            }
                            "capa" => c.cap_a = ChannelEnd::from_tag(value)?,
                            "capb" => c.cap_b = ChannelEnd::from_tag(value)?,
                            "exttype" => {
                                c.ext_type_a = ChannelExtType::from_tag(value)?;
                                c.ext_type_b = c.ext_type_a;
                            }
                            "exttypea" => c.ext_type_a = ChannelExtType::from_tag(value)?,
                            "exttypeb" => c.ext_type_b = ChannelExtType::from_tag(value)?,
                            "mirror" => c.mirror = toggle("cutter mirror")?,
                            "flip" | "flipab" => c.flip = toggle("cutter flip")?,
                            "cornerangle" => c.corner_angle = number("channel corner angle")?,
                            "tweakcorners" => c.tweak_corners = toggle("channel tweak corners")?,
                            "middleprofile" => c.middle_profile = toggle("channel middle profile")?,
                            "closed" => c.closed = toggle("channel closed")?,
                            _ => return Err(Error::Invalid("channel option")),
                        }
                        // An answer for end B is only seen with the two ends apart.
                        if name.len() > 4 && name.ends_with('b') && name != "flipab" || name == "capb" {
                            c.mirror = false;
                        }
                        c.validate()
                    }
                    RowTool::MicroProng => {
                        let m = &mut self.microprong;
                        match name.as_str() {
                            "mode" => m.mode = MicroProngMode::from_tag(value)?,
                            "drop" => m.drop_mm = number("microprong drop")?,
                            "middlewidth" => m.middle_width_mm = number("microprong middle width")?,
                            "widthadjustment" | "widthadj" => {
                                m.width_adjustment_mm = number("microprong width adjustment")?
                            }
                            "height" => m.height_mm = number("microprong height")?,
                            "bend" => m.bend_mm = number("microprong bend")?,
                            "length" => m.length_mm = number("microprong length")?,
                            "start" => m.start_mm = number("microprong start width")?,
                            "end" => {
                                m.end_mm = number("microprong end width")?;
                                m.mirror = false;
                            }
                            "mirror" => m.mirror = toggle("cutter mirror")?,
                            "flip" | "flipab" => m.flip = toggle("cutter flip")?,
                            _ => return Err(Error::Invalid("microprong option")),
                        }
                        m.validate()
                    }
                    RowTool::BrightCutChannel => {
                        let b = &mut self.bright;
                        match name.as_str() {
                            "height" | "cutheight" => b.height_mm = number("bright cutter height")?,
                            "spacing" => b.spacing_mm = number("bright cutter spacing")?,
                            "taper" => b.taper_mm = number("bright cutter taper")?,
                            "depth" => b.depth_mm = number("bright cutter depth")?,
                            "outside" => b.outside_mm = number("bright cutter outside")?,
                            "start" => b.start_mm = number("bright cutter start")?,
                            "end" => {
                                b.end_mm = number("bright cutter end")?;
                                b.mirror = false;
                            }
                            "mirror" => b.mirror = toggle("cutter mirror")?,
                            "flip" | "flipab" => b.flip = toggle("cutter flip")?,
                            _ => return Err(Error::Invalid("bright cutter option")),
                        }
                        b.validate()
                    }
                    RowTool::BrightCutter => {
                        let b = &mut self.bright;
                        match name.as_str() {
                            "angle" | "rotation" => b.rotation_deg = number("bright cutter angle")?,
                            "cutangle" => b.cut_angle_deg = number("bright cutter cut angle")?,
                            "depth" => b.depth_mm = number("bright cutter depth")?,
                            "height" | "cutheight" => b.height_mm = number("bright cutter height")?,
                            "length" => b.length_mm = number("bright cutter length")?,
                            "2dscale" | "scale2d" => b.scale_2d_percent = number("cutter 2D scale")?,
                            _ => return Err(Error::Invalid("bright cutter option")),
                        }
                        b.validate()
                    }
                };
                known?;
            }
        }
        Ok(())
    }

    pub fn reset(&mut self) -> Result<()> {
        if self.stones.is_empty() {
            self.channel = ChannelParams::default();
            self.microprong = MicroProngParams::default();
            self.bright = BrightParams::default();
        } else {
            let specs = self
                .stones
                .iter()
                .map(|stone| stone.spec.clone())
                .collect::<Vec<_>>();
            self.channel = ChannelParams::for_row(&specs)?;
            self.microprong = MicroProngParams::for_row(&specs)?;
            self.bright = BrightParams::for_gem(&self.stones[0].spec, self.tool.bright_mode())?;
        }
        self.boolean = BooleanMode::Off;
        self.keep = CutterKeep::Preserve;
        Ok(())
    }
}

/// The typed payload every committed row cutter carries in `om9.cutter`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RowCutterPayload {
    pub version: u32,
    pub kind: String,
    pub seat: String,
    pub gem_id: String,
    pub stones: usize,
    /// The stone labels in row order: stable provenance for a later rebuild.
    pub row: Vec<String>,
    pub volume_mm3: f64,
    pub boolean: String,
    pub preserve: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_mm3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
}

impl RowCutterPayload {
    pub fn to_extension(&self) -> Result<om9_core::model::Extension> {
        let payload = serde_json::to_string(self).map_err(|_| Error::Invalid("cutter payload"))?;
        om9_core::model::Extension::new(CUTTER_PAYLOAD_VERSION, payload)
    }
}

impl Controller {
    /// Dispatch the four row cutter builders.
    pub fn dispatch_row_cutter(&mut self, feature: &str) -> Result<()> {
        let tool = RowTool::from_feature(feature).ok_or(Error::Unsupported("cutter command"))?;
        if self.is_running() {
            return Err(Error::Busy);
        }
        let session = RowCutterSession::open(self, tool)?;
        let message = session.message.clone();
        self.row_cutters = Some(session);
        self.report_measurement(Measurement::with_text(
            tool.feature(),
            0.0,
            MeasureUnit::Count,
            message,
        ));
        Ok(())
    }

    pub fn row_cutter_session(&self) -> Option<&RowCutterSession> {
        self.row_cutters.as_ref()
    }

    pub fn row_cutter_session_mut(&mut self) -> Option<&mut RowCutterSession> {
        self.row_cutters.as_mut()
    }

    pub fn row_cutter_prompt(&self) -> Option<String> {
        self.row_cutters
            .as_ref()
            .map(|session| session.prompt().to_owned())
    }

    pub fn row_cutter_cancel(&mut self) -> bool {
        self.row_cutters.take().is_some()
    }

    pub fn row_cutter_needs_pick(&self) -> bool {
        self.row_cutters
            .as_ref()
            .is_some_and(|s| s.pick_gems || s.pick_surface)
    }

    pub fn row_cutter_pick_object(&mut self, id: om9_core::identity::ObjectId) -> Result<()> {
        let Some(mut session) = self.row_cutters.clone() else {
            return Err(Error::Missing("cutter session"));
        };
        let entity = self
            .document()
            .entities
            .get(&id)
            .ok_or(Error::Stale("cutter pick"))?;
        if session.pick_gems {
            let record = gem_record_in(self.document(), id)
                .ok_or(Error::Invalid("select a gem object"))?;
            if !session.stones.iter().any(|s| s.id == id) {
                session.stones.push(CutterStone {
                    id,
                    label: entity.label.clone(),
                    spec: record.spec.clone(),
                    placement: entity.placement,
                });
                if session.stones.len() == 1 {
                    let specs = vec![record.spec.clone()];
                    session.channel = ChannelParams::for_row(&specs)?;
                    session.microprong = MicroProngParams::for_row(&specs)?;
                    session.bright = BrightParams::for_gem(&record.spec, session.tool.bright_mode())?;
                }
            }
            if session.stones.len() >= 2 || session.tool == RowTool::BrightCutter {
                session.pick_gems = false;
            }
        } else if session.pick_surface {
            let (mesh, _) = super::gem_cutters::cut_target(&entity.geometry)
                .ok_or(Error::Invalid("select a closed metal body to cut"))?;
            if entity.extension(om9_core::model::CUTTER_EXTENSION_SLOT).is_some() {
                return Err(Error::Invalid("cannot cut a cutter body"));
            }
            if !session.targets.iter().any(|(tid, _, _)| *tid == id) {
                session.targets.push((id, mesh, entity.placement));
            }
            session.pick_surface = false;
            if !session.boolean.cuts() {
                session.boolean = BooleanMode::On;
            }
        } else {
            return Err(Error::Invalid("cutter picker inactive"));
        }
        session.recompute()?;
        self.row_cutters = Some(session);
        Ok(())
    }

    pub fn row_cutter_load_selected_targets(&mut self) -> Result<()> {
        let mut targets = Vec::new();
        for id in self.selected_ordered() {
            let Some(entity) = self.document().entities.get(&id) else {
                continue;
            };
            if gem_record_in(self.document(), id).is_some()
                || entity.extension(om9_core::model::CUTTER_EXTENSION_SLOT).is_some()
            {
                continue;
            }
            if let Some((mesh, _)) = super::gem_cutters::cut_target(&entity.geometry) {
                targets.push((id, mesh, entity.placement));
            }
        }
        if targets.is_empty() {
            return Err(Error::Missing("select metal body(ies)"));
        }
        let Some(mut session) = self.row_cutters.clone() else {
            return Err(Error::Missing("cutter session"));
        };
        session.targets = targets;
        session.pick_surface = false;
        if !session.boolean.cuts() {
            session.boolean = BooleanMode::On;
        }
        session.recompute()?;
        self.row_cutters = Some(session);
        Ok(())
    }

    pub fn row_cutter_load_selected_gems(&mut self) -> Result<()> {
        let mut stones = Vec::new();
        for id in self.selected_ordered() {
            let Some(entity) = self.document().entities.get(&id) else {
                continue;
            };
            if let Some(record) = gem_record_in(self.document(), id) {
                stones.push(CutterStone {
                    id,
                    label: entity.label.clone(),
                    spec: record.spec.clone(),
                    placement: entity.placement,
                });
            }
        }
        if stones.is_empty() {
            return Err(Error::Missing("select stone(s)"));
        }
        let Some(mut session) = self.row_cutters.clone() else {
            return Err(Error::Missing("cutter session"));
        };
        session.stones = stones;
        session.pick_gems = false;
        let specs: Vec<_> = session.stones.iter().map(|s| s.spec.clone()).collect();
        session.channel = ChannelParams::for_row(&specs)?;
        session.microprong = MicroProngParams::for_row(&specs)?;
        session.bright = BrightParams::for_gem(&session.stones[0].spec, session.tool.bright_mode())?;
        session.recompute()?;
        self.row_cutters = Some(session);
        Ok(())
    }

    /// A typed option, Enter or Cancel. `None` when no row builder is open.
    pub fn row_cutter_text(&mut self, text: &str) -> Option<Result<()>> {
        let feature = self
            .row_cutters
            .as_ref()
            .map(|session| session.tool.feature())?;
        let trimmed = text.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower == "cancel" || lower == "esc" {
            self.row_cutters = None;
            self.events.emit(
                crate::command_events::EventKind::Finished,
                feature,
                "cancelled",
                Some(crate::command_events::EventOutcome::Cancelled),
            );
            return Some(Ok(()));
        }
        if lower == "enter" || trimmed.is_empty() {
            return Some(self.row_cutter_commit());
        }
        let result = self
            .row_cutters
            .as_mut()
            .ok_or(Error::Missing("cutter session"))
            .and_then(|session| session.set_option(trimmed));
        if result.is_ok() {
            let message = self
                .row_cutters
                .as_ref()
                .map(|session| session.message.clone())
                .unwrap_or_default();
            self.report_measurement(Measurement::with_text(
                feature,
                0.0,
                MeasureUnit::Count,
                message,
            ));
        }
        Some(result)
    }

    /// Commit the open builder through one host transaction: the Boolean cuts of every target,
    /// then the cutter bodies (kept, or removed when the Preserve answer says so).
    pub fn row_cutter_commit(&mut self) -> Result<()> {
        let session = self
            .row_cutters
            .take()
            .ok_or(Error::Missing("cutter session"))?;
        if session.stones.is_empty() || session.cutters.is_empty() {
            self.row_cutters = Some(session);
            return Err(Error::Invalid("cutter bodies"));
        }
        let layer = self.document().current_layer;
        let removed = session.removed_mm3();
        let mut mutations = Vec::new();
        #[cfg(feature = "occt-brep")]
        let mut brep_guards = Vec::new();
        #[cfg(feature = "occt-brep")]
        if session.boolean.cuts() {
            let limit = session.boolean.cutter_limit().unwrap_or(session.cutters.len()).min(session.cutters.len());
            for (target, _, _) in session.targets.iter().filter(|(_, mesh, _)| mesh.is_none()) {
                let source = self.document().stamp(*target)?;
                let mut extensions = self.document().entities.get(target).ok_or(Error::Stale("cutter boolean surface"))?.extensions.clone();
                let record = serde_json::json!({
                    "version": CUTTER_PAYLOAD_VERSION, "kind": session.tool.kind(), "seat": session.tool.label(),
                    "row": session.row(), "applied": limit, "preserve": session.keep.label(),
                }).to_string();
                extensions.insert(CUTTER_CUT_SLOT.to_owned(), om9_core::model::Extension::new(CUTTER_PAYLOAD_VERSION, record)?);
                let (body, guard) = match self.gem_cutter_brep_cut(*target, &session.cutters[..limit]) {
                    Ok(cut) => cut,
                    // The builder stays open: the cutter can be changed and tried again.
                    Err(error) => { self.row_cutters = Some(session); return Err(error); }
                };
                brep_guards.push(guard);
                mutations.push(Mutation::Geometry { source, geometry: Geometry::Brep(body) });
                mutations.push(Mutation::Extensions { source, extensions });
            }
        }
        for ((target, _, _), cut) in session.targets.iter().filter(|(_, mesh, _)| mesh.is_some()).zip(session.cuts.iter()) {
            let entity = self
                .document()
                .entities
                .get(target)
                .ok_or(Error::Stale("cutter boolean surface"))?;
            let Geometry::Mesh(_) = entity.geometry else {
                return Err(Error::Invalid("cutter boolean surface"));
            };
            let source = self.document().stamp(*target)?;
            let inv = om9_core::cutters::invert_transform(&entity.placement)?;
            let local_result = om9_core::cutters::place(&cut.result, &inv)?;
            let mut extensions = entity.extensions.clone();
            let record = serde_json::json!({
                "version": CUTTER_PAYLOAD_VERSION,
                "kind": session.tool.kind(),
                "seat": session.tool.label(),
                "row": session.row(),
                "removed_mm3": cut.removed_mm3,
                "applied": cut.applied,
                "preserve": session.keep.label(),
            })
            .to_string();
            extensions.insert(
                CUTTER_CUT_SLOT.to_owned(),
                om9_core::model::Extension::new(CUTTER_PAYLOAD_VERSION, record)?,
            );
            mutations.push(Mutation::Geometry {
                source,
                geometry: Geometry::Mesh(local_result),
            });
            mutations.push(Mutation::Extensions { source, extensions });
        }
        if session.keep.keeps() || !session.boolean.cuts() {
            let row = session.row();
            for mesh in &session.cutters {
                let mut entity =
                    Entity::new(session.tool.label(), Geometry::Mesh(mesh.clone()), layer);
                let payload = RowCutterPayload {
                    version: CUTTER_PAYLOAD_VERSION,
                    kind: session.tool.kind().to_owned(),
                    seat: session.tool.label().to_owned(),
                    gem_id: row.first().cloned().unwrap_or_default(),
                    stones: session.stones.len(),
                    row: row.clone(),
                    volume_mm3: om9_core::cutters::volume_mm3(mesh)?,
                    boolean: session.boolean.label().to_owned(),
                    preserve: session.keep.label().to_owned(),
                    removed_mm3: removed,
                    params: serde_json::to_value(&(
                        session.channel,
                        session.microprong,
                        session.bright,
                    ))
                    .ok(),
                };
                entity.extensions.insert(
                    om9_core::model::CUTTER_EXTENSION_SLOT.to_owned(),
                    payload.to_extension()?,
                );
                mutations.push(Mutation::Insert {
                    document: self.document,
                    entity,
                });
            }
        }
        if mutations.is_empty() {
            return Err(Error::Invalid("cutter commit is empty"));
        }
        #[cfg(feature = "occt-brep")]
        if brep_guards.is_empty() {
            self.commit_utility_mutations(session.tool.transaction_label(), mutations)?;
        } else {
            let selected = self.selected_ordered();
            let result = self.commit_solid_result_with_reserved_sources(session.tool.feature(),
                session.tool.transaction_label(), mutations, Some(selected), &mut brep_guards);
            if result.is_err() { self.coordinator.prune_orphaned_brep_representations(); }
            result?;
        }
        #[cfg(not(feature = "occt-brep"))]
        self.commit_utility_mutations(session.tool.transaction_label(), mutations)?;
        self.report_measurement(Measurement::with_text(
            session.tool.feature(),
            session.total_volume_mm3(),
            MeasureUnit::CubicMillimetre,
            session.message.clone(),
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_row_commands_resolve_and_keep_their_kinds() {
        for tool in RowTool::ALL {
            assert_eq!(RowTool::from_feature(tool.feature()), Some(tool));
            assert!(RowTool::handles(tool.feature()));
            assert!(tool.kind().contains("cut"));
        }
        assert_eq!(
            RowTool::command_name("gvChannelBuilder"),
            Some(CHANNEL_BUILDER)
        );
        assert_eq!(
            RowTool::command_name("micro prong cutter"),
            Some(MICRO_PRONG)
        );
        assert_eq!(
            RowTool::command_name("BrightCutChannel"),
            Some(BRIGHT_CUT_CHANNEL)
        );
        assert_eq!(RowTool::command_name("gvBrightCutter"), Some(BRIGHT_CUTTER));
        assert_eq!(RowTool::command_name("not a command"), None);
    }
}
