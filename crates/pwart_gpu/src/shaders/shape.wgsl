// Draws instanced rounded rects, with or without a hole, under any affine
// transform, and paths from the mask atlas. Fills them with a color, a gradient
// or an image. Also draws the shadows of rounded rects.
//
// Must give the same result as the CPU renderer in pwart_raster.

const NONE: u32 = 0xffffffffu;
// Shape ids are indices into `rrects`, or into `masks` with this bit set. Check
// for NONE first.
const MASK_BIT: u32 = 0x80000000u;
// The same for `shadows`.
const SHADOW_BIT: u32 = 0x40000000u;
const TAU: f32 = 6.283185307179586;

const KIND_SOLID: u32 = 0u;
const KIND_LINEAR: u32 = 1u;
const KIND_RADIAL: u32 = 2u;
const KIND_CONIC: u32 = 3u;
const KIND_IMAGE: u32 = 4u;
// A finished layer. Its pixels line up with those of the target.
const KIND_LAYER: u32 = 5u;
const KIND_TWO_CIRCLES: u32 = 6u;
// A layer that was turned in space. Uses the fields of `Paint` for other things.
const KIND_LAYER_3D: u32 = 7u;
const KIND_PROGRAM: u32 = 8u;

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

struct Shadow {
    // Both are indices into `rrects`.
    caster_id: u32,
    box_id: u32,
    sigma_local: f32,
    is_inset: u32,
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
    // Only used by `fs_backdrop`. The numbers are those of `BlendMode`.
    blend: u32,
}

// Also holds the instructions of programs, and then the numbers that they load.
struct Stop {
    color: vec4<f32>, // premultiplied; operation, target, first and second argument
    offset: f32,      // third argument
    fourth: f32,
    parts: f32,
}

struct Frame {
    viewport: vec2<f32>, // size of the texture being drawn into
    origin: vec2<f32>,   // device position of its top left corner
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> transforms: array<Transform>;
@group(0) @binding(2) var<storage, read> paints: array<Paint>;
@group(0) @binding(3) var<storage, read> stops: array<Stop>;
@group(0) @binding(4) var<storage, read> rrects: array<RRect>;
@group(0) @binding(5) var<storage, read> clips: array<Clip>;
@group(0) @binding(6) var<storage, read> masks: array<Mask>;
@group(0) @binding(7) var<storage, read> shadows: array<Shadow>;
@group(0) @binding(8) var atlas: texture_2d_array<f32>;
@group(0) @binding(9) var small_images: texture_2d_array<f32>; // premultiplied

@group(1) @binding(0) var image: texture_2d<f32>; // premultiplied

// Copy of the target, with pixels at the same position. Only for `fs_backdrop`.
@group(2) @binding(0) var backdrop: texture_2d<f32>;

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

fn is_shadow(shape_id: u32) -> bool {
    return shape_id != NONE && (shape_id & (MASK_BIT | SHADOW_BIT)) == SHADOW_BIT;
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
    let normalized = (position_device - frame.origin) / frame.viewport;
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

const OUTWARD_X: vec4<f32> = vec4<f32>(-1.0, 1.0, 1.0, -1.0);
const OUTWARD_Y: vec4<f32> = vec4<f32>(-1.0, -1.0, 1.0, 1.0);

fn rrect_coverage(id: u32, p: vec2<f32>, inverse: vec4<f32>, units: vec2<f32>) -> f32 {
    let shape = rrects[id];
    let coverage = box_coverage(shape.rect, p, units);
    // How far `p` is beyond the center of each corner, towards the outside:
    // top-left, top-right, bottom-right, bottom-left.
    let r = shape.rect;
    let x = (p.x - (r.xzzx + shape.radii_x * -OUTWARD_X)) * OUTWARD_X;
    let y = (p.y - (r.yyww + shape.radii_y * -OUTWARD_Y)) * OUTWARD_Y;
    var near = (x > vec4<f32>(0.0)) & (y > vec4<f32>(0.0)) & (shape.radii_x > vec4<f32>(0.0));
    var result = coverage;
    // Nearly always runs once or not at all, but two opposite corners can overlap.
    //
    // A single place that computes an ellipse, and no indexing with a variable: both
    // would make the whole shader slower, even for pixels that never get here.
    while result > 0.0 && any(near) {
        // Only the first corner that is left.
        let is_first = near & vec4<bool>(true, !near.x, !any(near.xy), !any(near.xyz));
        let pick = select(vec4<f32>(0.0), vec4<f32>(1.0), is_first);
        let radius = vec2<f32>(dot(pick, shape.radii_x), dot(pick, shape.radii_y));
        let offset = vec2<f32>(dot(pick, x * OUTWARD_X), dot(pick, y * OUTWARD_Y));
        result = min(result, ellipse_coverage(offset, radius, inverse));
        near = near & !is_first;
    }
    return result;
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

// Abramowitz and Stegun, formula 7.1.26. The error is below 1.5e-7.
fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.3275911 * abs(x));
    let series = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t
        - 0.284496736) * t + 0.254829592) * t;
    let result = 1.0 - series * exp(-x * x);
    return select(result, -result, x < 0.0);
}

// Part of a normal distribution that lies below `x`.
fn normal_cdf(x: f32) -> f32 {
    return 0.5 + 0.5 * erf(x * 0.70710678);
}

// How far a round corner moves the end of a line inwards. `depth` is the distance
// from the horizontal edge.
fn corner_inset(radius: vec2<f32>, depth: f32) -> f32 {
    if depth >= radius.y {
        return 0.0;
    }
    let y = 1.0 - depth / radius.y;
    return radius.x * (1.0 - sqrt(max(1.0 - y * y, 0.0)));
}

// Must match `shadow_coverage` of pwart_raster.
const STRIPS: u32 = 16u;

// Coverage of a blurred rrect. Along a horizontal line, a blurred interval has an
// exact formula. So the shape is cut into strips, whose ends follow the corners.
fn blurred_coverage(
    id: u32,
    sigma: f32,
    p: vec2<f32>,
    inverse: vec4<f32>,
    units: vec2<f32>,
) -> f32 {
    if sigma <= 0.0 {
        return rrect_coverage(id, p, inverse, units);
    }
    let shape = rrects[id];
    // The variance of a pixel, because a pixel is not a point.
    let sigmas = sqrt(vec2<f32>(sigma * sigma) + units * units / 12.0);
    let lower = (shape.rect.xy - p) / sigmas;
    let upper = (shape.rect.zw - p) / sigmas;
    if all(shape.radii_x <= vec4<f32>(0.0)) {
        return (normal_cdf(upper.x) - normal_cdf(lower.x)) * (normal_cdf(upper.y) - normal_cdf(lower.y));
    }

    // From here on, y counts standard deviations lower the pixel.
    let start = max(lower.y, -3.0);
    let end = min(upper.y, 3.0);
    if start >= end {
        return 0.0;
    }
    // Everything beyond the outermost strips counts as part of them.
    var below = select(normal_cdf(lower.y), 0.0, start > lower.y);
    let all_below = select(normal_cdf(upper.y), 1.0, end < upper.y);

    // Where no corner is near, all strips have the same ends.
    let top = max(shape.radii_y.x, shape.radii_y.y);
    let bottom = max(shape.radii_y.z, shape.radii_y.w);
    let is_plain_above = (start - lower.y) * sigmas.y >= top;
    let is_plain_below = (upper.y - end) * sigmas.y >= bottom;
    let left_corners = max(shape.radii_x.x, shape.radii_x.w) / sigmas.x;
    let right_corners = max(shape.radii_x.y, shape.radii_x.z) / sigmas.x;
    let is_far_from_sides = -lower.x - left_corners >= 4.0 && upper.x - right_corners >= 4.0;
    if (is_plain_above && is_plain_below) || is_far_from_sides {
        return (normal_cdf(upper.x) - normal_cdf(lower.x)) * (all_below - below);
    }

    let height = (end - start) / f32(STRIPS);
    var coverage = 0.0;
    for (var i = 1u; i <= STRIPS; i++) {
        let edge = start + height * f32(i);
        var next = all_below;
        if i < STRIPS {
            next = normal_cdf(edge);
        }
        let middle = p.y + (edge - 0.5 * height) * sigmas.y;
        let depth_top = middle - shape.rect.y;
        let depth_bottom = shape.rect.w - middle;
        // Top-left, top-right, bottom-right, bottom-left.
        let inset_left = max(
            corner_inset(vec2<f32>(shape.radii_x.x, shape.radii_y.x), depth_top),
            corner_inset(vec2<f32>(shape.radii_x.w, shape.radii_y.w), depth_bottom),
        );
        let inset_right = max(
            corner_inset(vec2<f32>(shape.radii_x.y, shape.radii_y.y), depth_top),
            corner_inset(vec2<f32>(shape.radii_x.z, shape.radii_y.z), depth_bottom),
        );
        let left = normal_cdf((shape.rect.x + inset_left - p.x) / sigmas.x);
        let right = normal_cdf((shape.rect.z - inset_right - p.x) / sigmas.x);
        coverage += (next - below) * max(right - left, 0.0);
        below = next;
    }
    return coverage;
}

fn shadow_coverage(id: u32, p: vec2<f32>, inverse: vec4<f32>, units: vec2<f32>) -> f32 {
    let shadow = shadows[id];
    let inside = rrect_coverage(shadow.box_id, p, inverse, units);
    // Most pixels of a shadow are hidden by its box.
    if inside == select(1.0, 0.0, shadow.is_inset != 0u) {
        return 0.0;
    }
    let blurred = blurred_coverage(shadow.caster_id, shadow.sigma_local, p, inverse, units);
    if shadow.is_inset != 0u {
        return (1.0 - blurred) * inside;
    }
    return blurred * (1.0 - inside);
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
    if (paint.sampling & 1u) == SAMPLING_NEAREST {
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

// ---- Color spaces, as in `ColorSpace::to_srgb`. Negative numbers mirror the curves.

fn decode_srgb(v: vec3<f32>) -> vec3<f32> {
    let size = abs(v);
    let light = select(
        pow((size + 0.055) / 1.055, vec3<f32>(2.4)),
        size / 12.92,
        size <= vec3<f32>(0.04045),
    );
    return light * sign(v);
}

fn encode_srgb(light: vec3<f32>) -> vec3<f32> {
    let size = abs(light);
    let v = select(
        1.055 * pow(size, vec3<f32>(1.0 / 2.4)) - 0.055,
        size * 12.92,
        size <= vec3<f32>(0.0031308),
    );
    return v * sign(light);
}

fn decode_rec2020(v: vec3<f32>) -> vec3<f32> {
    return select(
        pow((v + 0.0992968) / 1.0992968, vec3<f32>(1.0 / 0.45)),
        v / 4.5,
        v < vec3<f32>(0.01805397 * 4.5),
    );
}

const SPACE_DISPLAY_P3: u32 = 1u;

fn converted_image_color(paint: Paint, p: vec2<f32>) -> vec4<f32> {
    let color = image_color(paint, p);
    let space = (paint.sampling >> 1u) & 3u;
    if space == 0u || color.a <= 0.0 {
        return color;
    }
    let v = color.rgb / color.a;
    var light: vec3<f32>;
    if space == SPACE_DISPLAY_P3 {
        let l = decode_srgb(v);
        light = vec3<f32>(
            dot(l, vec3<f32>(1.2249401763, -0.2249401763, 0.0)),
            dot(l, vec3<f32>(-0.0420569547, 1.0420569547, 0.0)),
            dot(l, vec3<f32>(-0.0196375546, -0.0786360456, 1.0982736001)),
        );
    } else {
        let l = decode_rec2020(v);
        light = vec3<f32>(
            dot(l, vec3<f32>(1.6604910021, -0.5876411388, -0.0728498633)),
            dot(l, vec3<f32>(-0.1245504745, 1.1328998971, -0.0083494226)),
            dot(l, vec3<f32>(-0.0181507634, -0.1005788980, 1.1187296614)),
        );
    }
    var result = encode_srgb(light);
    if (paint.sampling & 8u) == 0u {
        result = clamp(result, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return vec4<f32>(result * color.a, color.a);
}

// Must match `last_circle` in `shade.rs`. The second circle is on the x axis.
fn two_circles_color(paint: Paint, p: vec2<f32>) -> vec4<f32> {
    let distance = bitcast<f32>(paint.source.x);
    let start = bitcast<f32>(paint.source.y);
    let growth = bitcast<f32>(paint.source.z);
    let a = distance * distance - growth * growth;
    let b = p.x * distance + start * growth;
    let c = dot(p, p) - start * start;
    var t = 0.0;
    if abs(a) < 1e-6 * (distance * distance + growth * growth) {
        if b == 0.0 {
            return vec4<f32>(0.0);
        }
        t = c / (2.0 * b);
    } else {
        let squared = b * b - a * c;
        if squared < 0.0 {
            return vec4<f32>(0.0);
        }
        let root = sqrt(squared);
        let t0 = (b + root) / a;
        let t1 = (b - root) / a;
        t = max(t0, t1);
        if start + t * growth < 0.0 {
            t = min(t0, t1);
        }
    }
    if start + t * growth < 0.0 {
        return vec4<f32>(0.0);
    }
    return gradient_color(paint, t);
}

fn paint_color(id: u32, position_local: vec2<f32>, device: vec2<f32>) -> vec4<f32> {
    let paint = paints[id];
    if paint.kind == KIND_SOLID {
        return paint.color;
    }
    if paint.kind == KIND_LAYER {
        let index = vec2<i32>(floor(device)) - vec2<i32>(paint.origin);
        return paint.color * textureLoad(image, index, 0);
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

// Where a device pixel is in a layer that was turned in space, in its pixels. The third
// number is only positive in front of the viewer.
fn in_layer_3d(paint: Paint, device: vec2<f32>) -> vec3<f32> {
    let w = bitcast<vec3<f32>>(paint.source.xyz);
    return vec3<f32>(
        apply(paint.matrix, device) + paint.origin,
        w.x * device.x + w.y * device.y + w.z,
    );
}

fn layer_3d_coverage(paint: Paint, device: vec2<f32>) -> f32 {
    let q = in_layer_3d(paint, device);
    if q.z <= 0.0 {
        return 0.0;
    }
    let p = q.xy / q.z;
    // How far this moves in the layer from one device pixel to the next.
    let w = bitcast<vec3<f32>>(paint.source.xyz);
    let along_x = (paint.matrix.xy - p * w.x) / q.z;
    let along_y = (paint.matrix.zw - p * w.y) / q.z;
    let units = vec2<f32>(
        length(vec2<f32>(along_x.x, along_y.x)),
        length(vec2<f32>(along_x.y, along_y.y)),
    );
    return box_coverage(vec4<f32>(0.0, 0.0, vec2<f32>(paint.tile)), p, units);
}

fn layer_3d_texel(paint: Paint, position: vec2<f32>) -> vec4<f32> {
    let inside = clamp(position, vec2<f32>(0.0), vec2<f32>(paint.tile) - 1.0);
    let index = vec2<i32>(inside) - paint.atlas;
    let size = vec2<i32>(i32(paint.first_stop), i32(paint.stop_count));
    if any(index < vec2<i32>(0)) || any(index >= size) {
        return vec4<f32>(0.0);
    }
    return textureLoad(image, index, 0);
}

fn layer_3d_color(paint: Paint, device: vec2<f32>) -> vec4<f32> {
    let q = in_layer_3d(paint, device);
    let p = q.xy / q.z - 0.5;
    let base = floor(p);
    let weight = p - base;
    let upper = mix(
        layer_3d_texel(paint, base),
        layer_3d_texel(paint, base + vec2<f32>(1.0, 0.0)),
        weight.x,
    );
    let lower = mix(
        layer_3d_texel(paint, base + vec2<f32>(0.0, 1.0)),
        layer_3d_texel(paint, base + vec2<f32>(1.0, 1.0)),
        weight.x,
    );
    return mix(upper, lower, weight.y);
}

struct Shaded {
    position_local: vec2<f32>,
    device: vec2<f32>,
    coverage: f32,
}

fn shade(in: VertexOutput) -> Shaded {
    // The center of the pixel. Going back to local space from here is more
    // precise than interpolating across a shape that may be huge.
    let device = in.position.xy + frame.origin;
    let transform = transforms[in.ids.x];
    let units = transform.units_per_pixel;
    let position_local = apply(transform.inverse, device - transform.translation);

    var coverage: f32;
    if in.ids.w == NONE {
        coverage = box_coverage(in.rect_local, position_local, units);
    } else if is_mask(in.ids.w) {
        coverage = mask_coverage(in.ids.w & ~MASK_BIT, device);
    } else if is_shadow(in.ids.w) {
        let id = in.ids.w & ~SHADOW_BIT;
        coverage = shadow_coverage(id, position_local, transform.inverse, units);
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
    return Shaded(position_local, device, max(coverage, 0.0));
}

// For blend modes that the hardware can do.
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let shaded = shade(in);
    if shaded.coverage == 0.0 {
        return vec4<f32>(0.0);
    }
    return paint_color(in.ids.y, shaded.position_local, shaded.device) * shaded.coverage;
}

// The same for rare kinds of paints. See `Batch::is_special`.
@fragment
fn fs_special(in: VertexOutput) -> @location(0) vec4<f32> {
    let shaded = shade_special(in);
    if shaded.coverage == 0.0 {
        return vec4<f32>(0.0);
    }
    return special_color(paints[in.ids.y], shaded) * shaded.coverage;
}

fn shade_special(in: VertexOutput) -> Shaded {
    var shaded = shade(in);
    let paint = paints[in.ids.y];
    if shaded.coverage > 0.0 && paint.kind == KIND_LAYER_3D {
        shaded.coverage *= layer_3d_coverage(paint, shaded.device);
    }
    return shaded;
}

fn special_color(paint: Paint, shaded: Shaded) -> vec4<f32> {
    switch paint.kind {
        case KIND_LAYER_3D: {
            return paint.color * layer_3d_color(paint, shaded.device);
        }
        case KIND_PROGRAM: {
            return program_color(paint, shaded.position_local);
        }
        case KIND_TWO_CIRCLES: {
            let p = apply(paint.matrix, shaded.position_local - paint.origin);
            return paint.color * two_circles_color(paint, p);
        }
        default: {
            let p = apply(paint.matrix, shaded.position_local - paint.origin);
            return paint.color * converted_image_color(paint, p);
        }
    }
}

// For all other blend modes. Replaces the target with the finished result.
@fragment
fn fs_backdrop(in: VertexOutput) -> @location(0) vec4<f32> {
    let shaded = shade(in);
    if shaded.coverage <= 0.0 {
        // Must not write anything: the copy only includes pixels that the clips
        // let through, so what it has here is out of date.
        discard;
    }
    let color = paint_color(in.ids.y, shaded.position_local, shaded.device);
    return on_backdrop(in, color, shaded.coverage);
}

@fragment
fn fs_special_backdrop(in: VertexOutput) -> @location(0) vec4<f32> {
    let shaded = shade_special(in);
    if shaded.coverage <= 0.0 {
        discard;
    }
    let color = special_color(paints[in.ids.y], shaded);
    return on_backdrop(in, color, shaded.coverage);
}

fn on_backdrop(in: VertexOutput, color: vec4<f32>, coverage: f32) -> vec4<f32> {
    let below = textureLoad(backdrop, vec2<i32>(in.position.xy), 0);
    return mix(below, blended(color, below, paints[in.ids.y].blend), coverage);
}

// ---- Programs, as in `Program::color_at`. See there for what the instructions do.

fn divide(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    let is_zero = b == vec4<f32>(0.0);
    return select(a / select(b, vec4<f32>(1.0), is_zero), vec4<f32>(0.0), is_zero);
}

fn truth(v: vec4<bool>) -> vec4<f32> {
    return select(vec4<f32>(0.0), vec4<f32>(1.0), v);
}

// Which of the components take part in a sum.
fn first_parts(count: u32) -> vec4<f32> {
    return truth(vec4<u32>(0u, 1u, 2u, 3u) < vec4<u32>(count));
}

// The same as `v[index]`. The compiler of Direct3D 12 that comes with Windows gives up with
// an internal error if a loop contains that and reads a texture.
fn component(v: vec4<f32>, index: u32) -> f32 {
    return select(select(v.w, v.z, index == 2u), select(v.y, v.x, index == 0u), index < 2u);
}

fn program_texture(paint: Paint, p: vec2<f32>) -> vec4<f32> {
    if paint.source.z == 0 {
        return vec4<f32>(0.0);
    }
    let color = converted_image_color(paint, p);
    if color.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(color.rgb / color.a, color.a);
}

fn program_color(paint: Paint, p: vec2<f32>) -> vec4<f32> {
    var registers: array<vec4<f32>, 16>;
    registers[0] = vec4<f32>(p, 0.0, 0.0);
    var result = vec4<f32>(0.0);
    let values = paint.first_stop + paint.stop_count;
    for (var i = 0u; i < paint.stop_count; i++) {
        let code = stops[paint.first_stop + i];
        let first = u32(code.color.z);
        let parts = u32(code.parts);
        if code.color.x == 0.0 {
            result = stops[values + first].color;
        } else {
            let a = registers[first];
            let b = registers[u32(code.color.w)];
            let c = registers[u32(code.offset)];
            switch u32(code.color.x) {
                case 1u: { result = a + b; }
                case 2u: { result = a - b; }
                case 3u: { result = a * b; }
                case 4u: { result = divide(a, b); }
                case 5u: { result = a - b * floor(divide(a, b)); }
                case 6u: { result = min(a, b); }
                case 7u: { result = max(a, b); }
                case 8u: { result = abs(a); }
                case 9u: { result = sign(a); }
                case 10u: { result = floor(a); }
                case 11u: { result = ceil(a); }
                case 12u: { result = a - floor(a); }
                case 13u: { result = sqrt(max(a, vec4<f32>(0.0))); }
                case 14u: { result = exp(min(a, vec4<f32>(80.0))); }
                case 15u: { result = log(max(a, vec4<f32>(1e-30))); }
                case 16u: { result = sin(a); }
                case 17u: { result = cos(a); }
                case 18u: {
                    let is_positive = a > vec4<f32>(0.0);
                    let power = pow(select(vec4<f32>(1.0), a, is_positive), b);
                    result = select(vec4<f32>(0.0), power, is_positive);
                }
                case 19u: {
                    // atan2(0, 0) is undefined in WGSL.
                    let is_center = (a == vec4<f32>(0.0)) & (b == vec4<f32>(0.0));
                    result = select(atan2(a, select(b, vec4<f32>(1.0), is_center)), vec4<f32>(0.0), is_center);
                }
                case 20u: { result = truth(b >= a); }
                case 21u: { result = min(max(a, b), c); }
                case 22u: { result = a + (b - a) * c; }
                case 23u: {
                    let t = clamp(divide(c - a, b - a), vec4<f32>(0.0), vec4<f32>(1.0));
                    result = t * t * (3.0 - 2.0 * t);
                }
                case 24u: { result = vec4<f32>(dot(a * first_parts(parts), b)); }
                case 25u: { result = vec4<f32>(length(a * first_parts(parts))); }
                case 26u: { result = truth(a < b); }
                case 27u: { result = truth(a == b); }
                case 28u: { result = select(b, a, c == vec4<f32>(0.0)); }
                case 29u: {
                    let d = registers[u32(code.fourth)];
                    result = vec4<f32>(
                        component(a, parts & 3u),
                        component(b, (parts >> 2u) & 3u),
                        component(c, (parts >> 4u) & 3u),
                        component(d, (parts >> 6u) & 3u),
                    );
                }
                default: { result = program_texture(paint, a.xy); }
            }
        }
        registers[u32(code.color.y)] = result;
    }
    let color = clamp(result, vec4<f32>(0.0), vec4<f32>(1.0));
    return paint.color * vec4<f32>(color.rgb * color.a, color.a);
}

// ---- Blending, as in blend.rs of pwart_raster. See there for the source of the
// formulas. `cs` and `cb` are the colors of source and backdrop.

const BLEND_CLEAR: u32 = 0u;
const BLEND_SRC: u32 = 1u;
const BLEND_SRC_IN: u32 = 5u;
const BLEND_DST_IN: u32 = 6u;
const BLEND_SRC_OUT: u32 = 7u;
const BLEND_DST_ATOP: u32 = 10u;
const BLEND_MULTIPLY: u32 = 13u;
const BLEND_SCREEN: u32 = 14u;
const BLEND_OVERLAY: u32 = 15u;
const BLEND_DARKEN: u32 = 16u;
const BLEND_LIGHTEN: u32 = 17u;
const BLEND_COLOR_DODGE: u32 = 18u;
const BLEND_COLOR_BURN: u32 = 19u;
const BLEND_HARD_LIGHT: u32 = 20u;
const BLEND_SOFT_LIGHT: u32 = 21u;
const BLEND_DIFFERENCE: u32 = 22u;
const BLEND_EXCLUSION: u32 = 23u;
const BLEND_HUE: u32 = 24u;
const BLEND_SATURATION: u32 = 25u;
const BLEND_COLOR: u32 = 26u;
const BLEND_LUMINOSITY: u32 = 27u;

// Closer to a limit than this counts as being at it.
const EPSILON: f32 = 1e-4;

// All colors are premultiplied.
fn blended(src: vec4<f32>, below: vec4<f32>, mode: u32) -> vec4<f32> {
    switch mode {
        case BLEND_CLEAR: {
            return vec4<f32>(0.0);
        }
        case BLEND_SRC: {
            return src;
        }
        case BLEND_SRC_IN: {
            return src * below.a;
        }
        case BLEND_DST_IN: {
            return below * src.a;
        }
        case BLEND_SRC_OUT: {
            return src * (1.0 - below.a);
        }
        case BLEND_DST_ATOP: {
            return src * (1.0 - below.a) + below * src.a;
        }
        default: {}
    }
    let mixed = blend_mix(straight(below), straight(src), mode);
    // Source-over, with the source replaced by the blended color where there is
    // a backdrop.
    let color = src.rgb * (1.0 - below.a) + below.rgb * (1.0 - src.a)
        + src.a * below.a * mixed;
    return vec4<f32>(color, src.a + below.a * (1.0 - src.a));
}

fn straight(c: vec4<f32>) -> vec3<f32> {
    if c.a <= 0.0 {
        return vec3<f32>(0.0);
    }
    return clamp(c.rgb / c.a, vec3<f32>(0.0), vec3<f32>(1.0));
}

// `B(Cb, Cs)`
fn blend_mix(cb: vec3<f32>, cs: vec3<f32>, mode: u32) -> vec3<f32> {
    let one = vec3<f32>(1.0);
    switch mode {
        case BLEND_MULTIPLY: {
            return cb * cs;
        }
        case BLEND_SCREEN: {
            return screen(cb, cs);
        }
        case BLEND_OVERLAY: {
            return hard_light(cs, cb);
        }
        case BLEND_DARKEN: {
            return min(cb, cs);
        }
        case BLEND_LIGHTEN: {
            return max(cb, cs);
        }
        case BLEND_COLOR_DODGE: {
            // Checked in reverse order, because the last `select` wins.
            var c = min(cb / max(one - cs, vec3<f32>(EPSILON)), one);
            c = select(c, one, cs >= one - EPSILON);
            return select(c, vec3<f32>(0.0), cb <= vec3<f32>(EPSILON));
        }
        case BLEND_COLOR_BURN: {
            var c = one - min((one - cb) / max(cs, vec3<f32>(EPSILON)), one);
            c = select(c, vec3<f32>(0.0), cs <= vec3<f32>(EPSILON));
            return select(c, one, cb >= one - EPSILON);
        }
        case BLEND_HARD_LIGHT: {
            return hard_light(cb, cs);
        }
        case BLEND_SOFT_LIGHT: {
            let dark = cb - (one - 2.0 * cs) * cb * (one - cb);
            let polynomial = ((16.0 * cb - 12.0) * cb + 4.0) * cb;
            let d = select(sqrt(cb), polynomial, cb <= vec3<f32>(0.25));
            let light = cb + (2.0 * cs - one) * (d - cb);
            return select(light, dark, cs <= vec3<f32>(0.5));
        }
        case BLEND_DIFFERENCE: {
            return abs(cb - cs);
        }
        case BLEND_EXCLUSION: {
            return cb + cs - 2.0 * cb * cs;
        }
        case BLEND_HUE: {
            return set_lum(set_sat(cs, sat(cb)), lum(cb));
        }
        case BLEND_SATURATION: {
            return set_lum(set_sat(cb, sat(cs)), lum(cb));
        }
        case BLEND_COLOR: {
            return set_lum(cs, lum(cb));
        }
        case BLEND_LUMINOSITY: {
            return set_lum(cb, lum(cs));
        }
        default: {
            return cs;
        }
    }
}

fn screen(cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    return cb + cs - cb * cs;
}

fn hard_light(cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    let dark = cb * (2.0 * cs);
    return select(screen(cb, 2.0 * cs - 1.0), dark, cs <= vec3<f32>(0.5));
}

fn lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.3, 0.59, 0.11));
}

fn min_channel(c: vec3<f32>) -> f32 {
    return min(c.r, min(c.g, c.b));
}

fn max_channel(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b));
}

fn sat(c: vec3<f32>) -> f32 {
    return max_channel(c) - min_channel(c);
}

fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    return clip_color(c + (l - lum(c)));
}

fn clip_color(color: vec3<f32>) -> vec3<f32> {
    let l = lum(color);
    let n = min_channel(color);
    let x = max_channel(color);
    var c = color;
    if n < 0.0 {
        c = l + (c - l) * l / (l - n);
    }
    if x > 1.0 {
        c = l + (c - l) * (1.0 - l) / (x - l);
    }
    return c;
}

fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let low = min_channel(c);
    let range = max_channel(c) - low;
    if range <= EPSILON {
        return vec3<f32>(0.0);
    }
    return (c - low) * s / range;
}
