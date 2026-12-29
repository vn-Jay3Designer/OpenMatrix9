// SPDX-License-Identifier: LGPL-2.1-or-later
// Curves found on exact objects: the section with a plane, the intersection of two objects and
// the silhouette seen from a view. Every native object dies before returning; only curves and
// points cross into Rust.
#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepAlgoAPI_Section.hxx>
#include <BRepBuilderAPI_GTransform.hxx>
#include <BRepBuilderAPI_MakeVertex.hxx>
#include <BRepBuilderAPI_Transform.hxx>
#include <BRepExtrema_DistShapeShape.hxx>
#include <BRepTools.hxx>
#include <BRepTopAdaptor_FClass2d.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <GC_MakeArcOfCircle.hxx>
#include <GeomAPI_Interpolate.hxx>
#include <GeomAPI_PointsToBSpline.hxx>
#include <GeomAPI_ProjectPointOnSurf.hxx>
#include <GeomConvert.hxx>
#include <Geom2d_Curve.hxx>
#include <Geom_BSplineCurve.hxx>
#include <Geom_Circle.hxx>
#include <Geom_Line.hxx>
#include <Geom_TrimmedCurve.hxx>
#include <TColgp_Array1OfPnt.hxx>
#include <TColgp_HArray1OfPnt.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <TopTools_IndexedMapOfShape.hxx>
#include <TopTools_ListOfShape.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <gp_GTrsf.hxx>
#include <gp_Pln.hxx>
#include <gp_Trsf.hxx>
#include <algorithm>
#include <cmath>
#include <cstdio>
#include <map>
#include <memory>
#include <sstream>
#include <stdexcept>
#include <vector>

namespace {

using Sink = int (*)(void*, int, const double*, const double*, size_t, const double*, size_t);

// Reads an object and puts it where it stands in the document (`placement`: three rows of four).
TopoDS_Shape placed(const char* source, size_t length, const double* placement) {
  if (!source || !length || !placement) throw std::invalid_argument("object curves: no object");
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull()) throw std::invalid_argument("object curves: unreadable object");
  const double* m = placement;
  bool rigid = true, identity = true;
  for (int a = 0; a < 3; ++a) {
    for (int b = 0; b < 4; ++b)
      identity = identity && m[a * 4 + b] == (a == b ? 1.0 : 0.0);
    for (int b = 0; b < 3; ++b) {
      double dot = 0;
      for (int i = 0; i < 3; ++i) dot += m[i * 4 + a] * m[i * 4 + b];
      rigid = rigid && std::abs(dot - (a == b ? 1.0 : 0.0)) < 1e-10;
    }
  }
  if (identity) return shape;
  if (rigid) {
    gp_Trsf t;
    t.SetValues(m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8], m[9], m[10], m[11]);
    return BRepBuilderAPI_Transform(shape, t, true).Shape();
  }
  gp_GTrsf t;
  for (int a = 0; a < 3; ++a)
    for (int b = 0; b < 4; ++b) t.SetValue(a + 1, b + 1, m[a * 4 + b]);
  return BRepBuilderAPI_GTransform(shape, t, true).Shape();
}

void send(const occ::handle<Geom_Curve>& curve, double first, double last, Sink sink, void* context) {
  if (curve.IsNull() || !(last - first > 1e-12)) return;
  occ::handle<Geom_BSplineCurve> spline = occ::down_cast<Geom_BSplineCurve>(curve);
  if (!spline.IsNull()) {
    spline = occ::down_cast<Geom_BSplineCurve>(spline->Copy());
    spline->Segment(first, last);
  } else {
    spline = GeomConvert::CurveToBSplineCurve(new Geom_TrimmedCurve(curve, first, last));
  }
  if (spline.IsNull()) throw std::runtime_error("object curves: curve conversion");
  if (spline->IsPeriodic()) spline->SetNotPeriodic();
  std::vector<double> poles, weights, knots;
  for (int i = 1; i <= spline->NbPoles(); ++i) {
    const gp_Pnt p = spline->Pole(i);
    poles.insert(poles.end(), {p.X(), p.Y(), p.Z()});
    weights.push_back(spline->Weight(i));
  }
  for (int i = 1; i <= spline->NbKnots(); ++i)
    knots.insert(knots.end(), size_t(spline->Multiplicity(i)), spline->Knot(i));
  if (sink(context, spline->Degree(), poles.data(), weights.data(), weights.size(), knots.data(), knots.size()))
    throw std::runtime_error("object curves: output refused");
}

void send_point(const gp_Pnt& p, Sink sink, void* context) {
  const double at[3] = {p.X(), p.Y(), p.Z()}, weight = 1;
  if (sink(context, 0, at, &weight, 1, nullptr, 0))
    throw std::runtime_error("object curves: output refused");
}

void send_section(BRepAlgoAPI_Section& section, Sink sink, void* context) {
  section.Approximation(true);
  section.ComputePCurveOn1(false);
  section.ComputePCurveOn2(false);
  section.SetRunParallel(true);
  section.Build();
  if (!section.IsDone()) throw std::runtime_error("object curves: the objects could not be intersected");
  TopTools_IndexedMapOfShape edges, on_edges, points;
  TopExp::MapShapes(section.Shape(), TopAbs_EDGE, edges);
  for (int i = 1; i <= edges.Extent(); ++i) {
    const TopoDS_Edge edge = TopoDS::Edge(edges(i));
    TopExp::MapShapes(edge, TopAbs_VERTEX, on_edges);
    if (BRep_Tool::Degenerated(edge)) continue;
    double first, last;
    const occ::handle<Geom_Curve> curve = BRep_Tool::Curve(edge, first, last);
    send(curve, first, last, sink, context);
  }
  TopExp::MapShapes(section.Shape(), TopAbs_VERTEX, points);
  for (int i = 1; i <= points.Extent(); ++i)
    if (!on_edges.Contains(points(i))) send_point(BRep_Tool::Pnt(TopoDS::Vertex(points(i))), sink, context);
}

/* ------------------------------------- silhouette ------------------------------------- */

struct View {
  gp_Pnt eye;
  gp_Dir towards;
  bool perspective;
  gp_Vec at(const gp_Pnt& p) const {
    if (!perspective) return gp_Vec(towards);
    const gp_Vec v(eye, p);
    return v.Magnitude() > 1e-12 ? v.Normalized() : gp_Vec(towards);
  }
};

// How a face turns to the view: positive away from it, negative towards it, zero on its horizon.
struct Turn {
  BRepAdaptor_Surface surface;
  View view;
  double sign;
  Turn(const TopoDS_Face& face, const View& v)
      : surface(face, true), view(v), sign(face.Orientation() == TopAbs_REVERSED ? -1.0 : 1.0) {}
  bool eval(double u, double v, double& value, gp_Pnt& p) const {
    gp_Vec du, dv;
    surface.D1(u, v, p, du, dv);
    const gp_Vec n = du.Crossed(dv);
    const double size = n.Magnitude();
    if (!(size > 1e-10 * (1.0 + du.Magnitude() * dv.Magnitude())) || !(size > 1e-14)) return false;
    value = sign * n.Dot(view.at(p)) / size;
    return std::isfinite(value);
  }
};

struct Spot {
  double u, v;
  gp_Pnt p;
};

// The point between two spots of opposite turn where the face is edge-on to the view.
Spot horizon(const Turn& turn, double u0, double v0, double f0, double u1, double v1) {
  double lo = 0, hi = 1;
  gp_Pnt p;
  double f;
  for (int i = 0; i < 60; ++i) {
    const double mid = (lo + hi) / 2;
    if (!turn.eval(u0 + (u1 - u0) * mid, v0 + (v1 - v0) * mid, f, p)) break;
    ((f < 0) == (f0 < 0) ? lo : hi) = mid;
  }
  const double t = (lo + hi) / 2;
  Spot s{u0 + (u1 - u0) * t, v0 + (v1 - v0) * t, p};
  s.p = turn.surface.Value(s.u, s.v);
  return s;
}

// Halfway between two spots of a horizon, brought back onto it.
bool between(const Turn& turn, const Spot& a, const Spot& b, double t, Spot& out) {
  const double du = b.u - a.u, dv = b.v - a.v;
  const double u = a.u + du * t, v = a.v + dv * t;
  double f0, f1;
  gp_Pnt p;
  if (!turn.eval(u, v, f0, p)) return false;
  if (std::abs(f0) < 1e-13) { out = {u, v, p}; return true; }
  const double u_lo = turn.surface.FirstUParameter(), u_hi = turn.surface.LastUParameter();
  const double v_lo = turn.surface.FirstVParameter(), v_hi = turn.surface.LastVParameter();
  for (double reach = 0.05; reach <= 3.3; reach *= 2)
    for (double side : {-1.0, 1.0}) {
      const double u1 = std::clamp(u - dv * reach * side, u_lo, u_hi);
      const double v1 = std::clamp(v + du * reach * side, v_lo, v_hi);
      if (turn.eval(u1, v1, f1, p) && (f1 < 0) != (f0 < 0)) {
        out = horizon(turn, u, v, f0, u1, v1);
        return true;
      }
    }
  return false;
}

// A smooth curve through the spots: a line or a circle when they lie on one.
void send_smooth(std::vector<gp_Pnt> points, bool closed, double tolerance, Sink sink, void* context) {
  std::vector<gp_Pnt> clean;
  for (const gp_Pnt& p : points)
    if (clean.empty() || clean.back().Distance(p) > 1e-7) clean.push_back(p);
  if (closed && clean.size() > 1 && clean.back().Distance(clean.front()) <= 1e-7) clean.pop_back();
  const size_t n = clean.size();
  if (n < 2) return;
  const gp_Pnt a = clean.front(), b = clean.back();
  if (!closed && a.Distance(b) > 1e-6) {
    const gp_Lin line(a, gp_Dir(gp_Vec(a, b)));
    if (std::all_of(clean.begin(), clean.end(), [&](const gp_Pnt& p) { return line.Distance(p) < 1e-7; })) {
      send(new Geom_Line(line), 0, a.Distance(b), sink, context);
      return;
    }
  }
  if (n < 3) return;
  const gp_Pnt c1 = clean[n / 3], c2 = clean[closed ? 2 * n / 3 : n - 1];
  const gp_Vec x(a, c1), y(a, c2), z = x.Crossed(y);
  if (z.Magnitude() > 1e-9 * x.Magnitude() * y.Magnitude() && z.Magnitude() > 1e-14) {
    const gp_Vec to = (z.Crossed(x) * y.SquareMagnitude() + y.Crossed(z) * x.SquareMagnitude()) / (2 * z.SquareMagnitude());
    const gp_Pnt centre = a.Translated(to);
    const double radius = to.Magnitude();
    const gp_Dir axis(z);
    if (radius < 1e5 && std::all_of(clean.begin(), clean.end(), [&](const gp_Pnt& p) {
          return std::abs(centre.Distance(p) - radius) < 1e-7 && std::abs(gp_Vec(centre, p).Dot(gp_Vec(axis))) < 1e-7;
        })) {
      const occ::handle<Geom_Circle> circle = new Geom_Circle(gp_Ax2(centre, axis, gp_Dir(gp_Vec(centre, a))), radius);
      if (closed) { send(circle, 0, 2 * M_PI, sink, context); return; }
      // The spots run round the axis one way; the end is where the last one stands.
      const auto angle = [&](const gp_Pnt& p) {
        const gp_Vec v(centre, p);
        double t = std::atan2(v.Dot(gp_Vec(circle->YAxis().Direction())), v.Dot(gp_Vec(circle->XAxis().Direction())));
        return t < 0 ? t + 2 * M_PI : t;
      };
      const double end = angle(b), middle = angle(clean[n / 2]);
      if (middle < end) send(circle, 0, end, sink, context);
      else {
        circle->Reverse();
        send(circle, 0, 2 * M_PI - end, sink, context);
      }
      return;
    }
  }
  if (closed) {
    occ::handle<TColgp_HArray1OfPnt> array = new TColgp_HArray1OfPnt(1, int(n));
    for (size_t i = 0; i < n; ++i) array->SetValue(int(i) + 1, clean[i]);
    GeomAPI_Interpolate fit(array, true, 1e-9);
    fit.Perform();
    if (fit.IsDone()) { send(fit.Curve(), fit.Curve()->FirstParameter(), fit.Curve()->LastParameter(), sink, context); return; }
  } else {
    TColgp_Array1OfPnt array(1, int(n));
    for (size_t i = 0; i < n; ++i) array.SetValue(int(i) + 1, clean[i]);
    GeomAPI_PointsToBSpline fit(array, 3, 5, GeomAbs_C2, tolerance / 10);
    if (fit.IsDone()) { send(fit.Curve(), fit.Curve()->FirstParameter(), fit.Curve()->LastParameter(), sink, context); return; }
  }
  throw std::runtime_error("object curves: the silhouette could not be drawn");
}

std::vector<double> stations(double first, double last, int spans, int isoline) {
  const int n = std::clamp(std::max(spans * 6, isoline), 24, 240);
  std::vector<double> out;
  // Off the middle, so a symmetrical face has no grid line along its horizon.
  for (int i = 0; i <= n; ++i) {
    double t = double(i) / n;
    if (i > 0 && i < n) t += 0.137 / n;
    out.push_back(first + (last - first) * t);
  }
  return out;
}

// The horizon inside one face.
void face_silhouette(const TopoDS_Face& face, const View& view, double tolerance, Sink sink, void* context) {
  Turn turn(face, view);
  if (turn.surface.GetType() == GeomAbs_Plane) return;
  double u0, u1, v0, v1;
  BRepTools::UVBounds(face, u0, u1, v0, v1);
  if (!(u1 > u0) || !(v1 > v0) || !std::isfinite(u1 - u0) || !std::isfinite(v1 - v0)) return;
  const std::vector<double> us = stations(u0, u1, turn.surface.NbUIntervals(GeomAbs_C2), 40);
  const std::vector<double> vs = stations(v0, v1, turn.surface.NbVIntervals(GeomAbs_C2), 40);
  const int nu = int(us.size()), nv = int(vs.size());
  std::vector<double> f(size_t(nu) * nv, 0.0);
  std::vector<char> good(size_t(nu) * nv, 0);
  double largest = 0;
  gp_Pnt p;
  for (int i = 0; i < nu; ++i)
    for (int j = 0; j < nv; ++j) {
      const size_t k = size_t(i) * nv + j;
      good[k] = turn.eval(us[i], vs[j], f[k], p);
      if (good[k]) {
        if (std::abs(f[k]) < 1e-9) f[k] = 0;
        largest = std::max(largest, std::abs(f[k]));
      }
    }
  if (largest < 1e-7) return;  // the whole face is edge-on: its edges are the silhouette
  // A crossing on the grid is known by the grid edge it lies on: 2k along u, 2k+1 along v.
  std::map<long, Spot> spots;
  std::multimap<long, long> links;
  const auto cross = [&](int i0, int j0, int i1, int j1) -> long {
    const size_t a = size_t(i0) * nv + j0, b = size_t(i1) * nv + j1;
    if ((f[a] < 0) == (f[b] < 0)) return -1;
    const long key = long(a) * 2 + (i0 == i1);
    if (!spots.count(key)) spots[key] = horizon(turn, us[i0], vs[j0], f[a], us[i1], vs[j1]);
    return key;
  };
  for (int i = 0; i + 1 < nu; ++i)
    for (int j = 0; j + 1 < nv; ++j) {
      if (!good[size_t(i) * nv + j] || !good[size_t(i + 1) * nv + j] || !good[size_t(i) * nv + j + 1] ||
          !good[size_t(i + 1) * nv + j + 1])
        continue;
      const long sides[4] = {cross(i, j, i + 1, j), cross(i + 1, j, i + 1, j + 1), cross(i, j + 1, i + 1, j + 1), cross(i, j, i, j + 1)};
      std::vector<long> hit;
      for (long s : sides) if (s >= 0) hit.push_back(s);
      const auto link = [&](long a, long b) { links.insert({a, b}); links.insert({b, a}); };
      if (hit.size() == 2) link(hit[0], hit[1]);
      if (hit.size() == 4) {
        double middle = 0;
        turn.eval((us[i] + us[i + 1]) / 2, (vs[j] + vs[j + 1]) / 2, middle, p);
        if ((middle < 0) == (f[size_t(i) * nv + j] < 0)) { link(hit[0], hit[1]); link(hit[2], hit[3]); }
        else { link(hit[0], hit[3]); link(hit[1], hit[2]); }
      }
    }
  BRepTopAdaptor_FClass2d inside(face, 1e-9);
  const auto kept = [&](const Spot& s) { return inside.Perform(gp_Pnt2d(s.u, s.v), false) != TopAbs_OUT; };
  const auto inner = [&](const Spot& s) { return inside.Perform(gp_Pnt2d(s.u, s.v), false) == TopAbs_IN; };
  while (!links.empty()) {
    // Start at a loose end when there is one.
    long start = links.begin()->first;
    for (auto it = links.begin(); it != links.end(); it = links.upper_bound(it->first))
      if (links.count(it->first) == 1) { start = it->first; break; }
    std::vector<Spot> chain{spots[start]};
    long at = start;
    for (auto next = links.find(at); next != links.end(); next = links.find(at)) {
      const long to = next->second;
      links.erase(next);
      for (auto [i, end] = links.equal_range(to); i != end; ++i)
        if (i->second == at) { links.erase(i); break; }
      chain.push_back(spots[to]);
      at = to;
    }
    const bool loop = at == start && chain.size() > 3;
    // Fine enough that a curve through the spots stays on the horizon.
    for (int round = 0; round < 6; ++round) {
      std::vector<Spot> finer;
      bool split = false;
      for (size_t i = 0; i + 1 < chain.size(); ++i) {
        finer.push_back(chain[i]);
        Spot middle;
        if (finer.size() < 4000 && between(turn, chain[i], chain[i + 1], 0.5, middle)) {
          const gp_Pnt straight((chain[i].p.XYZ() + chain[i + 1].p.XYZ()) / 2);
          const double chord = chain[i].p.Distance(chain[i + 1].p), bulge = straight.Distance(middle.p);
          // A cubic through spots this close misses by about bulge * (bulge / chord)^2.
          if (chord > 1e-6 && bulge * (bulge / chord) * (bulge / chord) > tolerance / 50) {
            finer.push_back(middle);
            split = true;
          }
        }
      }
      finer.push_back(chain.back());
      chain = std::move(finer);
      if (!split) break;
    }
    if (std::none_of(chain.begin(), chain.end(), inner)) {
      // Along the border of the face: the edges answer for it.
      bool some = false;
      for (size_t i = 0; i + 1 < chain.size() && !some; ++i) {
        Spot middle;
        some = between(turn, chain[i], chain[i + 1], 0.5, middle) && inner(middle);
      }
      if (!some) continue;
    }
    std::vector<gp_Pnt> run;
    bool whole = true;
    const auto border = [&](Spot in, Spot out) {
      for (int k = 0; k < 40; ++k) {
        Spot middle;
        if (!between(turn, in, out, 0.5, middle)) break;
        (kept(middle) ? in : out) = middle;
      }
      return in.p;
    };
    for (size_t i = 0; i < chain.size(); ++i) {
      const bool in = kept(chain[i]);
      whole = whole && in;
      if (in) {
        if (run.empty() && i > 0) run.push_back(border(chain[i], chain[i - 1]));
        run.push_back(chain[i].p);
      } else if (!run.empty()) {
        run.push_back(border(chain[i - 1], chain[i]));
        send_smooth(run, false, tolerance, sink, context);
        run.clear();
      }
    }
    if (!run.empty()) {
      const bool closed = whole && run.size() > 3 && (loop || run.front().Distance(run.back()) < 1e-6);
      send_smooth(run, closed, tolerance, sink, context);
    }
  }
}

// The parts of the edges where one side turns towards the view and the other away, and borders.
void edge_silhouette(const TopoDS_Shape& shape, const View& view, Sink sink, void* context) {
  TopTools_IndexedDataMapOfShapeListOfShape edges;
  TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, edges);
  for (int e = 1; e <= edges.Extent(); ++e) {
    const TopoDS_Edge edge = TopoDS::Edge(edges.FindKey(e));
    if (BRep_Tool::Degenerated(edge)) continue;
    double first, last;
    const occ::handle<Geom_Curve> curve = BRep_Tool::Curve(edge, first, last);
    if (curve.IsNull()) continue;
    std::vector<TopoDS_Face> faces;
    for (const TopoDS_Shape& face : edges(e)) faces.push_back(TopoDS::Face(face));
    if (faces.size() == 1) { send(curve, first, last, sink, context); continue; }
    if (faces.size() != 2 || faces[0].IsSame(faces[1])) continue;  // a seam
    struct Side {
      Turn turn;
      occ::handle<Geom2d_Curve> uv;
      double a, b, reach;
      std::shared_ptr<BRepTopAdaptor_FClass2d> inside;
    };
    std::vector<Side> sides;
    for (const TopoDS_Face& face : faces) {
      double a, b, u0, u1, v0, v1;
      const occ::handle<Geom2d_Curve> uv = BRep_Tool::CurveOnSurface(edge, face, a, b);
      if (uv.IsNull()) break;
      BRepTools::UVBounds(face, u0, u1, v0, v1);
      sides.push_back({Turn(face, view), uv, a, b, std::min(u1 - u0, v1 - v0) * 1e-3, std::make_shared<BRepTopAdaptor_FClass2d>(face, 1e-9)});
    }
    if (sides.size() != 2) continue;
    const auto value = [](Side& side, double t, bool within) {
      gp_Pnt2d q;
      gp_Vec2d d;
      side.uv->D1(side.a + (side.b - side.a) * t, q, d);
      if (within && d.Magnitude() > 1e-14) {
        const gp_Vec2d n = gp_Vec2d(-d.Y(), d.X()).Normalized() * side.reach;
        const gp_Pnt2d left = q.Translated(n), right = q.Translated(-n);
        q = side.inside->Perform(left) == TopAbs_IN ? left : right;
      }
      double f = 0;
      gp_Pnt p;
      if (!side.turn.eval(q.X(), q.Y(), f, p)) return 0;
      return f > 1e-7 ? 1 : f < -1e-7 ? -1 : 0;
    };
    const auto counts = [&](double t) {
      int a = value(sides[0], t, false), b = value(sides[1], t, false);
      if (!a || !b) { a = value(sides[0], t, true); b = value(sides[1], t, true); }
      return a != b;
    };
    const int n = 48;
    double from = -1, before = 0;
    bool on = counts(1e-4);
    if (on) from = 0;
    for (int i = 1; i <= n; ++i) {
      const double t = i == n ? 1 - 1e-4 : double(i) / n;
      const bool now = counts(t);
      if (now != on) {
        double lo = before, hi = t;
        for (int k = 0; k < 40; ++k) {
          const double middle = (lo + hi) / 2;
          (counts(middle) == on ? lo : hi) = middle;
        }
        const double at = (lo + hi) / 2;
        if (on) send(curve, first + (last - first) * from, first + (last - first) * at, sink, context);
        from = at;
        on = now;
      }
      before = t;
    }
    if (on) send(curve, first + (last - first) * from, last, sink, context);
  }
}

/* ---------------------------------------- pull ---------------------------------------- */

using At = int (*)(const void*, double, double*);

// Where a point of the curve lands: the closest point of the object, when it lies straight
// under the point (along the normal of a face). Past an outer edge there is none.
struct Landing {
  bool on = false;
  gp_Pnt p;
  int face = 0;
};

class Puller {
 public:
  Puller(const TopoDS_Shape& shape, At at, const void* curve) : at_(at), curve_(curve) {
    TopExp::MapShapes(shape, TopAbs_FACE, faces_);
    TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, edges_);
    TopExp::MapShapesAndAncestors(shape, TopAbs_VERTEX, TopAbs_FACE, corners_);
    nearest_.LoadS2(shape);
    nearest_.SetFlag(Extrema_ExtFlag_MIN);
  }
  // `face`: the face the last point landed on, kept where two faces meet.
  Landing operator()(double t, int face) {
    double xyz[3];
    if (at_(curve_, t, xyz)) throw std::runtime_error("object curves: curve point");
    const gp_Pnt from(xyz[0], xyz[1], xyz[2]);
    nearest_.LoadS1(BRepBuilderAPI_MakeVertex(from).Vertex());
    if (!nearest_.Perform() || nearest_.NbSolution() < 1) return {};
    Landing out;
    out.p = nearest_.PointOnShape2(1);
    for (int i = 1; i <= nearest_.NbSolution(); ++i) {
      const gp_Pnt p = nearest_.PointOnShape2(i);
      if (p.Distance(out.p) > 1e-6) continue;
      const TopoDS_Shape support = nearest_.SupportOnShape2(i);
      const auto type = nearest_.SupportTypeShape2(i);
      if (type == BRepExtrema_IsInFace) {
        const int k = faces_.FindIndex(support);
        if (!out.on || k == face) { out.on = true; out.face = k; }
        continue;
      }
      const auto& around = type == BRepExtrema_IsOnEdge ? edges_ : corners_;
      if (!around.Contains(support)) continue;
      for (const TopoDS_Shape& side : around.FindFromKey(support)) {
        const int k = faces_.FindIndex(side);
        if ((!out.on || k == face) && under(TopoDS::Face(side), from, p)) { out.on = true; out.face = k; }
      }
    }
    return out;
  }

 private:
  static bool under(const TopoDS_Face& face, const gp_Pnt& from, const gp_Pnt& p) {
    const gp_Vec up(p, from);
    if (up.Magnitude() < 1e-7) return true;
    const occ::handle<Geom_Surface> surface = BRep_Tool::Surface(face);
    GeomAPI_ProjectPointOnSurf foot(p, surface);
    if (foot.NbPoints() < 1) return false;
    double u, v;
    foot.LowerDistanceParameters(u, v);
    gp_Pnt q;
    gp_Vec du, dv;
    surface->D1(u, v, q, du, dv);
    const gp_Vec n = du.Crossed(dv);
    if (n.Magnitude() < 1e-12) return false;
    return n.Crossed(up).Magnitude() < 1e-5 * n.Magnitude() * up.Magnitude();
  }
  At at_;
  const void* curve_;
  TopTools_IndexedMapOfShape faces_;
  TopTools_IndexedDataMapOfShapeListOfShape edges_, corners_;
  BRepExtrema_DistShapeShape nearest_;
};

// One smooth stretch of a curve, pulled.
void pull_span(Puller& pull, double first, double last, bool closed, double tolerance, Sink sink, void* context) {
  struct Step { double t; Landing at; };
  const auto together = [](const Step& a, const Step& b) { return a.at.on == b.at.on && (!a.at.on || a.at.face == b.at.face); };
  const int n = 32;
  std::vector<Step> steps;
  for (int i = 0; i <= n; ++i) {
    const double t = first + (last - first) * i / n;
    steps.push_back({t, pull(t, steps.empty() ? 0 : steps.back().at.face)});
  }
  for (int round = 0; round < 6; ++round) {
    std::vector<Step> finer;
    bool split = false;
    for (size_t i = 0; i + 1 < steps.size(); ++i) {
      const Step &a = steps[i], &b = steps[i + 1];
      finer.push_back(a);
      if (!a.at.on || !together(a, b)) continue;
      const double t = (a.t + b.t) / 2;
      const Step middle{t, pull(t, a.at.face)};
      const double chord = a.at.p.Distance(b.at.p);
      const double bulge = middle.at.on ? gp_Pnt((a.at.p.XYZ() + b.at.p.XYZ()) / 2).Distance(middle.at.p) : 0;
      // A cubic through points this close misses by about bulge * (bulge / chord)^2.
      if (!middle.at.on || (chord > 1e-6 && bulge * (bulge / chord) * (bulge / chord) > tolerance / 50)) {
        finer.push_back(middle);
        split = true;
      }
    }
    finer.push_back(steps.back());
    steps = std::move(finer);
    if (!split || steps.size() > 4000) break;
  }
  std::vector<gp_Pnt> run;
  bool whole = steps.front().at.on;
  const auto finish = [&] {
    if (run.size() > 1) send_smooth(run, false, tolerance, sink, context);
    run.clear();
  };
  for (size_t i = 0; i < steps.size(); ++i) {
    if (i > 0 && !together(steps[i - 1], steps[i])) {
      whole = false;
      Step a = steps[i - 1], b = steps[i];
      for (int k = 0; k < 40 && b.t - a.t > 1e-12; ++k) {
        const double t = (a.t + b.t) / 2;
        const Step middle{t, pull(t, a.at.face)};
        (together(a, middle) ? a : b) = middle;
      }
      if (a.at.on) run.push_back(a.at.p);
      finish();
      if (b.at.on) run.push_back(b.at.p);
      if (!together(b, steps[i])) finish();
    }
    if (steps[i].at.on) run.push_back(steps[i].at.p);
  }
  if (whole && closed && run.size() > 3 && run.front().Distance(run.back()) < 1e-6)
    send_smooth(run, true, tolerance, sink, context);
  else
    finish();
}

template <typename F>
int guarded(char* message, int capacity, F&& body) {
  const auto say = [&](const char* text) {
    if (message && capacity > 0) std::snprintf(message, size_t(capacity), "%s", text);
  };
  try { body(); return 0; }
  catch (const Standard_Failure& e) { say(e.what()); return 2; }
  catch (const std::exception& e) { say(e.what()); return 1; }
  catch (...) { say("object curves: unknown failure"); return 2; }
}

// Edges to draw: those where the object breaks (sharp, open or many-faced), or those between two
// faces that run smoothly into each other. Seams and poles are not edges of the object.
void drawn_edges(const TopoDS_Shape& shape, bool tangent, Sink sink, void* context) {
  TopTools_IndexedDataMapOfShapeListOfShape edges;
  TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, edges);
  for (int e = 1; e <= edges.Extent(); ++e) {
    const TopoDS_Edge edge = TopoDS::Edge(edges.FindKey(e));
    if (BRep_Tool::Degenerated(edge)) continue;
    double first, last;
    const occ::handle<Geom_Curve> curve = BRep_Tool::Curve(edge, first, last);
    if (curve.IsNull()) continue;
    std::vector<TopoDS_Face> faces;
    for (const TopoDS_Shape& face : edges(e)) faces.push_back(TopoDS::Face(face));
    if (faces.empty() || BRep_Tool::IsClosed(edge, faces[0]) || (faces.size() == 2 && faces[0].IsSame(faces[1]))) continue;
    bool smooth = faces.size() == 2;
    for (const double k : {0.2, 0.5, 0.8}) {
      if (!smooth) break;
      gp_Vec normals[2];
      for (int i = 0; i < 2 && smooth; ++i) {
        double a, b;
        const occ::handle<Geom2d_Curve> uv = BRep_Tool::CurveOnSurface(edge, faces[i], a, b);
        if (uv.IsNull()) { smooth = false; break; }
        const gp_Pnt2d q = uv->Value(a + (b - a) * k);
        gp_Pnt p;
        gp_Vec du, dv;
        BRepAdaptor_Surface(faces[i]).D1(q.X(), q.Y(), p, du, dv);
        normals[i] = du.Crossed(dv);
        if (normals[i].Magnitude() < 1e-14) smooth = false;
      }
      // Within one degree either way: which side is out does not matter here, a knife edge
      // folded right back is as rare as it is sharp.
      if (smooth && std::abs(normals[0].Normalized().Dot(normals[1].Normalized())) < 0.99985) smooth = false;
    }
    if (smooth == tangent) send(curve, first, last, sink, context);
  }
}

}  // namespace

// What a drawing of an object seen along `towards` (or from `eye`) shows: 0 the outlines of its
// round faces, 1 its sharp and open edges, 2 its tangent edges.
extern "C" int om9_occt_object_drawing(
    const char* source, size_t length, const double* placement, const double* eye, const double* towards,
    int perspective, int what, double tolerance, Sink sink, void* context, char* message, int capacity) {
  return guarded(message, capacity, [&] {
    if (!sink || !eye || !towards || !(tolerance > 0)) throw std::invalid_argument("object curves: no view");
    const TopoDS_Shape shape = placed(source, length, placement);
    if (what != 0) { drawn_edges(shape, what == 2, sink, context); return; }
    const View view{gp_Pnt(eye[0], eye[1], eye[2]), gp_Dir(towards[0], towards[1], towards[2]), perspective != 0};
    TopTools_IndexedMapOfShape faces;
    TopExp::MapShapes(shape, TopAbs_FACE, faces);
    for (int i = 1; i <= faces.Extent(); ++i) face_silhouette(TopoDS::Face(faces(i)), view, tolerance, sink, context);
  });
}

// The curves (and lone points) shared by two objects.
extern "C" int om9_occt_objects_intersection(
    const char* a, size_t a_length, const double* a_placement, const char* b, size_t b_length,
    const double* b_placement, Sink sink, void* context, char* message, int capacity) {
  return guarded(message, capacity, [&] {
    if (!sink) throw std::invalid_argument("object curves: no output");
    BRepAlgoAPI_Section section(placed(a, a_length, a_placement), placed(b, b_length, b_placement), false);
    send_section(section, sink, context);
  });
}

// The section of an object with the plane through `origin` across `normal`.
extern "C" int om9_occt_object_section(
    const char* source, size_t length, const double* placement, const double* origin, const double* normal,
    Sink sink, void* context, char* message, int capacity) {
  return guarded(message, capacity, [&] {
    if (!sink || !origin || !normal) throw std::invalid_argument("object curves: no plane");
    const gp_Pln plane(gp_Pnt(origin[0], origin[1], origin[2]), gp_Dir(normal[0], normal[1], normal[2]));
    BRepAlgoAPI_Section section(placed(source, length, placement), plane, false);
    send_section(section, sink, context);
  });
}

// The outline of an object seen along `towards`, or from `eye` in a perspective view.
extern "C" int om9_occt_object_silhouette(
    const char* source, size_t length, const double* placement, const double* eye, const double* towards,
    int perspective, double tolerance, Sink sink, void* context, char* message, int capacity) {
  return guarded(message, capacity, [&] {
    if (!sink || !eye || !towards || !(tolerance > 0)) throw std::invalid_argument("object curves: no view");
    const TopoDS_Shape shape = placed(source, length, placement);
    const View view{gp_Pnt(eye[0], eye[1], eye[2]), gp_Dir(towards[0], towards[1], towards[2]), perspective != 0};
    TopTools_IndexedMapOfShape faces;
    TopExp::MapShapes(shape, TopAbs_FACE, faces);
    for (int i = 1; i <= faces.Extent(); ++i) face_silhouette(TopoDS::Face(faces(i)), view, tolerance, sink, context);
    edge_silhouette(shape, view, sink, context);
  });
}

// The curve `at` gives (t from 0 to 1, smooth between two `breaks`), every point moved to the
// closest point of the object.
extern "C" int om9_occt_object_pull(
    const char* source, size_t length, const double* placement, At at, const void* curve, const double* breaks,
    size_t break_count, int smooth_loop, double tolerance, Sink sink, void* context, char* message, int capacity) {
  return guarded(message, capacity, [&] {
    if (!sink || !at || !breaks || break_count < 2 || !(tolerance > 0)) throw std::invalid_argument("object curves: no curve");
    Puller pull(placed(source, length, placement), at, curve);
    for (size_t i = 0; i + 1 < break_count; ++i)
      pull_span(pull, breaks[i], breaks[i + 1], smooth_loop && break_count == 2, tolerance, sink, context);
  });
}

// The closest point of the object to `point`.
extern "C" int om9_occt_object_closest(
    const char* source, size_t length, const double* placement, const double* point, Sink sink, void* context,
    char* message, int capacity) {
  return guarded(message, capacity, [&] {
    if (!sink || !point) throw std::invalid_argument("object curves: no point");
    BRepExtrema_DistShapeShape nearest(
        BRepBuilderAPI_MakeVertex(gp_Pnt(point[0], point[1], point[2])).Vertex(), placed(source, length, placement),
        Extrema_ExtFlag_MIN);
    if (nearest.IsDone() && nearest.NbSolution() > 0) send_point(nearest.PointOnShape2(1), sink, context);
  });
}
