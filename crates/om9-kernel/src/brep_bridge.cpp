// SPDX-License-Identifier: LGPL-2.1-or-later
// A synchronous snapshot operation. All native objects die before returning; the Rust sink copies
// bounded immutable arrays. No OCCT object or topology index becomes a persistent document ID.
#include "brep_snapshot.hxx"

#include <BRepGProp.hxx>
#include <GeomConvert.hxx>
#include <Geom_BSplineSurface.hxx>
#include <Geom_BezierSurface.hxx>
#include <BRepGProp_Domain.hxx>
#include <BRepGProp_Face.hxx>
#include <BRepGProp_VinertGK.hxx>
#include <BRepAdaptor_Curve2d.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepTools_ShapeSet.hxx>
#include <BRepTools_WireExplorer.hxx>
#include <TopoDS_Iterator.hxx>
#include <BRepPrimAPI_MakeBox.hxx>
#include <BRepPrimAPI_MakeSphere.hxx>
#include <BRepBuilderAPI_MakeSolid.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakePolygon.hxx>
#include <BRepBuilderAPI_Sewing.hxx>
#include <BRepBuilderAPI_GTransform.hxx>
#include <gp_GTrsf.hxx>
#include <gp_Trsf.hxx>
#include <gp_Quaternion.hxx>
#include <gp_Vec.hxx>
#include <Bnd_Box.hxx>
#include <BRepBndLib.hxx>
#include <GProp_GProps.hxx>
#include <ShapeFix_Shape.hxx>
#include <TopTools_IndexedDataMapOfShapeListOfShape.hxx>
#include <TopTools_ListOfShape.hxx>
#include <TopoDS_Shell.hxx>
#include <TopLoc_Location.hxx>

#include <algorithm>
#include <limits>
#include <vector>

// Area of a plane, a cylinder or an extruded wall, and the signed volume between it and `apex`.
// On S(u,v) = C(u) + v D neither the area density |C' x D| nor the flux (C - apex) . (C' x D)
// depends on v, so by Green's theorem both are integrals of one variable along the trims: exact
// to rounding and quick, where surface quadrature on a cut wall does not see the knots of C,
// takes a second or more and still ends at 2e-10. False when the face has another shape.
// A wall that was stored as a spline: degree 1 with one span along D, and both rows of poles the
// same curve. 1 when D runs along v, 2 when it runs along u, 0 for any other surface.
static int om9_spline_wall(const BRepAdaptor_Surface& surface) {
 const auto type = surface.GetType();
 if (type != GeomAbs_BSplineSurface && type != GeomAbs_BezierSurface) return 0;
 const Handle(Geom_BSplineSurface) spline = type == GeomAbs_BSplineSurface ? surface.BSpline()
  : GeomConvert::SurfaceToBSplineSurface(surface.Bezier());
 if (spline.IsNull()) return 0;
 const auto straight = [&](bool along_v) {
  if ((along_v ? spline->VDegree() : spline->UDegree()) != 1 || (along_v ? spline->NbVPoles() : spline->NbUPoles()) != 2) return false;
  const int count = along_v ? spline->NbUPoles() : spline->NbVPoles();
  const auto pole = [&](int k, int row) { return along_v ? spline->Pole(k, row) : spline->Pole(row, k); };
  const auto weight = [&](int k, int row) { return along_v ? spline->Weight(k, row) : spline->Weight(row, k); };
  const gp_XYZ d = pole(1, 2).XYZ() - pole(1, 1).XYZ();
  for (int k = 1; k <= count; ++k) {
   const gp_XYZ a = pole(k, 1).XYZ(), b = pole(k, 2).XYZ();
   const double size = d.Modulus() + a.Modulus() + b.Modulus();
   if ((b - a - d).Modulus() > 1.0e-14 * size || std::fabs(weight(k, 1) - weight(k, 2)) > 1.0e-14 * weight(k, 1)) return false;
  }
  return d.Modulus() > 0.0;
 };
 return straight(true) ? 1 : straight(false) ? 2 : 0;
}

struct Om9WallShare { double area = 0.0, volume = 0.0; };
static bool om9_ruled_share(const TopoDS_Face& face, const gp_Pnt& apex, Om9WallShare& share) {
 const BRepAdaptor_Surface surface(face, false);
 const GeomAbs_SurfaceType type = surface.GetType();
 int spline = -1;
 if (type != GeomAbs_Plane && type != GeomAbs_Cylinder && type != GeomAbs_SurfaceOfExtrusion) spline = om9_spline_wall(surface);
 if (spline == 0) return false;
 // x runs along C and y along D; the trims turn the other way round when D runs along u.
 const bool turned = spline == 2;
 const double base = spline < 0 ? 0.0 : turned ? surface.FirstUParameter() : surface.FirstVParameter();
 // Gauss 7, Kronrod 15.
 static const double nodes[8] = {0.991455371120812639206854697526329, 0.949107912342758524526189684047851,
  0.864864423359769072789712788640926, 0.741531185599394439863864773280788, 0.586087235467691130294144838693013,
  0.405845151377397166906606412076961, 0.207784955007898467600689403773245, 0.0};
 static const double kronrod[8] = {0.022935322010529224963732008058970, 0.063092092629978553290700663189204,
  0.104790010322250183839876322541518, 0.140653259715525918745189590510238, 0.169004726639267902826583426598550,
  0.190350578064785409913256402421014, 0.204432940075298892414161999234649, 0.209482141084727828012999174891714};
 static const double gauss[4] = {0.129484966168869693270611432679082, 0.279705391489276667901467771423780,
  0.381830050505118944950369775488975, 0.417959183673469387755102040816327};
 const TopoDS_Face forward = TopoDS::Face(face.Oriented(TopAbs_FORWARD));
 int spans = 0;
 // How far the trims reach from the base along D. The rounding of a trim that runs along the base
 // is held against this and not against its own y, which is rounding too and never settles.
 double low_u, high_u, low_v, high_v;
 BRepTools::UVBounds(forward, low_u, high_u, low_v, high_v);
 const double reach = turned ? std::max(std::fabs(low_u - base), std::fabs(high_u - base))
  : std::max(std::fabs(low_v - base), std::fabs(high_v - base));
 const auto weigh = [&](const gp_Pnt2d& uv, const gp_Vec2d& along) {
  gp_Pnt point; gp_Vec du, dv;
  const double x = turned ? uv.Y() : uv.X(), y = (turned ? uv.X() : uv.Y()) - base, dx = turned ? along.Y() : along.X();
  if (turned) surface.D1(base, x, point, du, dv);
  else surface.D1(x, base, point, du, dv);
  const gp_Vec normal = du.Crossed(dv);
  const gp_Vec arm(apex, point);
  const double step = turned ? y * dx : -y * dx, density = normal.Magnitude();
  // The last two are the sizes the sums are held against; the 1e-2 stands for rounding where
  // the trim runs along D or the wall points at the apex.
  const double size = density * reach * (std::fabs(dx) + 1.0e-2 * along.Magnitude());
  return std::array<double, 4>{density * step, arm.Dot(normal) * step, size, size * arm.Magnitude()};
 };
 // Where C breaks. The rules can agree on a wrong value beside such a break, so spans end there.
 std::vector<double> breaks;
 if (type != GeomAbs_Plane && type != GeomAbs_Cylinder) {
  NCollection_Array1<double> found(1, (turned ? surface.NbVIntervals(GeomAbs_CN) : surface.NbUIntervals(GeomAbs_CN)) + 1);
  if (turned) surface.VIntervals(found, GeomAbs_CN);
  else surface.UIntervals(found, GeomAbs_CN);
  for (int k = found.Lower(); k <= found.Upper(); ++k) breaks.push_back(found(k));
 }
 const double period = turned ? (surface.IsVPeriodic() ? surface.VPeriod() : 0.0) : surface.IsUPeriodic() ? surface.UPeriod() : 0.0;
 std::array<double, 2> total{0.0, 0.0};
 for (TopoDS_Iterator loop(forward); loop.More(); loop.Next()) {
  if (loop.Value().ShapeType() != TopAbs_WIRE) continue;
  const TopoDS_Wire wire = TopoDS::Wire(loop.Value());
  // In running order, so that the gap between two trims, up to a tolerance wide, can be closed.
  std::vector<TopoDS_Edge> trims;
  size_t whole = 0;
  for (TopoDS_Iterator it(wire); it.More(); it.Next())
   if (it.Value().Orientation() == TopAbs_FORWARD || it.Value().Orientation() == TopAbs_REVERSED) ++whole;
  for (BRepTools_WireExplorer it(wire, forward); it.More(); it.Next()) trims.push_back(it.Current());
  const bool ordered = trims.size() == whole;
  if (!ordered) {
   trims.clear();
   for (TopoDS_Iterator it(wire); it.More(); it.Next())
    if (it.Value().Orientation() == TopAbs_FORWARD || it.Value().Orientation() == TopAbs_REVERSED)
     trims.push_back(TopoDS::Edge(it.Value()));
  }
  if (trims.empty()) return false;
  std::vector<std::pair<gp_Pnt2d, gp_Pnt2d>> ends;
  for (const TopoDS_Edge& edge : trims) {
   double first = 0.0, last = 0.0;
   if (BRep_Tool::CurveOnSurface(edge, forward, first, last).IsNull()) return false;
   const BRepAdaptor_Curve2d trim(edge, forward);
   const auto at = [&](double t) {
    gp_Pnt2d uv; gp_Vec2d along;
    trim.D1(t, uv, along);
    return weigh(uv, along);
   };
   std::array<double, 2> sum{0.0, 0.0};
   NCollection_Array1<double> knots(1, trim.NbIntervals(GeomAbs_CN) + 1);
   trim.Intervals(knots, GeomAbs_CN);
   std::vector<double> stops;
   const auto along_c = [&](double t) { return turned ? trim.Value(t).Y() : trim.Value(t).X(); };
   for (int k = knots.Lower(); k < knots.Upper(); ++k) {
    stops.push_back(knots(k));
    constexpr int steps = 16;
    double t0 = knots(k), u0 = along_c(t0);
    for (int n = 1; n <= steps && !breaks.empty(); ++n) {
     const double t1 = knots(k) + (knots(k + 1) - knots(k)) * n / steps, u1 = along_c(t1);
     const double left = std::min(u0, u1), right = std::max(u0, u1);
     for (const double at_break : breaks) {
      const double first_turn = period > 0.0 ? std::ceil((left - at_break) / period) : 0.0;
      for (double goal = at_break + first_turn * period; goal < right; goal += period) {
       if (goal > left) {
        double from = t0, to = t1;
        for (int half = 0; half < 60; ++half) {
         const double middle = 0.5 * (from + to);
         ((along_c(middle) < goal) == (u0 < goal) ? from : to) = middle;
        }
        stops.push_back(0.5 * (from + to));
       }
       if (period <= 0.0) break;
      }
     }
     t0 = t1;
     u0 = u1;
    }
   }
   stops.push_back(knots(knots.Upper()));
   std::sort(stops.begin(), stops.end());
   // Halved further where the two rules differ.
   struct Span { double from, to; int depth; };
   std::vector<Span> open;
   for (size_t k = 0; k + 1 < stops.size(); ++k)
    if (stops[k] < stops[k + 1]) open.push_back({stops[k], stops[k + 1], 0});
   struct Rule { double fine[2] = {0.0, 0.0}, rough[2] = {0.0, 0.0}, size[2] = {0.0, 0.0}; };
   const auto measure = [&](const Span& span) {
    const double middle = 0.5 * (span.from + span.to), half = 0.5 * (span.to - span.from);
    Rule rule;
    for (int n = 0; n < 8; ++n) for (int side = n == 7 ? 1 : -1; side <= 1; side += 2) {
     const auto value = at(middle + side * half * nodes[n]);
     for (int q = 0; q < 2; ++q) {
      rule.fine[q] += kronrod[n] * value[q];
      rule.size[q] += kronrod[n] * value[size_t(q) + 2];
      if (n % 2) rule.rough[q] += gauss[n / 2] * value[q];
     }
    }
    return rule;
   };
   // Where C turns to run along D the density falls to nothing and only rounding is left of it,
   // which no halving settles: a span is held against the whole trim as well as against itself.
   double usual[2] = {0.0, 0.0}, length = 0.0;
   for (const Span& span : open) {
    const Rule rule = measure(span);
    for (int q = 0; q < 2; ++q) usual[q] += rule.size[q] * (span.to - span.from);
    length += span.to - span.from;
   }
   for (int q = 0; q < 2 && length > 0.0; ++q) usual[q] /= length;
   while (!open.empty()) {
    const Span span = open.back();
    open.pop_back();
    const double middle = 0.5 * (span.from + span.to), half = 0.5 * (span.to - span.from);
    const Rule rule = measure(span);
    const double* const fine = rule.fine;
    const double* const rough = rule.rough;
    const double size[2] = {std::max(rule.size[0], usual[0]), std::max(rule.size[1], usual[1])};
    const bool settled = std::fabs(fine[0] - rough[0]) <= 1.0e-13 * size[0] && std::fabs(fine[1] - rough[1]) <= 1.0e-13 * size[1];
    if (++spans > 100000) return false;
    if (!settled && span.depth < 40) {
     open.push_back({middle, span.to, span.depth + 1});
     open.push_back({span.from, middle, span.depth + 1});
     continue;
    }
    for (int q = 0; q < 2; ++q) sum[q] += half * fine[q];
   }
   const bool back = edge.Orientation() == TopAbs_REVERSED;
   for (int q = 0; q < 2; ++q) total[q] += back ? -sum[q] : sum[q];
   ends.emplace_back(trim.Value(back ? last : first), trim.Value(back ? first : last));
  }
  if (ordered) for (size_t k = 0; k < ends.size(); ++k) {
   const gp_Pnt2d from = ends[k].second, to = ends[(k + 1) % ends.size()].first;
   const auto gap = weigh(gp_Pnt2d(0.5 * (from.XY() + to.XY())), gp_Vec2d(from, to));
   for (int q = 0; q < 2; ++q) total[q] += gap[q];
  }
 }
 if (!spans) return false;
 share.area = std::fabs(total[0]);
 share.volume = total[1] / 3.0;
 if (face.Orientation() == TopAbs_REVERSED) share.volume = -share.volume;
 else if (face.Orientation() != TopAbs_FORWARD) share.volume = 0.0;
 return std::isfinite(share.area) && std::isfinite(share.volume);
}

// Signed volume, face by face from one apex. Other surfaces need adaptive quadrature: the no-Eps
// overload uses a fixed Gauss rule, and its error must not be mistaken for a geometry defect.
static double om9_exact_volume(const TopoDS_Shape& shape) {
 gp_XYZ middle(0.0, 0.0, 0.0);
 int corners = 0;
 for (TopExp_Explorer it(shape, TopAbs_VERTEX); it.More(); it.Next(), ++corners)
  middle += BRep_Tool::Pnt(TopoDS::Vertex(it.Current())).XYZ();
 const gp_Pnt apex(corners ? middle / corners : middle);
 double volume = 0.0;
 for (TopExp_Explorer it(shape, TopAbs_FACE); it.More(); it.Next()) {
  const TopoDS_Face face = TopoDS::Face(it.Current());
  if (face.Orientation() != TopAbs_FORWARD && face.Orientation() != TopAbs_REVERSED) continue;
  Om9WallShare wall;
  if (om9_ruled_share(face, apex, wall)) { volume += wall.volume; continue; }
  BRepGProp_Face surface(true);
  surface.Load(face);
  BRepGProp_VinertGK part;
  part.SetLocation(apex);
  double error;
  if (face.NbChildren() == 0) error = part.Perform(surface, 1.0e-12);
  else {
   BRepGProp_Domain domain;
   domain.Init(face);
   error = part.Perform(surface, domain, 1.0e-12);
  }
  if (error < 0.0) throw std::runtime_error("BRep volume integration failed");
  volume += part.Mass();
 }
 return volume;
}

static double om9_exact_area(const TopoDS_Shape& shape) {
 double area = 0.0;
 for (TopExp_Explorer it(shape, TopAbs_FACE); it.More(); it.Next()) {
  Om9WallShare wall;
  if (om9_ruled_share(TopoDS::Face(it.Current()), gp_Pnt(), wall)) { area += wall.area; continue; }
  GProp_GProps part;
  BRepGProp::SurfaceProperties(it.Current(), part, 1.0e-12);
  area += std::fabs(part.Mass());
 }
 return area;
}

// Descriptor visitation is opt-in and only valid during the snapshot sink.
// Subshape bytes are streamed to Rust for hashing; no native descriptor string
// or OCCT shape handle is retained by Rust after the synchronous callback.
using Om9TopologySink = int (*)(void*, int, int, uint32_t, uint32_t, int, const char*, size_t);
using Om9SignatureSink = int (*)(void*, int, size_t, const double*);
using Om9SourceHandleSink = int (*)(void*, const void*);

static void om9_emit_source_signatures(const TopoDS_Shape& shape, size_t max_nodes,
                                       Om9SignatureSink sink, void* context) {
  TopTools_IndexedMapOfShape maps[3];
  const TopAbs_ShapeEnum types[3] = {TopAbs_FACE, TopAbs_EDGE, TopAbs_VERTEX};
  size_t total = 0;
  for (int kind = 0; kind < 3; ++kind) {
   TopExp::MapShapes(shape, types[kind], maps[kind]);
   const auto count = size_t(maps[kind].Extent());
   if (count > max_nodes - total) throw std::length_error("signature topology budget");
   total += count;
  }
  if (sink(context, -1, total, nullptr)) throw std::runtime_error("signature allocation refused");
  for (int kind = 0; kind < 3; ++kind) {
   for (int i = 1; i <= maps[kind].Extent(); ++i) {
    if (sink(context, -2, 0, nullptr)) throw std::runtime_error("signature canceled");
    double values[7] = {};
    if (kind == 2) {
     const gp_Pnt point = BRep_Tool::Pnt(TopoDS::Vertex(maps[kind](i)));
     values[0] = values[3] = point.X(); values[1] = values[4] = point.Y(); values[2] = values[5] = point.Z();
    } else {
     GProp_GProps properties;
     if (kind == 0) {
      BRepGProp::SurfaceProperties(maps[kind](i), properties, 1.0e-12);
      const gp_Pnt center = properties.CentreOfMass();
      values[0] = values[3] = center.X(); values[1] = values[4] = center.Y(); values[2] = values[5] = center.Z();
     } else {
      const TopoDS_Edge edge = TopoDS::Edge(maps[kind](i));
      TopoDS_Vertex first, last;
      TopExp::Vertices(edge, first, last, true);
      if (first.IsNull() || last.IsNull()) throw std::invalid_argument("signature edge endpoints");
      const gp_Pnt a = BRep_Tool::Pnt(first), b = BRep_Tool::Pnt(last);
      values[0] = a.X(); values[1] = a.Y(); values[2] = a.Z();
      values[3] = b.X(); values[4] = b.Y(); values[5] = b.Z();
      BRepGProp::LinearProperties(edge, properties);
     }
     values[6] = properties.Mass();
    }
    if (sink(context, kind, size_t(i - 1), values)) throw std::runtime_error("signature output refused");
   }
  }
}

// Only valid while the snapshot callback owns the exact native root.
extern "C" int om9_occt_snapshot_signatures(const void* handle, size_t max_nodes,
                                            Om9SignatureSink sink, void* context) {
 try {
  if (!handle || !sink) throw std::invalid_argument("invalid signature snapshot");
  om9_emit_source_signatures(*static_cast<const TopoDS_Shape*>(handle), max_nodes, sink, context);
  return 0;
 } catch (...) { return 1; }
}

// The indices belong only to this source read. They are not UUIDs and must
// not be associated with an older display without a topology proof. OCCT's
// source parser and topology maps allocate outside the Rust memory budget.
extern "C" int om9_occt_source_signatures(const char* bytes, size_t length,
                                         size_t max_nodes, Om9SignatureSink sink, void* context,
                                         Om9SourceHandleSink handle_sink, void* handle_context,
                                         char* message, int capacity) {
 try {
  if (!bytes || !length || !sink) throw std::invalid_argument("invalid signature input");
  if (sink(context, -2, 0, nullptr)) throw std::runtime_error("signature canceled");
  std::istringstream input(std::string(bytes, length));
  BRep_Builder builder;
  TopoDS_Shape shape;
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull()) throw std::invalid_argument("invalid signature source");
  if (handle_sink && handle_sink(handle_context, &shape)) throw std::runtime_error("signature topology refused");
  om9_emit_source_signatures(shape, max_nodes, sink, context);
  return 0;
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown signature failure");
 }
 return 1;
}
namespace {
class Om9TopologyStream final : public std::streambuf {
 public:
  Om9TopologyStream(Om9TopologySink sink, void* context, size_t& remaining)
      : sink_(sink), context_(context), remaining_(remaining) {}
 protected:
  std::streamsize xsputn(const char* data, std::streamsize size) override {
   if (size < 0 || size_t(size) > remaining_) throw std::length_error("topology descriptor budget");
   // OCCT emits many tiny numeric tokens. Charge every byte before buffering
   // and flush at each descriptor boundary so hashes remain per subshape.
   remaining_ -= size_t(size);
   for (size_t left = size_t(size); left;) {
    const size_t n = std::min(left, sizeof(bytes_) - used_);
    std::memcpy(bytes_ + used_, data, n);
    used_ += n;
    left -= n;
    data += n;
    if (used_ == sizeof(bytes_)) sync();
   }
   return size;
  }
  int sync() override {
   if (used_ && sink_(context_, 1, 0, 0, 0, 0, bytes_, used_))
    throw std::runtime_error("topology descriptor refused");
   used_ = 0;
   return 0;
  }
  int_type overflow(int_type value) override {
   if (traits_type::eq_int_type(value, traits_type::eof())) return traits_type::not_eof(value);
   const char byte = traits_type::to_char_type(value);
   return xsputn(&byte, 1) == 1 ? value : traits_type::eof();
  }
 private:
  Om9TopologySink sink_;
  void* context_;
  size_t& remaining_;
  char bytes_[8192];
  size_t used_ = 0;
};
}

extern "C" int om9_occt_visit_snapshot_topology(const void* handle, size_t max_nodes,
                                                size_t max_bytes, Om9TopologySink sink, void* context) {
 try {
  if (!handle || !sink) throw std::invalid_argument("invalid topology visit");
  const auto& shape = *static_cast<const TopoDS_Shape*>(handle);
  TopTools_IndexedMapOfShape maps[3];
  TopExp::MapShapes(shape, TopAbs_FACE, maps[0]);
  TopExp::MapShapes(shape, TopAbs_EDGE, maps[1]);
  TopExp::MapShapes(shape, TopAbs_VERTEX, maps[2]);
  size_t nodes = 0, remaining = max_bytes;
  const auto node = [&]() { if (nodes >= max_nodes) throw std::length_error("topology visit nodes"); ++nodes; };
  for (int kind = 0; kind < 3; ++kind) {
   for (int index = 1; index <= maps[kind].Extent(); ++index) {
    node();
    const auto& element = maps[kind](index);
    if (sink(context, 0, kind, uint32_t(index - 1), 0, int(element.Orientation()), nullptr, 0))
     throw std::runtime_error("topology descriptor refused");
    Om9TopologyStream buffer(sink, context, remaining);
    std::ostream stream(&buffer);
    stream.exceptions(std::ios::badbit | std::ios::failbit);
    BRepTools::Write(element, stream, false, false, TopTools_FormatVersion_CURRENT);
    stream.flush();
    if (sink(context, 2, kind, uint32_t(index - 1), 0, int(element.Orientation()), nullptr, 0))
     throw std::runtime_error("topology descriptor refused");
   }
  }
  for (int parent_kind = 0; parent_kind < 2; ++parent_kind) {
   const auto child_type = parent_kind == 0 ? TopAbs_EDGE : TopAbs_VERTEX;
   for (int parent = 1; parent <= maps[parent_kind].Extent(); ++parent) {
    for (TopExp_Explorer child(maps[parent_kind](parent), child_type); child.More(); child.Next()) {
     node();
     const int index = maps[parent_kind + 1].FindIndex(child.Current());
     if (!index || sink(context, 3, parent_kind, uint32_t(parent - 1), uint32_t(index - 1),
                        int(child.Current().Orientation()), nullptr, 0))
      throw std::runtime_error("topology incidence refused");
    }
   }
  }
  return 0;
 } catch (...) { return 1; }
}

// Stream the root and explicit subshape references from the very same
// snapshot. Rust owns the resulting bytes and associates UUIDs in map order.
// OCCT's temporary native allocations are not bounded by max_bytes.
extern "C" int om9_occt_write_snapshot_shape_set(const void* handle, size_t max_nodes,
                                                 size_t max_bytes, Om9TopologySink sink, void* context) {
 try {
  if (!handle || !sink) throw std::invalid_argument("invalid shape set snapshot");
  const auto& shape = *static_cast<const TopoDS_Shape*>(handle);
  if (shape.IsNull()) throw std::invalid_argument("null shape set root");
  TopTools_IndexedMapOfShape maps[3];
  const TopAbs_ShapeEnum kinds[3] = {TopAbs_FACE, TopAbs_EDGE, TopAbs_VERTEX};
  size_t total = 0;
  for (int kind = 0; kind < 3; ++kind) {
   TopExp::MapShapes(shape, kinds[kind], maps[kind]);
   const auto count = size_t(maps[kind].Extent());
   if (count > max_nodes - total) throw std::length_error("shape set topology budget");
   total += count;
  }
  if (maps[0].IsEmpty()) throw std::invalid_argument("shape set has no faces");
  BRepTools_ShapeSet shapes(false, false);
  shapes.Add(shape);
  size_t remaining = max_bytes;
  Om9TopologyStream buffer(sink, context, remaining);
  std::ostream output(&buffer);
  output.exceptions(std::ios::badbit | std::ios::failbit);
  output << "OM9-SHAPESET 1\n" << maps[0].Extent() << ' ' << maps[1].Extent()
         << ' ' << maps[2].Extent() << '\n';
  shapes.Write(output);
  shapes.Write(shape, output);
  output << '\n';
  for (int kind = 0; kind < 3; ++kind) {
   for (int index = 1; index <= maps[kind].Extent(); ++index) {
    shapes.Write(maps[kind](index), output);
    output << '\n';
   }
  }
  output.flush();
  return 0;
 } catch (...) { return 1; }
}

// Decode and verify explicit references against the restored root before
// emitting a private B-rep snapshot. OCCT's internal parser allocations are
// not bounded by max_bytes: this entrypoint is not yet for untrusted files.
static int om9_read_shape_set(
    const char* bytes, size_t length, double deflection, double angular,
    size_t max_points, size_t max_nodes, size_t max_bytes,
    Om9TopologySink mapping_sink, void* mapping_context,
    Om9BrepSink snapshot_sink, void* snapshot_context, Om9SignatureSink signature_sink,
    void* signature_context, char* message, int capacity) {
 try {
  if (!bytes || !length || length > max_bytes || !mapping_sink || (!snapshot_sink && !signature_sink))
   throw std::invalid_argument("invalid shape set input");
  std::istringstream input(std::string(bytes, length));
  std::string header;
  std::getline(input, header);
  if (header != "OM9-SHAPESET 1") throw std::invalid_argument("shape set version");
  uint64_t counts[3] = {0, 0, 0};
  if (!(input >> counts[0] >> counts[1] >> counts[2]))
   throw std::invalid_argument("shape set counts");
  size_t total = 0;
  for (auto count : counts) {
   if (count > uint64_t(std::numeric_limits<int>::max()) || count > uint64_t(max_nodes - total))
    throw std::length_error("shape set topology budget");
   total += size_t(count);
  }
  if (!counts[0]) throw std::invalid_argument("shape set has no faces");
  input >> std::ws;
  BRepTools_ShapeSet shapes(false, false);
  shapes.Read(input);
  TopoDS_Shape root;
  shapes.Read(root, input);
  if (!input || root.IsNull() || !BRepCheck_Analyzer(root).IsValid())
   throw std::invalid_argument("invalid shape set root");
  TopTools_IndexedMapOfShape maps[3];
  const TopAbs_ShapeEnum kinds[3] = {TopAbs_FACE, TopAbs_EDGE, TopAbs_VERTEX};
  for (int kind = 0; kind < 3; ++kind) {
   TopExp::MapShapes(root, kinds[kind], maps[kind]);
   if (uint64_t(maps[kind].Extent()) != counts[kind])
    throw std::invalid_argument("shape set topology count mismatch");
   std::vector<unsigned char> seen(size_t(counts[kind]), 0);
   for (uint32_t old_index = 0; old_index < counts[kind]; ++old_index) {
    TopoDS_Shape reference;
    shapes.Read(reference, input);
    if (!input || reference.IsNull() || reference.ShapeType() != kinds[kind])
     throw std::invalid_argument("invalid shape set reference");
    const int new_index = maps[kind].FindIndex(reference);
    if (!new_index || seen[size_t(new_index - 1)] ||
        reference.Orientation() != maps[kind](new_index).Orientation())
     throw std::invalid_argument("ambiguous shape set reference");
    seen[size_t(new_index - 1)] = 1;
    if (mapping_sink(mapping_context, 0, kind, old_index, uint32_t(new_index - 1),
                     int(reference.Orientation()), nullptr, 0))
     throw std::runtime_error("shape set mapping refused");
   }
  }
  input >> std::ws;
  if (!input.eof()) throw std::invalid_argument("trailing shape set data");
  if (signature_sink) {
   om9_emit_source_signatures(root, max_nodes, signature_sink, signature_context);
   return 0;
  }
  std::ostringstream source_stream;
  BRepTools::Write(root, source_stream, false, false, TopTools_FormatVersion_CURRENT);
  const std::string source = source_stream.str();
  if (source.empty() || source.size() > max_bytes) throw std::length_error("shape set source budget");
  // Retain this exact root while emitting, so the mapping above and the
  // callback's face/edge/vertex indices describe the same native shapes.
  return om9_emit_brep_snapshot(root, deflection, max_points, max_nodes, max_bytes,
      snapshot_sink, snapshot_context, message, capacity, angular, nullptr, nullptr,
      false, false, source.data(), source.size());
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown shape set read failure");
  return 2;
 }
}

extern "C" int om9_occt_read_snapshot_shape_set(
    const char* bytes, size_t length, double deflection, double angular,
    size_t max_points, size_t max_nodes, size_t max_bytes,
    Om9TopologySink mapping_sink, void* mapping_context,
    Om9BrepSink snapshot_sink, void* snapshot_context, char* message, int capacity) {
 return om9_read_shape_set(bytes, length, deflection, angular, max_points, max_nodes, max_bytes,
     mapping_sink, mapping_context, snapshot_sink, snapshot_context, nullptr, nullptr, message, capacity);
}

// Only privately captured shape-set packets have an established association
// with Rust topology IDs; external packets cannot establish that association.
extern "C" int om9_occt_shape_set_signatures(
    const char* bytes, size_t length, size_t max_nodes, size_t max_bytes,
    Om9TopologySink mapping_sink, void* mapping_context,
    Om9SignatureSink signature_sink, void* signature_context, char* message, int capacity) {
 return om9_read_shape_set(bytes, length, 0., 0., 0, max_nodes, max_bytes,
     mapping_sink, mapping_context, nullptr, nullptr, signature_sink, signature_context, message, capacity);
}


// Copy native topological vertex positions; no display triangulation is used.
extern "C" int om9_occt_brep_vertices(const char* source, size_t length, double* points,
                                       size_t expected, char* message, int capacity) {
 try {
  if (!source || !length || (expected && !points)) throw std::invalid_argument("vertices: missing input");
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull() || !BRepCheck_Analyzer(shape).IsValid()) throw std::invalid_argument("vertices: invalid B-Rep");
  TopTools_IndexedMapOfShape vertices;
  TopExp::MapShapes(shape, TopAbs_VERTEX, vertices);
  if (size_t(vertices.Extent()) != expected) throw std::invalid_argument("vertices: topology count mismatch");
  for (int i = 1; i <= vertices.Extent(); ++i) {
   const gp_Pnt point = BRep_Tool::Pnt(TopoDS::Vertex(vertices(i)));
   points[size_t(i - 1) * 3] = point.X(); points[size_t(i - 1) * 3 + 1] = point.Y(); points[size_t(i - 1) * 3 + 2] = point.Z();
  }
  return 0;
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what()); return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what()); return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown BRep vertices failure"); return 2;
 }
}

// World bounds from source surfaces, without mesh generation or a snapshot.
// A world X coordinate is a dot product with the first affine row. Rotate
// that direction onto X without deforming analytic surfaces, bound the source,
// then apply the row's magnitude and translation.
extern "C" int om9_occt_brep_world_x_bounds(const char* source, size_t length,
                                             const double* matrix, double* bounds,
                                             char* message, int capacity) {
 try {
  if (!source || !length || !matrix || !bounds) throw std::invalid_argument("bounds: missing input");
  for (int i = 0; i < 16; ++i) if (!std::isfinite(matrix[i])) throw std::invalid_argument("bounds: non-finite transform");
  const double magnitude = std::hypot(std::hypot(matrix[0], matrix[1]), matrix[2]);
  if (!std::isfinite(magnitude) || magnitude == 0.) throw std::invalid_argument("bounds: invalid direction");
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull() || !BRepCheck_Analyzer(shape).IsValid()) throw std::invalid_argument("bounds: invalid B-Rep");
  const gp_Vec direction(matrix[0] / magnitude, matrix[1] / magnitude, matrix[2] / magnitude);
  if (direction.X() != 1. || direction.Y() != 0. || direction.Z() != 0.) {
   gp_Trsf rotation;
   rotation.SetRotation(gp_Quaternion(direction, gp_Vec(1., 0., 0.)));
   shape.Move(TopLoc_Location(rotation));
  }
  Bnd_Box box;
  BRepBndLib::AddOptimal(shape, box, false, false);
  if (box.IsVoid() || box.IsOpen()) throw std::runtime_error("bounds: empty or unbounded B-Rep");
  double xmin, ymin, zmin, xmax, ymax, zmax;
  box.Get(xmin, ymin, zmin, xmax, ymax, zmax);
  bounds[0] = magnitude * xmin + matrix[3];
  bounds[1] = magnitude * xmax + matrix[3];
  if (!std::isfinite(bounds[0]) || !std::isfinite(bounds[1]) || bounds[0] > bounds[1])
   throw std::runtime_error("bounds: non-finite result");
  return 0;
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what()); return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what()); return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown BRep X bounds failure"); return 2;
 }
}

extern "C" int om9_occt_brep_world_bounds(const char* source, size_t length,
                                           const double* matrix, double* bounds,
                                           char* message, int capacity) {
 try {
  if (!source || !length || !matrix || !bounds) throw std::invalid_argument("bounds: missing input");
  for (int i = 0; i < 16; ++i) if (!std::isfinite(matrix[i])) throw std::invalid_argument("bounds: non-finite transform");
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull() || !BRepCheck_Analyzer(shape).IsValid()) throw std::invalid_argument("bounds: invalid B-Rep");
  bool identity = true;
  for (int r = 0; r < 4; ++r) for (int c = 0; c < 4; ++c)
   identity = identity && matrix[4 * r + c] == (r == c ? 1.0 : 0.0);
  bool translation = true;
  for (int r = 0; r < 3; ++r) for (int c = 0; c < 3; ++c)
   translation = translation && matrix[4 * r + c] == (r == c ? 1.0 : 0.0);
  if (!identity && translation) {
   // A GTransform converts analytic surfaces to splines even for translation;
   // applying a location preserves the exact underlying surface and its bounds.
   gp_Trsf offset;
   offset.SetTranslation(gp_Vec(matrix[3], matrix[7], matrix[11]));
   shape.Move(TopLoc_Location(offset));
  } else if (!identity) {
   gp_GTrsf affine;
   for (int r = 0; r < 3; ++r) for (int c = 0; c < 4; ++c)
    affine.SetValue(r + 1, c + 1, matrix[4 * r + c]);
   BRepBuilderAPI_GTransform transformed(shape, affine, true);
   if (!transformed.IsDone() || transformed.Shape().IsNull()) throw std::runtime_error("bounds: transform failed");
   shape = transformed.Shape();
  }
  Bnd_Box box;
  BRepBndLib::AddOptimal(shape, box, false, false);
  if (box.IsVoid() || box.IsOpen()) throw std::runtime_error("bounds: empty or unbounded B-Rep");
  box.Get(bounds[0], bounds[1], bounds[2], bounds[3], bounds[4], bounds[5]);
  for (int i = 0; i < 6; ++i) if (!std::isfinite(bounds[i])) throw std::runtime_error("bounds: non-finite result");
  return 0;
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what()); return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what()); return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown BRep bounds failure"); return 2;
 }
}

// Diagonal of a box around the shape, to choose a display deflection. No mesh.
extern "C" double om9_occt_brep_diagonal(const char* source, size_t length) {
 try {
  if (!source || !length) return 0;
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull()) return 0;
  Bnd_Box box;
  BRepBndLib::Add(shape, box, false);
  if (box.IsVoid() || box.IsOpen()) return 0;
  const double diagonal = std::sqrt(box.SquareExtent());
  return std::isfinite(diagonal) ? diagonal : 0;
 } catch (...) {
  return 0;
 }
}

extern "C" int om9_occt_brep_volume(const char* source, size_t length, double* volume) {
 try {
  if (!source || !length || !volume) return 1;
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull() || !BRepCheck_Analyzer(shape).IsValid()) return 1;
  *volume = om9_exact_volume(shape);
  return std::isfinite(*volume) ? 0 : 1;
 } catch (...) {
  return 2;
 }
}

// Inspect the canonical source without meshing. Counts are snapshot-local and
// cannot establish any mapping to persisted UUIDs.
extern "C" int om9_occt_brep_inspect_source(const char* source, size_t length,
                                             uint64_t* counts, char* message, int capacity) {
 try {
  if (!source || !length || !counts) throw std::invalid_argument("invalid BRep source");
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  if (shape.IsNull() || !BRepCheck_Analyzer(shape).IsValid())
   throw std::invalid_argument("invalid OCCT BRep source");
  const TopAbs_ShapeEnum kinds[3] = {TopAbs_FACE, TopAbs_EDGE, TopAbs_VERTEX};
  for (int i = 0; i < 3; ++i) {
   TopTools_IndexedMapOfShape map;
   TopExp::MapShapes(shape, kinds[i], map);
   counts[i] = static_cast<uint64_t>(map.Extent());
  }
  if (!counts[0]) throw std::invalid_argument("BRep source has no faces");
  return 0;
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown BRep inspection failure");
  return 2;
 }
}

extern "C" int om9_occt_brep_snapshot(const char* source, size_t source_len, int kind,
                                      const double* dimensions, double deflection, double angular_deflection,
                                      size_t max_points, size_t max_nodes, size_t max_bytes,
                                      Om9BrepSink sink, void* context, char* message,
                                      int capacity) {
 try {
  if (!sink || !dimensions || !std::isfinite(deflection) || deflection <= 0)
   throw std::invalid_argument("invalid BRep snapshot input");
  TopoDS_Shape shape;
  if (source_len) {
   if (!source || source_len > max_bytes) throw std::invalid_argument("BRep source budget");
   std::istringstream input(std::string(source, source_len));
   BRep_Builder builder;
   BRepTools::Read(shape, input, builder);
  } else if (kind == 0) {
   for (int i = 0; i < 3; ++i)
    if (!std::isfinite(dimensions[i]) || dimensions[i] <= 0)
     throw std::invalid_argument("invalid box dimensions");
   shape = BRepPrimAPI_MakeBox(dimensions[0], dimensions[1], dimensions[2]).Shape();
  } else if (kind == 1 && std::isfinite(dimensions[0]) && dimensions[0] > 0) {
   shape = BRepPrimAPI_MakeSphere(dimensions[0]).Shape();
  } else {
   throw std::invalid_argument("unsupported BRep primitive");
  }
  return om9_emit_brep_snapshot(shape, deflection, max_points, max_nodes, max_bytes, sink, context,
                                message, capacity, angular_deflection, nullptr, nullptr, false, false,
                                source_len ? source : nullptr, source_len);
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown BRep snapshot failure");
  return 2;
 }
}

// Export-only face ownership, emitted from the same parsed shape as the mesh snapshot.
extern "C" int om9_occt_brep_snapshot_grouped(const char* source, size_t source_len,
                                               double deflection, double angular_deflection,
                                               size_t max_points, size_t max_nodes, size_t max_bytes,
                                               Om9BrepSink sink, void* context,
                                               Om9FaceShellSink shell_sink, void* shell_context,
                                               int include_edge_bindings,
                                               int optimize_export_sphere,
                                               char* message, int capacity) {
 try {
  if (!source || !source_len || source_len > max_bytes || !sink || !shell_sink)
   throw std::invalid_argument("invalid grouped BRep snapshot input");
  std::istringstream input(std::string(source, source_len));
  BRep_Builder builder;
  TopoDS_Shape shape;
  BRepTools::Read(shape, input, builder);
  return om9_emit_brep_snapshot(shape, deflection, max_points, max_nodes, max_bytes, sink, context,
                                message, capacity, angular_deflection, shell_sink, shell_context,
                                include_edge_bindings != 0, optimize_export_sphere != 0, source, source_len);
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown grouped BRep snapshot failure");
  return 2;
 }
}

// Build one exact B-Rep from a closed triangle mesh: one planar face per triangle, sewn into a
// single shell and promoted to a solid. The gem asset owns the mesh; this adapter only makes the
// same authored boundary editable as OCCT topology. An open or non-manifold mesh is refused rather
// than repaired into a fake solid.
extern "C" int om9_occt_brep_from_facets(
    const double* points, size_t point_count, const uint32_t* indices, size_t index_count,
    const size_t* face_sizes, size_t face_count,
    double tolerance, double deflection, size_t max_points, size_t max_nodes, size_t max_bytes,
    Om9BrepSink sink, void* context, char* message, int capacity) {
 try {
  if (!sink || !points || !indices || point_count < 4 || face_count < 4 ||
      !std::isfinite(tolerance) || tolerance <= 0 || !std::isfinite(deflection) || deflection <= 0)
   throw std::invalid_argument("invalid mesh BRep input");
  if (point_count > max_points / 3 || face_count > max_nodes || index_count > max_bytes / sizeof(uint32_t))
   throw std::length_error("mesh BRep budget");
  for (size_t i = 0; i < point_count; ++i)
   if (!std::isfinite(points[i * 3]) || !std::isfinite(points[i * 3 + 1]) ||
       !std::isfinite(points[i * 3 + 2]))
    throw std::invalid_argument("mesh BRep point is not finite");
  for (size_t i = 0; i < index_count; ++i)
   if (indices[i] >= point_count) throw std::invalid_argument("mesh BRep corner out of range");

  BRepBuilderAPI_Sewing sewing(std::min(tolerance, 1.0e-5));
  size_t offset = 0;
  for (size_t i = 0; i < face_count; ++i) {
   const size_t size = face_sizes ? face_sizes[i] : 3;
   if (size < 3 || size > 128 || size > index_count - offset)
    throw std::invalid_argument("mesh BRep facet corner count");
   BRepBuilderAPI_MakePolygon polygon;
   const uint32_t* face_indices = indices + offset;
   for (size_t j = 0; j < size; ++j) {
    const uint32_t index = face_indices[j];
    if (std::find(face_indices, face_indices + j, index) != face_indices + j)
     throw std::invalid_argument("mesh BRep degenerate facet");
    const size_t vertex = size_t(index) * 3;
    polygon.Add(gp_Pnt(points[vertex], points[vertex + 1], points[vertex + 2]));
   }
   offset += size;
   polygon.Close();
   if (!polygon.IsDone()) throw std::runtime_error("mesh BRep facet wire failed");
   BRepBuilderAPI_MakeFace face(polygon.Wire(), Standard_True);
   if (!face.IsDone()) throw std::runtime_error("mesh BRep planar face failed");
   sewing.Add(face.Face());
  }
  if (offset != index_count) throw std::invalid_argument("mesh BRep unused facet indices");
  sewing.Perform();
  TopoDS_Shape sewed = sewing.SewedShape();
  if (sewed.IsNull()) throw std::runtime_error("mesh BRep sewing produced no shape");

  // Exactly one closed shell: every non-degenerate edge must be shared by two faces.
  TopoDS_Shell shell;
  int shells = 0;
  for (TopExp_Explorer explorer(sewed, TopAbs_SHELL); explorer.More(); explorer.Next()) {
   shell = TopoDS::Shell(explorer.Current());
   ++shells;
  }
  if (shells == 0) throw std::runtime_error("mesh BRep has no shell");
  if (shells != 1) throw std::invalid_argument("mesh BRep has more than one shell");
  TopTools_IndexedDataMapOfShapeListOfShape edges;
  TopExp::MapShapesAndAncestors(shell, TopAbs_EDGE, TopAbs_FACE, edges);
  for (int i = 1; i <= edges.Extent(); ++i) {
   if (edges.FindFromIndex(i).Extent() != 2)
    throw std::invalid_argument("mesh BRep is not closed");
  }

  BRepBuilderAPI_MakeSolid solid(shell);
  if (!solid.IsDone()) throw std::runtime_error("mesh BRep solid failed");
  TopoDS_Shape shape = solid.Solid();
  if (!BRepCheck_Analyzer(shape).IsValid()) {
   ShapeFix_Shape fix(shape);
   fix.SetPrecision(std::min(tolerance, 1.0e-7));
   fix.SetMaxTolerance(std::min(tolerance, 1.0e-5));
   fix.Perform();
   shape = fix.Shape();
   if (!BRepCheck_Analyzer(shape).IsValid()) throw std::runtime_error("mesh BRep topology is invalid");
  }
  GProp_GProps properties;
  BRepGProp::VolumeProperties(shape, properties);
  if (!std::isfinite(properties.Mass()) || properties.Mass() == 0)
   throw std::invalid_argument("mesh BRep has no volume");
  if (properties.Mass() < 0) shape.Reverse();
  // Checked just above: the snapshot does not check it again.
  return om9_emit_brep_snapshot(shape, deflection, max_points, max_nodes, max_bytes, sink, context,
                                message, capacity, 0.3, nullptr, nullptr, false, false, nullptr, 0, true);
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 1;
 } catch (...) {
  if (message && capacity > 0)
   std::snprintf(message, capacity, "Unknown mesh BRep conversion failure");
  return 2;
 }
}

// Generic measured report used by the creation-op acceptance oracle: exact volume/area, topology
// counts, closedness (every edge has two face ancestors) and the optimal bounding box. Nothing is
// derived from the display mesh. Without `area` and `bounds` only the closed body is checked: no exact
// area, no optimal box, and a volume good to a thousandth, which is many times faster.
extern "C" int om9_occt_brep_measure(const char* source, size_t length, double* volume,
                                     double* area, long long* faces, long long* edges,
                                     long long* vertices, long long* solids, long long* shells,
                                     long long* naked_edges, int* closed, double* bounds,
                                     char* message, int capacity) {
 try {
  const bool quick = !area && !bounds;
  if (!source || !length || !volume || !faces || !edges || !vertices || !solids ||
      !shells || !naked_edges || !closed || (!quick && (!area || !bounds)))
   throw std::invalid_argument("invalid BRep measure output");
  TopoDS_Shape shape;
  BRep_Builder builder;
  std::istringstream input(std::string(source, length));
  BRepTools::Read(shape, input, builder);
  // The quick report is about a body this kernel has just made and checked.
  if (shape.IsNull() || (!quick && !BRepCheck_Analyzer(shape).IsValid()))
   throw std::invalid_argument("invalid measured BRep");
  TopTools_IndexedMapOfShape face_map, edge_map, vertex_map, solid_map, shell_map;
  TopExp::MapShapes(shape, TopAbs_FACE, face_map);
  TopExp::MapShapes(shape, TopAbs_EDGE, edge_map);
  TopExp::MapShapes(shape, TopAbs_VERTEX, vertex_map);
  TopExp::MapShapes(shape, TopAbs_SOLID, solid_map);
  TopExp::MapShapes(shape, TopAbs_SHELL, shell_map);
  *faces = face_map.Extent();
  *edges = edge_map.Extent();
  *vertices = vertex_map.Extent();
  *solids = solid_map.Extent();
  *shells = shell_map.Extent();
  if (!quick) *area = om9_exact_area(shape);
  if (quick) {
   GProp_GProps properties;
   if (solid_map.Extent() > 0) BRepGProp::VolumeProperties(shape, properties, 1.0e-3, Standard_False, Standard_False);
   *volume = std::fabs(properties.Mass());
  } else if (solid_map.Extent() > 0) {
   *volume = std::fabs(om9_exact_volume(shape));
  } else {
   *volume = 0.0;
  }
  // Closedness counts face ancestry per edge occurrence: a seam edge belongs twice to its face,
  // so a cylinder or a sphere is closed while a real free boundary keeps the shape open.
  TopTools_IndexedDataMapOfShapeListOfShape edge_faces;
  TopExp::MapShapesAndAncestors(shape, TopAbs_EDGE, TopAbs_FACE, edge_faces);
  int open_edges = 0;
  for (int i = 1; i <= edge_faces.Extent(); ++i) {
   const TopoDS_Edge& edge = TopoDS::Edge(edge_faces.FindKey(i));
   if (BRep_Tool::Degenerated(edge)) continue;
   int ancestors = 0;
   for (TopTools_ListOfShape::Iterator it(edge_faces.FindFromIndex(i)); it.More(); it.Next()) {
    const TopoDS_Face& face = TopoDS::Face(it.Value());
    ancestors += BRep_Tool::IsClosed(edge, face) ? 2 : 1;
   }
   if (ancestors < 2) ++open_edges;
  }
  *naked_edges = open_edges;
  *closed = open_edges == 0 ? 1 : 0;
  if (quick) return std::isfinite(*volume) ? 0 : 1;
  Bnd_Box box;
  BRepBndLib::AddOptimal(shape, box, false, false);
  if (box.IsVoid()) throw std::invalid_argument("empty BRep bounds");
  box.Get(bounds[0], bounds[1], bounds[2], bounds[3], bounds[4], bounds[5]);
  if (!std::isfinite(*volume) || !std::isfinite(*area)) return 1;
  for (int i = 0; i < 6; ++i)
   if (!std::isfinite(bounds[i])) return 1;
  return 0;
 } catch (const Standard_Failure& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 2;
 } catch (const std::exception& e) {
  if (message && capacity > 0) std::snprintf(message, capacity, "%s", e.what());
  return 1;
 } catch (...) {
  if (message && capacity > 0) std::snprintf(message, capacity, "Unknown BRep measure failure");
  return 2;
 }
}
