// SPDX-License-Identifier: LGPL-2.1-or-later
//! What the Utilities commands leave to OM9 itself: groups, and whether objects are sound.
use super::*;
use om9_addon_abi::session::HostOp;
use om9_core::identity::ObjectId;

impl Controller {
    /// A click on an object in a viewport: the whole group it belongs to is taken, as in Rhino
    /// (Ctrl+Shift picks inside a group). A step that asks for one surface or curve gets just
    /// the object clicked.
    pub fn select_clicked(&mut self, id: ObjectId, extend: bool, toggle: bool) -> Result<()> {
        if toggle { self.toggle_selection(id)?; } else { self.select_root(Some(id), extend)?; }
        let many = match self.addon_session() {
            Some(session) => session.reply.prompt.ends_with("Press Enter when done"),
            None => !self.is_running(),
        };
        if !many { return Ok(()); }
        let on = self.selected().contains(&id);
        let mates: Vec<ObjectId> = self.document().groups.values().filter(|g| g.members.contains(&id))
            .flat_map(|g| g.members.iter().copied()).filter(|m| *m != id && self.selected().contains(m) != on).collect();
        for mate in mates {
            // Hidden or locked members stay as they are.
            let _ = if on { self.select_root(Some(mate), true) } else { self.toggle_selection(mate) };
        }
        Ok(())
    }

    pub(super) fn host_op(&mut self, op: &HostOp) -> Result<usize> {
        let find = |c: &Controller, ids: &[String]| -> Vec<ObjectId> {
            c.document().entities.keys().copied().filter(|id| ids.contains(&id.to_string())).collect()
        };
        match op {
            HostOp::Group { ids } => {
                let ids = find(self, ids);
                self.select_objects(&ids)?;
                self.group_selection()?;
                Ok(ids.len())
            }
            HostOp::Ungroup { ids } => {
                let ids = find(self, ids);
                self.select_objects(&ids)?;
                self.ungroup_selection()?;
                Ok(ids.len())
            }
            HostOp::Make2D { ids, with } => {
                let ids = find(self, ids);
                self.make_2d(&ids, with)
            }
            HostOp::Check { ids } => {
                let all = ids.is_none();
                let ids = ids.as_ref().map_or_else(|| self.document().entities.keys().copied().collect(), |ids| find(self, ids));
                let mut bad = Vec::new();
                let mut lines = Vec::new();
                for id in &ids {
                    let (sound, says) = self.soundness(*id);
                    let label = &self.document().entities[id].label;
                    if !all || !sound { lines.push(format!("{label}: {says}")); }
                    if !sound { bad.push(*id); }
                }
                lines.push(match (bad.len(), all) {
                    (0, true) => format!("No bad objects among {}", ids.len()),
                    (0, false) => "No problems found".into(),
                    (n, _) => format!("{n} of {} objects are bad: delete them and build them again", ids.len()),
                });
                self.addon_messages.extend(lines);
                self.select_objects(if all { &bad } else { &ids })?;
                Ok(0)
            }
        }
    }

    /// Whether an object's data is sound, and what it is, in words.
    fn soundness(&self, id: ObjectId) -> (bool, String) {
        let limits = self.coordinator.limits();
        let entity = &self.document().entities[&id];
        #[cfg(feature = "occt-brep")]
        let exact = matches!(entity.geometry, Geometry::NativeBrep(_)).then(|| self.top11_exact_entity(entity));
        #[cfg(feature = "occt-brep")]
        let entity = match &exact {
            Some(Ok(e)) => &**e,
            Some(Err(error)) => return (false, format!("cannot be read ({error})")),
            None => entity,
        };
        let edges = |naked: usize| if naked == 1 { "1 naked edge".into() } else { format!("{naked} naked edges") };
        match &entity.geometry {
            #[cfg(feature = "occt-brep")]
            Geometry::Brep(brep) => match om9_kernel::editing::geometry_health(brep, limits) {
                Ok(h) if !h.valid => (false, "its faces or edges do not fit together".into()),
                Ok(h) if h.closed => (true, "sound, closed solid".into()),
                Ok(h) => (true, format!("sound, open, {}", edges(h.naked_edges))),
                Err(error) => (false, format!("cannot be read ({error})")),
            },
            Geometry::Mesh(mesh) => {
                let (naked, more) = crate::utilities::mesh_edge_report(mesh);
                match mesh.validate(limits) {
                    Err(error) => (false, format!("bad mesh ({error})")),
                    Ok(_) if more > 0 => (true, format!("sound mesh, {}, {more} edges with more than two faces", edges(naked))),
                    Ok(_) if naked > 0 => (true, format!("sound open mesh, {}", edges(naked))),
                    Ok(_) => (true, "sound, closed mesh".into()),
                }
            }
            geometry => match geometry.validate(limits) {
                Ok(_) => (true, "sound".into()),
                Err(error) => (false, format!("bad data ({error})")),
            },
        }
    }
}

/// Make 2-D Drawing: the layers it draws on, seen and hidden, lines and tangent edges.
const DRAWING_LAYERS: [(&str, [u8; 4]); 4] = [
    ("Make2D Visible Lines", [255, 255, 255, 255]), ("Make2D Visible Tangents", [190, 190, 190, 255]),
    ("Make2D Hidden Lines", [125, 125, 125, 255]), ("Make2D Hidden Tangents", [90, 90, 90, 255]),
];

impl Controller {
    #[cfg(not(feature = "occt-brep"))]
    fn make_2d(&mut self, _ids: &[ObjectId], _with: &om9_addon_abi::session::Make2D) -> Result<usize> {
        Err(Error::Invalid("this build has no B-Rep kernel to draw with"))
    }

    #[cfg(feature = "occt-brep")]
    fn make_2d(&mut self, ids: &[ObjectId], with: &om9_addon_abi::session::Make2D) -> Result<usize> {
        use om9_addon_abi::session::DrawingLayout;
        use om9_core::brep::BrepSourceAccess;
        use om9_core::drawing::{self, Sight, Stroke};
        use om9_core::geometry::{Curve, Point3, Transform};
        use om9_kernel::object_curves::{Drawing, Placed, drawing as curves_of};
        let limits = self.coordinator.limits().clone();
        let k = self.document().page_unit.factor();
        let tolerance = self.document().effective_tolerance().map_or(1e-3, |t| t.absolute_mm);
        let coarse = 0.02 / k;

        // What hides: the triangles on screen.
        let mut faces: Vec<[Point3; 3]> = Vec::new();
        let mut meshes: std::collections::BTreeMap<ObjectId, (Vec<Point3>, Vec<[u32; 3]>)> = Default::default();
        let scene = self.scene.as_ref().ok_or(Error::Missing("drawing scene"))?;
        for object in &scene.objects {
            if !ids.contains(&object.root) { continue; }
            let om9_scene::scene::RenderBuffers::Mesh { vertices, triangles, .. } = object.buffers.as_ref() else { continue };
            let t = object.display_transform()?;
            let points = vertices.iter().map(|p| t.point(*p)).collect::<om9_core::Result<Vec<_>>>()?;
            faces.extend(triangles.iter().map(|(t, _)| t.map(|i| points[i as usize])));
            let mesh = meshes.entry(object.root).or_default();
            let base = mesh.0.len() as u32;
            mesh.0.extend(points);
            mesh.1.extend(triangles.iter().map(|(t, _)| t.map(|i| i + base)));
        }
        if faces.is_empty() { return Err(Error::Invalid("Make 2-D Drawing: select surfaces, solids or meshes")); }
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in faces.iter().flatten() { for i in 0..3 { low[i] = low[i].min(p[i]); high[i] = high[i].max(p[i]); } }
        let middle: Point3 = std::array::from_fn(|i| (low[i] + high[i]) / 2.0);
        let reach = (0..3).map(|i| (high[i] - low[i]).powi(2)).sum::<f64>().sqrt().max(1e-6);

        let across = |towards: Point3, up: Point3| Sight::new(middle, towards, up, None);
        let camera = |view: &om9_scene::workspace::ViewId| -> Result<Sight> {
            let c = &self.workspace.views.get(view).ok_or(Error::Missing("drawing view"))?.camera;
            let towards: Point3 = std::array::from_fn(|i| c.target[i] - c.eye[i]);
            let away = towards.iter().map(|v| v * v).sum::<f64>().sqrt();
            let eye = matches!(c.projection, om9_scene::camera::Projection::Perspective { .. }).then_some(away);
            Ok(Sight::new(c.target, towards, c.up, eye)?)
        };
        const Z: Point3 = [0.0, 0.0, 1.0];
        let front = across([0.0, 1.0, 0.0], Z)?;
        let top = across([0.0, 0.0, -1.0], [0.0, 1.0, 0.0])?;
        let plane = self.input_plane();
        // Each view with its place on the sheet: column and row, up from the lower left.
        let perspective = om9_scene::workspace::ViewId::Perspective;
        let views: Vec<(Sight, [usize; 2])> = match with.layout {
            DrawingLayout::View => vec![(camera(&self.workspace.active)?, [0, 0])],
            DrawingLayout::CPlane => {
                let n: Point3 = [plane.x[1] * plane.y[2] - plane.x[2] * plane.y[1], plane.x[2] * plane.y[0] - plane.x[0] * plane.y[2],
                    plane.x[0] * plane.y[1] - plane.x[1] * plane.y[0]];
                vec![(Sight::new(plane.origin, n.map(|v| -v), plane.y, None)?, [0, 0])]
            }
            DrawingLayout::ThirdAngle => vec![(top, [0, 1]), (camera(&perspective)?, [1, 1]), (front, [0, 0]),
                (across([-1.0, 0.0, 0.0], Z)?, [1, 0])],
            DrawingLayout::FirstAngle => vec![(front, [0, 1]), (across([1.0, 0.0, 0.0], Z)?, [1, 1]), (top, [0, 0]),
                (camera(&perspective)?, [1, 0])],
        };

        // Sharp and tangent edges are the same in every view.
        let failed = |e: om9_kernel::KernelError| Error::Io(format!("Make 2-D Drawing: {e}"));
        let mut bodies = Vec::new();
        for (object, id) in ids.iter().enumerate() {
            let entity = &self.document().entities[id];
            match (!matches!(entity.geometry, Geometry::Mesh(_))).then(|| self.faces_of(entity)).flatten() {
                Some(body) => {
                    let placed = Placed { source: body.source(), placement: entity.placement };
                    let mut fixed = Vec::new();
                    for (what, tangent) in [(Drawing::Edges, false), (Drawing::TangentEdges, true)] {
                        if tangent && !with.tangents { continue; }
                        fixed.extend(curves_of(placed, what, middle, Z, false, tolerance, &limits).map_err(failed)?.into_iter()
                            .map(|curve| Stroke { curve, tangent, object }));
                    }
                    bodies.push((object, Some((body, entity.placement)), fixed));
                }
                None if meshes.contains_key(id) => bodies.push((object, None, Vec::new())),
                None => {}
            }
        }
        let mut sheets = Vec::new();
        for (sight, place) in &views {
            let mut strokes = Vec::new();
            let eye: Point3 = std::array::from_fn(|i| sight.origin[i] - sight.towards[i] * sight.eye.unwrap_or(reach));
            for (object, body, fixed) in &bodies {
                strokes.extend(fixed.iter().cloned());
                if let Some((body, placement)) = body {
                    let placed = Placed { source: body.source(), placement: *placement };
                    strokes.extend(curves_of(placed, Drawing::Outlines, eye, sight.towards, sight.eye.is_some(), tolerance, &limits)
                        .map_err(failed)?.into_iter().map(|curve| Stroke { curve, tangent: false, object: *object }));
                } else {
                    let (points, triangles) = &meshes[&ids[*object]];
                    // TSClay is smooth: only its outline is drawn.
                    let creases = !om9_core::model::is_tspline_box_cage(&self.document().entities[&ids[*object]]);
                    strokes.extend(drawing::mesh_strokes(points, triangles, sight, creases, &limits)?.into_iter()
                        .map(|curve| Stroke { curve, tangent: false, object: *object }));
                }
            }
            let mut drawn = drawing::draw(&strokes, &faces, sight, coarse, with.hidden, &limits)?;
            if with.frame && with.layout == DrawingLayout::View && let Some(view) = self.workspace.views.get(&self.workspace.active) {
                // The view looks at the origin of its sight, which is the middle of the frame.
                let half = match view.camera.projection {
                    om9_scene::camera::Projection::Orthographic { vertical_span_mm } => vertical_span_mm / 2.0,
                    om9_scene::camera::Projection::Perspective { vertical_fov_rad } => sight.eye.unwrap_or(reach) * (vertical_fov_rad / 2.0).tan(),
                };
                let wide = half * self.view_aspects.get(&self.workspace.active).copied().unwrap_or(1.6);
                let corners = [[-wide, -half, 0.0], [wide, -half, 0.0], [wide, half, 0.0], [-wide, half, 0.0], [-wide, -half, 0.0]];
                drawn.push(drawing::Drawn { curve: om9_core::curve_build::polyline(&corners)?, hidden: false, tangent: false, object: 0 });
            }
            let (mut a, mut b) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for d in &drawn {
                for p in om9_core::curve_ops::sample_curve(&d.curve, 33, &limits)? {
                    for i in 0..2 { a[i] = a[i].min(p[i]); b[i] = b[i].max(p[i]); }
                }
            }
            if !drawn.is_empty() { sheets.push((drawn, *place, a, b)); }
        }
        if sheets.is_empty() { return Err(Error::Invalid("Make 2-D Drawing: these objects show no edges in this view")); }

        // Views that belong side by side are lined up on their middles, which is where
        // the same point of the object lies in both.
        let gap = sheets.iter().map(|s| (s.3[0] - s.2[0]).max(s.3[1] - s.2[1])).fold(0.0, f64::max) * 0.2;
        let extent = |axis: usize, n: usize| sheets.iter().filter(|s| s.1[axis] == n).map(|s| s.3[axis] - s.2[axis]).fold(0.0, f64::max);
        let cells: [[f64; 2]; 2] = std::array::from_fn(|axis| std::array::from_fn(|n| extent(axis, n)));
        let start = [[0.0, cells[0][0] + gap], [0.0, cells[1][0] + gap]];
        let layers = self.document().layers.values().map(|l| (l.name.clone(), l.id)).collect::<Vec<_>>();
        let mut mutations = Vec::new();
        let mut slots = [None; 4];
        let mut created = Vec::new();
        for (drawn, place, a, b) in sheets {
            let shift: [f64; 2] = std::array::from_fn(|i| {
                if with.layout == DrawingLayout::CPlane { return 0.0; }
                start[i][place[i]] + (cells[i][place[i]] - (b[i] - a[i])) / 2.0 - a[i]
            });
            let mut at = Transform::translation([shift[0], shift[1], 0.0]);
            if with.layout == DrawingLayout::CPlane {
                let n: Point3 = [plane.x[1] * plane.y[2] - plane.x[2] * plane.y[1], plane.x[2] * plane.y[0] - plane.x[0] * plane.y[2],
                    plane.x[0] * plane.y[1] - plane.x[1] * plane.y[0]];
                for i in 0..3 { at.0[i] = [plane.x[i], plane.y[i], n[i], plane.origin[i]]; }
            }
            for d in drawn {
                let layer = if with.source_layers {
                    self.document().entities[&ids[d.object]].attributes.layer
                } else {
                    let slot = usize::from(d.hidden) * 2 + usize::from(d.tangent);
                    Some(match slots[slot] {
                        Some(id) => id,
                        None => {
                            let (name, color) = DRAWING_LAYERS[slot];
                            let id = match layers.iter().find(|l| l.0 == name) {
                                Some((_, id)) => *id,
                                None => {
                                    let layer = om9_core::model::Layer::new(name, color);
                                    let id = layer.id;
                                    mutations.push(Mutation::Layers(Box::new(om9_core::layers::LayerPlan::capture(&self.coordinator, self.document,
                                        om9_core::layers::LayerAction::Create { layer, make_current: false }, None)?)));
                                    id
                                }
                            };
                            slots[slot] = Some(id);
                            id
                        }
                    })
                };
                let curve: Curve = om9_core::top11::bake_curve(&d.curve, at)?;
                let mut entity = Entity::new(if d.hidden { "Hidden line" } else { "Visible line" }, Geometry::Curve(curve), layer);
                if entity.attributes.layer.is_some() { entity.attributes.color = None; }
                created.push(entity.id);
                mutations.push(Mutation::Insert { document: self.document, entity });
            }
        }
        self.commit_utility_mutations("Make2D", mutations)?;
        self.select_objects(&created)?;
        self.addon_messages.push(format!("Make 2-D Drawing: {} curves", created.len()));
        Ok(created.len())
    }
}
