// Draws instanced rects under any affine transform, with antialiasing.

// Mirrors `GpuTransform` in plan.rs.
struct Transform {
    matrix: vec4<f32>,      // a, b, c, d
    translation: vec2<f32>, // e, f
    // Local units per device pixel, perpendicular to the local x and y edges.
    units_per_pixel: vec2<f32>,
}

struct Frame {
    viewport: vec2<f32>, // target size in device pixels
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> transforms: array<Transform>;
@group(0) @binding(2) var<storage, read> paints: array<vec4<f32>>; // premultiplied

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    // Signed distances in device pixels, positive inside the rect.
    @location(0) to_left_top: vec2<f32>,
    @location(1) to_right_bottom: vec2<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs_main(
    @builtin(vertex_index) index: u32,
    @location(0) rect_local: vec4<f32>, // left, top, right, bottom
    @location(1) transform_id: u32,
    @location(2) paint_id: u32,
) -> VertexOutput {
    // Two triangles covering the unit square: 0 picks left/top, 1 picks right/bottom.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let transform = transforms[transform_id];

    // Grow by one pixel, so pixels that are only partly covered are shaded too.
    let grow = transform.units_per_pixel;
    let left_top = rect_local.xy - grow;
    let right_bottom = rect_local.zw + grow;
    let position_local = mix(left_top, right_bottom, corners[index]);

    let position_device = transform.matrix.xy * position_local.x
        + transform.matrix.zw * position_local.y
        + transform.translation;
    // Device pixels have y pointing down, NDC has y pointing up.
    let normalized = position_device / frame.viewport;
    let ndc = vec2<f32>(normalized.x * 2.0 - 1.0, 1.0 - normalized.y * 2.0);

    var out: VertexOutput;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.to_left_top = (position_local - rect_local.xy) / transform.units_per_pixel;
    out.to_right_bottom = (rect_local.zw - position_local) / transform.units_per_pixel;
    out.color = paints[paint_id];
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // How much of the pixel lies between each pair of edges. Unlike the usual
    // `0.5 - distance`, this stays right for rects thinner than a pixel.
    let half = vec2<f32>(0.5);
    let overlap = max(min(in.to_left_top, half) + min(in.to_right_bottom, half), vec2<f32>(0.0));
    return in.color * (overlap.x * overlap.y);
}
