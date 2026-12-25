// Draws a rectangle given in device pixels.

// Mirrors `RectUniforms` in demo.rs.
struct Uniforms {
    rect: vec4<f32>,     // left, top, right, bottom in device pixels
    color: vec4<f32>,    // premultiplied
    viewport: vec2<f32>, // target size in device pixels
}

@group(0) @binding(0) var<uniform> u: Uniforms;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // Two triangles covering the unit square: 0 picks left/top, 1 picks right/bottom.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let position_device = mix(u.rect.xy, u.rect.zw, corners[index]);

    // Device pixels have y pointing down, NDC has y pointing up.
    let normalized = position_device / u.viewport;
    let ndc = vec2<f32>(normalized.x * 2.0 - 1.0, 1.0 - normalized.y * 2.0);
    return vec4<f32>(ndc, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return u.color;
}
