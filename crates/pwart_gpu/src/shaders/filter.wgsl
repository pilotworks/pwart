// The passes that filters are made of. Each one draws a single triangle that
// covers the whole result. filters.rs decides what each pass reads.
//
// All colors are premultiplied, except inside of `fs_color_matrix`.

struct Filter {
    // From a pixel of the result to the same place in the source.
    source_offset: vec2<i32>,
    // The rest of the texture has undefined content.
    source_size: vec2<i32>,
    second_size: vec2<i32>,
    // Direction of a blur, or the size of the blocks that become one pixel.
    step: vec2<i32>,
    // From a pixel of the result to the same place in the source, if that may lie
    // between pixels.
    shift: vec2<f32>,
    sigma: f32,
    // Outside of the source is the source again, mirrored, instead of nothing.
    is_mirrored: u32,
    // Rows for red, green, blue and alpha.
    matrix: array<vec4<f32>, 4>,
    // What the matrix adds, or the color of a shadow.
    color: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Filter;
@group(1) @binding(0) var source: texture_2d<f32>;
@group(2) @binding(0) var second: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = select(-1.0, 3.0, index == 1u);
    let y = select(-1.0, 3.0, index == 2u);
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn mirror(value: i32, size: i32) -> i32 {
    let period = 2 * size;
    let wrapped = ((value % period) + period) % period;
    return min(wrapped, period - 1 - wrapped);
}

// Where to read a pixel, or -1 for transparent.
fn place(index: vec2<i32>, size: vec2<i32>) -> vec2<i32> {
    if all(index >= vec2<i32>(0)) && all(index < size) {
        return index;
    }
    if params.is_mirrored == 0u {
        return vec2<i32>(-1);
    }
    return vec2<i32>(mirror(index.x, size.x), mirror(index.y, size.y));
}

fn source_pixel(index: vec2<i32>) -> vec4<f32> {
    let position = place(index, params.source_size);
    if position.x < 0 {
        return vec4<f32>(0.0);
    }
    return textureLoad(source, position, 0);
}

fn second_pixel(index: vec2<i32>) -> vec4<f32> {
    let position = place(index, params.second_size);
    if position.x < 0 {
        return vec4<f32>(0.0);
    }
    return textureLoad(second, position, 0);
}

// Averages blocks of pixels.
@fragment
fn fs_downsample(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let start = vec2<i32>(position.xy) * params.step + params.source_offset;
    var sum = vec4<f32>(0.0);
    for (var y = 0; y < params.step.y; y++) {
        for (var x = 0; x < params.step.x; x++) {
            sum += source_pixel(start + vec2<i32>(x, y));
        }
    }
    return sum / f32(params.step.x * params.step.y);
}

// Shrinks to half the size with the weights 1, 3, 3, 1 along each axis that has a step
// of 2. Unlike plain averages, this blurs nearly the same everywhere.
@fragment
fn fs_halve(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let start = vec2<i32>(position.xy) * params.step + params.source_offset;
    let is_halved = params.step == vec2<i32>(2);
    let first = select(vec2<i32>(0), vec2<i32>(-1), is_halved);
    let last = select(vec2<i32>(0), vec2<i32>(2), is_halved);
    var sum = vec4<f32>(0.0);
    for (var y = first.y; y <= last.y; y++) {
        for (var x = first.x; x <= last.x; x++) {
            let is_inner = vec2<bool>(x == 0 || x == 1, y == 0 || y == 1);
            let halved = select(vec2<f32>(0.125), vec2<f32>(0.375), is_inner);
            let weight = select(vec2<f32>(1.0), halved, is_halved);
            sum += weight.x * weight.y * source_pixel(start + vec2<i32>(x, y));
        }
    }
    return sum;
}

// Weighted average along one axis. The pixel itself is in the middle of an odd
// number of samples, so nothing can move.
@fragment
fn fs_blur(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let center = vec2<i32>(position.xy) + params.source_offset;
    var sum = source_pixel(center);
    if params.sigma <= 0.0 {
        return sum;
    }
    var weights = 1.0;
    let radius = i32(ceil(3.0 * params.sigma));
    // From one weight to the next of `exp(-0.5 * (i / sigma)^2)`, without an `exp` for
    // every sample.
    let shrinks = exp(-1.0 / (params.sigma * params.sigma));
    var factor = sqrt(shrinks);
    var weight = 1.0;
    // Most pixels are so far from the edges that nothing has to be checked.
    let reach = radius * params.step;
    if all(center >= reach) && all(center + reach < params.source_size) {
        for (var i = 1; i <= radius; i++) {
            weight *= factor;
            factor *= shrinks;
            let offset = i * params.step;
            sum += weight * (textureLoad(source, center - offset, 0)
                + textureLoad(source, center + offset, 0));
            weights += 2.0 * weight;
        }
        return sum / weights;
    }
    for (var i = 1; i <= radius; i++) {
        weight *= factor;
        factor *= shrinks;
        let offset = i * params.step;
        sum += weight * (source_pixel(center - offset) + source_pixel(center + offset));
        // Samples that are transparent count, too. Leaving them out would make the
        // edges of the image brighter.
        weights += 2.0 * weight;
    }
    return sum / weights;
}

// Undoes `fs_downsample`, with a quadratic B-spline. Unlike linear interpolation, it
// blurs equally much at every position between two pixels.
@fragment
fn fs_upsample(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    // `position` is the center of a pixel. Centers are at half coordinates in the
    // small image as well.
    let p = position.xy / vec2<f32>(params.step) + params.shift - 0.5;
    let nearest = floor(p + 0.5);
    let t = p - nearest;
    let index = vec2<i32>(nearest);
    let before = 0.5 * (0.5 - t) * (0.5 - t);
    let after = 0.5 * (0.5 + t) * (0.5 + t);
    let middle = 0.75 - t * t;
    var sum = vec4<f32>(0.0);
    for (var y = -1; y <= 1; y++) {
        let row = before.x * source_pixel(index + vec2<i32>(-1, y))
            + middle.x * source_pixel(index + vec2<i32>(0, y))
            + after.x * source_pixel(index + vec2<i32>(1, y));
        sum += row * select(select(after.y, middle.y, y == 0), before.y, y < 0);
    }
    return sum;
}

// The source on top of its shadow. Only the alpha of `second` matters.
@fragment
fn fs_shadow(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let weight = params.shift;
    let index = vec2<i32>(position.xy) + params.step;
    let upper = mix(second_pixel(index).a, second_pixel(index + vec2<i32>(1, 0)).a, weight.x);
    let lower = mix(
        second_pixel(index + vec2<i32>(0, 1)).a,
        second_pixel(index + vec2<i32>(1, 1)).a,
        weight.x,
    );
    let shadow = mix(upper, lower, weight.y);
    let color = source_pixel(vec2<i32>(position.xy) + params.source_offset);
    return color + params.color * shadow * (1.0 - color.a);
}

@fragment
fn fs_color_matrix(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let color = source_pixel(vec2<i32>(position.xy) + params.source_offset);
    var straight = vec4<f32>(0.0);
    if color.a > 0.0 {
        straight = vec4<f32>(min(color.rgb / color.a, vec3<f32>(params.shift.y)), color.a);
    }
    let result = clamp(
        vec4<f32>(
            dot(params.matrix[0], straight),
            dot(params.matrix[1], straight),
            dot(params.matrix[2], straight),
            dot(params.matrix[3], straight),
        ) + params.color,
        vec4<f32>(params.shift.xxx, 0.0),
        vec4<f32>(params.shift.yyy, 1.0),
    );
    return vec4<f32>(result.rgb * result.a, result.a);
}
