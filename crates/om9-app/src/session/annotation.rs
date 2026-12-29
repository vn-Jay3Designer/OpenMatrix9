// SPDX-License-Identifier: LGPL-2.1-or-later
//! OM9-L2-03-21: thirteen catalog commands share one typed model-space owner.
use super::Controller;
use om9_core::{
    Error, Result,
    annotation::{Annotation, Kind, SLOT},
    geometry::{Curve, Point3},
    identity::{ObjectId, SourceStamp},
    model::Entity,
    transaction::Mutation,
};
pub const FEATURES: [&str; 13] = [
    "OM9-MEASURE-004",
    "OM9-MEASURE-006",
    "OM9-MEASURE-007",
    "OM9-MEASURE-008",
    "OM9-MEASURE-009",
    "OM9-MEASURE-010",
    "OM9-MEASURE-011",
    "OM9-MEASURE-012",
    "OM9-MEASURE-013",
    "OM9-MEASURE-014",
    "OM9-MEASURE-015",
    "OM9-MEASURE-016",
    "OM9-MEASURE-017",
];
pub fn handles(feature: &str) -> bool {
    FEATURES.contains(&feature)
}
pub fn from_alias(text: &str) -> Option<&'static str> {
    let aliases = [
        "Dim",
        "DimVertical",
        "DimAngle",
        "DimRotated",
        "DimAligned",
        "DimDiameter",
        "DimRadius",
        "Leader",
        "TextBlock",
        "DimEdit",
        "gvEditText",
        "DimOptions",
        "DimRecenter",
    ];
    aliases
        .iter()
        .position(|a| a.eq_ignore_ascii_case(text))
        .or_else(|| FEATURES.iter().position(|f| f.eq_ignore_ascii_case(text)))
        .map(|i| FEATURES[i])
        .or_else(|| {
            if text.eq_ignore_ascii_case("DimText") {
                Some(FEATURES[8])
            } else {
                None
            }
        })
}
#[derive(Debug, Clone)]
pub struct Pending {
    pub feature: &'static str,
    pub record: Annotation,
    pub points: Vec<Point3>,
    pub source: Option<SourceStamp>,
    pub plane: om9_scene::camera::CPlane,
    pub unit: om9_core::geometry::Unit,
    /// Waiting for a circle, an arc or two lines to be selected; the objects taken so far.
    picking: bool,
    picked: Vec<ObjectId>,
    /// The two lines of an angle: their crossing and the way along each.
    lines: Option<[Point3; 3]>,
    /// Rotated Dimension: the angle is still asked for; its first point.
    turning: bool,
    turn_from: Option<Point3>,
    /// Continue=Yes: the next dimension starts at the last point, on the same line.
    chain: bool,
    chained: Option<Point3>,
}
impl Pending {
    fn editing(&self) -> bool {
        self.feature == FEATURES[9] || self.feature == FEATURES[10] || self.feature == FEATURES[11]
    }
    fn expected(&self) -> usize {
        match self.record.kind {
            Kind::Text => 1,
            Kind::Radius | Kind::Diameter => 1,
            Kind::Angular if self.lines.is_some() => 1,
            Kind::Angular => 4,
            Kind::Leader => usize::MAX,
            _ if self.chained.is_some() => 2,
            _ => 3,
        }
    }
    fn text_stage(&self) -> bool {
        self.feature == FEATURES[10]
            || (!self.editing()
                && match self.record.kind {
                    Kind::Leader => self.leader_ended(),
                    Kind::Text => self.points.len() == self.expected(),
                    _ => false,
                })
    }
    /// A text of several lines may be typed (Text Block).
    fn text_block(&self) -> bool { self.text_stage() && self.record.kind == Kind::Text }
    fn leader_ended(&self) -> bool {
        !self.record.points.is_empty()
    }
    pub fn chains(&self) -> bool { self.chain }
    fn linear(&self) -> bool {
        matches!(self.record.kind, Kind::Horizontal | Kind::Vertical | Kind::Aligned | Kind::Rotated)
    }
    pub fn prompt(&self) -> &'static str {
        if self.text_stage() {
            return "Annotation text: ";
        }
        if self.editing() {
            return "Edit annotation options; Enter to apply: ";
        }
        if self.picking {
            return match (self.record.kind, self.picked.len()) {
                (Kind::Radius, _) => "Select curve for radius dimension: ",
                (Kind::Diameter, _) => "Select curve for diameter dimension: ",
                (_, 0) => "Select arc or first line: ",
                _ => "Select second line: ",
            };
        }
        if self.turning {
            return if self.turn_from.is_none() { "Rotation angle: " } else { "Second point of rotation angle: " };
        }
        match (self.record.kind, self.points.len()) {
            (Kind::Text, _) => "Text location: ",
            (Kind::Radius | Kind::Diameter, _) => "Dimension location: ",
            (Kind::Angular, _) if self.lines.is_some() => "Dimension location: ",
            (Kind::Angular, 0) => "Apex of the angle: ",
            (Kind::Angular, 1) => "First dimension point: ",
            (Kind::Angular, 2) => "Second dimension point: ",
            (Kind::Leader, 0) => "First point of leader: ",
            (Kind::Leader, 1) => "Next point of leader: ",
            (Kind::Leader, _) => "Next point of leader. Press Enter when done: ",
            (_, 1) if self.chained.is_some() => "Next dimension point. Press Enter when done: ",
            (_, 0) => "First dimension point: ",
            (_, 1) => "Second dimension point: ",
            _ => "Dimension location: ",
        }
    }
    /// The dimension with these points: measured as seen along the construction plane, its text
    /// in the middle of the dimension line.
    fn candidate(&self, points: &[Point3]) -> Annotation {
        let mut r = self.record.clone();
        if self.record.kind == Kind::Leader {
            if !self.leader_ended() && points.len() >= 2 {
                r.text_point = points[points.len() - 1];
                r.points = points[..points.len() - 1].to_vec();
            }
            return r;
        }
        if points.len() != self.expected() { return r; }
        if r.kind == Kind::Text {
            r.text_point = points[0];
            return r;
        }
        let mut points = points.to_vec();
        points.extend(self.chained);
        let n = cross(r.x, r.y);
        let level = match r.kind { Kind::Radius | Kind::Diameter => r.points[0], Kind::Angular => self.lines.map_or(points[0], |l| l[0]), _ => points[0] };
        for p in &mut points { *p = along(*p, n, -dot(sub(*p, level), n)); }
        let at = points[points.len() - 1];
        r.text_point = at;
        match r.kind {
            Kind::Radius | Kind::Diameter => {
                // The arrow stands on the curve where the text is.
                let (c, d) = (r.points[0], sub(at, r.points[0]));
                let long = dot(d, d).sqrt();
                if long > 1e-9 {
                    let e = sub(r.points[1], c);
                    r.points[1] = along(c, d, dot(e, e).sqrt() / long);
                }
            }
            Kind::Angular => {
                if let Some([o, a, b]) = self.lines {
                    // Of the four corners two lines make, the one the location lies in.
                    let q = sub(at, o);
                    let (ab, qa, qb) = (dot(a, b), dot(q, a), dot(q, b));
                    let det = 1.0 - ab * ab;
                    let side = |v: f64| if v < 0.0 { -1.0 } else { 1.0 };
                    let (i, j) = if det > 1e-12 && !self.record.points.is_empty() { (1.0, 1.0) }
                        else if det > 1e-12 { (side((qa - ab * qb) / det), side((qb - ab * qa) / det)) } else { (1.0, 1.0) };
                    r.points = vec![o, along(o, a, i), along(o, b, j)];
                } else {
                    r.points = points[..3].to_vec();
                }
            }
            _ => r.points = points[..2].to_vec(),
        }
        r
    }
}
/// The text in the middle of the dimension line, as Rhino places it.
fn centred(mut r: Annotation, limits: &om9_core::budget::Limits) -> Annotation {
    if matches!(r.kind, Kind::Horizontal | Kind::Vertical | Kind::Aligned | Kind::Rotated | Kind::Angular)
        && let Ok(layout) = r.layout(limits) {
        r.text_point = layout.center;
    }
    r
}
fn sub(a: Point3, b: Point3) -> Point3 { std::array::from_fn(|i| a[i] - b[i]) }
fn dot(a: Point3, b: Point3) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn along(a: Point3, d: Point3, t: f64) -> Point3 { std::array::from_fn(|i| a[i] + d[i] * t) }
fn cross(a: Point3, b: Point3) -> Point3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: Point3) -> Option<Point3> {
    let l = dot(a, a).sqrt();
    (l > 1e-10).then(|| a.map(|v| v / l))
}
/// Where two lines cross and the way along each, from the crossing towards the drawn part.
fn crossing(p: [Point3; 2], q: [Point3; 2]) -> Result<[Point3; 3]> {
    let (d, e) = unit(sub(p[1], p[0])).zip(unit(sub(q[1], q[0]))).ok_or(Error::Invalid("a line has no length"))?;
    let n = cross(d, e);
    let nn = dot(n, n);
    if nn < 1e-14 { return Err(Error::Invalid("the lines are parallel: they make no angle")); }
    let w = sub(q[0], p[0]);
    if dot(w, n).abs() / nn.sqrt() > 1e-3 { return Err(Error::Invalid("the lines do not lie in one plane")); }
    let o = along(p[0], d, dot(cross(w, e), n) / nn);
    let away = |l: [Point3; 2], d: Point3| {
        let m = sub(along(l[0], sub(l[1], l[0]), 0.5), o);
        if dot(m, d) < 0.0 { d.map(|v| -v) } else { d }
    };
    Ok([o, away(p, d), away(q, e)])
}
impl Controller {
    pub(super) fn annotation_wants_point(&self) -> bool {
        self.annotation_pending.as_ref().is_some_and(|pending| !pending.editing() && !pending.text_stage() && !pending.picking)
    }
    pub fn begin_annotation(&mut self, feature: &str) -> Result<()> {
        let index = FEATURES
            .iter()
            .position(|f| *f == feature)
            .ok_or(Error::Unsupported("annotation command"))?;
        let feature = FEATURES[index];
        let plane = self.workspace.views[&self.workspace.active].cplane;
        let kind = [
            Kind::Horizontal,
            Kind::Vertical,
            Kind::Angular,
            Kind::Rotated,
            Kind::Aligned,
            Kind::Diameter,
            Kind::Radius,
            Kind::Leader,
            Kind::Text,
        ];
        let mut record = Annotation {
            kind: kind.get(index).copied().unwrap_or(Kind::Text),
            points: vec![],
            x: plane.x,
            y: plane.y,
            text_point: plane.origin,
            text: None,
            rotation_degrees: 0.,
            style: self.annotation_style.clone(),
        };
        let mut source = None;
        if index == 12 { return self.recenter_dimensions(); }
        if index >= 9 {
            let ids = self.selected_ordered();
            if ids.is_empty() && index == 11 {
            } else {
                if ids.len() != 1 {
                    return Err(Error::Invalid("select one annotation"));
                }
                if !self.document().permissions(ids[0], false)?.editable {
                    return Err(Error::Permission("annotation edit"));
                }
                record = Annotation::read(&self.document().entities[&ids[0]])?;
                record.layout(self.coordinator.limits())?;
                source = Some(self.document().stamp(ids[0])?);
                if index == 9 && matches!(record.kind, Kind::Text | Kind::Leader) {
                    return Err(Error::Invalid("select a dimension"));
                }
                if index == 10 && !matches!(record.kind, Kind::Text | Kind::Leader) {
                    return Err(Error::Invalid("select a Text Block or Leader"));
                }
            }
        }
        if source.is_none() {
            let unit = self.document().page_unit;
            record.style.model = (unit != om9_core::geometry::Unit::Millimeter).then_some(unit);
        }
        self.annotation_pending = Some(Pending {
            feature,
            record,
            points: vec![],
            source,
            plane,
            unit: self.document().page_unit,
            picking: index < 9 && matches!(kind[index], Kind::Radius | Kind::Diameter | Kind::Angular),
            picked: vec![],
            lines: None,
            turning: index == 3,
            turn_from: None,
            chain: false,
            chained: None,
        });
        // Objects selected before the command count as picked.
        if let Err(error) = self.poll_annotation_selection() {
            self.clear_selection();
            self.events.emit(crate::command_events::EventKind::Warn, feature, &error.to_string(), None);
        }
        self.events.emit(
            crate::command_events::EventKind::Started,
            feature,
            "started",
            None,
        );
        Ok(())
    }
    /// Take the circle, arc or lines selected since the last look.
    pub fn poll_annotation_selection(&mut self) -> Result<()> {
        let Some(p) = self.annotation_pending.as_ref().filter(|p| p.picking) else { return Ok(()) };
        let fresh: Vec<ObjectId> = self.selected_ordered().into_iter().filter(|id| !p.picked.contains(id)).collect();
        for id in fresh {
            if let Err(error) = self.take_annotation_curve(id) {
                self.clear_selection();
                return Err(error);
            }
            if self.annotation_pending.as_ref().is_none_or(|p| !p.picking) { break; }
        }
        Ok(())
    }
    fn take_annotation_curve(&mut self, id: ObjectId) -> Result<()> {
        let curves = super::measure::selected_curves(self.document(), &[id])?;
        let first = match self.annotation_pending.as_ref().and_then(|p| p.picked.first()) {
            Some(first) => Some(super::measure::selected_curves(self.document(), &[*first])?),
            None => None,
        };
        let Some(p) = self.annotation_pending.as_mut() else { return Ok(()) };
        let ends = |c: &Curve| match c { Curve::Line { start, end, .. } => Some([*start, *end]), _ => None };
        let record = &mut p.record;
        match (record.kind, curves.first()) {
            (Kind::Radius | Kind::Diameter, Some(Curve::Circle { center, x, y, radius, .. })) => {
                (record.x, record.y) = (*x, *y);
                record.points = vec![*center, along(*center, *x, *radius)];
            }
            (Kind::Radius | Kind::Diameter, _) => return Err(Error::Invalid("a radius or diameter needs a circle or an arc")),
            (_, Some(Curve::Circle { center, x, y, domain, angle_domain, .. })) if p.picked.is_empty() => {
                let [from, to] = angle_domain.unwrap_or(*domain);
                let sweep = (to - from).abs();
                if sweep > std::f64::consts::PI + 1e-9 {
                    return Err(Error::Invalid("this arc is longer than half a circle: use Points"));
                }
                let at = |t: f64| along(along([0.; 3], *x, t.cos()), *y, t.sin());
                (record.x, record.y) = (*x, *y);
                record.points = vec![*center];
                p.lines = Some([*center, at(from), at(to)]);
            }
            (_, Some(line)) => {
                let line = ends(line).ok_or(Error::Invalid("an angle needs an arc or two straight lines"))?;
                let Some(first) = first.as_ref().and_then(|c| c.first()).and_then(ends) else {
                    p.picked.push(id);
                    return Ok(());
                };
                let l = crossing(first, line)?;
                // Drawn in the plane of the two lines, read from the side the CPlane faces.
                let (x, y) = (record.x, record.y);
                let n = cross(l[1], l[2]);
                let n = if dot(n, cross(x, y)) < 0.0 { n.map(|v| -v) } else { n };
                let n = unit(n).ok_or(Error::Invalid("the lines are parallel: they make no angle"))?;
                let flat = |v: Point3| unit(along(v, n, -dot(v, n)));
                record.x = flat(x).filter(|_| dot(x, n).abs() < 0.9).or_else(|| flat(cross(y, n))).unwrap_or(l[1]);
                record.y = cross(n, record.x);
                p.lines = Some(l);
            }
            _ => return Err(Error::Invalid("select a curve")),
        }
        p.picking = false;
        self.clear_selection();
        Ok(())
    }
    /// Dimension text back to the middle of the dimension line, for every selected dimension.
    fn recenter_dimensions(&mut self) -> Result<()> {
        let limits = self.coordinator.limits();
        let document = self.document();
        let mut mutations = Vec::new();
        for id in self.selected_ordered() {
            let entity = &document.entities[&id];
            if !entity.extensions.contains_key(SLOT) { continue; }
            let mut record = Annotation::read(entity)?;
            if matches!(record.kind, Kind::Text | Kind::Leader) { continue; }
            if !document.permissions(id, false)?.editable { return Err(Error::Permission("annotation edit")); }
            record.text_point = record.layout(limits)?.center;
            let source = document.stamp(id)?;
            let mut extensions = entity.extensions.clone();
            extensions.insert(SLOT.into(), record.extension(limits)?);
            mutations.push(Mutation::Geometry { source, geometry: record.geometry(limits)? });
            mutations.push(Mutation::Extensions { source, extensions });
        }
        if mutations.is_empty() { return Err(Error::Invalid("select dimensions to recenter")); }
        self.commit_utility_mutations("Recenter Dimension Text", mutations)?;
        self.events.emit(crate::command_events::EventKind::Finished, FEATURES[12], "text recentered",
            Some(crate::command_events::EventOutcome::Committed));
        Ok(())
    }
    fn commit_annotation_edit(
        &mut self,
        feature: &'static str,
        source: SourceStamp,
        record: Annotation,
    ) -> Result<()> {
        self.document().resolve(&source)?;
        let geometry = record.geometry(self.coordinator.limits())?;
        let extension = record.extension(self.coordinator.limits())?;
        let mut extensions = self.document().entities[&source.object].extensions.clone();
        extensions.insert(SLOT.into(), extension);
        self.commit_utility_mutations(
            "Edit Annotation",
            vec![
                Mutation::Geometry { source, geometry },
                Mutation::Extensions { source, extensions },
            ],
        )?;
        self.events.emit(
            crate::command_events::EventKind::Finished,
            feature,
            "annotation edited",
            Some(crate::command_events::EventOutcome::Committed),
        );
        Ok(())
    }
    /// Give the drawing's dimensions one style, as a single Undo step. Text
    /// blocks and leaders keep their own size. Returns how many changed.
    pub(crate) fn restyle_dimensions(&mut self, style: &om9_core::annotation::Style) -> Result<usize> {
        style.validate()?;
        let limits = self.coordinator.limits();
        let document = self.document();
        let mut mutations = Vec::new();
        for entity in document.entities.values().filter(|entity| entity.extensions.contains_key(SLOT)) {
            let mut record = Annotation::read(entity)?;
            if matches!(record.kind, Kind::Text | Kind::Leader) || (om9_core::annotation::Style { model: style.model, ..record.style.clone() }) == *style
                || !document.permissions(entity.id, false)?.editable { continue; }
            let model = record.style.model;
            record.style = style.clone();
            record.style.model = model;
            let source = document.stamp(entity.id)?;
            let mut extensions = entity.extensions.clone();
            extensions.insert(SLOT.into(), record.extension(limits)?);
            mutations.push(Mutation::Geometry { source, geometry: record.geometry(limits)? });
            mutations.push(Mutation::Extensions { source, extensions });
        }
        let count = mutations.len() / 2;
        if count > 0 { self.commit_utility_mutations("Dimension Style", mutations)?; }
        Ok(count)
    }
    fn finish_annotation(&mut self, p: &Pending, record: Annotation) -> Result<()> {
        if let Some(source) = p.source {
            return self.commit_annotation_edit(p.feature, source, record);
        }
        if p.feature == FEATURES[11] {
            self.set_annotation_style(om9_core::annotation::Style { model: None, ..record.style })?;
            self.events.emit(
                crate::command_events::EventKind::Finished,
                p.feature,
                "session dimension defaults updated",
                Some(crate::command_events::EventOutcome::Committed),
            );
            return Ok(());
        }
        let geometry = record.geometry(self.coordinator.limits())?;
        let extension = record.extension(self.coordinator.limits())?;
        let mut entity = Entity::new("Annotation", geometry, self.document().current_layer);
        entity.extensions.insert(SLOT.into(), extension);
        self.commit_entity(p.feature, "Annotation", entity)
    }
    pub fn accept_annotation_point(&mut self, point: Point3) -> Result<()> {
        let mut p = self
            .annotation_pending
            .take()
            .ok_or(Error::Missing("annotation run"))?;
        if p.editing() || p.text_stage() {
            self.annotation_pending = Some(p);
            return Err(Error::Invalid("annotation expects text/options"));
        }
        if p.picking {
            self.annotation_pending = Some(p);
            return Err(Error::Invalid("select a curve for this dimension"));
        }
        if p.turning {
            match p.turn_from {
                None => p.turn_from = Some(point),
                Some(from) => {
                    let d = sub(point, from);
                    let (x, y) = (dot(d, p.record.x), dot(d, p.record.y));
                    if x.hypot(y) < 1e-9 {
                        self.annotation_pending = Some(p);
                        return Err(Error::Invalid("the two points of the angle are the same"));
                    }
                    p.record.rotation_degrees = y.atan2(x).to_degrees();
                    p.turning = false;
                }
            }
            self.annotation_pending = Some(p);
            return Ok(());
        }
        p.points.push(point);
        if p.points.len() < p.expected() {
            self.annotation_pending = Some(p);
            return Ok(());
        }
        let record = centred(p.candidate(&p.points), self.coordinator.limits());
        if record.kind == Kind::Text {
            p.record = record;
            self.annotation_pending = Some(p);
            return Ok(());
        }
        match self.finish_annotation(&p, record) {
            Ok(()) => {
                if p.chain && p.linear() {
                    // The same dimension line, from the last point on.
                    p.chained = Some(*p.chained.as_ref().unwrap_or(&p.points[p.points.len() - 1]));
                    p.points = vec![p.points[1]];
                    self.annotation_pending = Some(p);
                }
                Ok(())
            }
            Err(e) => {
                p.points.pop();
                self.annotation_pending = Some(p);
                Err(e)
            }
        }
    }
    pub fn submit_annotation_text(&mut self, text: &str) -> Option<Result<()>> {
        let mut p = self.annotation_pending.take()?;
        if text.eq_ignore_ascii_case("cancel") || text.eq_ignore_ascii_case("esc") {
            self.events.emit(
                crate::command_events::EventKind::Finished,
                p.feature,
                "cancelled",
                Some(crate::command_events::EventOutcome::Cancelled),
            );
            return Some(Ok(()));
        }
        let result = (|| {
            if p.text_stage() {
                if text.trim().is_empty() {
                    return Err(Error::Invalid("empty annotation text"));
                }
                let mut r = p.record.clone();
                r.text = Some(text.to_owned());
                self.finish_annotation(&p, r)?;
                return Ok(true);
            }
            if p.record.kind == Kind::Leader && text.trim().is_empty() && !p.editing() {
                if p.points.len() < 2 { return Err(Error::Invalid("a leader needs at least two points")); }
                p.record = p.candidate(&p.points);
                return Ok(false);
            }
            if text.trim().is_empty() && p.chained.is_some() { return Ok(true); }
            if text.eq_ignore_ascii_case("undo") && !p.points.is_empty() && p.chained.is_none() {
                p.points.pop();
                return Ok(false);
            }
            if text.eq_ignore_ascii_case("points") && p.picking && p.record.kind == Kind::Angular {
                p.picking = false;
                return Ok(false);
            }
            if p.turning && let Ok(angle) = super::transform::parse_number(text) {
                if !angle.is_finite() { return Err(Error::Invalid("dimension angle")); }
                p.record.rotation_degrees = angle;
                p.turning = false;
                return Ok(false);
            }
            if p.picking && !text.contains('=') {
                return Err(Error::Invalid("select a curve for this dimension"));
            }
            if text.trim().is_empty() && p.editing() {
                self.finish_annotation(&p, p.record.clone())?;
                return Ok(true);
            }
            if let Some((key, value)) = text.split_once('=') {
                let mut r = p.record.clone();
                match key.to_ascii_lowercase().as_str() {
                    "continue" if p.linear() && !p.editing() => {
                        p.chain = matches!(value.to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "on");
                        return Ok(false);
                    }
                    "height" => r.style.height_mm = super::transform::parse_number(value)?,
                    "arrow" => r.style.arrow_mm = super::transform::parse_number(value)?,
                    "scale" => r.style.scale = super::transform::parse_number(value)?,
                    "precision" => {
                        r.style.precision = value
                            .parse()
                            .map_err(|_| Error::Invalid("dimension precision 0..8"))?
                    }
                    "units" => {
                        use om9_core::geometry::Unit;
                        r.style.unit = match value.to_ascii_lowercase().as_str() {
                            "drawing" | "document" => None,
                            "mm" | "millimeters" => Some(Unit::Millimeter),
                            "cm" | "centimeters" => Some(Unit::Centimeter),
                            "in" | "inch" | "inches" => Some(Unit::Inch),
                            _ => return Err(Error::Invalid("dimension units: Drawing, mm, cm or in")),
                        }
                    }
                    "showunits" => r.style.hide_unit = !matches!(value.to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "on"),
                    "angle" => { r.rotation_degrees = super::transform::parse_number(value)?; p.turning = false; }
                    "text" => {
                        r.text = if value.eq_ignore_ascii_case("auto") {
                            None
                        } else {
                            Some(value.into())
                        }
                    }
                    "position" | "point1" | "point2" | "point3" => {
                        let input = om9_core::coords::parse_input(value, p.unit)?;
                        let mut point =
                            om9_core::coords::resolve_with_base(input, Some(&p.plane), None)?.xyz();
                        if let Some(source) = p.source {
                            point = om9_core::top11::inverse_affine(
                                self.document().entities[&source.object].placement,
                            )?
                            .point(point)?;
                        }
                        if key.eq_ignore_ascii_case("position") {
                            r.text_point = point;
                        } else {
                            let i = key[5..].parse::<usize>().unwrap() - 1;
                            let dest = r
                                .points
                                .get_mut(i)
                                .ok_or(Error::Invalid("dimension witness index"))?;
                            *dest = point;
                        }
                    }
                    _ => return Err(Error::Invalid("annotation option")),
                }
                r.style.validate()?;
                if !r.rotation_degrees.is_finite() {
                    return Err(Error::Invalid("dimension angle"));
                }
                p.record = r;
                return Ok(false);
            }
            if p.editing() {
                return Err(Error::Invalid("use annotation option=value or Enter"));
            }
            let point = om9_core::coords::resolve_with_base(
                om9_core::coords::parse_input(text, p.unit)?,
                Some(&p.plane),
                self.relative_base(),
            )?
            .xyz();
            self.annotation_pending = Some(p.clone());
            self.accept_annotation_point(point)?;
            Ok(true)
        })();
        match result {
            Ok(true) => Some(Ok(())),
            Ok(false) => {
                self.annotation_pending = Some(p);
                Some(Ok(()))
            }
            Err(e) => {
                self.annotation_pending = Some(p);
                Some(Err(e))
            }
        }
    }
    /// The text and its height while Text Block or Edit Text asks for them.
    pub fn annotation_text_block(&self) -> Option<(String, f64)> {
        let p = self.annotation_pending.as_ref().filter(|p| p.text_block())?;
        Some((p.record.text.clone().unwrap_or_default(), p.record.style.height_mm))
    }
    pub fn finish_annotation_text(&mut self, text: &str, height_mm: f64) -> Result<()> {
        let p = self.annotation_pending.as_mut().ok_or(Error::Missing("annotation"))?;
        let mut style = p.record.style.clone();
        style.height_mm = height_mm;
        style.validate()?;
        p.record.style = style;
        self.submit_annotation_text(text).unwrap_or(Ok(()))
    }
    pub fn annotation_option_tokens(&self) -> Vec<(&'static str, &'static str)> {
        let Some(p) = &self.annotation_pending else {
            return vec![];
        };
        if p.text_stage() {
            return vec![("Cancel", "Cancel")];
        }
        let mut result = Vec::new();
        if p.picking && p.record.kind == Kind::Angular { result.push(("Points", "Points")); }
        if !p.editing() && p.linear() {
            result.push(if p.chain { ("Continue=Yes", "Continue=No") } else { ("Continue=No", "Continue=Yes") });
        }
        if !p.editing() && !p.points.is_empty() && p.chained.is_none() { result.push(("Undo", "Undo")); }
        result.extend([
            ("Height=", "Height="),
            ("Arrow=", "Arrow="),
            ("Precision=", "Precision="),
            ("Scale=", "Scale="),
        ]);
        if !matches!(p.record.kind, Kind::Text | Kind::Leader) || p.feature == FEATURES[11] {
            use om9_core::geometry::Unit;
            result.push(match p.record.style.unit {
                None => ("Units=Drawing", "Units=mm"),
                Some(Unit::Millimeter) => ("Units=mm", "Units=cm"),
                Some(Unit::Centimeter) => ("Units=cm", "Units=in"),
                Some(_) => ("Units=in", "Units=Drawing"),
            });
            result.push(if p.record.style.hide_unit { ("ShowUnits=No", "ShowUnits=Yes") } else { ("ShowUnits=Yes", "ShowUnits=No") });
        }
        if p.record.kind == Kind::Rotated {
            result.push(("Angle=", "Angle="));
        }
        if p.editing() && p.feature != FEATURES[11] {
            result.extend([
                ("Text=", "Text="),
                ("Position=", "Position="),
                ("Point1=", "Point1="),
                ("Point2=", "Point2="),
            ]);
            if p.record.kind == Kind::Angular {
                result.push(("Point3=", "Point3="));
            }
        }
        result.push(("Cancel", "Cancel"));
        result
    }
    pub fn annotation_preview(
        &self,
        point: Point3,
    ) -> Result<Option<(Annotation, om9_core::annotation::Layout)>> {
        let Some(p) = &self.annotation_pending else {
            return Ok(None);
        };
        let mut points = p.points.clone();
        if !p.editing() && !p.text_stage() {
            if p.picking || p.turning { return Ok(None); }
            points.push(point);
            if points.len() != p.expected() && (p.record.kind != Kind::Leader || points.len() < 2) {
                return Ok(None);
            }
        }
        let mut r = if p.editing() || p.text_stage() {
            p.record.clone()
        } else {
            centred(p.candidate(&points), self.coordinator.limits())
        };
        if matches!(r.kind, Kind::Text | Kind::Leader) && r.text.is_none() {
            r.text = Some("Text".into());
        }
        if let Some(source) = p.source {
            r = r.placed(self.document().entities[&source.object].placement)?;
        }
        let layout = r.layout(self.coordinator.limits())?;
        Ok(Some((r, layout)))
    }
}
