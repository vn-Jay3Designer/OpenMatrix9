// SPDX-License-Identifier: LGPL-2.1-or-later
//! The options of the running built-in builder with their values and what they accept, for a
//! client that has no builder panel in front of it (the MCP server).
use super::Controller;
use super::gem_cluster::{ClusterTool, LayoutKind};
use super::gem_pave::PaveKind;
use super::gem_placement::GemPlacementTool;
use super::head_commands::HeadDraft;
use super::settings_commands::{BeadModel, SettingsDraft};
use om9_core::gem_cluster::ClusterStart;
use om9_core::gem_pave::{PaveStart, RemovalPattern};
use om9_core::gem_placement::RowFit;
use om9_core::settings::bead::BeadDirection;
use om9_core::settings::channel_border::ChannelExtension;
use om9_core::settings::head::{HeadMode, ProfileKind, ProfileLibrary};
use om9_core::settings::rail::RailPullMode;
use om9_core::settings::metal_piece::{MetalCap, MetalPieceMode};
use om9_core::settings::prong::{EndMode, ProngMode};
use om9_core::settings::bezel::BezelMode;

#[derive(Debug, Clone, PartialEq)]
pub enum NativeValue {
    Number(f64),
    Flag(bool),
    Text(String),
    /// A command word: it takes no value.
    Action,
    /// The option exists, its value is not reported.
    Unknown,
}

#[derive(Debug, Clone)]
pub struct NativeParameter {
    pub option: String,
    pub value: NativeValue,
    pub choices: Vec<String>,
    pub unit: &'static str,
}

fn mm(option: &str, value: f64) -> NativeParameter {
    NativeParameter { option: option.into(), value: NativeValue::Number(value), choices: Vec::new(), unit: "mm" }
}
fn degrees(option: &str, value: f64) -> NativeParameter {
    NativeParameter { unit: "°", ..mm(option, value) }
}
fn percent(option: &str, fraction: f64) -> NativeParameter {
    NativeParameter { unit: "%", ..mm(option, fraction * 100.0) }
}
fn plain(option: &str, value: f64) -> NativeParameter {
    NativeParameter { unit: "", ..mm(option, value) }
}
fn flag(option: &str, value: bool) -> NativeParameter {
    NativeParameter { value: NativeValue::Flag(value), choices: vec!["Yes".into(), "No".into()], ..plain(option, 0.0) }
}
fn choice<S: Into<String>>(option: &str, value: &str, choices: impl IntoIterator<Item = S>) -> NativeParameter {
    NativeParameter {
        value: NativeValue::Text(value.into()),
        choices: choices.into_iter().map(Into::into).collect(),
        ..plain(option, 0.0)
    }
}
fn profiles(kind: ProfileKind) -> Vec<String> {
    ProfileLibrary::builtin(kind).into_iter().map(|profile| profile.name).collect()
}

const PRONG_ENDS: [EndMode; 6] =
    [EndMode::FollowMode, EndMode::None, EndMode::One, EndMode::Two, EndMode::Left, EndMode::Right];

impl Controller {
    fn setting_parameters(&self) -> Option<Vec<NativeParameter>> {
        Some(match &self.settings_pending.as_ref()?.draft {
            SettingsDraft::Prongs { params: p, closed, style_name, .. } => vec![
                choice("Mode", &p.mode.name(), ProngMode::presets().into_iter().map(|mode| mode.name())),
                mm("Diameter", p.large_diameter_mm),
                mm("SmallDiameter", p.small_diameter_mm),
                mm("Height", p.large_height_mm),
                mm("SmallHeight", p.small_height_mm),
                mm("Drop", p.drop_mm),
                percent("Nudge", p.nudge),
                percent("Fillet", p.fillet),
                percent("Taper", p.taper),
                degrees("Rotate", p.rotate_deg),
                choice("Ends", p.end_mode.name(), PRONG_ENDS.map(EndMode::name)),
                p.spacing_mm.map_or_else(|| choice("Spacing", "Auto", ["Auto"]), |spacing| mm("Spacing", spacing)),
                flag("Closed", *closed),
                choice("Style", style_name, self.prong_styles.iter().map(|style| style.name.clone())),
            ],
            SettingsDraft::Editor { params: p, edits, active_index, .. } => {
                let edit = edits.get(*active_index).cloned().unwrap_or_default();
                vec![
                    mm("Diameter", edit.diameter_mm.unwrap_or(p.large_diameter_mm)),
                    mm("Height", edit.height_mm.unwrap_or(p.large_height_mm)),
                    mm("Drop", edit.drop_mm.unwrap_or(p.drop_mm)),
                    percent("Nudge", edit.nudge.unwrap_or(p.nudge)),
                    percent("Fillet", edit.fillet.unwrap_or(p.fillet)),
                    percent("Taper", edit.taper.unwrap_or(p.taper)),
                    degrees("Rotate", edit.rotate_deg.unwrap_or(p.rotate_deg)),
                    NativeParameter {
                        value: edit.angle_deg.map_or(NativeValue::Unknown, NativeValue::Number),
                        ..degrees("Angle", 0.0)
                    },
                ]
            }
            SettingsDraft::ProngSurface { params: p, uv, style_name, .. } => vec![
                mm("Diameter", p.diameter_mm),
                mm("Height", p.height_mm),
                mm("Drop", p.drop_mm),
                percent("Fillet", p.fillet),
                percent("Taper", p.taper),
                degrees("Rotate", p.rotate_deg),
                flag("Flip", p.flip),
                choice("UV", &format!("{},{}", uv[0], uv[1]), [""; 0]),
                choice("Style", style_name, self.prong_styles.iter().map(|style| style.name.clone())),
            ],
            SettingsDraft::Metal { params: p, piece, .. } => {
                let modes: Vec<&str> =
                    MetalPieceMode::OPEN.into_iter().chain(MetalPieceMode::CLOSED).map(|mode| mode.name()).collect();
                let cap = MetalCap::CHOICES.iter().find(|(cap, _)| *cap == p.top_profile).map_or("", |(_, name)| *name);
                vec![
                    choice("Mode", p.mode.name(), modes),
                    mm("Wall", p.wall_mm),
                    mm("Height", p.height_mm),
                    mm("Depth", p.depth_mm),
                    mm("Floor", p.floor_mm),
                    mm("Offset", p.gem_offset_mm),
                    mm("EndOffset", p.gem_end_offset_mm),
                    mm("EndWidth", if p.profile_end_width_mm > 0.0 { p.profile_end_width_mm } else { p.wall_mm }),
                    choice("TopProfile", cap, MetalCap::CHOICES.iter().map(|(_, name)| *name)),
                    mm("ProfileOffset", p.profile_offset_mm),
                    mm("EndCurvature", p.end_curvature_mm),
                    choice(
                        "Extension",
                        p.extension.name(),
                        [ChannelExtension::Line, ChannelExtension::Arc, ChannelExtension::Smooth].map(|e| e.name()),
                    ),
                    flag("Mirror", p.mirror_ends),
                    flag("TweakCorners", p.tweak_corners),
                    flag("Closed", piece.closed_row),
                    flag("Border", p.use_border),
                ]
            }
            SettingsDraft::Border { row, params: p, .. } => vec![
                mm("Offset", p.side_offset_mm),
                mm("EndOffset", p.end_offset_mm),
                mm("VOffset", p.v_offset_mm),
                plain("Corner", p.corner_angle),
                choice(
                    "Extension",
                    p.extension.name(),
                    [ChannelExtension::Line, ChannelExtension::Arc, ChannelExtension::Smooth].map(|e| e.name()),
                ),
                flag("TweakCorners", p.tweak_corners),
                flag("SnapToCorners", p.snap_to_corners),
                flag("Closed", row.is_closed()),
            ],
            SettingsDraft::Beads { params: p, model, row, .. } => vec![
                choice(
                    "ObjectType",
                    match model {
                        BeadModel::Sphere => "Sphere",
                        BeadModel::Pick { gem: true } => "SelectGem",
                        BeadModel::Pick { gem: false } | BeadModel::Object { .. } => "Object",
                        BeadModel::Gem(_) => "RoundGem",
                    },
                    ["Sphere", "SelectGem", "Object", "RoundGem"],
                ),
                plain("Start", p.start_fraction),
                plain("End", p.end_fraction),
                mm(if p.gap_spacing { "Spacing" } else { "Pitch" }, p.spacing_mm),
                plain("Count", p.count.unwrap_or(row.beads.len()) as f64),
                mm("Size", p.start_size_mm),
                mm("EndSize", p.end_size_mm),
                flag("Taper", p.taper_gems),
                degrees("Roll", p.roll_deg),
                mm("ZOffset", p.z_offset_mm),
                flag("Mirror", p.mirror),
                flag("Flip", p.flip),
                flag("GemTops", p.gem_tops),
                choice(
                    "Direction",
                    &match p.direction {
                        BeadDirection::F4 => "F4".to_string(),
                        BeadDirection::Down => "Down".to_string(),
                        BeadDirection::Object(at) => format!("{},{},{}", at[0], at[1], at[2]),
                    },
                    ["F4", "Down", "x,y,z"],
                ),
            ],
            SettingsDraft::SurfaceBead { params: p, uv, guide, .. } => vec![
                plain("Scale", p.scale),
                mm("Offset", p.vertical_offset_mm),
                degrees("Angle", p.object_angle_deg),
                flag("Flip", p.flip),
                choice("UV", &format!("{},{}", uv[0], uv[1]), [""; 0]),
                choice("Curve", if guide.is_some() { "On" } else { "Off" }, ["On", "Off"]),
            ],
            SettingsDraft::Pull { mode, zone, gap, .. } => vec![
                choice(
                    "Mode",
                    match mode {
                        RailPullMode::Rigid => "Rigid",
                        RailPullMode::Deform => "Deform",
                        RailPullMode::Conform => "Conform",
                    },
                    ["Conform", "Rigid", "Deform"],
                ),
                percent("Zone", *zone),
                mm("Gap", *gap),
            ],
        })
    }

    fn gem_loader_parameters(&self) -> Option<Vec<NativeParameter>> {
        let gem = self.gem_session.as_ref().filter(|gem| gem.tool == super::gem::GemTool::Loader)?;
        Some(vec![
            choice("Shape", gem.shape.tag(), gem.cut.shapes().iter().map(|shape| shape.tag())),
            choice("Cut", gem.cut.tag(), om9_core::gem::GemCut::ALL.iter().map(|cut| cut.tag())),
            mm("Length", gem.dimensions[0]),
            mm("Width", gem.dimensions[1]),
            mm("Depth", gem.dimensions[2]),
            flag("KeepOriginal", gem.keep_original),
        ])
    }

    fn head_parameters(&self) -> Option<Vec<NativeParameter>> {
        Some(match &self.head_pending.as_ref()?.draft {
            HeadDraft::Head { feature, seat_params, level, .. } => {
                let p = &feature.params;
                let mut out = vec![
                    choice(
                        "Mode",
                        match p.mode {
                            HeadMode::Basket => "Basket",
                            HeadMode::HalfBezel => "HalfBezel",
                        },
                        ["Basket", "HalfBezel"],
                    ),
                    plain("Prongs", f64::from(p.prongs)),
                    choice("Profile", &p.prong_profile, profiles(ProfileKind::Prong)),
                    plain("Rails", f64::from(p.rail_count)),
                    choice("RailProfile", &p.rail_profile, profiles(ProfileKind::Rail)),
                    mm("Height", p.height_above_girdle_mm),
                    mm("Drop", p.head_drop_mm),
                    mm("Size", p.prong_size_mm),
                    mm("ProngX", p.prong_x_size_mm.unwrap_or(p.prong_size_mm)),
                    mm("ProngY", p.prong_y_size_mm.unwrap_or(p.prong_size_mm)),
                    degrees("ProngAngle", p.prong_angle_deg),
                    degrees("HeadAngleX", p.head_angle_x_deg),
                    degrees("TopAngle", p.top_angle_deg),
                    percent("Nudge", p.prong_nudge),
                    flag("Dome", p.dome),
                    flag("Shear", p.shear_rails),
                    mm("RailDrop", p.rail_drop_mm),
                    mm("RailSize", p.rail_size_mm),
                    mm("RailY", p.rail_y_size_mm.unwrap_or(p.rail_size_mm)),
                    mm("RailOffset", p.rail_x_offset_mm),
                    mm("SeatDepth", seat_params.depth_mm),
                    degrees("SeatAngle", seat_params.seat_angle_deg),
                    NativeParameter {
                        value: NativeValue::Number(f64::from(level.number())),
                        ..choice("Level", "", ["1", "2", "3", "4"])
                    },
                ];
                if p.mode == HeadMode::HalfBezel {
                    out.extend([
                        degrees("Span", p.half_bezel.span_deg),
                    ]);
                }
                out
            }
            HeadDraft::Bezel { params: p, .. } => vec![
                choice(
                    "Mode",
                    match p.mode {
                        BezelMode::Bezel => "Bezel",
                        BezelMode::UnderBezel => "UnderBezel",
                        BezelMode::GalleryRail => "GalleryRail",
                    },
                    ["Bezel", "UnderBezel", "GalleryRail"],
                ),
                choice("Profile", &p.edge_profile, profiles(ProfileKind::Edge)),
                mm("Height", p.height_mm),
                mm("Top", p.top_mm),
                mm("Base", p.base_mm),
                mm("Dome", p.dome_mm),
                degrees("Angle", p.angle_deg),
                degrees("SeatAngle", p.seat_angle_deg),
                mm("SeatDepth", p.seat_depth_mm),
                mm("SeatLength", p.seat_length_mm),
                mm("Placement", p.placement_mm),
                plain("Scale", p.scale),
                mm("ChamferX", p.chamfer_x_mm),
                mm("ChamferZ", p.chamfer_z_mm),
                flag("Shear", p.shear_rails),
                flag("Boolean", p.boolean),
            ],
            HeadDraft::Scallop { params: p, .. } => {
                // The other options carry their value in their label.
                vec![choice("Profile", &p.profile, profiles(ProfileKind::Edge))]
            }
        })
    }

    /// Every option of the running built-in command, `Enter` and `Cancel` aside.
    /// Halo, Cluster, the gem channels and Orient to Gem.
    fn cluster_parameters(&self) -> Option<Vec<NativeParameter>> {
        let session = self.gem_cluster.as_ref()?;
        let count = |count: Option<usize>| match count {
            Some(count) => plain("Count", count as f64),
            None => choice("Count", "auto", ["auto", "a number"]),
        };
        if session.tool == ClusterTool::Orient {
            return Some(vec![flag("ScaleToGem", session.orient_options.scale_to_gem)]);
        }
        let mut rows = match &session.kind {
            LayoutKind::Halo(p) => vec![
                mm("Length", p.accent.length_mm), mm("Width", p.accent.width_mm), mm("Depth", p.accent.depth_mm()),
                mm("Spacing", p.spacing_mm), mm("FromCenter", p.spacing_from_center_mm), count(p.count),
                mm("Height", p.height_offset_mm), degrees("Angle", p.angle_deg), degrees("Rotation", p.rotation_deg),
                mm("Placement", p.placement_mm), flag("Even", p.even), flag("Match", p.match_shape),
                flag("Fix", p.fix_position), flag("Metal", p.build_metal),
                mm("InnerWall", p.inner_wall_mm), mm("OuterWall", p.outer_wall_mm),
                mm("ProfileWidth", p.profile_width_mm), mm("ProfileHeight", p.profile_height_mm),
                mm("ChannelSpacing", p.channel_spacing_mm), mm("WallHeight", p.channel_wall_height_mm),
                mm("Blend", p.channel_blend_mm), mm("EdgeNudge", p.edge_nudge_mm), mm("GemNudge", p.gem_nudge_mm),
                mm("ProngHeight", p.prong_height_offset_mm), plain("ProngDome", p.prong_dome),
                plain("ProngTaper", p.prong_taper), mm("ProngVertical", p.prong_vertical_mm),
                flag("ProngsMeshed", p.prongs_meshed),
            ],
            LayoutKind::Cluster(p) => {
                let section = p.bezel_section.clone().unwrap_or_default();
                let start = match p.start {
                    ClusterStart::Bottom => "Bottom",
                    ClusterStart::Top => "Top",
                    ClusterStart::Left => "Left",
                    ClusterStart::Right => "Right",
                };
                vec![
                    mm("Length", p.accent.length_mm), mm("Width", p.accent.width_mm), mm("Depth", p.accent.depth_mm()),
                    count(p.count), mm("XY", p.xy_offset_mm), mm("Z", p.z_offset_mm), degrees("Degree", p.degree_deg),
                    choice("Start", start, ["Top", "Left", "Right", "Bottom"]),
                    flag("Bezels", p.build_under_bezels), choice("EdgeProfile", &section.profile, [] as [&str; 0]),
                    plain("BezelHeightPercent", section.height_percent),
                    plain("BezelDiameterPercent", section.diameter_percent),
                    mm("GirdleDistance", section.girdle_distance_mm),
                    flag("Prongs", p.build_prongs), mm("ProngDiameter", p.prong_diameter_mm),
                    mm("ClusterProngHeight", p.prong_height_mm),
                ]
            }
            LayoutKind::Channel(p) => vec![
                mm("Length", p.section.length_mm), mm("Width", p.section.width_mm), mm("Depth", p.section.depth_mm()),
                choice("Mode", if p.auto_spacing { "Shape" } else { "Spacing" }, ["Spacing", "Shape"]),
                mm("Spacing", p.spacing_mm), plain("Taper", p.taper), degrees("Banking", p.banking_deg),
                flag("Flip", p.flip), flag("Middle", p.middle), flag("Straight", p.straight), flag("GemTop", p.gem_top),
                plain("PointA", p.point_a), plain("PointB", p.point_b),
            ],
        };
        rows.push(flag("BRep", session.brep));
        Some(rows)
    }

    fn placement_parameters(&self) -> Option<Vec<NativeParameter>> {
        let session = self.gem_placement.as_ref()?;
        let row = &session.curve_row;
        let spec = &session.spec;
        let size = || vec![mm("Size", spec.length_mm)];
        let count = |count: Option<usize>| match count {
            Some(count) => plain("Count", count as f64),
            None => choice("Count", "auto", ["auto", "a number"]),
        };
        Some(match session.tool {
            GemPlacementTool::OnCurve | GemPlacementTool::OnCurveAdvanced | GemPlacementTool::OnCurveMulti => {
                let simple = session.tool == GemPlacementTool::OnCurve;
                let mut rows = size();
                rows.extend([
                    mm("Spacing", row.gap),
                    NativeParameter { unit: "%", ..plain("Start", row.start) },
                    NativeParameter { unit: "%", ..plain("End", row.end) },
                    mm("ZOffset", session.params.z_offset_mm), degrees("Rotate", session.params.rotation_deg),
                    choice("SpacingMethod", match row.fit {
                        RowFit::Spacing => "Spacing",
                        RowFit::SizeGems => "SizeGems",
                        RowFit::Fixed => "Fixed",
                    }, ["Spacing", "SizeGems", "Fixed"]),
                    flag("Mirror", row.mirror),
                    flag("ShowProngs", row.show_prongs),
                    choice("ProngMode", &row.prong_params.mode.name(), ProngMode::presets().into_iter().map(|mode| mode.name())),
                    mm("ProngDiameter", row.prong_params.large_diameter_mm),
                    mm("ProngHeight", row.prong_params.large_height_mm),
                    mm("ProngDrop", row.prong_params.drop_mm),
                ]);
                let toward = |axis: bool| match (row.guide, axis, session.count_toward_y_axis && !simple) {
                    (Some(_), ..) => "Object",
                    (None, true, _) => "F4",
                    (None, false, true) => "YAxis",
                    _ => "Down",
                };
                if simple {
                    rows.push(count(row.count));
                    rows.push(choice("CuletDir", toward(row.toward_origin), ["F4", "Down", "Object"]));
                    rows.push(flag("Flip", row.flipped));
                } else {
                    rows.push(choice("CuletDir", toward(session.count_toward_origin),
                        ["F4", "Down", "YAxis", "Point", "Curve", "Surface"]));
                    rows.push(flag("Flip", session.count_flip));
                    rows.push(flag("Close", row.close));
                }
                rows
            }
            GemPlacementTool::CountOnCurve | GemPlacementTool::ListOnCurve => {
                let mut rows = size();
                rows.extend([
                    mm("Spacing", session.gap_mm), mm("ZOffset", session.params.z_offset_mm),
                    degrees("Rotate", session.params.rotation_deg), flag("Flip", session.count_flip),
                    choice("CuletDir", if row.guide.is_some() { "Object" } else if session.count_toward_origin { "F4" }
                        else if session.count_toward_y_axis { "YAxis" } else { "Down" },
                        ["F4", "Down", "YAxis", "Point", "Curve", "Surface"]),
                ]);
                if session.tool == GemPlacementTool::CountOnCurve { rows.push(count(session.count)); }
                rows
            }
            GemPlacementTool::OnSurface => {
                let mut rows = size();
                rows.extend([
                    mm("Spacing", session.surface_spacing), degrees("Angle", session.surface_params.rotation_deg),
                    mm("VerticalOffset", session.surface_params.z_offset_mm), flag("Flip", session.surface_flip),
                ]);
                rows
            }
            _ => return None,
        })
    }

    fn pave_parameters(&self) -> Option<Vec<NativeParameter>> {
        let session = self.gem_pave.as_ref()?;
        let count = |count: Option<usize>| match count {
            Some(count) => plain("Count", count as f64),
            None => choice("Count", "auto", ["0 for auto", "a number"]),
        };
        Some(match &session.kind {
            PaveKind::Stone(p) => vec![
                choice("Pattern", &p.pattern.label().replace(' ', ""), ["Hex", "Square", "Tri", "HexPent", "AllDirections", "Hexr"]),
                choice("Start", match p.start {
                    PaveStart::BaseDirection => "BaseDirection",
                    PaveStart::Curve => "Curve",
                    PaveStart::Edges => "Edges",
                    PaveStart::SeedGems => "SeedGems",
                }, ["BaseDirection", "Curve", "Edges", "SeedGems"]),
                mm("Base", p.base_size_mm), mm("Min", p.min_size_mm), mm("Max", p.max_size_mm),
                mm("Spacing", p.spacing_mm), mm("MinSpacing", p.min_spacing_mm), mm("Margin", p.margin_mm),
                mm("Border", p.border_mm), degrees("Angle", p.angle_deg), count(session.quantity),
                flag("Flip", p.flip), plain("Taper", p.taper), plain("Equalize", p.equalize),
                plain("Perturb", p.perturb), plain("Relax", f64::from(p.relax_iterations)),
                plain("Strength", p.relax_strength),
            ],
            PaveKind::Azure(p) => vec![
                flag("Hex", p.hexagonal), degrees("Angle", p.angle_deg), mm("Depth", p.azure_depth_mm),
                NativeParameter { unit: "%", ..plain("Size", p.azure_size_percent) },
                NativeParameter { unit: "%", ..plain("Through", p.through_hole_percent) },
                degrees("Seat", p.seat_angle_deg), mm("MinSpacing", p.min_spacing_mm), plain("Scale", p.scale),
            ],
            PaveKind::Prong(p) => vec![
                plain("Fillet", p.fillet), mm("Height", p.height_mm), mm("Drop", p.drop_mm), plain("Taper", p.taper),
                plain("Scale", p.scale), mm("Shared", p.shared_size_mm), mm("Unshared", p.unshared_size_mm),
                mm("CenterMin", p.center_min_mm), mm("CenterMax", p.center_max_mm), plain("Touch", p.touch_fraction),
            ],
            PaveKind::Sphere(p) => vec![
                mm("Radius", p.radius_mm), mm("Size", p.spec.length_mm), mm("Min", p.min_size_mm), count(p.count),
                plain("X", f64::from(p.x)), plain("T", f64::from(p.t)),
                choice("Removal", match p.removal {
                    RemovalPattern::None => "None",
                    RemovalPattern::PatternA => "A",
                    RemovalPattern::PatternB => "B",
                }, ["None", "A", "B"]),
                plain("Relax", f64::from(p.relax_amount)), plain("Strength", p.relax_strength),
            ],
            PaveKind::Spring(p) => vec![
                mm("Spacing", p.spacing_mm), mm("MinSpacing", p.min_spacing_mm),
                plain("Iterations", f64::from(p.iterations)), plain("Strength", p.strength), plain("Resize", p.resize),
            ],
        })
    }

    pub fn native_parameters(&self) -> Vec<NativeParameter> {
        let mut known = self.setting_parameters()
            .or_else(|| self.head_parameters())
            .or_else(|| self.cluster_parameters())
            .or_else(|| self.placement_parameters())
            .or_else(|| self.pave_parameters())
            .or_else(|| self.gem_loader_parameters())
            .unwrap_or_default();
        for option in &self.active_command_input_snapshot().options {
            let (name, value) = option.label.split_once('=').unwrap_or((&option.label, ""));
            let (name, value) = (name.trim(), value.trim());
            if name.is_empty()
                || ["Enter", "Apply", "Cancel"].contains(&name)
                || known.iter().any(|have| have.option.eq_ignore_ascii_case(name))
            {
                continue;
            }
            known.push(NativeParameter {
                value: if !option.label.contains('=') {
                    NativeValue::Action
                } else if value.is_empty() {
                    NativeValue::Unknown
                } else if let Ok(number) = value.parse::<f64>() {
                    NativeValue::Number(number)
                } else {
                    NativeValue::Text(value.to_owned())
                },
                ..plain(name, 0.0)
            });
        }
        known
    }

    /// Why the running prong, bead, metal, head or bezel command would silently ignore `text`:
    /// the options it has. `None` when the command knows the option.
    pub fn unknown_native_option(&self, text: &str) -> Option<String> {
        /// Accepted beside the listed options: other names, and the level editor's words.
        const ALSO: &[&str] = &[
            "largediameter", "largeheight", "family", "type", "spacing", "gap", "level", "reset", "flip", "keys",
            "curve", "add", "addprong", "x", "z", "surface", "profilesave", "prong", "prongbase", "rail", "railx",
            "headdrop", "headangle", "prongnudge", "shearrails", "seat", "seats", "dims", "cutterlength", "enter",
            "cancel", "esc", "undo", "span", "position", "angle", "offset", "depth",
        ];
        if self.settings_pending.is_none() && self.head_pending.is_none() {
            return None;
        }
        let (name, value) = text.split_once('=').map_or((text, None), |(name, value)| (name, Some(value)));
        let name = name.trim().to_ascii_lowercase();
        // Points, the one-key steps of Prong on Surface and the panel's own rows (`profile.0.1`).
        if name.len() < 2 || name.contains('.') || !name.starts_with(char::is_alphabetic) {
            return None;
        }
        let parameters = self.native_parameters();
        if name.starts_with("end") || name.starts_with("selected") || ALSO.contains(&name.as_str()) {
            return None;
        }
        if let Some(have) = parameters.iter().find(|p| p.option.eq_ignore_ascii_case(&name)) {
            return (value.is_none() && !matches!(have.value, NativeValue::Action | NativeValue::Flag(_)))
                .then(|| format!("`{0}` needs a value: {0}=…", have.option));
        }
        let names: Vec<&str> = parameters.iter().map(|p| p.option.as_str()).collect();
        Some(format!("this command has no option `{}`; it has {}", text.trim(), names.join(", ")))
    }
}
