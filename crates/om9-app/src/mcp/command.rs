// SPDX-License-Identifier: LGPL-2.1-or-later
//! MCP command, dispatch, click and selection tools.
use super::{NO_DOCUMENT, Server, message, point3, required_str};
use crate::session::{Controller, DispatchOutcome, InvocationOrigin};
use om9_core::identity::ObjectId;
use serde_json::{Value, json};

/// What to use in place of a menu command that opens a dialog or works in the window.
fn window_only(feature: &str) -> Option<&'static str> {
    Some(match feature {
        "FileNew" => "use om9_new",
        "FileOpen" => "use om9_open with the path",
        "FileSave" | "FileSaveAs" | "FileSaveSmall" | "FileSaveSmallAs" => "use om9_save with the path",
        "" => "this command opens a file dialog; use om9_new, om9_open, om9_save or om9_export_stl with a path",
        "FileImport" => "Import asks for a file in the OM9 window; om9_open opens a file by its path",
        "FileUserLibrary" | "FileUserLibraryAdd" | "EmbossClayEmbossResources" | "FileNotes" | "FilePrint" | "ViewBackgroundBitmapPictureFrame" | "ClayooCreationBlueprint"
        | "ViewManager" | "ViewShowZBuffer" => "this command works in the OM9 window only; it changes no geometry",
        _ => return None,
    })
}

impl Server {
    pub(super) fn controller(&mut self) -> Result<&mut Controller, String> {
        self.controller.as_mut().ok_or_else(|| NO_DOCUMENT.into())
    }

    pub(super) fn command(&mut self, text: &str) -> Result<Value, String> {
        let outcome = {
            let controller = self.controller()?;
            // The gem report and the gem map are the result of their command: a window shows
            // them, a client gets their text when the command ends.
            let report = controller.gem_edits_session().filter(|session| session.is_report()).map(|session| session.report_text());
            if let Some(why) = controller.unknown_native_option(text) {
                return Ok(json!({"result": {"ok": false, "error": why}, "state": self.snapshot(50)}));
            }
            let accepts = text.split_once('=').and_then(|(name, _)| {
                controller.native_parameters().into_iter().find(|p| p.option.eq_ignore_ascii_case(name.trim()))
            }).filter(|p| !p.choices.is_empty());
            let outcome = controller.submit_effect(text).map_err(|error| match accepts {
                Some(p) => format!("{error}; {} accepts: {}", p.option, p.choices.join(", ")),
                None => error.to_string(),
            });
            (outcome, report.filter(|text| !text.is_empty() && controller.gem_edits_session().is_none()))
        };
        let (outcome, report) = outcome;
        self.drop_file_dialog(&outcome);
        let events = self.drain_events();
        let result = match outcome {
            Ok(DispatchOutcome::Command) if report.is_some() => json!({"ok": true, "report": report}),
            Ok(DispatchOutcome::Command) => json!({"ok": true}),
            Ok(DispatchOutcome::Top11(result)) => json!({"ok": true, "message": result.message()}),
            Ok(DispatchOutcome::File(_)) => json!({"ok": false, "error": window_only("").unwrap_or_default()}),
            Ok(DispatchOutcome::StlExport) => json!({
                "ok": true,
                "stl": "selection ready; call om9_export_stl with a destination path"
            }),
            Err(error) => json!({"ok": false, "error": error}),
        };
        Ok(json!({"result": result, "events": events, "state": self.snapshot(50)}))
    }

    pub(super) fn dispatch(&mut self, args: &Value) -> Result<Value, String> {
        let feature = required_str(args, "feature")?.to_owned();
        let origin = match args.get("origin").and_then(Value::as_str).unwrap_or("menu") {
            "menu" => InvocationOrigin::Menu,
            "cmd" => InvocationOrigin::Cmd,
            "f6" => InvocationOrigin::F6,
            "builder" => InvocationOrigin::Builder,
            other => {
                return Err(format!(
                    "origin must be menu, cmd, f6 or builder (got `{other}`)"
                ));
            }
        };
        let outcome = {
            let controller = self.controller()?;
            if origin == InvocationOrigin::Menu {
                controller.dispatch_menu_icon(&feature)
            } else {
                controller.dispatch_effect(&feature, origin)
            }
        };
        self.drop_file_dialog(&outcome);
        let events = self.drain_events();
        let result = match outcome {
            Ok(DispatchOutcome::File(_)) => json!({"ok": false, "error": window_only(&feature).unwrap_or_default()}),
            Ok(DispatchOutcome::StlExport) => json!({"ok": true, "stl": "selection ready; call om9_export_stl with a destination path"}),
            Ok(_) => match Controller::studio_usage(&feature) {
                Some(usage) => json!({"ok": true, "usage": usage}),
                None => json!({"ok": true}),
            },
            Err(om9_core::Error::Unsupported(why)) => {
                json!({"ok": false, "error": window_only(&feature).map_or_else(|| format!("unsupported {why}"), str::to_owned)})
            }
            Err(error) => json!({"ok": false, "error": error.to_string()}),
        };
        Ok(json!({"result": result, "events": events, "state": self.snapshot(50)}))
    }

    /// A file command waits for a file dialog. There is none here, so it ends at once instead of
    /// holding up every command after it.
    fn drop_file_dialog<E>(&mut self, outcome: &Result<DispatchOutcome, E>) {
        if let Ok(DispatchOutcome::File(_)) = outcome
            && let Some(controller) = self.controller.as_mut()
            && let Some(token) = controller.file_operation().map(|operation| operation.token())
        {
            let _ = controller.cancel_file_operation(token);
        }
    }

    pub(super) fn point(&mut self, args: &Value) -> Result<Value, String> {
        let point = args
            .get("point")
            .and_then(point3)
            .ok_or("`point` must be three finite numbers [x, y, z]")?;
        let outcome = {
            let controller = self.controller()?;
            controller.command_surface_point(point).unwrap_or_else(|| controller.accept_world_point(point))
        };
        let events = self.drain_events();
        let result = match outcome {
            Ok(()) => json!({"ok": true}),
            Err(error) => json!({"ok": false, "error": error.to_string()}),
        };
        Ok(json!({"result": result, "events": events, "state": self.snapshot(50)}))
    }

    pub(super) fn select(&mut self, args: &Value) -> Result<Value, String> {
        let clear = args.get("clear").and_then(Value::as_bool).unwrap_or(false);
        let clear_sub = args
            .get("clear_subobjects")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_object_target = args.get("ids").is_some()
            || args.get("labels").is_some()
            || args.get("all").and_then(Value::as_bool).unwrap_or(false);
        let subobjects = args.get("subobjects").and_then(Value::as_array);
        if let Some(items) = args.get("control_points").and_then(Value::as_array) {
            return self.select_control_points(items, args);
        }
        if clear {
            let controller = self.controller()?;
            controller.clear_selection();
            controller.clear_subselection();
            return Ok(self.snapshot(50));
        }
        if !has_object_target && !clear_sub && subobjects.is_none() {
            return Err("give `ids`, `labels`, `all: true`, `clear: true`, `clear_subobjects: true` or `subobjects`".into());
        }
        if clear_sub {
            self.controller()?.clear_subselection();
        }
        let at = match args.get("at") {
            None | Some(Value::Null) => None,
            Some(value) => Some(point3(value).ok_or("`at` must be three finite numbers [x, y, z]")?),
        };
        let remove = args.get("remove").and_then(Value::as_bool).unwrap_or(false);
        // While a command waits for an object, a pick is a click on it: the command takes it,
        // as it does from a viewport. Otherwise it is an ordinary selection.
        let mut result = Ok(());
        if has_object_target {
            let ids = self.selection_ids(args)?;
            let controller = self.controller()?;
            let taken = ids.first().and_then(|id| controller.command_pick(*id, None, at, remove));
            if let Some(first) = taken {
                result = first;
                for id in &ids[1..] {
                    if result.is_err() { break; }
                    result = controller.command_pick(*id, None, at, remove)
                        .unwrap_or(Err(om9_core::Error::Invalid("the command takes no more objects at this step")));
                }
            } else if remove {
                controller.remove_objects(&ids).map_err(message)?;
            } else {
                controller.note_session_pick(at);
                // A running command keeps what it already has: a click never empties it.
                if controller.addon_collects_objects() || controller.addon_session().is_some() {
                    controller.add_objects(&ids).map_err(message)?;
                } else {
                    controller.select_objects(&ids).map_err(message)?;
                }
            }
        }
        if let Some(items) = subobjects {
            let append = args
                .get("append_subobjects")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut resolved = Vec::with_capacity(items.len());
            {
                let controller = self.controller.as_ref().ok_or(NO_DOCUMENT)?;
                for item in items {
                    resolved.push(resolve_subobject(controller, item)?);
                }
            }
            let controller = self.controller()?;
            let mut started = false;
            for (root, subset) in resolved {
                match controller.command_pick(root, Some(&subset), at, remove) {
                    Some(Ok(())) => {}
                    Some(Err(error)) => { result = Err(error); break; }
                    None => {
                        if !append && !started { controller.clear_subselection(); }
                        started = true;
                        controller.note_session_pick(at);
                        if controller.addon_session().is_some() { controller.add_objects(&[root]).map_err(message)?; }
                        controller.select_subobject(root, subset).map_err(message)?;
                    }
                }
            }
        }
        self.controller()?.refresh_addon_session();
        if result.is_ok() { result = self.controller()?.poll_annotation_selection(); }
        let events = self.drain_events();
        let mut state = self.snapshot(50);
        match result {
            Ok(()) => state["events"] = json!(events),
            Err(error) => return Err(format!("{error}")),
        }
        Ok(state)
    }

    /// Pick shown control points (turned on by PointsOn or EditPoints), as a click on them does.
    fn select_control_points(&mut self, items: &[Value], args: &Value) -> Result<Value, String> {
        use crate::session::GripPick;
        let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
        let controller = self.controller()?;
        let shown = controller.top11_grip_handles().map_err(message)?;
        if shown.is_empty() {
            return Err("no control points are shown: select the object and run PointsOn first".into());
        }
        let mut picked = Vec::with_capacity(items.len());
        for item in items {
            let owner = match item.get("id").and_then(Value::as_str) {
                Some(id) => Some(parse_id(id)?),
                None => None,
            };
            let mut of = shown.iter().filter(|h| owner.is_none_or(|id| h.object == id));
            let handle = if let Some(index) = item.get("index").and_then(Value::as_u64) {
                of.find(|h| h.index as u64 == index)
            } else {
                let at = item.get("at").and_then(point3).ok_or("a control point needs `index` or `at`")?;
                let off = |p: [f64; 3]| (0..3).map(|i| (p[i] - at[i]).powi(2)).sum::<f64>();
                of.min_by(|a, b| off(a.point).total_cmp(&off(b.point)))
            };
            picked.push(*handle.ok_or("there is no such control point")?);
        }
        let change = if flag("remove") { GripPick::Remove } else if flag("append_subobjects") { GripPick::Add } else { GripPick::Replace };
        controller.select_grips(&picked, change);
        let count = controller.selected_grips().len();
        controller.refresh_addon_session();
        let mut state = self.snapshot(50);
        state["control_points_selected"] = json!(count);
        Ok(state)
    }

    pub(super) fn selection_ids(&self, args: &Value) -> Result<Vec<ObjectId>, String> {
        if let Some(list) = args.get("ids").and_then(Value::as_array) {
            return list
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .ok_or_else(|| "`ids` entries must be strings".to_owned())
                        .and_then(parse_id)
                })
                .collect();
        }
        if let Some(labels) = args.get("labels").and_then(Value::as_array) {
            let controller = self.controller.as_ref().ok_or(NO_DOCUMENT)?;
            let document = controller.document();
            let mut ids = Vec::new();
            for label in labels {
                let label = label
                    .as_str()
                    .ok_or_else(|| "`labels` entries must be strings".to_owned())?;
                let matches: Vec<ObjectId> = document
                    .entities
                    .values()
                    .filter(|entity| entity.label == label)
                    .map(|entity| entity.id)
                    .collect();
                match matches.as_slice() {
                    [] => return Err(format!("no object labelled `{label}`")),
                    [id] => ids.push(*id),
                    many => {
                        return Err(format!(
                            "label `{label}` is ambiguous; use one of: {}",
                            many.iter()
                                .map(|id| id.to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                }
            }
            return Ok(ids);
        }
        if args.get("all").and_then(Value::as_bool).unwrap_or(false) {
            let controller = self.controller.as_ref().ok_or(NO_DOCUMENT)?;
            let scene = controller.scene().ok_or("no scene")?;
            let mut ids: Vec<ObjectId> = Vec::new();
            for object in &scene.objects {
                if object.selectable && object.has_pick_geometry() && !ids.contains(&object.root) {
                    ids.push(object.root);
                }
            }
            return Ok(ids);
        }
        Err("give `ids`, `labels`, `all: true` or `clear: true`".into())
    }

    pub(super) fn undo_redo(&mut self, undo: bool) -> Result<Value, String> {
        {
            let controller = self.controller()?;
            if undo {
                controller.undo()
            } else {
                controller.redo()
            }
        }
        .map_err(message)?;
        let events = self.drain_events();
        Ok(json!({"events": events, "state": self.snapshot(50)}))
    }
}

fn parse_id(text: &str) -> Result<ObjectId, String> {
    uuid::Uuid::parse_str(text.trim())
        .map(ObjectId)
        .map_err(|_| format!("invalid object id `{text}`"))
}

fn resolve_subobject(
    controller: &Controller,
    item: &Value,
) -> Result<(ObjectId, om9_scene::scene::Subelement), String> {
    use om9_core::geometry::Geometry;
    use om9_scene::scene::Subelement;

    let document = controller.document();
    let root = if let Some(id) = item.get("id").and_then(Value::as_str) {
        parse_id(id)?
    } else if let Some(label) = item.get("label").and_then(Value::as_str) {
        let matches: Vec<ObjectId> = document
            .entities
            .values()
            .filter(|entity| entity.label == label)
            .map(|entity| entity.id)
            .collect();
        match matches.as_slice() {
            [] => return Err(format!("no object labelled `{label}`")),
            [id] => *id,
            _ => return Err(format!("label `{label}` is ambiguous; pass `id`")),
        }
    } else {
        return Err("subobject entry requires `id` or `label`".into());
    };

    let entity = document
        .entities
        .get(&root)
        .ok_or_else(|| format!("unknown object `{root}`"))?;
    let kind = required_str(item, "kind")?;

    let subset = match kind {
        "brep_edge" | "brep_face" | "brep_vertex" => {
            let uuid = if let Some(sub_id) = item.get("sub_id").and_then(Value::as_str) {
                uuid::Uuid::parse_str(sub_id.trim())
                    .map_err(|_| format!("invalid `sub_id` `{sub_id}`"))?
            } else if let Some(index) = item.get("index").and_then(Value::as_u64) {
                let Geometry::Brep(brep) = &entity.geometry else {
                    return Err(format!("object `{root}` is not a B-rep"));
                };
                let topo = brep.topology();
                let list = match kind {
                    "brep_face" => &topo.faces,
                    "brep_edge" => &topo.edges,
                    _ => &topo.vertex_ids,
                };
                let idx = usize::try_from(index).map_err(|_| "subobject index out of range")?;
                *list
                    .get(idx)
                    .ok_or_else(|| format!("{kind} index {index} out of bounds (len {})", list.len()))?
            } else {
                return Err(format!("{kind} requires `sub_id` or `index`"));
            };
            match kind {
                "brep_face" => Subelement::BrepFace(uuid),
                "brep_edge" => Subelement::BrepEdge(uuid),
                _ => Subelement::BrepVertex(uuid),
            }
        }
        "mesh_face" => Subelement::MeshFace(required_u32(item, "index")?),
        "mesh_vertex" => Subelement::MeshVertex(required_u32(item, "index")?),
        "cloud_point" => Subelement::CloudPoint(required_u32(item, "index")?),
        "mesh_edge" => Subelement::MeshEdge {
            a: required_u32(item, "a")?,
            b: required_u32(item, "b")?,
        },
        other => return Err(format!("unsupported subobject kind `{other}`")),
    };
    Ok((root, subset))
}

fn required_u32(item: &Value, key: &str) -> Result<u32, String> {
    let value = item
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing non-negative integer `{key}`"))?;
    u32::try_from(value).map_err(|_| format!("`{key}` exceeds u32 range"))
}
