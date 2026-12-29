// SPDX-License-Identifier: LGPL-2.1-or-later
// Shading normals of a display mesh, taken from the exact surfaces of its solid.
//
// A mesh alone only knows the direction of its flat triangles. OCCT meshes a bent tube with long
// thin ones, and averaging those gives a smooth surface a blotchy shade. As in a Rhino render
// mesh, each vertex gets the normal of the surface it lies on instead.
#include <BRepAdaptor_Surface.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <BRepTools.hxx>
#include <ElSLib.hxx>
#include <GeomAPI_ProjectPointOnSurf.hxx>
#include <Geom2d_Curve.hxx>
#include <Geom_BSplineSurface.hxx>
#include <Geom_Surface.hxx>
#include <OSD_Parallel.hxx>
#include <Standard_Failure.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <gp_Pnt2d.hxx>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>
#include "brep_snapshot.hxx"

namespace {

struct Uv { double u = 0., v = 0.; };

gp_Vec unit_or_zero(const gp_Vec& v) {
 const double length = v.Magnitude();
 return length > 1e-300 && std::isfinite(length) ? v / length : gp_Vec(0., 0., 0.);
}

// One face: its surface, and how to find the parameters of a point that lies on it.
class FaceSurface {
public:
 explicit FaceSurface(const TopoDS_Face& face) : face_(face), surface_(face, false) {
  low_[0] = surface_.FirstUParameter(); high_[0] = surface_.LastUParameter();
  low_[1] = surface_.FirstVParameter(); high_[1] = surface_.LastVParameter();
  closed_[0] = surface_.IsUPeriodic() || surface_.IsUClosed();
  closed_[1] = surface_.IsVPeriodic() || surface_.IsVClosed();
  // Edges, and so the mesh nodes on them, may lie off the surface by their tolerance.
  accept_ = 1e-3;
  for (TopExp_Explorer it(face, TopAbs_EDGE); it.More(); it.Next())
   accept_ = std::max(accept_, 2. * BRep_Tool::Tolerance(TopoDS::Edge(it.Current())));
  find_kinks();
 }

 bool planar() const { return surface_.GetType() == GeomAbs_Plane; }

 bool elementary() const {
  switch (surface_.GetType()) {
   case GeomAbs_Plane: case GeomAbs_Cylinder: case GeomAbs_Cone: case GeomAbs_Sphere: case GeomAbs_Torus: return true;
   default: return false;
  }
 }

 bool invert(const gp_Pnt& p, Uv& at) const {
  switch (surface_.GetType()) {
   case GeomAbs_Plane: ElSLib::Parameters(surface_.Plane(), p, at.u, at.v); break;
   case GeomAbs_Cylinder: ElSLib::Parameters(surface_.Cylinder(), p, at.u, at.v); break;
   case GeomAbs_Cone: ElSLib::Parameters(surface_.Cone(), p, at.u, at.v); break;
   case GeomAbs_Sphere: ElSLib::Parameters(surface_.Sphere(), p, at.u, at.v); break;
   case GeomAbs_Torus: ElSLib::Parameters(surface_.Torus(), p, at.u, at.v); break;
   default: return false;
  }
  return surface_.Value(at.u, at.v).Distance(p) <= accept_;
 }

 // Newton steps from the parameters of a neighbouring mesh node.
 bool follow(const gp_Pnt& p, Uv& at) const {
  Uv now = at;
  for (int step = 0; step < 20; ++step) {
   gp_Pnt s; gp_Vec du, dv;
   surface_.D1(now.u, now.v, s, du, dv);
   const gp_Vec gap(s, p);
   const double a = du.Dot(du), b = du.Dot(dv), c = dv.Dot(dv), e = gap.Dot(du), f = gap.Dot(dv);
   const double det = a * c - b * b;
   double mu = 0., mv = 0.;
   if (det > 1e-14 * a * c && det > 0.) { mu = (e * c - f * b) / det; mv = (f * a - e * b) / det; }
   else if (a >= c && a > 0.) mu = e / a;
   else if (c > 0.) mv = f / c;
   mu = std::clamp(mu, -0.25 * (high_[0] - low_[0]), 0.25 * (high_[0] - low_[0]));
   mv = std::clamp(mv, -0.25 * (high_[1] - low_[1]), 0.25 * (high_[1] - low_[1]));
   const Uv next{inside(0, now.u + mu), inside(1, now.v + mv)};
   const double moved = std::max(std::abs(next.u - now.u) * std::sqrt(a), std::abs(next.v - now.v) * std::sqrt(c));
   now = next;
   if (moved <= 1e-7) break;
  }
  if (surface_.Value(now.u, now.v).Distance(p) > accept_) return false;
  at = now;
  return true;
 }

 bool search(const gp_Pnt& p, Uv& at) {
  if (surface3d_.IsNull()) surface3d_ = BRep_Tool::Surface(face_);
  if (surface3d_.IsNull()) return false;
  GeomAPI_ProjectPointOnSurf nearest(p, surface3d_);
  if (nearest.NbPoints() == 0 || nearest.LowerDistance() > accept_) return false;
  nearest.LowerDistanceParameters(at.u, at.v);
  return true;
 }

 // Zero where the surface has no single normal: at a pole, or along a crease inside the face.
 gp_Vec normal(const Uv& at, bool& pole) const {
  pole = false;
  for (int axis = 0; axis < 2; ++axis)
   for (const double kink : kinks_[axis])
    if (std::abs((axis == 0 ? at.u : at.v) - kink) <= 1e-6 * (high_[axis] - low_[axis])) return gp_Vec(0., 0., 0.);
  gp_Pnt s; gp_Vec du, dv;
  surface_.D1(at.u, at.v, s, du, dv);
  const gp_Vec n = du.Crossed(dv);
  if (n.Magnitude() <= 1e-9 * reach_[0] * reach_[1] || n.Magnitude() <= 1e-7 * du.Magnitude() * dv.Magnitude()) {
   pole = true;
   return gp_Vec(0., 0., 0.);
  }
  return unit_or_zero(n);
 }

 // The normal that a rounded tip has at its pole: next to it, all around, it is the same.
 // Zero at a sharp tip, as a cone's.
 gp_Vec tip(const Uv& at) const {
  gp_Vec sum(0., 0., 0.), first;
  for (int axis = 0; axis < 2; ++axis) {
   // Step off the pole along this axis, at both ends and the middle of the other one.
   const double value = axis == 0 ? at.u : at.v, range = high_[axis] - low_[axis];
   const double beside = value + (value - low_[axis] < 0.5 * range ? 1e-5 : -1e-5) * range;
   bool same = true;
   for (int i = 0; i < 4 && same; ++i) {
    const int other = 1 - axis;
    const double along = low_[other] + (high_[other] - low_[other]) * (0.05 + 0.3 * i);
    gp_Pnt s; gp_Vec du, dv;
    surface_.D1(axis == 0 ? beside : along, axis == 0 ? along : beside, s, du, dv);
    const gp_Vec n = unit_or_zero(du.Crossed(dv));
    if (i == 0) { first = n; sum = n; continue; }
    same = n.Dot(first) > 0.9999;
    sum += n;
   }
   gp_Pnt a, b;
   surface_.D0(at.u, at.v, a);
   surface_.D0(axis == 0 ? beside : 0.5 * (low_[0] + high_[0]), axis == 0 ? 0.5 * (low_[1] + high_[1]) : beside, b);
   if (same && a.Distance(b) <= 0.01 * (1. + reach_[axis] * range)) return unit_or_zero(sum);
  }
  return gp_Vec(0., 0., 0.);
 }

private:
 double inside(int axis, double value) const {
  const double range = high_[axis] - low_[axis];
  if (closed_[axis] && std::isfinite(range) && range > 0.) {
   if (value < low_[axis]) value += range;
   if (value > high_[axis]) value -= range;
  }
  return std::clamp(value, low_[axis], high_[axis]);
 }

 // Knots where a spline surface bends sharply, and seams that do not close smoothly.
 void find_kinks() {
  double middle[2];
  for (int axis = 0; axis < 2; ++axis) {
   const bool bounded = std::abs(low_[axis]) < 1e50 && std::abs(high_[axis]) < 1e50;
   middle[axis] = bounded ? 0.5 * (low_[axis] + high_[axis]) : 0.;
  }
  {
   gp_Pnt s; gp_Vec du, dv;
   surface_.D1(middle[0], middle[1], s, du, dv);
   reach_[0] = du.Magnitude(); reach_[1] = dv.Magnitude();
  }
  if (surface_.GetType() != GeomAbs_BSplineSurface) return;
  const Handle(Geom_BSplineSurface) spline = surface_.BSpline();
  for (int axis = 0; axis < 2; ++axis) {
   const int count = axis == 0 ? spline->NbUKnots() : spline->NbVKnots();
   const int degree = axis == 0 ? spline->UDegree() : spline->VDegree();
   const double range = high_[axis] - low_[axis];
   for (int k = 2; k < count; ++k)
    if ((axis == 0 ? spline->UMultiplicity(k) : spline->VMultiplicity(k)) >= degree) {
     const double knot = axis == 0 ? spline->UKnot(k) : spline->VKnot(k);
     if (bends(axis, knot - 1e-7 * range, knot + 1e-7 * range)) kinks_[axis].push_back(knot);
    }
   if (closed_[axis] && bends(axis, high_[axis] - 1e-7 * range, low_[axis] + 1e-7 * range)) {
    kinks_[axis].push_back(low_[axis]);
    kinks_[axis].push_back(high_[axis]);
   }
  }
 }

 bool bends(int axis, double before, double after) const {
  const int other = 1 - axis;
  for (int i = 1; i < 8; ++i) {
   const double along = low_[other] + (high_[other] - low_[other]) * i / 8.;
   gp_Vec side[2];
   for (int k = 0; k < 2; ++k) {
    const double across = k == 0 ? before : after;
    gp_Pnt s; gp_Vec du, dv;
    surface_.D1(axis == 0 ? across : along, axis == 0 ? along : across, s, du, dv);
    side[k] = unit_or_zero(du.Crossed(dv));
   }
   // One degree.
   if (side[0].Magnitude() > 0.5 && side[1].Magnitude() > 0.5 && side[0].Dot(side[1]) < 0.99985) return true;
  }
  return false;
 }

 TopoDS_Face face_;
 BRepAdaptor_Surface surface_;
 Handle(Geom_Surface) surface3d_;
 double low_[2], high_[2], reach_[2], accept_;
 bool closed_[2];
 std::vector<double> kinks_[2];
};

// Parameters of every node of a spline face, passed from node to node through the triangles.
void locate(FaceSurface& surface, const TopoDS_Face& face, const std::vector<gp_Pnt>& nodes,
            const std::vector<std::array<uint32_t, 3>>& triangles, std::vector<Uv>& at, std::vector<char>& found) {
 const size_t count = nodes.size();
 std::vector<uint32_t> first(count + 1, 0), around(triangles.size() * 6);
 for (const auto& t : triangles) for (uint32_t i : t) first[i + 1] += 2;
 for (size_t i = 0; i < count; ++i) first[i + 1] += first[i];
 std::vector<uint32_t> fill(first.begin(), first.end() - 1);
 for (const auto& t : triangles)
  for (int k = 0; k < 3; ++k) {
   around[fill[t[k]]++] = t[(k + 1) % 3];
   around[fill[t[k]]++] = t[(k + 2) % 3];
  }
 std::vector<uint32_t> queue;
 queue.reserve(count);
 size_t next = 0;
 const auto spread = [&] {
  for (; next < queue.size(); ++next) {
   const uint32_t from = queue[next];
   for (uint32_t i = first[from]; i < first[from + 1]; ++i) {
    const uint32_t to = around[i];
    if (found[to]) continue;
    Uv guess = at[from];
    if (!surface.follow(nodes[to], guess)) continue;
    at[to] = guess; found[to] = 1; queue.push_back(to);
   }
  }
 };
 // Start at the ends of the trims, whose parameters are known.
 for (TopExp_Explorer it(face, TopAbs_EDGE); it.More() && queue.size() < count; it.Next()) {
  double a = 0., b = 0.;
  const TopoDS_Edge edge = TopoDS::Edge(it.Current());
  const Handle(Geom2d_Curve) trim = BRep_Tool::CurveOnSurface(edge, face, a, b);
  TopoDS_Vertex vertex = TopExp::FirstVertex(edge);
  if (trim.IsNull() || vertex.IsNull()) continue;
  const gp_Pnt2d uv = trim->Value(a);
  const gp_Pnt start = BRep_Tool::Pnt(vertex);
  size_t nearest = count;
  double distance = 1e300;
  for (size_t i = 0; i < count; ++i) {
   const double d = nodes[i].SquareDistance(start);
   if (d < distance) { distance = d; nearest = i; }
  }
  if (nearest == count || found[nearest]) continue;
  Uv guess{uv.X(), uv.Y()};
  if (!surface.follow(nodes[nearest], guess)) continue;
  at[nearest] = guess; found[nearest] = 1; queue.push_back(uint32_t(nearest));
  spread();
 }
 // A few nodes behind a fold are searched for on the whole surface.
 int searches = 0;
 for (size_t i = 0; i < count && searches < 16; ++i) {
  if (found[i] || first[i] == first[i + 1]) continue;
  ++searches;
  if (!surface.search(nodes[i], at[i])) continue;
  found[i] = 1; queue.push_back(uint32_t(i));
  spread();
 }
}

void face_normals(const TopoDS_Face& face, const std::vector<gp_Pnt>& nodes,
                  const std::vector<std::array<uint32_t, 3>>& triangles, std::vector<gp_Vec>& normals) {
 FaceSurface surface(face);
 const size_t count = nodes.size();
 std::vector<Uv> at(count);
 std::vector<char> found(count, 0), poles(count, 0);
 if (surface.elementary()) { for (size_t i = 0; i < count; ++i) found[i] = surface.invert(nodes[i], at[i]); }
 else locate(surface, face, nodes, triangles, at, found);
 for (size_t i = 0; i < count; ++i) {
  if (!found[i]) continue;
  bool pole = false;
  normals[i] = surface.normal(at[i], pole);
  if (pole) normals[i] = surface.tip(at[i]);
  poles[i] = pole && normals[i].Magnitude() < 0.5;
 }
 // At a sharp tip the surrounding normals meet in their mean.
 std::vector<gp_Vec> tips(count, gp_Vec(0., 0., 0.));
 for (const auto& t : triangles)
  for (int k = 0; k < 3; ++k) if (poles[t[k]])
   for (int other = 1; other < 3; ++other) tips[t[k]] += normals[t[(k + other) % 3]];
 for (size_t i = 0; i < count; ++i) if (poles[i]) normals[i] = unit_or_zero(tips[i]);
 // One side for the whole face: the side its triangles show.
 double side = 0.;
 for (const auto& t : triangles) {
  const gp_Vec flat = gp_Vec(nodes[t[0]], nodes[t[1]]).Crossed(gp_Vec(nodes[t[0]], nodes[t[2]]));
  side += flat.Dot(normals[t[0]] + normals[t[1]] + normals[t[2]]);
 }
 if (side < 0.) for (gp_Vec& n : normals) n.Reverse();
}

}  // namespace

// `triangles` holds three point offsets and a face offset each, as a snapshot returns them.
// `normals` receives three values per point; zero means that the caller must use the mesh.
// `checkpoint` is asked before each face and stops the work when it returns non-zero.
extern "C" int om9_occt_display_normals(const char* source, size_t length,
                                        const double* points, size_t point_count,
                                        const uint32_t* triangles, size_t triangle_count,
                                        float* normals, int (*checkpoint)(void*), void* context,
                                        char* message, int capacity) {
 try {
  if (!source || !length || !points || !triangles || !normals || !checkpoint)
   throw std::invalid_argument("display normals: invalid input");
  Om9Prof prof("display normals");
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull()) throw std::runtime_error("display normals: unreadable source");
  TopTools_IndexedMapOfShape faces;
  TopExp::MapShapes(shape, TopAbs_FACE, faces);
  std::fill(normals, normals + point_count * 3, 0.f);
  std::vector<uint32_t> first(size_t(faces.Extent()) + 1, 0);
  for (size_t t = 0; t < triangle_count; ++t) {
   const uint32_t* row = triangles + 4 * t;
   if (row[0] >= point_count || row[1] >= point_count || row[2] >= point_count || row[3] >= uint32_t(faces.Extent()))
    throw std::invalid_argument("display normals: invalid triangle");
   ++first[row[3] + 1];
  }
  for (size_t f = 1; f < first.size(); ++f) first[f] += first[f - 1];
  std::vector<uint32_t> order(triangle_count), fill(first.begin(), first.end() - 1);
  for (size_t t = 0; t < triangle_count; ++t) order[fill[triangles[4 * t + 3]]++] = uint32_t(t);
  std::vector<uint32_t> local(point_count, UINT32_MAX);
  // Faces are read one after the other and worked out side by side, a few at a time: the caller is
  // asked before each batch.
  struct Work { std::vector<gp_Pnt> nodes; std::vector<std::array<uint32_t, 3>> mesh; std::vector<uint32_t> global; std::vector<gp_Vec> found; };
  constexpr size_t batch_nodes = 20000;
  for (int f = 0; f < faces.Extent();) {
   if (checkpoint(context)) throw std::runtime_error("display normals: canceled");
   const int start = f;
   std::vector<Work> batch;
   for (size_t nodes = 0; f < faces.Extent() && (nodes < batch_nodes || batch.size() < 8); ++f) {
    Work& work = batch.emplace_back();
    work.mesh.reserve(first[f + 1] - first[f]);
    for (uint32_t i = first[f]; i < first[f + 1]; ++i) {
     std::array<uint32_t, 3> corners;
     for (int k = 0; k < 3; ++k) {
      const uint32_t p = triangles[4 * size_t(order[i]) + k];
      if (local[p] == UINT32_MAX) {
       local[p] = uint32_t(work.nodes.size());
       work.global.push_back(p);
       work.nodes.emplace_back(points[3 * size_t(p)], points[3 * size_t(p) + 1], points[3 * size_t(p) + 2]);
      }
      corners[k] = local[p];
     }
     work.mesh.push_back(corners);
    }
    for (const uint32_t p : work.global) local[p] = UINT32_MAX;
    work.found.assign(work.nodes.size(), gp_Vec(0., 0., 0.));
    nodes += work.nodes.size();
   }
   size_t total = 0;
   for (const Work& work : batch) total += work.nodes.size();
   OSD_Parallel::For(0, int(batch.size()), [&](int i) {
    Work& work = batch[size_t(i)];
    try { face_normals(TopoDS::Face(faces(start + i + 1)), work.nodes, work.mesh, work.found); }
    catch (const Standard_Failure&) { std::fill(work.found.begin(), work.found.end(), gp_Vec(0., 0., 0.)); }
   }, total < 5000);
   for (const Work& work : batch)
    for (size_t i = 0; i < work.global.size(); ++i) {
     float* out = normals + 3 * size_t(work.global[i]);
     out[0] = float(work.found[i].X()); out[1] = float(work.found[i].Y()); out[2] = float(work.found[i].Z());
    }
  }
  return 0;
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown display normal failure");
  return 2;
 }
}
