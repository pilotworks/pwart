// Puts finished tiles onto the target.

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    // What to add to a pixel of the target to get to the pixel of the tile.
    @location(0) @interpolate(flat) offset: vec2<i32>,
    @location(1) @interpolate(flat) layer: u32,
}

@group(0) @binding(0) var tiles: texture_2d_array<f32>; // premultiplied

@vertex
fn vs_main(
    @builtin(vertex_index) index: u32,
    @location(0) edges: vec4<f32>, // left, top, right, bottom in NDC
    @location(1) offset: vec2<i32>,
    @location(2) layer: u32,
) -> VertexOutput {
    // Two triangles. Bit 0 picks left or right, bit 1 top or bottom.
    var corners = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let corner = corners[index];
    let position = vec2<f32>(
        select(edges.x, edges.z, (corner & 1u) != 0u),
        select(edges.y, edges.w, (corner & 2u) != 0u),
    );
    return VertexOutput(vec4<f32>(position, 0.0, 1.0), offset, layer);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureLoad(tiles, vec2<i32>(in.position.xy) + in.offset, in.layer, 0);
}
