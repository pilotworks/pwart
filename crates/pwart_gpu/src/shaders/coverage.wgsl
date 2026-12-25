// Computes masks of paths that were sorted into tiles by `tiles.rs` of pwart_raster. See
// there for what the data means.

struct Tile {
    first: u32,
    // The highest bit is set for the even-odd rule.
    count: u32,
    winding: i32,
    // Where the first four pixels go, or `NONE`.
    target_index: u32,
}

@group(0) @binding(0) var<storage, read> tiles: array<Tile>;
@group(0) @binding(1) var<storage, read> edges: array<vec4<f32>>;
// One byte per pixel, four in each number.
@group(0) @binding(2) var<storage, read_write> coverages: array<u32>;

const NONE: u32 = 0xffffffffu;
const EVEN_ODD_BIT: u32 = 0x80000000u;

// Numbers from one row of pixels to the next. Must match `compute.rs`.
const ROW_STRIDE: u32 = 256u;
// Workgroups next to each other. The same.
const GROUPS_PER_ROW: u32 = 256u;

// Rows inside of a pixel, for the rare ones that have no simple formula.
const SAMPLES: u32 = 64u;
// Edges in such a pixel. There are never more in a whole tile, see `tiles.rs`.
const MAX_TOUCHING: u32 = 64u;

fn is_inside(winding: i32, is_even_odd: bool) -> bool {
    if is_even_odd {
        return (winding & 1) != 0;
    }
    return winding != 0;
}

// Integral of `clamp(s, 0, 1)` from 0 to `u`.
fn ramp_area(u: f32) -> f32 {
    let v = clamp(u, 0.0, 1.0);
    return 0.5 * v * v + max(u - 1.0, 0.0);
}

// How much of the pixels between `left` and `left + 1` is on the right of a line that
// goes from `x0` to `x1`.
fn area_right_of(left: f32, x0: f32, x1: f32) -> f32 {
    let a = left + 1.0 - max(x0, x1);
    let b = left + 1.0 - min(x0, x1);
    if b - a < 0.005 {
        return clamp(0.5 * (a + b), 0.0, 1.0);
    }
    return (ramp_area(b) - ramp_area(a)) / (b - a);
}

fn x_at(edge: vec4<f32>, y: f32) -> f32 {
    let t = clamp((y - edge.y) / (edge.w - edge.y), 0.0, 1.0);
    return edge.x + (edge.z - edge.x) * t;
}

fn pixel_coverage(tile: Tile, corner: vec2<f32>) -> f32 {
    let is_even_odd = (tile.count & EVEN_ODD_BIT) != 0u;
    let count = tile.count & ~EVEN_ODD_BIT;
    let bottom = corner.y + 1.0;

    // The winding number, averaged over the pixel.
    var average = f32(tile.winding);
    // The same at the left side of the pixel, and how that is distributed from top to
    // bottom: the average, multiplied with the distance from the top.
    var left = vec2<f32>(average, 0.5 * average);
    var touching: array<u32, MAX_TOUCHING>;
    var touching_count = 0u;
    for (var i = tile.first; i < tile.first + count; i++) {
        let edge = edges[i];
        if edge.x < 0.0 {
            let height = clamp(bottom - edge.y, 0.0, 1.0);
            average += edge.z * height;
            left += edge.z * height * vec2<f32>(1.0, 1.0 - 0.5 * height);
            continue;
        }
        let top_y = max(min(edge.y, edge.w), corner.y);
        let bottom_y = min(max(edge.y, edge.w), bottom);
        if top_y >= bottom_y {
            continue;
        }
        let x0 = x_at(edge, top_y);
        let x1 = x_at(edge, bottom_y);
        if min(x0, x1) >= corner.x + 1.0 {
            continue;
        }
        let height = (bottom_y - top_y) * sign(edge.w - edge.y);
        average += height * area_right_of(corner.x, x0, x1);
        if max(x0, x1) > corner.x {
            touching[touching_count] = i;
            touching_count++;
        } else {
            let middle = 0.5 * (top_y + bottom_y) - corner.y;
            left += height * vec2<f32>(1.0, middle);
        }
    }

    // If the winding number at the left side is the same from top to bottom, and there is
    // at most one edge, the pixel has only two of them, one apart. The average then says
    // how large the part with each is.
    //
    // It is not the same if there is a horizontal edge, or several in the same place. Those
    // are not in the list, but show up here.
    let whole = round(left.x);
    let is_constant = abs(left.x - whole) < 0.001 && abs(left.y - 0.5 * whole) < 0.001;
    var is_simple = touching_count <= 1u && is_constant;
    if !is_simple {
        // The same is true if several edges only ever separate the same two numbers. Find
        // out by looking at some rows, and measure the inside there.
        var lowest = 1000000;
        var highest = -1000000;
        var inside = 0.0;
        for (var row = 0u; row < SAMPLES; row++) {
            let y = corner.y + (f32(row) + 0.5) / f32(SAMPLES);
            // At the left side of the pixel.
            var winding = tile.winding;
            for (var i = tile.first; i < tile.first + count; i++) {
                let edge = edges[i];
                if edge.x < 0.0 {
                    winding += select(0, i32(edge.z), edge.y <= y);
                } else if min(edge.y, edge.w) <= y && y < max(edge.y, edge.w)
                    && x_at(edge, y) <= corner.x {
                    winding += i32(sign(edge.w - edge.y));
                }
            }
            // From one edge to the next.
            var x = corner.x;
            for (var step = 0u; step <= touching_count; step++) {
                lowest = min(lowest, winding);
                highest = max(highest, winding);
                var next = corner.x + 1.0;
                var change = 0;
                for (var k = 0u; k < touching_count; k++) {
                    let edge = edges[touching[k]];
                    if min(edge.y, edge.w) > y || y >= max(edge.y, edge.w) {
                        continue;
                    }
                    let at = x_at(edge, y);
                    if at <= x || at > next {
                        continue;
                    }
                    let direction = i32(sign(edge.w - edge.y));
                    change = select(direction, change + direction, at == next);
                    next = at;
                }
                if is_inside(winding, is_even_odd) {
                    inside += next - x;
                }
                if next >= corner.x + 1.0 {
                    break;
                }
                x = next;
                winding += change;
            }
        }
        is_simple = highest - lowest <= 1;
        if !is_even_odd {
            // Other numbers than zero all look the same.
            is_simple = is_simple || lowest > 0 || highest < 0;
        }
        if !is_simple {
            return inside / f32(SAMPLES);
        }
    }

    if is_even_odd {
        // From one even number to the next, coverage goes up to 1 and back.
        let part = average - 2.0 * floor(average / 2.0);
        return min(part, 2.0 - part);
    }
    return min(abs(average), 1.0);
}

// One workgroup for each tile, and four pixels for each invocation.
@compute @workgroup_size(4, 16)
fn cs_coverage(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
) {
    let tile = tiles[group.y * GROUPS_PER_ROW + group.x];
    if tile.target_index == NONE {
        return;
    }
    var packed = 0u;
    for (var i = 0u; i < 4u; i++) {
        let corner = vec2<f32>(f32(local.x * 4u + i), f32(local.y));
        let coverage = clamp(pixel_coverage(tile, corner), 0.0, 1.0);
        packed |= u32(round(coverage * 255.0)) << (8u * i);
    }
    coverages[tile.target_index + local.y * ROW_STRIDE + local.x] = packed;
}
