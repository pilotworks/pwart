//! The formulas of <https://drafts.csswg.org/compositing-1/>, in the same order
//! and with the same names: `cs` and `cb` are the colors of source and backdrop,
//! `a_s` and `a_b` their alphas.

use pwart_core::BlendMode;

type Rgb = [f64; 3];

/// Colors come from 8-bit values, so anything closer to a limit than this is
/// meant to be at it. Without the margin, rounding would decide which branch is
/// taken, and renderers would disagree. Must match `shape.wgsl`.
const EPSILON: f64 = 1e-4;

/// Blends one premultiplied color, covering part of the pixel, onto a pixel. Returns what
/// that becomes.
pub(crate) fn blend(backdrop: [f64; 4], src: [f64; 4], coverage: f64, mode: BlendMode) -> [f64; 4] {
    if mode.fades_with_source() {
        blended(src.map(|v| v * coverage), backdrop, mode)
    } else {
        let full = blended(src, backdrop, mode);
        [0, 1, 2, 3].map(|i| backdrop[i] + (full[i] - backdrop[i]) * coverage)
    }
}

pub(crate) fn to_u8(v: f64) -> u8 {
    // A float to int cast saturates, so values above 1 become 255.
    (v * 255.0).round() as u8
}

/// All colors are premultiplied.
fn blended(src: [f64; 4], backdrop: [f64; 4], mode: BlendMode) -> [f64; 4] {
    let (a_s, a_b) = (src[3], backdrop[3]);
    if let Some((f_a, f_b)) = porter_duff(mode, a_s, a_b) {
        return [0, 1, 2, 3].map(|i| src[i] * f_a + backdrop[i] * f_b);
    }
    let straight = |c: [f64; 4]| -> Rgb {
        let divide = |v: f64| {
            if c[3] > 0.0 {
                (v / c[3]).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        [divide(c[0]), divide(c[1]), divide(c[2])]
    };
    let mixed = mix(straight(backdrop), straight(src), mode);
    // Source-over, with the source replaced by the blended color where there is
    // a backdrop.
    let channel =
        |i: usize| src[i] * (1.0 - a_b) + backdrop[i] * (1.0 - a_s) + a_s * a_b * mixed[i];
    [channel(0), channel(1), channel(2), a_s + a_b * (1.0 - a_s)]
}

/// `Fa` and `Fb` of the Porter-Duff operators. `None` for the blend modes.
fn porter_duff(mode: BlendMode, a_s: f64, a_b: f64) -> Option<(f64, f64)> {
    Some(match mode {
        BlendMode::Clear => (0.0, 0.0),
        BlendMode::Src => (1.0, 0.0),
        BlendMode::Dst => (0.0, 1.0),
        BlendMode::SrcOver => (1.0, 1.0 - a_s),
        BlendMode::DstOver => (1.0 - a_b, 1.0),
        BlendMode::SrcIn => (a_b, 0.0),
        BlendMode::DstIn => (0.0, a_s),
        BlendMode::SrcOut => (1.0 - a_b, 0.0),
        BlendMode::DstOut => (0.0, 1.0 - a_s),
        BlendMode::SrcAtop => (a_b, 1.0 - a_s),
        BlendMode::DstAtop => (1.0 - a_b, a_s),
        BlendMode::Xor => (1.0 - a_b, 1.0 - a_s),
        BlendMode::Plus => (1.0, 1.0),
        _ => return None,
    })
}

/// `B(Cb, Cs)`
fn mix(cb: Rgb, cs: Rgb, mode: BlendMode) -> Rgb {
    let separable = match mode {
        BlendMode::Multiply => multiply,
        BlendMode::Screen => screen,
        BlendMode::Overlay => |cb, cs| hard_light(cs, cb),
        BlendMode::Darken => f64::min,
        BlendMode::Lighten => f64::max,
        BlendMode::ColorDodge => color_dodge,
        BlendMode::ColorBurn => color_burn,
        BlendMode::HardLight => hard_light,
        BlendMode::SoftLight => soft_light,
        BlendMode::Difference => |cb: f64, cs: f64| (cb - cs).abs(),
        BlendMode::Exclusion => |cb, cs| cb + cs - 2.0 * cb * cs,
        BlendMode::Hue => return set_lum(set_sat(cs, sat(cb)), lum(cb)),
        BlendMode::Saturation => return set_lum(set_sat(cb, sat(cs)), lum(cb)),
        BlendMode::Color => return set_lum(cs, lum(cb)),
        BlendMode::Luminosity => return set_lum(cb, lum(cs)),
        // Handled by `porter_duff`.
        _ => |_, cs| cs,
    };
    [0, 1, 2].map(|i| separable(cb[i], cs[i]))
}

fn multiply(cb: f64, cs: f64) -> f64 {
    cb * cs
}

fn screen(cb: f64, cs: f64) -> f64 {
    cb + cs - cb * cs
}

fn hard_light(cb: f64, cs: f64) -> f64 {
    if cs <= 0.5 {
        multiply(cb, 2.0 * cs)
    } else {
        screen(cb, 2.0 * cs - 1.0)
    }
}

fn color_dodge(cb: f64, cs: f64) -> f64 {
    if cb <= EPSILON {
        0.0
    } else if cs >= 1.0 - EPSILON {
        1.0
    } else {
        (cb / (1.0 - cs)).min(1.0)
    }
}

fn color_burn(cb: f64, cs: f64) -> f64 {
    if cb >= 1.0 - EPSILON {
        1.0
    } else if cs <= EPSILON {
        0.0
    } else {
        1.0 - ((1.0 - cb) / cs).min(1.0)
    }
}

fn soft_light(cb: f64, cs: f64) -> f64 {
    if cs <= 0.5 {
        return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb);
    }
    let d = if cb <= 0.25 {
        ((16.0 * cb - 12.0) * cb + 4.0) * cb
    } else {
        cb.sqrt()
    };
    cb + (2.0 * cs - 1.0) * (d - cb)
}

fn lum(c: Rgb) -> f64 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn min_max(c: Rgb) -> (f64, f64) {
    (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]))
}

fn sat(c: Rgb) -> f64 {
    let (min, max) = min_max(c);
    max - min
}

fn set_lum(c: Rgb, l: f64) -> Rgb {
    let d = l - lum(c);
    clip_color(c.map(|v| v + d))
}

fn clip_color(mut c: Rgb) -> Rgb {
    let l = lum(c);
    let (n, x) = min_max(c);
    if n < 0.0 {
        c = c.map(|v| l + (v - l) * l / (l - n));
    }
    if x > 1.0 {
        c = c.map(|v| l + (v - l) * (1.0 - l) / (x - l));
    }
    c
}

/// The specification sorts the channels first. Stretching all of them from
/// `min..max` to `0..s` does the same.
fn set_sat(c: Rgb, s: f64) -> Rgb {
    let (min, max) = min_max(c);
    if max - min <= EPSILON {
        return [0.0; 3];
    }
    c.map(|v| (v - min) * s / (max - min))
}
