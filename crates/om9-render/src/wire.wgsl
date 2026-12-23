// Model wires reuse the resident line list. Each pair of vertices is an instance.
struct Uniforms {
    view_projection: mat4x4<f32>,
    model: mat4x4<f32>,
    depth_plane: vec4<f32>,
    viewport: vec2<f32>,
    padding: vec2<f32>,
    // Curve, surface and mesh width factors (0 hides), then 1 without depth cue.
    strokes: vec4<f32>,
    // Outlines: the direction to a model point p is p * w - xyz; then the width in pixels.
    sight: vec4<f32>,
    outline: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;

struct Stroke {
    @builtin(position) position: vec4<f32>,
    @location(0) colour: vec4<f32>,
};

// Unit vector on screen, in pixels, across the segment from a to b.
fn across(a: vec4<f32>, b: vec4<f32>) -> vec2<f32> {
    let tangent = (b.xy / b.w - a.xy / a.w) * u.viewport;
    return vec2<f32>(-tangent.y, tangent.x) / max(length(tangent), 1e-6);
}

fn unfolded(e: vec2<f32>) -> vec3<f32> {
    let z = 1. - abs(e.x) - abs(e.y);
    let t = max(-z, 0.);
    return vec3<f32>(e.x - select(-t, t, e.x >= 0.), e.y - select(-t, t, e.y >= 0.), z);
}

// The outline of a curved surface: mesh edges between a triangle that faces the eye and one that
// faces away. Every other edge collapses outside the view.
@vertex
fn outline(@location(0) a: vec3<f32>, @location(1) b: vec3<f32>, @location(2) normals: vec4<f32>,
           @location(3) colour: vec4<f32>, @builtin(vertex_index) corner: u32) -> Stroke {
    let hidden = Stroke(vec4<f32>(0., 0., -1., 1.), colour);
    let seen = a * u.sight.w - u.sight.xyz;
    // `seen` points away from the eye. A triangle seen edge-on counts as facing away, so the edge
    // it shares with a front triangle still closes the outline.
    let left = dot(unfolded(normals.xy), seen) < 0.;
    let right = dot(unfolded(normals.zw), seen) < 0.;
    if left == right { return hidden; }
    var ca = u.view_projection * u.model * vec4<f32>(a, 1.);
    var cb = u.view_projection * u.model * vec4<f32>(b, 1.);
    if ca.z < 0. && cb.z < 0. { return hidden; }
    if ca.z < 0. { ca = mix(ca, cb, ca.z / (ca.z - cb.z)); }
    else if cb.z < 0. { cb = mix(cb, ca, cb.z / (cb.z - ca.z)); }
    let offset = across(ca, cb) * select(-1., 1., (corner & 1u) != 0u) * u.outline.x / u.viewport;
    let clip = select(ca, cb, corner >= 2u);
    return Stroke(vec4<f32>(clip.xy + offset * clip.w, clip.zw), vec4<f32>(colour.rgb, 1.));
}

@vertex
fn wire(@location(0) a: vec3<f32>, @location(1) colour: vec4<f32>,
        @location(2) b: vec3<f32>, @builtin(vertex_index) corner: u32) -> Stroke {
    let wa = u.model * vec4<f32>(a, 1.);
    let wb = u.model * vec4<f32>(b, 1.);
    var ca = u.view_projection * wa;
    var cb = u.view_projection * wb;
    var da = dot(u.depth_plane, wa);
    var db = dot(u.depth_plane, wb);
    // Clip the centreline against the near plane before dividing by w.
    let flat_wires = u.strokes.w > 0.;
    var factor = 1.;
    if colour.a == 2. { factor = u.strokes.x; }
    else if colour.a == 3. || colour.a < 0. { factor = u.strokes.y; }
    else if colour.a == 4. { factor = u.strokes.z; }
    if factor == 0. || colour.a == select(-2., -1., flat_wires) || (ca.z < 0. && cb.z < 0.) {
        return Stroke(vec4<f32>(0., 0., -1., 1.), colour);
    }
    if ca.z < 0. {
        let t = ca.z / (ca.z - cb.z);
        ca = mix(ca, cb, t);
        da = mix(da, db, t);
    } else if cb.z < 0. {
        let t = cb.z / (cb.z - ca.z);
        cb = mix(cb, ca, t);
        db = mix(db, da, t);
    }
    let normal = across(ca, cb);
    let at_b = corner >= 2u;
    let depth = select(clamp(select(da, db, at_b), 0., 1.), 0., flat_wires);
    let width_px = factor * select(mix(2.0, 1.0, depth), 1.0, colour.a < 0. || flat_wires);
    var clip = select(ca, cb, at_b);
    if flat_wires { clip = lifted(clip, u.view_projection, u.viewport.y, colour.a); }
    let offset = normal * select(-1., 1., (corner & 1u) != 0u) * width_px / u.viewport;
    clip = vec4<f32>(clip.xy + offset * clip.w, clip.zw);
    return Stroke(clip, vec4<f32>(colour.rgb * mix(1., 0.65, depth), min(abs(colour.a), 1.)));
}

@fragment
fn shade(input: Stroke) -> @location(0) vec4<f32> {
    return input.colour;
}
