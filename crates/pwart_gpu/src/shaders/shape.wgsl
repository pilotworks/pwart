// Draws instanced rounded rects, with or without a hole, under any affine
// transform, and paths from the mask atlas. Fills them with a color, a gradient
// or an image.
//
// Must give the same result as the CPU renderer in pwart_raster.

const NONE: u32 = 0xffffffffu;
// Shape ids are indices into `rrects`, or into `masks` with this bit set. Check
// for NONE first.
const MASK_BIT: u32 = 0x80000000u;
const TAU: f32 = 6.283185307179586;

const KIND_SOLID: u32 = 0u;
const KIND_LINEAR: u32 = 1u;
const KIND_RADIAL: u32 = 2u;
const KIND_CONIC: u32 = 3u;
const KIND_IMAGE: u32 = 4u;

const TILE_CLAMP: u32 = 0u;
const TILE_REPEAT: u32 = 1u;
const TILE_MIRROR: u32 = 2u;
const TILE_DECAL: u32 = 3u;

const SAMPLING_NEAREST: u32 = 0u;
// Decides ties when pixel centers fall exactly between two texels.
const NEAREST_BIAS: f32 = 0.0009765625;

// The structs mirror plan.rs. Matrices are (a, b, c, d) with
// x' = a*x + c*y and y' = b*x + d*y.
struct Transform {
    matrix: vec4<f32>,
    inverse: vec4<f32>,
    translation: vec2<f32>,
    // Local units per device pixel, perpendicular to the local x and y edges.
    units_per_pixel: vec2<f32>,
}

struct RRect {
    rect: vec4<f32>, // left, top, right, bottom
    // Top-left, top-right, bottom-right, bottom-left.
    radii_x: vec4<f32>,
    radii_y: vec4<f32>,
}

struct Clip {
    inverse: vec4<f32>,
    translation: vec2<f32>,
    units_per_pixel: vec2<f32>,
    shape_id: u32,
    // The clip outside this one, or NONE.
    parent_id: u32,
}

struct Mask {
    // Device pixels covered by the mask: x, y, width, height.
    device: vec4<i32>,
    // Where it starts in the atlas.
    atlas: vec2<i32>,
    page: u32,
}

struct Paint {
    // Premultiplied color of a solid paint, or the alpha in every channel.
    color: vec4<f32>,
    // Maps `local - origin` to gradient space or to image pixels.
    matrix: vec4<f32>,
    origin: vec2<f32>,
    kind: u32,
    sampling: u32,
    source: vec4<i32>, // x, y, width, height in image pixels
    tile: vec2<u32>,
    first_stop: u32,
    stop_count: u32,
    // Where the image starts in the atlas of small images, and on which page.
    // The page is -1 for images with a texture of their own.
    atlas: vec2<i32>,
    page: i32,
}

struct Stop {
    color: vec4<f32>, // premultiplied
    offset: f32,
}

struct Frame {
    viewport: vec2<f32>, // target size in device pixels
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> transforms: array<Transform>;
@group(0) @binding(2) var<storage, read> paints: array<Paint>;
@group(0) @binding(3) var<storage, read> stops: array<Stop>;
@group(0) @binding(4) var<storage, read> rrects: array<RRect>;
@group(0) @binding(5) var<storage, read> clips: array<Clip>;
@group(0) @binding(6) var<storage, read> masks: array<Mask>;
@group(0) @binding(7) var atlas: texture_2d_array<f32>;
@group(0) @binding(8) var small_images: texture_2d_array<f32>; // premultiplied

@group(1) @binding(0) var image: texture_2d<f32>; // premultiplied

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) rect_local: vec4<f32>,
    @location(1) @interpolate(flat) clip_device: vec4<f32>,
    // transform, paint, clip, outer shape
    @location(2) @interpolate(flat) ids: vec4<u32>,
    @location(3) @interpolate(flat) inner_id: u32,
}

fn is_mask(shape_id: u32) -> bool {
    return shape_id != NONE && (shape_id & MASK_BIT) != 0u;
}

fn apply(matrix: vec4<f32>, p: vec2<f32>) -> vec2<f32> {
    return matrix.xy * p.x + matrix.zw * p.y;
}

@vertex
fn vs_main(
    @builtin(vertex_index) index: u32,
    @location(0) rect_local: vec4<f32>,
    @location(1) clip_device: vec4<f32>,
    @location(2) ids: vec4<u32>,
    @location(3) inner_id: u32,
) -> VertexOutput {
    // Two triangles covering the unit square: 0 picks left/top, 1 picks right/bottom.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let transform = transforms[ids.x];

    var position_device: vec2<f32>;
    if is_mask(ids.w) {
        let device = vec4<f32>(masks[ids.w & ~MASK_BIT].device);
        position_device = device.xy + device.zw * corners[index];
    } else {
        // Grow by one pixel, so pixels that are only partly covered are shaded too.
        let grow = transform.units_per_pixel;
        let position_local = mix(rect_local.xy - grow, rect_local.zw + grow, corners[index]);
        position_device = apply(transform.matrix, position_local) + transform.translation;
    }
    // Device pixels have y pointing down, NDC has y pointing up.
    let normalized = position_device / frame.viewport;
    let ndc = vec2<f32>(normalized.x * 2.0 - 1.0, 1.0 - normalized.y * 2.0);

    var out: VertexOutput;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.rect_local = rect_local;
    out.clip_device = clip_device;
    out.ids = ids;
    out.inner_id = inner_id;
    return out;
}

// ---- Coverage

// Along each axis, how much of a one-pixel interval around `p` lies between the
// two edges. Unlike the usual `0.5 - distance`, this stays right for rects
// thinner than a pixel.
fn box_coverage(rect: vec4<f32>, p: vec2<f32>, units: vec2<f32>) -> f32 {
    let half = vec2<f32>(0.5);
    let to_first = min((p - rect.xy) / units, half);
    let to_second = min((rect.zw - p) / units, half);
    let overlap = max(to_first + to_second, vec2<f32>(0.0));
    return overlap.x * overlap.y;
}

// `|p / radius| - 1` is zero on the edge of the ellipse. Dividing it by the
// length of its gradient in device space gives the distance in pixels.
fn ellipse_coverage(p: vec2<f32>, radius: vec2<f32>, inverse: vec4<f32>) -> f32 {
    let q = p / radius;
    let q_length = max(length(q), 1e-6);
    let gradient_local = q / radius / q_length;
    let gradient = vec2<f32>(
        dot(gradient_local, inverse.xy),
        dot(gradient_local, inverse.zw),
    );
    let distance = (q_length - 1.0) / max(length(gradient), 1e-20);
    return clamp(0.5 - distance, 0.0, 1.0);
}

fn rrect_coverage(id: u32, p: vec2<f32>, inverse: vec4<f32>, units: vec2<f32>) -> f32 {
    let shape = rrects[id];
    var coverage = box_coverage(shape.rect, p, units);
    // From the rect towards the outside of each corner.
    var directions = array<vec2<f32>, 4>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    for (var i = 0u; i < 4u; i++) {
        let radius = vec2<f32>(shape.radii_x[i], shape.radii_y[i]);
        if radius.x <= 0.0 {
            continue;
        }
        let outward = directions[i];
        let corner = select(shape.rect.xy, shape.rect.zw, outward > vec2<f32>(0.0));
        let offset = p - (corner - outward * radius);
        if all(offset * outward > vec2<f32>(0.0)) {
            coverage = min(coverage, ellipse_coverage(offset, radius, inverse));
        }
    }
    return coverage;
}

// Masks line up with device pixels, so there is exactly one texel to read. That
// also means neighbors in the atlas can never bleed in.
fn mask_coverage(id: u32, device: vec2<f32>) -> f32 {
    let mask = masks[id];
    let offset = vec2<i32>(floor(device)) - mask.device.xy;
    if any(offset < vec2<i32>(0)) || any(offset >= mask.device.zw) {
        return 0.0;
    }
    return textureLoad(atlas, mask.atlas + offset, mask.page, 0).r;
}

fn clip_coverage(device: vec2<f32>, clip_device: vec4<f32>, first_id: u32) -> f32 {
    var coverage = box_coverage(clip_device, device, vec2<f32>(1.0));
    var id = first_id;
    while id != NONE && coverage > 0.0 {
        let clip = clips[id];
        if is_mask(clip.shape_id) {
            coverage *= mask_coverage(clip.shape_id & ~MASK_BIT, device);
        } else {
            let p = apply(clip.inverse, device - clip.translation);
            coverage *= rrect_coverage(clip.shape_id, p, clip.inverse, clip.units_per_pixel);
        }
        id = clip.parent_id;
    }
    return coverage;
}

// ---- Color

fn gradient_color(paint: Paint, position: f32) -> vec4<f32> {
    var t = position;
    switch paint.tile.x {
        case TILE_REPEAT: {
            t = t - floor(t);
        }
        case TILE_MIRROR: {
            t = t - 2.0 * floor(t * 0.5);
            t = min(t, 2.0 - t);
        }
        case TILE_DECAL: {
            if t < 0.0 || t > 1.0 {
                return vec4<f32>(0.0);
            }
        }
        default: {}
    }
    // Binary search for the first stop after `t`. Stops sharing an offset make a
    // hard edge, and the last of them wins.
    var low = 0u;
    var high = paint.stop_count;
    while low < high {
        let middle = (low + high) / 2u;
        if stops[paint.first_stop + middle].offset <= t {
            low = middle + 1u;
        } else {
            high = middle;
        }
    }
    if low == 0u {
        return stops[paint.first_stop].color;
    }
    let a = stops[paint.first_stop + low - 1u];
    if low == paint.stop_count {
        return a.color;
    }
    let b = stops[paint.first_stop + low];
    return mix(a.color, b.color, (t - a.offset) / (b.offset - a.offset));
}

// Remainder that is never negative.
fn wrap(value: i32, size: i32) -> i32 {
    return ((value % size) + size) % size;
}

// Moves an offset into `0..size`, or returns -1 for transparent.
fn tile_offset(offset: i32, size: i32, tile: u32) -> i32 {
    switch tile {
        case TILE_REPEAT: {
            return wrap(offset, size);
        }
        case TILE_MIRROR: {
            let wrapped = wrap(offset, 2 * size);
            return min(wrapped, 2 * size - 1 - wrapped);
        }
        case TILE_DECAL: {
            return select(-1, offset, offset >= 0 && offset < size);
        }
        default: {
            return clamp(offset, 0, size - 1);
        }
    }
}

// Reads one texel of the tiled source. Done by hand instead of with a sampler,
// so tiling and clamping work for any part of the image.
fn texel(paint: Paint, index: vec2<i32>) -> vec4<f32> {
    let offset = index - paint.source.xy;
    let x = tile_offset(offset.x, paint.source.z, paint.tile.x);
    let y = tile_offset(offset.y, paint.source.w, paint.tile.y);
    if x < 0 || y < 0 {
        return vec4<f32>(0.0);
    }
    let position = paint.source.xy + vec2<i32>(x, y);
    if paint.page >= 0 {
        return textureLoad(small_images, paint.atlas + position, paint.page, 0);
    }
    return textureLoad(image, position, 0);
}

fn image_color(paint: Paint, p: vec2<f32>) -> vec4<f32> {
    if paint.sampling == SAMPLING_NEAREST {
        return texel(paint, vec2<i32>(floor(p + NEAREST_BIAS)));
    }
    // Texel centers are at half coordinates.
    let base = floor(p - 0.5);
    let weight = p - 0.5 - base;
    let index = vec2<i32>(base);
    let upper = mix(texel(paint, index), texel(paint, index + vec2<i32>(1, 0)), weight.x);
    let lower = mix(
        texel(paint, index + vec2<i32>(0, 1)),
        texel(paint, index + vec2<i32>(1, 1)),
        weight.x,
    );
    return mix(upper, lower, weight.y);
}

fn paint_color(id: u32, position_local: vec2<f32>) -> vec4<f32> {
    let paint = paints[id];
    if paint.kind == KIND_SOLID {
        return paint.color;
    }
    let p = apply(paint.matrix, position_local - paint.origin);
    switch paint.kind {
        case KIND_LINEAR: {
            return paint.color * gradient_color(paint, p.x);
        }
        case KIND_RADIAL: {
            return paint.color * gradient_color(paint, length(p));
        }
        case KIND_CONIC: {
            // atan2(0, 0) is undefined in WGSL.
            let is_center = p.x == 0.0 && p.y == 0.0;
            let turns = select(atan2(p.y, p.x), 0.0, is_center) / TAU;
            return paint.color * gradient_color(paint, turns - floor(turns));
        }
        default: {
            return paint.color * image_color(paint, p);
        }
    }
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // The center of the pixel. Going back to local space from here is more
    // precise than interpolating across a shape that may be huge.
    let device = in.position.xy;
    let transform = transforms[in.ids.x];
    let units = transform.units_per_pixel;
    let position_local = apply(transform.inverse, device - transform.translation);

    var coverage: f32;
    if in.ids.w == NONE {
        coverage = box_coverage(in.rect_local, position_local, units);
    } else if is_mask(in.ids.w) {
        coverage = mask_coverage(in.ids.w & ~MASK_BIT, device);
    } else {
        coverage = rrect_coverage(in.ids.w, position_local, transform.inverse, units);
    }
    if in.inner_id != NONE {
        // Subtracting, not multiplying by the inverse: where both edges coincide,
        // this leaves nothing behind.
        let hole = rrect_coverage(in.inner_id, position_local, transform.inverse, units);
        coverage = max(coverage - hole, 0.0);
    }
    if coverage > 0.0 {
        coverage *= clip_coverage(device, in.clip_device, in.ids.z);
    }
    if coverage <= 0.0 {
        return vec4<f32>(0.0);
    }
    return paint_color(in.ids.y, position_local) * coverage;
}
