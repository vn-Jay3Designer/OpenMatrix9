// SPDX-License-Identifier: LGPL-2.1-or-later
// Tools > Metal Weights: fuse the selected solids into one body and measure it, and mesh a
// solid finely for the independent ray-cast check. Read-only: inputs are canonical BRep
// sources; nothing is written back to the document.
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>

#include <BOPAlgo_Builder.hxx>
#include <BRepAlgoAPI_BuilderAlgo.hxx>
#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepBuilderAPI_GTransform.hxx>
#include <BRepBuilderAPI_Transform.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepGProp.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <GProp_GProps.hxx>
#include <Poly_Triangulation.hxx>
#include <ShapeUpgrade_UnifySameDomain.hxx>
#include <Standard_Failure.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopLoc_Location.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <TopTools_ListOfShape.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Face.hxx>
#include <gp_GTrsf.hxx>
#include <gp_Trsf.hxx>

namespace {

TopoDS_Shape read_source(const char* source, size_t length) {
  if (!source || !length) throw std::invalid_argument("metal fuse: empty source");
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull()) throw std::invalid_argument("metal fuse: unreadable source");
  return shape;
}

// `m` is a row-major 4x4 matrix (the OM9 Transform layout, translation in column 3).
TopoDS_Shape place(const TopoDS_Shape& shape, const double* m) {
  if (!m) return shape;
  const bool identity = m[0] == 1 && m[1] == 0 && m[2] == 0 && m[3] == 0 && m[4] == 0 && m[5] == 1 &&
                        m[6] == 0 && m[7] == 0 && m[8] == 0 && m[9] == 0 && m[10] == 1 && m[11] == 0;
  if (identity) return shape;
  const double det = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) +
                     m[2] * (m[4] * m[9] - m[5] * m[8]);
  if (!std::isfinite(det) || std::fabs(det) < 1e-18) throw std::invalid_argument("metal fuse: singular placement");
  // A rigid motion (orthonormal rows, det +1) keeps the exact geometry; anything else goes
  // through the general transform.
  auto dot = [&](int a, int b) { return m[a * 4] * m[b * 4] + m[a * 4 + 1] * m[b * 4 + 1] + m[a * 4 + 2] * m[b * 4 + 2]; };
  const bool rigid = std::fabs(dot(0, 0) - 1) < 1e-12 && std::fabs(dot(1, 1) - 1) < 1e-12 &&
                     std::fabs(dot(2, 2) - 1) < 1e-12 && std::fabs(dot(0, 1)) < 1e-12 &&
                     std::fabs(dot(0, 2)) < 1e-12 && std::fabs(dot(1, 2)) < 1e-12 && det > 0;
  if (rigid) {
    gp_Trsf t;
    t.SetValues(m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8], m[9], m[10], m[11]);
    return BRepBuilderAPI_Transform(shape, t, true).Shape();
  }
  gp_GTrsf g;
  for (int r = 0; r < 3; ++r)
    for (int c = 0; c < 4; ++c) g.SetValue(r + 1, c + 1, m[r * 4 + c]);
  BRepBuilderAPI_GTransform transform(shape, g, true);
  if (!transform.IsDone()) throw std::runtime_error("metal fuse: placement failed");
  return transform.Shape();
}

double volume_of(const TopoDS_Shape& shape) {
  GProp_GProps properties;
  if (BRepGProp::VolumePropertiesGK(shape, properties, 1.0e-10, false, true) < 0.0)
    throw std::runtime_error("metal fuse: volume integration failed");
  return properties.Mass();
}

int count(const TopoDS_Shape& shape, TopAbs_ShapeEnum kind) {
  TopTools_IndexedMapOfShape map;
  TopExp::MapShapes(shape, kind, map);
  return map.Extent();
}

}  // namespace

// Fuse `n` placed solids in one General Fuse run and measure the result.
// Fuzzy values are tried in order until one yields a valid closed body.
// Returns 0 (done), 1 (bad input), 2 (every fuzzy value failed).
extern "C" int om9_occt_metal_fuse(size_t n, const char* const* sources, const size_t* lengths,
                                   const double* matrices, const double* fuzzies, size_t fuzzy_count,
                                   double* union_volume, double* sum_volume, double* used_fuzzy,
                                   int* solids, char* message, int capacity) {
  try {
    if (!n || !sources || !lengths || !union_volume || !sum_volume || !used_fuzzy || !solids)
      throw std::invalid_argument("metal fuse: missing arguments");
    TopTools_ListOfShape shapes;
    double sum = 0;
    for (size_t i = 0; i < n; ++i) {
      TopoDS_Shape shape = place(read_source(sources[i], lengths[i]), matrices ? matrices + 16 * i : nullptr);
      if (count(shape, TopAbs_SOLID) == 0) throw std::invalid_argument("metal fuse: input is not a closed solid");
      sum += std::fabs(volume_of(shape));
      shapes.Append(shape);
    }
    *sum_volume = sum;
    if (n == 1) {
      *union_volume = sum;
      *used_fuzzy = 0;
      *solids = count(shapes.First(), TopAbs_SOLID);
      return 0;
    }
    std::string last = "metal fuse failed";
    for (size_t k = 0; k < (fuzzies ? fuzzy_count : 0); ++k) {
      try {
        TopTools_ListOfShape arguments, tools;
        bool first = true;
        for (TopTools_ListIteratorOfListOfShape it(shapes); it.More(); it.Next()) {
          if (first) arguments.Append(it.Value()); else tools.Append(it.Value());
          first = false;
        }
        BRepAlgoAPI_Fuse fuse;
        fuse.SetArguments(arguments);
        fuse.SetTools(tools);
        fuse.SetFuzzyValue(fuzzies[k]);
        fuse.SetNonDestructive(true);
        fuse.SetUseOBB(true);
        fuse.SetRunParallel(true);
        fuse.Build();
        if (!fuse.IsDone() || fuse.HasErrors()) { last = "boolean union failed"; continue; }
        TopoDS_Shape result = fuse.Shape();
        ShapeUpgrade_UnifySameDomain unify(result, true, true, false);
        unify.Build();
        if (!unify.Shape().IsNull()) result = unify.Shape();
        if (result.IsNull() || count(result, TopAbs_SOLID) == 0) { last = "union has no solid"; continue; }
        if (!BRepCheck_Analyzer(result).IsValid()) { last = "union is not a valid body"; continue; }
        const double v = std::fabs(volume_of(result));
        if (!std::isfinite(v) || v <= 0) { last = "union volume is not finite"; continue; }
        *union_volume = v;
        *used_fuzzy = fuzzies[k];
        *solids = count(result, TopAbs_SOLID);
        return 0;
      } catch (const Standard_Failure& e) {
        last = e.what() ? e.what() : "OCCT failure";
      }
    }
    if (message && capacity > 0) std::snprintf(message, capacity, "%s", last.c_str());
    return 2;
  } catch (const Standard_Failure& e) {
    if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
    return 2;
  } catch (const std::exception& e) {
    if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
    return 1;
  } catch (...) {
    if (message && capacity > 0) std::snprintf(message, capacity, "unknown metal fuse failure");
    return 2;
  }
}

typedef void (*Om9MetalMeshSink)(void* context, const double* points, size_t point_count,
                                 const uint32_t* triangles, size_t triangle_count);

// Mesh one placed solid with a chordal `deflection` (mm) and emit every face's triangles in
// world coordinates, oriented outward. Returns 0, 1 (bad input) or 2 (meshing failed).
extern "C" int om9_occt_metal_mesh(const char* source, size_t length, const double* matrix, double deflection,
                                   Om9MetalMeshSink sink, void* context, char* message, int capacity) {
  try {
    if (!sink || !(deflection > 0)) throw std::invalid_argument("metal mesh: bad arguments");
    TopoDS_Shape shape = place(read_source(source, length), matrix);
    BRepMesh_IncrementalMesh mesher(shape, deflection, false, 0.2, true);
    if (!mesher.IsDone()) throw std::runtime_error("metal mesh: meshing failed");
    std::vector<double> points;
    std::vector<uint32_t> triangles;
    for (TopExp_Explorer face_it(shape, TopAbs_FACE); face_it.More(); face_it.Next()) {
      const TopoDS_Face face = TopoDS::Face(face_it.Current());
      TopLoc_Location location;
      Handle(Poly_Triangulation) mesh = BRep_Tool::Triangulation(face, location);
      if (mesh.IsNull()) throw std::runtime_error("metal mesh: a face has no triangulation");
      const gp_Trsf trsf = location.Transformation();
      const uint32_t base = static_cast<uint32_t>(points.size() / 3);
      for (int i = 1; i <= mesh->NbNodes(); ++i) {
        gp_Pnt p = mesh->Node(i).Transformed(trsf);
        points.push_back(p.X());
        points.push_back(p.Y());
        points.push_back(p.Z());
      }
      const bool reversed = face.Orientation() == TopAbs_REVERSED;
      for (int i = 1; i <= mesh->NbTriangles(); ++i) {
        int a, b, c;
        mesh->Triangle(i).Get(a, b, c);
        if (reversed) std::swap(b, c);
        triangles.push_back(base + a - 1);
        triangles.push_back(base + b - 1);
        triangles.push_back(base + c - 1);
      }
    }
    if (triangles.empty()) throw std::runtime_error("metal mesh: no triangles");
    sink(context, points.data(), points.size() / 3, triangles.data(), triangles.size() / 3);
    return 0;
  } catch (const Standard_Failure& e) {
    if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
    return 2;
  } catch (const std::exception& e) {
    if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
    return 1;
  } catch (...) {
    if (message && capacity > 0) std::snprintf(message, capacity, "unknown metal mesh failure");
    return 2;
  }
}
