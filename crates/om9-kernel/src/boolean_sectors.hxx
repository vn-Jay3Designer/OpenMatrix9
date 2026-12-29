// SPDX-License-Identifier: LGPL-2.1-or-later
#pragma once
// Bodies swept all the way round (a ring band) for a Boolean.
//
// OCCT looks for the start of an intersection on a fixed grid over a whole face. On one face
// that runs round a ring the grid is so coarse that a stone seat now and then falls between its
// lines: the seat is then left out, or cut as a closed hole inside the metal. So such faces are
// divided into sectors first, which is also faster, and put together again afterwards. A sector
// keeps the parameters of the surface it came from, so the way back changes no geometry.
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepGProp.hxx>
#include <BRepTools_ReShape.hxx>
#include <GProp_GProps.hxx>
#include <Geom2d_Curve.hxx>
#include <Geom_BSplineSurface.hxx>
#include <ShapeBuild_ReShape.hxx>
#include <ShapeUpgrade_FaceDivide.hxx>
#include <ShapeUpgrade_ShapeDivide.hxx>
#include <ShapeUpgrade_ShapeDivideClosed.hxx>
#include <ShapeUpgrade_SplitSurface.hxx>
#include <TColStd_HSequenceOfReal.hxx>
#include <ShapeUpgrade_UnifySameDomain.hxx>
#include <Standard_Failure.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Compound.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <TopoDS_Iterator.hxx>
#include <algorithm>
#include <cmath>
#include <exception>
#include <stdexcept>
#include <vector>

namespace om9_sectors {

// Cuts a surface that closes both ways (a tube round a ring) along its long way only. Cutting it
// both ways would make thousands of small faces of one tube.
class LongWay : public ShapeUpgrade_SplitSurface {
public:
 explicit LongWay(int count) : count_(count) {}
 void Compute(const Standard_Boolean) override {
  double a, b, c, d;
  mySurface->Bounds(a, b, c, d);
  const bool u = length(a, b, c, d, true) >= length(a, b, c, d, false);
  const double from = u ? a : c, to = u ? b : d;
  const Handle(TColStd_HSequenceOfReal) values = new TColStd_HSequenceOfReal();
  for (int i = 1; i < count_; ++i) values->Append(from + (to - from) * i / count_);
  if (u) SetUSplitValues(values);
  else SetVSplitValues(values);
 }
 DEFINE_STANDARD_RTTI_INLINE(LongWay, ShapeUpgrade_SplitSurface)

private:
 int count_;
 double length(double a, double b, double c, double d, bool along_u) const {
  double sum = 0.0;
  gp_Pnt last = mySurface->Value(a, c);
  for (int i = 1; i <= 64; ++i) {
   const gp_Pnt next = along_u ? mySurface->Value(a + (b - a) * i / 64.0, c) : mySurface->Value(a, c + (d - c) * i / 64.0);
   sum += last.Distance(next);
   last = next;
  }
  return sum;
 }
};

// Sectors of a face round a ring. Measured on stone seats in a swept band: eight still lose one
// seat in five, from two dozen on none is lost, and twice that costs next to nothing more.
inline constexpr int USUAL = 48;

class Sectors {
public:
 // The shape with every face that runs round it on many spans divided into `count` sectors;
 // the shape itself when it has none, or when dividing does not keep it whole. A tube that closes
 // both ways is divided only with `tubes`: its sectors cannot always be joined again, so that is
 // for a Boolean that did not come out right without it.
 TopoDS_Shape split(const TopoDS_Shape& shape, int count, bool tubes_too) {
  std::vector<Handle(Geom_BSplineSurface)> found;
  TopTools_IndexedMapOfShape faces;
  TopExp::MapShapes(shape, TopAbs_FACE, faces);
  BRep_Builder builder;
  TopoDS_Compound round, tubes;
  builder.MakeCompound(round);
  builder.MakeCompound(tubes);
  for (int i = 1; i <= faces.Extent(); ++i) {
   const TopoDS_Face& face = TopoDS::Face(faces(i));
   const Handle(Geom_BSplineSurface) surface = Handle(Geom_BSplineSurface)::DownCast(BRep_Tool::Surface(face));
   if (surface.IsNull()) continue;
   const bool u = surface->IsUClosed() && surface->NbUKnots() > 8, v = surface->IsVClosed() && surface->NbVKnots() > 8;
   if (!u && !v) continue;
   const bool tube = surface->IsUClosed() && surface->IsVClosed();
   if (tube && !tubes_too) continue;
   found.push_back(surface);
   builder.Add(tube ? tubes : round, face);
  }
  if (found.empty()) return shape;
  try {
   const Handle(ShapeBuild_ReShape) changes = new ShapeBuild_ReShape();
   ShapeUpgrade_ShapeDivideClosed divide(round);
   divide.SetNbSplitPoints(count - 1);
   divide.SetPrecision(1.0e-7);
   divide.SetContext(changes);
   if (TopoDS_Iterator(round).More()) divide.Perform(false);
   if (TopoDS_Iterator(tubes).More()) {
    ShapeUpgrade_ShapeDivide along(tubes);
    const Handle(ShapeUpgrade_FaceDivide) faces_of = new ShapeUpgrade_FaceDivide();
    faces_of->SetSplitSurfaceTool(new LongWay(count));
    along.SetSplitFaceTool(faces_of);
    along.SetPrecision(1.0e-7);
    along.SetContext(changes);
    along.Perform(false);
   }
   const TopoDS_Shape made = changes->Apply(shape);
   if (made.IsNull() || !BRepCheck_Analyzer(made).IsValid()) return shape;
   whole_.insert(whole_.end(), found.begin(), found.end());
   return made;
  } catch (const Standard_Failure&) {
   return shape;
  }
 }

 // The result of the Boolean with its sectors joined; the result as it is when that fails.
 TopoDS_Shape join(const TopoDS_Shape& result) const {
  if (whole_.empty() || result.IsNull()) return result;
  try {
   TopTools_IndexedMapOfShape lines, seams;
   const TopoDS_Shape on_whole = restored(result, lines, seams);
   if (lines.IsEmpty()) return on_whole;
   ShapeUpgrade_UnifySameDomain unify(on_whole, true, true, true);
   // Only the sector lines go: edges the body had, also flat ones, are its own.
   TopTools_IndexedMapOfShape ends, edges, corners;
   for (int i = 1; i <= lines.Extent(); ++i) TopExp::MapShapes(lines(i), TopAbs_VERTEX, ends);
   for (int i = 1; i <= seams.Extent(); ++i) TopExp::MapShapes(seams(i), TopAbs_VERTEX, ends);
   TopExp::MapShapes(on_whole, TopAbs_EDGE, edges);
   for (int i = 1; i <= edges.Extent(); ++i) {
    if (lines.Contains(edges(i)) || seams.Contains(edges(i))) continue;
    bool cut = false;
    for (TopExp_Explorer v(edges(i), TopAbs_VERTEX); v.More(); v.Next()) cut |= ends.Contains(v.Current());
    if (!cut) unify.KeepShape(edges(i));
   }
   TopExp::MapShapes(on_whole, TopAbs_VERTEX, corners);
   for (int i = 1; i <= corners.Extent(); ++i)
    if (!ends.Contains(corners(i))) unify.KeepShape(corners(i));
   unify.Build();
   const TopoDS_Shape made = unify.Shape();
   if (made.IsNull() || !BRepCheck_Analyzer(made).IsValid()) return result;
   const double before = volume(result), after = volume(made);
   return std::abs(after - before) <= 1.0e-4 * std::abs(before) ? made : result;
  } catch (const Standard_Failure&) {
   return result;
  } catch (const std::exception&) {
   return result;
  }
 }

private:
 std::vector<Handle(Geom_BSplineSurface)> whole_;

 static double volume(const TopoDS_Shape& shape) {
  GProp_GProps props;
  BRepGProp::VolumeProperties(shape, props, 1.0e-3, Standard_False, Standard_False);
  return props.Mass();
 }

 // The surface a sector was taken from.
 Handle(Geom_BSplineSurface) source(const Handle(Geom_Surface)& surface) const {
  const Handle(Geom_BSplineSurface) part = Handle(Geom_BSplineSurface)::DownCast(surface);
  if (part.IsNull()) return {};
  double a, b, c, d;
  part->Bounds(a, b, c, d);
  for (const Handle(Geom_BSplineSurface)& whole : whole_) {
   if (part == whole) return whole;
   double a0, b0, c0, d0;
   whole->Bounds(a0, b0, c0, d0);
   if (a < a0 - 1.0e-9 || b > b0 + 1.0e-9 || c < c0 - 1.0e-9 || d > d0 + 1.0e-9) continue;
   bool same = true;
   for (int i = 0; i <= 4 && same; ++i)
    for (int j = 0; j <= 4 && same; ++j) {
     const double u = a + (b - a) * i / 4.0, v = c + (d - c) * j / 4.0;
     same = part->Value(u, v).Distance(whole->Value(u, v)) < 1.0e-9;
    }
   if (same) return whole;
  }
  return {};
 }

 // The same faces, those of sectors lying on the whole surface; `lines` gets the edges between
 // two sectors of one surface, `seams` those where the whole surface meets itself.
 TopoDS_Shape restored(const TopoDS_Shape& shape, TopTools_IndexedMapOfShape& lines, TopTools_IndexedMapOfShape& seams) const {
  struct Use {
   TopoDS_Edge edge;
   Handle(Geom2d_Curve) curve;
   Handle(Geom_Surface) surface;
   TopLoc_Location place;
   gp_Pnt2d middle;
   size_t face;
  };
  BRep_Builder builder;
  const Handle(BRepTools_ReShape) changes = new BRepTools_ReShape();
  TopTools_IndexedMapOfShape faces, edges;
  TopExp::MapShapes(shape, TopAbs_FACE, faces);
  std::vector<std::vector<Use>> uses(1);
  std::vector<TopoDS_Face> made;
  for (int i = 1; i <= faces.Extent(); ++i) {
   const TopoDS_Face face = TopoDS::Face(faces(i).Oriented(TopAbs_FORWARD));
   TopLoc_Location place;
   const Handle(Geom_BSplineSurface) whole = source(BRep_Tool::Surface(face, place));
   if (whole.IsNull()) continue;
   for (TopExp_Explorer x(face, TopAbs_EDGE); x.More(); x.Next()) {
    const TopoDS_Edge edge = TopoDS::Edge(x.Current());
    double from, to;
    const Handle(Geom2d_Curve) curve = BRep_Tool::CurveOnSurface(edge, face, from, to);
    if (curve.IsNull()) throw std::runtime_error("sector edge without a curve on its surface");
    const int at = edges.Add(edge.Oriented(TopAbs_FORWARD));
    uses.resize(std::max(uses.size(), size_t(at) + 1));
    uses[size_t(at)].push_back(Use{edge, curve, Handle(Geom_Surface)(whole), place, curve->Value((from + to) / 2.0), size_t(made.size())});
   }
   TopoDS_Face next;
   builder.MakeFace(next, whole, place, BRep_Tool::Tolerance(face));
   for (TopoDS_Iterator it(face); it.More(); it.Next()) builder.Add(next, it.Value());
   changes->Replace(face, next);
   made.push_back(next);
  }
  for (std::vector<Use>& at : uses) {
   for (size_t i = 0; i < at.size(); ++i) {
    const Use& use = at[i];
    bool first = true;
    const Use* other = nullptr;
    for (size_t j = 0; j < at.size(); ++j) {
     if (j == i || at[j].surface != use.surface) continue;
     first &= j > i;
     other = &at[j];
    }
    if (!first) continue;
    const TopoDS_Edge edge = TopoDS::Edge(use.edge.Oriented(TopAbs_FORWARD));
    const double tolerance = BRep_Tool::Tolerance(edge);
    if (other && other->middle.Distance(use.middle) > 1.0e-6) {
     // The seam of the whole surface: one curve on each side of it.
     const bool turned = use.edge.Orientation() == TopAbs_REVERSED;
     builder.UpdateEdge(edge, turned ? other->curve : use.curve, turned ? use.curve : other->curve, use.surface, use.place, tolerance);
     builder.Continuity(edge, made[use.face], made[use.face], GeomAbs_C1);
     seams.Add(edge);
    } else {
     builder.UpdateEdge(edge, use.curve, use.surface, use.place, tolerance);
     if (other && other->face != use.face) lines.Add(edge);
    }
   }
  }
  return changes->Apply(shape);
 }
};

}  // namespace om9_sectors
