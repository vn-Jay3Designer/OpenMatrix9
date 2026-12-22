// SPDX-License-Identifier: LGPL-2.1-or-later
// Isocurves of a trimmed face, clipped to its trims in the face's own UV space.
#pragma once
#include <BRep_Tool.hxx>
#include <Geom2dAdaptor_Curve.hxx>
#include <Geom2d_Curve.hxx>
#include <NCollection_Array1.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <gp_Pnt2d.hxx>
#include <gp_Vec2d.hxx>
#include <algorithm>
#include <cmath>
#include <utility>
#include <vector>

// Every place where a trim meets an isocurve is found on the trim curve itself, and each
// stretch between two neighbouring places is kept only when a point in it lies inside the face.
// A stretch therefore never continues past a trim: a crossing listed twice, or a corner that
// two trims share, only adds an empty stretch.
class Om9FaceIsoSpans {
public:
 using Spans = std::vector<std::pair<double, double>>;

 // `ok()` is false when an edge has no curve in the face's UV space.
 Om9FaceIsoSpans(const TopoDS_Face& face, double u0, double u1, double v0, double v1)
     : low_{u0, v0}, high_{u1, v1} {
  for (TopExp_Explorer it(face.Oriented(TopAbs_FORWARD), TopAbs_EDGE); it.More(); it.Next()) {
   double a = 0., b = 0.;
   const Handle(Geom2d_Curve) curve = BRep_Tool::CurveOnSurface(TopoDS::Edge(it.Current()), face, a, b);
   if (curve.IsNull() || !std::isfinite(a) || !std::isfinite(b)) { ok_ = false; return; }
   if (b - a <= 0.) continue;
   Trim trim{Geom2dAdaptor_Curve(curve, a, b), {}};
   sample(trim, a, b);
   trims_.push_back(std::move(trim));
  }
  ok_ = !trims_.empty();
  if (!ok_) return;
  // A face without trims is bounded by the four sides of its UV rectangle. A trim that only
  // reaches as far as the rectangle, as a gem facet does, still cuts its corners off.
  whole_ = std::all_of(trims_.begin(), trims_.end(), [this](const Trim& trim) { return on_side(trim); });
 }

 bool ok() const { return ok_; }

 // axis 0: the isocurve u = value, as ranges of v. axis 1: v = value, as ranges of u.
 Spans at(int axis, double value) {
  const double lo = low_[1 - axis], hi = high_[1 - axis], range = hi - lo;
  if (whole_) return {{lo, hi}};
  std::vector<double> cuts{lo, hi};
  for (const Trim& trim : trims_) crossings(trim, axis, value, cuts);
  for (double& cut : cuts) cut = std::clamp(cut, lo, hi);
  std::sort(cuts.begin(), cuts.end());
  Spans spans;
  double from = cuts.front();
  for (size_t i = 1; i < cuts.size(); ++i) {
   const double to = cuts[i];
   if (to - from <= 1e-7 * range) continue;
   // Not the exact middle, where the corners of a symmetric face would be level with the point.
   const double middle = from + (to - from) * 0.4871;
   if (inside(axis, value, middle)) {
    if (!spans.empty() && spans.back().second == from) spans.back().second = to;
    else spans.push_back({from, to});
   }
   from = to;
  }
  return spans;
 }

private:
 struct Sample { double t; double at[2]; double slope[2]; };
 struct Trim { Geom2dAdaptor_Curve curve; std::vector<Sample> samples; };

 // Counts the trims beyond the point along `axis`, at the fixed other coordinate. This holds
 // for loops of either direction, which OCCT's own classifier does not accept.
 bool inside(int axis, double value, double middle) const {
  bool odd = false;
  std::vector<double> reach;
  for (const Trim& trim : trims_)
   for (size_t i = 1; i < trim.samples.size(); ++i) {
    const Sample &r = trim.samples[i - 1], &s = trim.samples[i];
    if ((r.at[1 - axis] > middle) == (s.at[1 - axis] > middle)) continue;
    if (r.at[axis] < value && s.at[axis] < value) continue;
    if (r.at[axis] <= value || s.at[axis] <= value) {
     reach.clear();
     root(trim, 1 - axis, middle, r.t, s.t, r.at[1 - axis] - middle, reach);
     if (reach.front() < value) continue;
    }
    odd = !odd;
   }
  return odd;
 }

 bool on_side(const Trim& trim) const {
  for (int axis = 0; axis < 2; ++axis)
   for (const double side : {low_[axis], high_[axis]})
    if (std::all_of(trim.samples.begin(), trim.samples.end(), [&](const Sample& s) {
         return std::abs(s.at[axis] - side) <= 1e-9 * (high_[axis] - low_[axis]) + 1e-12 * std::abs(side); }))
     return true;
  return false;
 }

 static double coordinate(const Trim& trim, int axis, double t) {
  const gp_Pnt2d p = trim.curve.Value(t);
  return axis == 0 ? p.X() : p.Y();
 }

 static void sample(Trim& trim, double a, double b) {
  int steps = 32;
  std::vector<double> ends{a, b};
  if (trim.curve.GetType() == GeomAbs_Line) steps = 1;
  else if (trim.curve.GetType() == GeomAbs_BSplineCurve || trim.curve.GetType() == GeomAbs_BezierCurve) {
   steps = trim.curve.Degree() == 1 ? 1 : 4 * trim.curve.Degree();
   const int spans = trim.curve.NbIntervals(GeomAbs_CN);
   NCollection_Array1<double> knots(1, spans + 1);
   trim.curve.Intervals(knots, GeomAbs_CN);
   ends.assign(knots.begin(), knots.end());
  }
  for (size_t i = 1; i < ends.size(); ++i)
   for (int k = i == 1 ? 0 : 1; k <= steps; ++k) {
    const double t = k == steps ? ends[i] : ends[i - 1] + (ends[i] - ends[i - 1]) * k / steps;
    gp_Pnt2d p; gp_Vec2d d;
    trim.curve.D1(t, p, d);
    trim.samples.push_back({t, {p.X(), p.Y()}, {d.X(), d.Y()}});
   }
 }

 void crossings(const Trim& trim, int axis, double value, std::vector<double>& cuts) const {
  for (size_t i = 0; i < trim.samples.size(); ++i) {
   const Sample& s = trim.samples[i];
   if (s.at[axis] == value) cuts.push_back(s.at[1 - axis]);
   if (i == 0) continue;
   const Sample& r = trim.samples[i - 1];
   const double before = r.at[axis] - value, after = s.at[axis] - value;
   if (before * after < 0.) root(trim, axis, value, r.t, s.t, before, cuts);
   else if (before * after > 0. && r.slope[axis] * s.slope[axis] < 0. && r.slope[axis] * before < 0.) {
    // The trim turns between the samples and may reach the isocurve and come back.
    double left = r.t, right = s.t;
    const double sign = before < 0. ? -1. : 1.;
    for (int step = 0; step < 60 && right - left > 1e-12 * (1. + std::abs(left)); ++step) {
     const double third = (right - left) / 3.;
     if (sign * coordinate(trim, axis, left + third) < sign * coordinate(trim, axis, right - third)) right -= third;
     else left += third;
    }
    const double turn = 0.5 * (left + right), reach = coordinate(trim, axis, turn) - value;
    if (reach * before < 0.) {
     root(trim, axis, value, r.t, turn, before, cuts);
     root(trim, axis, value, turn, s.t, reach, cuts);
    }
   }
  }
 }

 static void root(const Trim& trim, int axis, double value, double a, double b, double at_a, std::vector<double>& cuts) {
  for (int step = 0; step < 60; ++step) {
   const double middle = 0.5 * (a + b);
   if (middle == a || middle == b) break;
   const double at_middle = coordinate(trim, axis, middle) - value;
   if (at_middle == 0.) { a = b = middle; break; }
   if (at_middle * at_a < 0.) b = middle; else { a = middle; at_a = at_middle; }
  }
  cuts.push_back(coordinate(trim, 1 - axis, 0.5 * (a + b)));
 }

 double low_[2], high_[2];
 std::vector<Trim> trims_;
 bool ok_ = true, whole_ = false;
};
