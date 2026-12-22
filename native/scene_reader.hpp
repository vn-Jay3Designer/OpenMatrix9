// SPDX-License-Identifier: LGPL-2.1-or-later
// Tolerant reader for File > Open / Import of Rhino archives of any version.
//
// The strict inventory in native_exchange.cpp accepts only complete Rhino 5
// archives, because it guarantees that every record can be written back. Open
// has another contract: show everything that can be shown, in millimetres, and
// count what was left out. Nothing here is a save or round-trip guarantee.
//
// Output is a private file: the magic, then records of
//   u32 json bytes, json, u64 blob bytes, blob
// in native byte order, closed by an "end" record. Mesh and solid data are in
// the blob so that large files are not expanded into JSON.
constexpr char scene_magic[] = "OM9SCN01";

class SceneOutput {
public:
  explicit SceneOutput(const std::filesystem::path& path) : file_(path) { raw(scene_magic, 8); }
  void record(const J& value, const std::vector<unsigned char>& blob = {}) {
    const std::string text = value.dump(-1, ' ', false, J::error_handler_t::replace);
    require(text.size() <= std::numeric_limits<uint32_t>::max(), "scene record size");
    const auto header = static_cast<uint32_t>(text.size());
    const auto bytes = static_cast<uint64_t>(blob.size());
    raw(&header, sizeof(header)); raw(text.data(), text.size());
    raw(&bytes, sizeof(bytes)); raw(blob.data(), blob.size());
  }
  void finish() {
    require(std::fflush(file_.value) == 0, "scene output flush");
    file_.complete = true;
  }
private:
  void raw(const void* data, size_t size) {
    require(size == 0 || std::fwrite(data, 1, size, file_.value) == size, "scene output write");
  }
  PrivateFile file_;
};

template <class T> void append_blob(std::vector<unsigned char>& blob, const T* data, size_t count) {
  if (count == 0) return;
  const auto* bytes = reinterpret_cast<const unsigned char*>(data);
  blob.insert(blob.end(), bytes, bytes + count * sizeof(T));
}

// Vertices f64x3, faces u32x4 (the last index repeats for triangles), normals
// f32x3 and colors u8x4, with vertices scaled to millimetres. Broken faces are dropped.
J mesh_blob(const ON_Mesh& mesh, std::vector<unsigned char>& blob, double scale = 1.0) {
  const int count = mesh.VertexCount();
  if (count <= 0 || mesh.FaceCount() <= 0) return nullptr;
  std::vector<double> points; points.reserve(static_cast<size_t>(count) * 3);
  for (int i = 0; i < count; ++i) {
    const ON_3dPoint p = mesh.Vertex(i);
    if (!p.IsValid()) return nullptr;
    for (const double value : {p.x, p.y, p.z}) points.push_back(scale_coordinate(value, scale));
  }
  std::vector<uint32_t> faces; faces.reserve(static_cast<size_t>(mesh.FaceCount()) * 4);
  size_t dropped = 0;
  for (int i = 0; i < mesh.m_F.Count(); ++i) {
    std::array<uint32_t, 4> corners{}; size_t used = 0; bool inside = true;
    for (int c = 0; c < 4; ++c) {
      const int vi = mesh.m_F[i].vi[c];
      if (vi < 0 || vi >= count) { inside = false; break; }
      const auto index = static_cast<uint32_t>(vi);
      if (std::find(corners.begin(), corners.begin() + static_cast<std::ptrdiff_t>(used), index) == corners.begin() + static_cast<std::ptrdiff_t>(used))
        corners[used++] = index;
    }
    if (!inside || used < 3) { ++dropped; continue; }
    if (used == 3) corners[3] = corners[2];
    faces.insert(faces.end(), corners.begin(), corners.end());
  }
  if (faces.empty()) return nullptr;
  std::vector<float> normals;
  if (mesh.m_N.Count() == count) {
    normals.reserve(static_cast<size_t>(count) * 3);
    for (int i = 0; i < count; ++i) {
      ON_3fVector n = mesh.m_N[i];
      if (!n.IsValid() || !n.Unitize()) { normals.clear(); break; }
      normals.push_back(n.x); normals.push_back(n.y); normals.push_back(n.z);
    }
  }
  std::vector<unsigned char> colors;
  if (mesh.m_C.Count() == count) {
    colors.reserve(static_cast<size_t>(count) * 4);
    for (int i = 0; i < count; ++i) {
      const ON_Color c = mesh.m_C[i];
      colors.push_back(static_cast<unsigned char>(c.Red())); colors.push_back(static_cast<unsigned char>(c.Green()));
      colors.push_back(static_cast<unsigned char>(c.Blue())); colors.push_back(static_cast<unsigned char>(255 - c.Alpha()));
    }
  }
  append_blob(blob, points.data(), points.size()); append_blob(blob, faces.data(), faces.size());
  append_blob(blob, normals.data(), normals.size()); append_blob(blob, colors.data(), colors.size());
  return J{{"vertices", count}, {"faces", faces.size() / 4}, {"normals", !normals.empty()}, {"colors", !colors.empty()}, {"dropped_faces", dropped}};
}

J scene_curve(const ON_Curve& curve, size_t depth);
J scene_nurbs_curve(const ON_Curve& curve) {
  std::unique_ptr<ON_NurbsCurve> nurbs(curve.NurbsCurve());
  require(nurbs != nullptr, "curve without NURBS form");
  if (nurbs->Dimension() != 3) require(nurbs->ChangeDimension(3), "curve dimension");
  nurbs->SetUserString(L"org.openmatrix9.periodic_outer_knots.v1", nullptr);
  if (!nurbs->IsPeriodic()) nurbs->ClampEnd(2);
  return curve_inventory(*nurbs);
}
J scene_curve(const ON_Curve& curve, size_t depth) {
  require(depth <= max_depth, "curve depth");
  if (const auto* line = ON_PolylineCurve::Cast(&curve)) {
    require(line->PointCount() >= 2, "polyline points");
    J segments = J::array();
    ON_3dPoint start = line->m_pline[0];
    for (int i = 1; i < line->PointCount(); ++i) {
      const ON_3dPoint end = line->m_pline[i];
      if (start == end) continue;
      segments.push_back(J{{"Line", {{"start", point_json(start)}, {"end", point_json(end)}, {"domain", J::array({0.0, 1.0})}}}});
      start = end;
    }
    require(!segments.empty(), "polyline without length");
    if (segments.size() == 1) return segments[0];
    return J{{"Polycurve", {{"segments", std::move(segments)}, {"reversed", false}}}};
  }
  if (const auto* poly = ON_PolyCurve::Cast(&curve)) {
    J segments = J::array();
    for (int i = 0; i < poly->Count(); ++i) {
      const ON_Curve* segment = poly->SegmentCurve(i);
      if (!segment) continue;
      const J value = scene_curve(*segment, depth + 1);
      // OM9 keeps one level of segments; Rhino may nest them.
      if (value.contains("Polycurve")) for (const auto& inner : value["Polycurve"]["segments"]) segments.push_back(inner);
      else segments.push_back(value);
    }
    require(!segments.empty(), "polycurve without segments");
    if (segments.size() == 1) return segments[0];
    return J{{"Polycurve", {{"segments", std::move(segments)}, {"reversed", false}}}};
  }
  if (ON_LineCurve::Cast(&curve) || ON_ArcCurve::Cast(&curve)) {
    try { return curve_inventory(curve); } catch (const std::runtime_error&) {}
  }
  return scene_nurbs_curve(curve);
}

class SceneReader {
public:
  SceneReader(ONX_Model& model, SceneOutput& output) : model_(model), output_(output) {}

  void run(int version, size_t warnings) {
    const auto& units = model_.m_settings.m_ModelUnitsAndTolerances;
    const auto system = units.m_unit_system.UnitSystem();
    known_units_ = system != ON::LengthUnitSystem::None && system != ON::LengthUnitSystem::Unset;
    const double factor = known_units_ ? ON::UnitScale(units.m_unit_system, ON_UnitSystem(ON::LengthUnitSystem::Millimeters)) : 1.0;
    if (std::isfinite(factor) && factor > 0) scale_ = factor; else known_units_ = false;
    J header{{"record", "header"}, {"version", version}, {"millimeters_per_unit", scale_}, {"units_known", known_units_},
      {"unit_name", native_text(units.m_unit_system.UnitSystemName())}, {"read_warnings", warnings}};
    const double tolerance = units.m_absolute_tolerance * scale_, angle = units.m_angle_tolerance;
    if (std::isfinite(tolerance) && tolerance > 0) header["tolerance_mm"] = tolerance;
    if (std::isfinite(angle) && angle > 0) header["angle_tolerance"] = angle;
    output_.record(header);
    layers(); line_patterns(); groups(); definitions(); objects();
    J skipped = J::object();
    for (const auto& [reason, count] : skipped_) skipped[reason] = count;
    output_.record(J{{"record", "end"}, {"skipped", skipped}});
  }

private:
  static double positive(double value) { return std::isfinite(value) && value > 0 ? value : 0; }
  J pattern_id(int index) const {
    if (index < 0) return nullptr;
    const auto* pattern = ON_Linetype::Cast(model_.LinePatternFromIndex(index).ModelComponent());
    return pattern ? nullable_id(pattern->Id()) : J(nullptr);
  }
  void layers() {
    ONX_ModelComponentIterator items(model_, Type::Layer);
    for (const auto* item = items.FirstComponent(); item; item = items.NextComponent()) {
      const auto* layer = ON_Layer::Cast(item); if (!layer) continue;
      const bool child = ON_UuidIsNotNil(layer->ParentLayerId());
      output_.record(J{{"record", "layer"}, {"id", id_string(layer->Id())}, {"parent", nullable_id(layer->ParentLayerId())},
        {"name", native_text(layer->Name())}, {"visible", child ? layer->PersistentVisibility() : layer->IsVisible()},
        {"locked", child ? layer->PersistentLocking() : layer->IsLocked()}, {"color", color_json(layer->Color())},
        {"pattern", pattern_id(layer->LinetypeIndex())}, {"order", layer->Index()},
        {"current", layer->Index() == model_.m_settings.CurrentLayerIndex()}});
    }
  }
  void line_patterns() {
    ONX_ModelComponentIterator items(model_, Type::LinePattern);
    for (const auto* item = items.FirstComponent(); item; item = items.NextComponent()) {
      const auto* pattern = ON_Linetype::Cast(item); if (!pattern) continue;
      J segments = J::array();
      for (int i = 0; i < pattern->SegmentCount(); ++i) {
        const auto segment = pattern->Segment(i);
        if (std::isfinite(segment.m_length) && segment.m_length >= 0)
          segments.push_back(J::array({segment.m_length, segment.m_seg_type == ON_LinetypeSegment::eSegType::stSpace ? 2 : 1}));
      }
      output_.record(J{{"record", "pattern"}, {"id", id_string(pattern->Id())}, {"name", native_text(pattern->Name())}, {"segments", segments}});
    }
  }
  void groups() {
    ONX_ModelComponentIterator items(model_, Type::Group);
    for (const auto* item = items.FirstComponent(); item; item = items.NextComponent())
      output_.record(J{{"record", "group"}, {"index", item->Index()}, {"name", native_text(item->Name())}});
  }
  void definitions() {
    ONX_ModelComponentIterator items(model_, Type::InstanceDefinition);
    for (const auto* item = items.FirstComponent(); item; item = items.NextComponent()) {
      const auto* definition = ON_InstanceDefinition::Cast(item); if (!definition) continue;
      J members = J::array(); const auto& ids = definition->InstanceGeometryIdList();
      for (int i = 0; i < ids.Count(); ++i) members.push_back(id_string(ids[i]));
      output_.record(J{{"record", "definition"}, {"id", id_string(definition->Id())}, {"name", native_text(definition->Name())}, {"members", members}});
    }
  }
  J attributes(const ON_3dmObjectAttributes& a) const {
    J color = nullptr;
    if (a.ColorSource() == ON::color_from_object) color = color_json(a.m_color);
    else if (a.ColorSource() == ON::color_from_material) {
      const auto* material = ON_Material::Cast(model_.RenderMaterialFromAttributes(a).ModelComponent());
      if (material) color = color_json(material->Diffuse());
    }
    // Opaque display colors: Rhino's object color carries no usable alpha.
    if (!color.is_null()) color[3] = 255;
    J groups = J::array(); const int* list = a.GroupList();
    for (int i = 0; list && i < a.GroupCount(); ++i) groups.push_back(list[i]);
    const auto* layer = ON_Layer::Cast(model_.LayerFromIndex(a.m_layer_index).ModelComponent());
    return J{{"id", id_string(a.m_uuid)}, {"name", native_text(a.m_name)}, {"layer", layer ? nullable_id(layer->Id()) : J(nullptr)},
      {"hidden", !a.IsVisible() || a.Mode() == ON::hidden_object}, {"locked", a.Mode() == ON::locked_object},
      {"member", a.IsInstanceDefinitionObject()}, {"isocurves", a.m_wire_density >= 0}, {"color", color}, {"groups", groups},
      {"pattern", a.LinetypeSource() == ON::linetype_from_object ? pattern_id(a.m_linetype_index) : J(nullptr)}};
  }
  void objects() {
    ONX_ModelComponentIterator items(model_, Type::ModelGeometry);
    for (const auto* item = items.FirstComponent(); item; item = items.NextComponent()) {
      operation_record = "scene object " + id_string(item->Id());
      const auto* object = ON_ModelGeometryComponent::Cast(item);
      const ON_Geometry* source = object ? object->Geometry(nullptr) : nullptr;
      const ON_3dmObjectAttributes* a = object ? object->Attributes(nullptr) : nullptr;
      if (!source || !a) { ++skipped_["unreadable"]; continue; }
      if (a->m_space == ON::page_space) { ++skipped_["layout"]; continue; }
      J record = attributes(*a);
      if (record["id"] == id_string(ON_nil_uuid)) record["id"] = id_string(item->Id());
      record["record"] = "object"; record["source"] = kind(*source);
      try { object_geometry(*source, record); }
      catch (const std::bad_alloc&) { throw; }
      catch (const std::exception&) { ++skipped_["unreadable"]; }
    }
    ONX_ModelComponentIterator lights(model_, Type::RenderLight);
    for (const auto* item = lights.FirstComponent(); item; item = lights.NextComponent()) ++skipped_["light"];
  }
  // Emits exactly one record, or counts the object as skipped.
  void object_geometry(const ON_Geometry& source, J& record) {
    if (ON_Annotation::Cast(&source) || ON_TextDot::Cast(&source)) { ++skipped_["annotation"]; return; }
    if (ON_DetailView::Cast(&source) || ON_ClippingPlaneSurface::Cast(&source)) { ++skipped_["view"]; return; }
    if (ON_Light::Cast(&source)) { ++skipped_["light"]; return; }
    if (const auto* instance = ON_InstanceRef::Cast(&source)) {
      ON_Xform x = instance->m_xform;
      for (int i = 0; i < 3; ++i) x[i][3] *= scale_;
      record["type"] = "instance"; record["definition"] = id_string(instance->m_instance_definition_uuid);
      record["transform"] = matrix_json(x); output_.record(record); return;
    }
    // The model is not used after this pass, so a scaled private copy is made
    // only when the file is not already in millimetres.
    const ON_Geometry* geometry = &source;
    std::unique_ptr<ON_Geometry> scaled;
    const auto resize = [&](const ON_Geometry& value) -> const ON_Geometry* {
      if (scale_ == 1.0) return &value;
      scaled.reset(value.Duplicate());
      require(scaled && scaled->Transform(ON_Xform::DiagonalTransformation(scale_)), "object unit scale");
      return scaled.get();
    };
    if (const auto* extrusion = ON_Extrusion::Cast(geometry)) {
      std::unique_ptr<ON_Brep> form(extrusion->BrepForm(nullptr, true));
      const ON_Mesh* cached = nullptr;
      for (const auto type : {ON::render_mesh, ON::any_mesh}) if (!cached) cached = extrusion->m_mesh_cache.Mesh(type);
      if (form) { solid(*ON_Brep::Cast(resize(*form)), cached, record); return; }
      require(cached != nullptr, "extrusion without a solid form");
      mesh(*cached, record, scale_); return;
    }
    if (const auto* brep = ON_Brep::Cast(geometry)) { solid(*ON_Brep::Cast(resize(*brep)), nullptr, record); return; }
    if (const auto* subd = ON_SubD::Cast(geometry)) { subdivision(*subd, record); return; }
    if (const auto* value = ON_Mesh::Cast(geometry)) { mesh(*value, record, scale_); return; }
    if (const auto* curve = ON_Curve::Cast(geometry)) {
      const auto* sized = ON_Curve::Cast(resize(*curve));
      J value;
      try { value = scene_curve(*sized, 0); } catch (const std::runtime_error&) { value = scene_nurbs_curve(*sized); }
      record["type"] = "geometry"; record["geometry"] = J{{"Curve", std::move(value)}}; output_.record(record); return;
    }
    if (const auto* surface = ON_Surface::Cast(geometry)) {
      const auto* sized = ON_Surface::Cast(resize(*surface));
      if (ON_NurbsSurface::Cast(sized)) {
        try { record["geometry"] = geometry_inventory(*sized); record["type"] = "geometry"; output_.record(record); return; }
        catch (const std::runtime_error&) { record.erase("geometry"); }
      }
      std::unique_ptr<ON_Brep> form(sized->BrepForm(nullptr)); require(form != nullptr, "surface form");
      solid(*form, nullptr, record); return;
    }
    if (const auto* cloud = ON_PointCloud::Cast(geometry)) { points(*ON_PointCloud::Cast(resize(*cloud)), record); return; }
    if (ON_Point::Cast(geometry) || ON_Hatch::Cast(geometry)) {
      record["geometry"] = geometry_inventory(*resize(*geometry)); record["type"] = "geometry"; output_.record(record); return;
    }
    ++skipped_["other"];
  }
  // Largest distance between an edge and the ends of the trims that use it.
  static double measured_gap(const ON_Brep& brep, const ON_BrepEdge& edge) {
    double gap = 0.0;
    for (int i = 0; i < edge.m_ti.Count(); ++i) {
      const ON_BrepTrim* trim = brep.Trim(edge.m_ti[i]);
      const ON_BrepFace* face = trim ? trim->Face() : nullptr;
      if (!face) continue;
      for (const bool end : {false, true}) {
        const ON_3dPoint uv = end ? trim->PointAtEnd() : trim->PointAtStart();
        const double distance = face->PointAt(uv.x, uv.y).DistanceTo(end != trim->m_bRev3d ? edge.PointAtEnd() : edge.PointAtStart());
        if (std::isfinite(distance)) gap = std::max(gap, distance);
      }
    }
    return gap * 1.01;
  }
  void solid(const ON_Brep& source, const ON_Mesh* cached, J& record) {
    ON_Brep brep(source);
    ON_Mesh display;
    bool complete = brep.m_F.Count() > 0;
    for (int i = 0; complete && i < brep.m_F.Count(); ++i) {
      const ON_Mesh* part = brep.m_F[i].Mesh(ON::render_mesh);
      if (!part) part = brep.m_F[i].Mesh(ON::any_mesh);
      if (part && part->FaceCount() > 0) display.Append(*part); else complete = false;
    }
    std::vector<unsigned char> blob, mesh_bytes; J mesh_info = nullptr;
    if (complete) mesh_info = mesh_blob(display, mesh_bytes);
    else if (cached) mesh_info = mesh_blob(*cached, mesh_bytes, scale_);
    brep.DestroyMesh(ON::any_mesh);
    size_t payload = 0;
    if (!brep.IsValid()) {
      // Old writers left derived data out of date; the geometry itself is fine.
      brep.Compact(); brep.SetTrimIsoFlags(); brep.SetTolerancesBoxesAndFlags(false, true, true, true, true, true, true, true);
      for (int i = 0; i < brep.m_T.Count(); ++i) {
        ON_BrepTrim& trim = brep.m_T[i];
        const ON_BrepEdge* edge = trim.Edge(); const ON_BrepFace* face = trim.Face();
        if (!edge || !face || !edge->IsClosed()) continue;
        ON_3dPoint uv, point; ON_3dVector along, du, dv;
        if (!trim.Ev1Der(trim.Domain().Min(), uv, along) || !face->Ev1Der(uv.x, uv.y, point, du, dv)) continue;
        const double same = ON_DotProduct(along.x * du + along.y * dv, edge->TangentAt(edge->Domain().Min()));
        if (same != 0.0) trim.m_bRev3d = same < 0.0;
      }
      for (int i = 0; i < brep.m_E.Count(); ++i) {
        ON_BrepEdge& edge = brep.m_E[i];
        if (!(edge.m_tolerance >= 0.0)) edge.m_tolerance = measured_gap(brep, edge);
      }
      for (int i = 0; i < brep.m_V.Count(); ++i) if (!(brep.m_V[i].m_tolerance >= 0.0)) brep.m_V[i].m_tolerance = 0.0;
    }
    if (brep.IsValid()) {
      ON_Write3dmBufferArchive archive(0, 0, 50, ON::Version());
      if (archive.WriteObject(&brep)) {
        payload = archive.SizeOfArchive();
        append_blob(blob, static_cast<const unsigned char*>(archive.Buffer()), payload);
      }
    }
    require(payload > 0 || !mesh_info.is_null(), "solid without data");
    blob.insert(blob.end(), mesh_bytes.begin(), mesh_bytes.end());
    record["type"] = "brep"; record["payload"] = payload; record["mesh"] = mesh_info; record["brep_faces"] = brep.m_F.Count();
    output_.record(record, blob);
  }
  void mesh(const ON_Mesh& source, J& record, double scale) {
    std::vector<unsigned char> blob; const J info = mesh_blob(source, blob, scale);
    require(!info.is_null(), "mesh without faces");
    record["type"] = "mesh"; record["mesh"] = info; output_.record(record, blob);
  }
  // SubD is shown as the smooth surface: subdivide, then move every vertex to
  // its limit point.
  void subdivision(const ON_SubD& source, J& record) {
    ON_SubD subd(source);
    unsigned int faces = subd.FaceCount(); int level = 0;
    while (level < 4 && faces > 0 && faces < 200000u / 4u && (level < 2 || faces < 20000u)) { faces *= 4; ++level; }
    if (level > 0) require(subd.GlobalSubdivide(static_cast<unsigned>(level)), "SubD subdivision");
    ON_Mesh display; std::map<unsigned int, int> index;
    auto vertices = subd.VertexIterator();
    for (const auto* v = vertices.FirstVertex(); v; v = vertices.NextVertex()) {
      ON_3dPoint p = v->SurfacePoint();
      if (!p.IsValid()) p = v->ControlNetPoint();
      index[v->m_id] = display.m_dV.Count(); display.m_dV.Append(p); display.m_V.Append(ON_3fPoint(p));
    }
    auto parts = subd.FaceIterator(); int written = 0;
    for (const auto* face = parts.FirstFace(); face; face = parts.NextFace()) {
      const unsigned int corners = face->EdgeCount();
      std::vector<int> ring;
      for (unsigned int i = 0; i < corners; ++i) { const auto* v = face->Vertex(i); if (v) ring.push_back(index.at(v->m_id)); }
      if (ring.size() == 4) display.SetQuad(written++, ring[0], ring[1], ring[2], ring[3]);
      else for (size_t i = 1; i + 1 < ring.size(); ++i) display.SetTriangle(written++, ring[0], ring[i], ring[i + 1]);
    }
    display.ComputeVertexNormals();
    record["subd"] = true; mesh(display, record, scale_);
  }
  void points(const ON_PointCloud& cloud, J& record) {
    const int count = cloud.m_P.Count(); require(count > 0, "empty point cloud");
    std::vector<double> values; values.reserve(static_cast<size_t>(count) * 3);
    for (int i = 0; i < count; ++i) {
      const auto p = cloud.m_P[i]; require(p.IsValid(), "point cloud value");
      values.push_back(p.x); values.push_back(p.y); values.push_back(p.z);
    }
    std::vector<unsigned char> blob; append_blob(blob, values.data(), values.size());
    const bool colors = cloud.m_C.Count() == count;
    for (int i = 0; colors && i < count; ++i) {
      const ON_Color c = cloud.m_C[i];
      const std::array<unsigned char, 4> rgba{static_cast<unsigned char>(c.Red()), static_cast<unsigned char>(c.Green()), static_cast<unsigned char>(c.Blue()), 255};
      append_blob(blob, rgba.data(), rgba.size());
    }
    record["type"] = "cloud"; record["points"] = count; record["colors"] = colors; output_.record(record, blob);
  }

  ONX_Model& model_;
  SceneOutput& output_;
  double scale_ = 1.0;
  bool known_units_ = true;
  std::map<std::string, size_t> skipped_;
};

J read_scene(const std::filesystem::path& source, const std::filesystem::path& target) {
  File input(source);
  ON_BinaryFile archive(ON::archive_mode::read3dm, input.value);
  ONX_Model model; ON_wString messages; ON_TextLog log(messages);
  const int errors = ON_GetErrorCount();
  operation_record = "read Rhino archive";
  // A damaged tail still leaves the objects read so far in the model.
  const bool complete = model.Read(archive, 0, 0, &log);
  size_t objects = 0;
  ONX_ModelComponentIterator items(model, Type::ModelGeometry);
  for (const auto* item = items.FirstComponent(); item; item = items.NextComponent()) ++objects;
  require(complete || objects > 0, "not a readable Rhino 3dm file");
  const size_t warnings = complete && archive.BadCRCCount() == 0 ? 0 : 1 + static_cast<size_t>(std::max(0, ON_GetErrorCount() - errors));
  SceneOutput output(target);
  SceneReader(model, output).run(model.m_3dm_file_version, warnings);
  output.finish();
  return J{{"complete", complete}, {"objects", objects}, {"version", model.m_3dm_file_version}};
}
