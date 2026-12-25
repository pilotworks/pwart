// M0 exercise 1: draw a triangle without a vertex buffer.

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // TODO(M0): return a different corner for index 0, 1 and 2.
    //
    // Positions are in NDC: x and y go from -1 to 1, the center is (0, 0) and
    // y points UP. Use z = 0 and w = 1.
    //
    // All three corners are the same point for now, so nothing is visible.
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return vec4<f32>(0.2, 0.4, 1.0, 1.0);
}
