// M0 exercise 2: draw a rectangle given in device pixels.

// Mirrors `RectUniforms` in demo.rs.
struct Uniforms {
    rect: vec4<f32>,     // left, top, right, bottom in device pixels
    color: vec4<f32>,    // premultiplied
    viewport: vec2<f32>, // target size in device pixels
}

@group(0) @binding(0) var<uniform> u: Uniforms;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // TODO(M0):
    // 1. Pick a corner of u.rect for each index 0..=5 (two triangles).
    // 2. Convert it from device pixels to NDC using u.viewport.
    //
    // Device: (0, 0) is the top-left, y points DOWN.
    // NDC:    (-1, 1) is the top-left, y points UP.
    //
    // All corners are the same point for now, so nothing is visible.
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return u.color;
}
