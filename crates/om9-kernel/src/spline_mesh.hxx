// SPDX-License-Identifier: LGPL-2.1-or-later
// The mesh of BRepMesh_IncrementalMesh, made faster on large spline faces.
//
// OCCT finds the triangles around a new point through a grid of cells. The grid still holds the
// circles of the first triangulation, and has few cells whatever the number of points to come: on a
// spline with a few thousand knot spans most of the time went into looking through full cells. Here
// the grid is laid out again before the points are inserted. The points, their order and the
// parameters stay OCCT's own, so the mesh is the same, triangle by triangle.
#pragma once

#include <BRepAdaptor_Surface.hxx>
#include <BRepMesh_Context.hxx>
#include <BRepMesh_Delaun.hxx>
#include <BRepMesh_DelaunayBaseMeshAlgo.hxx>
#include <BRepMesh_DelaunayDeflectionControlMeshAlgo.hxx>
#include <BRepMesh_FaceDiscret.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepMesh_MeshAlgoFactory.hxx>
#include <BRepMesh_NURBSRangeSplitter.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>

#include <algorithm>
#include <optional>
#include <utility>

namespace om9_mesh {

// Knot spans from which a face gets the finer grid; smaller faces gain nothing.
constexpr int LARGE_SPLINE_KNOTS = 400;
constexpr int LARGE_SPLINE_CELLS = 32;

inline int spline_knots(const BRepAdaptor_Surface& surface) {
 return surface.GetType() == GeomAbs_BSplineSurface ? surface.NbUKnots() * surface.NbVKnots() : 0;
}

class SplineMeshAlgo
    : public BRepMesh_DelaunayDeflectionControlMeshAlgo<BRepMesh_NURBSRangeSplitter, BRepMesh_DelaunayBaseMeshAlgo> {
 using Base = BRepMesh_DelaunayDeflectionControlMeshAlgo<BRepMesh_NURBSRangeSplitter, BRepMesh_DelaunayBaseMeshAlgo>;

protected:
 void postProcessMesh(BRepMesh_Delaun& mesher, const Message_ProgressRange& range) override {
  if (spline_knots(*this->getDFace()->GetSurface()) > LARGE_SPLINE_KNOTS) {
   const std::pair<int, int> cells = this->getCellsCount(this->getStructure()->NbNodes());
   mesher.InitCirclesTool(std::max(cells.first, LARGE_SPLINE_CELLS), std::max(cells.second, LARGE_SPLINE_CELLS));
  }
  Base::postProcessMesh(mesher, range);
 }
};

class MeshAlgoFactory : public BRepMesh_MeshAlgoFactory {
public:
 occ::handle<IMeshTools_MeshAlgo> GetAlgo(const GeomAbs_SurfaceType type,
                                          const IMeshTools_Parameters& parameters) const override {
  if (type == GeomAbs_BSplineSurface) return new SplineMeshAlgo;
  return BRepMesh_MeshAlgoFactory::GetAlgo(type, parameters);
 }
};

// `mesh` becomes the mesh of `shape`. Two or more large spline faces are meshed side by side: the
// faces of a shape do not depend on each other once its edges are done.
inline void perform(std::optional<BRepMesh_IncrementalMesh>& mesh, const TopoDS_Shape& shape,
                    IMeshTools_Parameters parameters) {
 if (parameters.MeshAlgo != IMeshTools_MeshAlgoType_DEFAULT) { mesh.emplace(shape, parameters); return; }
 if (!parameters.InParallel) {
  int large = 0;
  for (TopExp_Explorer it(shape, TopAbs_FACE); it.More() && large < 2; it.Next())
   large += spline_knots(BRepAdaptor_Surface(TopoDS::Face(it.Current()), false)) > LARGE_SPLINE_KNOTS;
  parameters.InParallel = large >= 2;
 }
 mesh.emplace();
 mesh->SetShape(shape);
 mesh->ChangeParameters() = parameters;
 const occ::handle<BRepMesh_Context> context = new BRepMesh_Context(IMeshTools_MeshAlgoType_Watson);
 context->SetFaceDiscret(new BRepMesh_FaceDiscret(new MeshAlgoFactory));
 mesh->Perform(context);
}

}  // namespace om9_mesh
