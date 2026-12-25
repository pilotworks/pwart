use crate::{Color, color::unit};

/// Where the color of each pixel comes from. Gradients and images arrive in M2.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Shader {
    Solid(Color),
}

/// How a color is combined with what is already there. More modes arrive in M5.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendMode {
    /// `src + dst * (1 - src.a)`
    #[default]
    SrcOver,
    /// `min(src + dst, 1)`, CSS `plus-lighter`.
    Plus,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paint {
    pub shader: Shader,
    /// Multiplied into the shader output.
    pub alpha: f32,
    pub blend: BlendMode,
}

impl Paint {
    pub const fn fill(color: Color) -> Self {
        Self {
            shader: Shader::Solid(color),
            alpha: 1.0,
            blend: BlendMode::SrcOver,
        }
    }

    pub const fn with_blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    pub const fn with_alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }

    /// Solid color with `alpha` applied, premultiplied.
    pub fn premultiplied_color(&self) -> [f32; 4] {
        let Shader::Solid(color) = self.shader;
        let alpha = unit(self.alpha);
        color.premultiplied().map(|v| v * alpha)
    }
}
