//! Small programs that compute the color of each point.
//!
//! They are not compiled for the GPU, because creating a pipeline can take longer than a
//! frame. Instead, they become a list of simple instructions, which a pipeline that always
//! exists carries out one by one. The CPU renderer does the same.

mod compile;
mod parse;

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// Values that can exist at the same time. Must match `shape.wgsl`.
pub(crate) const REGISTERS: usize = 16;

/// More than enough for effects, and few enough to be done for every pixel.
pub(crate) const MAX_INSTRUCTIONS: usize = 256;

/// Computes colors, see [`Shader::Program`](crate::Shader::Program). Cloning is cheap.
///
/// The language is a small part of WGSL, without loops:
///
/// ```
/// # use pwart_core::Program;
/// let ripples = Program::new("
///     param center: vec2;
///     param time;
///     // `p` is the point, in local units.
///     let d = distance(p, center);
///     let wave = 0.5 + 0.5 * sin(d * 0.3 - time);
///     // Red, green, blue and alpha, not premultiplied.
///     return vec4(mix(vec3(0.1, 0.2, 0.6), vec3(0.9), wave), 1.0);
/// ").unwrap();
/// assert_eq!(ripples.param_count(), 3);
/// ```
///
/// - `param` values come from the paint. `let` names a value. `return` ends the program.
/// - Types are `f32`, `vec2`, `vec3`, `vec4` and `bool`. Numbers and vectors mix as in WGSL.
/// - Operators: `+ - * / %`, comparisons of numbers, `&& || !`, and parts such as `.xy`.
///   Dividing by zero gives zero, and `%` never gives negative numbers for positive divisors.
/// - Functions: `abs sign floor ceil fract sqrt exp log sin cos min max pow step atan2 clamp
///   mix smoothstep dot length distance normalize select`, and `texture(p)` for the color of
///   the image at a place in its pixels.
/// - `select(no, yes, condition)` takes the place of `if`. Both values are computed.
///
/// GPUs round differently. Avoid what magnifies that, such as `fract(sin(x) * 43758.5)`.
#[derive(Clone)]
pub struct Program {
    inner: Arc<Inner>,
}

struct Inner {
    id: u64,
    params: Vec<Param>,
    instructions: Vec<Instruction>,
    constants: Vec<[f32; 4]>,
}

/// An input of a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    /// Numbers that it consists of.
    pub size: usize,
}

/// What is wrong with the source of a program.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProgramError {
    /// Counted from 1.
    pub line: usize,
    pub message: String,
}

/// The numbers are used in `shape.wgsl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Operation {
    /// Parameter or constant number `args[0]`. Parameters come first.
    Load,
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Min,
    Max,
    Abs,
    Sign,
    Floor,
    Ceil,
    Fract,
    Sqrt,
    Exp,
    Log,
    Sin,
    Cos,
    Pow,
    Atan2,
    /// 1 if the second is at least as large as the first.
    Step,
    Clamp,
    Mix,
    Smoothstep,
    /// Of the first `parts` components.
    Dot,
    Length,
    Less,
    Equal,
    /// The second where the third is not zero.
    Select,
    /// One component of each argument. Two bits of `parts` for each say which.
    Pack,
    Texture,
}

/// `registers[target] = operation(registers[args]...)`, for all four components.
///
/// Single numbers are the same in all four, so that they work together with vectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub operation: Operation,
    pub target: u8,
    pub args: [u8; 4],
    pub parts: u8,
}

impl Program {
    /// Translates the source. The error says where a mistake is.
    pub fn new(source: &str) -> Result<Self, ProgramError> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let parsed = parse::parse(source)?;
        let (instructions, constants) = compile::compile(&parsed)?;
        Ok(Self {
            inner: Arc::new(Inner {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                params: parsed.params,
                instructions,
                constants,
            }),
        })
    }

    /// What a paint has to provide, in this order.
    pub fn params(&self) -> &[Param] {
        &self.inner.params
    }

    /// Numbers that all parameters consist of together.
    pub fn param_count(&self) -> usize {
        self.params().iter().map(|param| param.size).sum()
    }

    /// The last one computes the color. For renderers.
    pub fn instructions(&self) -> &[Instruction] {
        &self.inner.instructions
    }

    /// What `Load` can load: the given parameters, and then the constants. For renderers.
    pub fn values(&self, params: &[f32]) -> Vec<[f32; 4]> {
        let mut rest = params;
        let mut values = Vec::with_capacity(self.params().len() + self.inner.constants.len());
        for param in self.params() {
            let (own, others) = rest.split_at(param.size.min(rest.len()));
            rest = others;
            let part = |i: usize| own.get(i).copied().unwrap_or(0.0);
            values.push(match param.size {
                1 => [part(0); 4],
                _ => [0, 1, 2, 3].map(part),
            });
        }
        values.extend(&self.inner.constants);
        values
    }

    /// Color at a point, between 0 and 1 and not premultiplied. `values` are those of
    /// [`values`](Self::values), and `texture` looks up the image.
    ///
    /// Uses `f32` like the GPU. More precise numbers would give different patterns.
    pub fn color_at(
        &self,
        values: &[[f32; 4]],
        p: [f32; 2],
        texture: impl Fn([f32; 2]) -> [f32; 4],
    ) -> [f32; 4] {
        let mut registers = [[0.0_f32; 4]; REGISTERS];
        registers[0] = [p[0], p[1], 0.0, 0.0];
        let mut last = 0;
        for instruction in self.instructions() {
            let Instruction {
                operation,
                target,
                args,
                parts,
            } = *instruction;
            let [a, b, c, d] = args.map(|i| registers[usize::from(i) % REGISTERS]);
            let each = |f: &dyn Fn(f32, f32, f32) -> f32| [0, 1, 2, 3].map(|i| f(a[i], b[i], c[i]));
            let sum =
                |other: [f32; 4]| -> f32 { (0..usize::from(parts)).map(|i| a[i] * other[i]).sum() };
            let truth = |v: bool| f32::from(u8::from(v));
            last = usize::from(target);
            registers[last] = match operation {
                Operation::Load => values[usize::from(args[0])],
                Operation::Add => each(&|a, b, _| a + b),
                Operation::Subtract => each(&|a, b, _| a - b),
                Operation::Multiply => each(&|a, b, _| a * b),
                Operation::Divide => each(&|a, b, _| divide(a, b)),
                Operation::Modulo => each(&|a, b, _| a - b * divide(a, b).floor()),
                Operation::Min => each(&|a, b, _| a.min(b)),
                Operation::Max => each(&|a, b, _| a.max(b)),
                Operation::Abs => each(&|a, _, _| a.abs()),
                Operation::Sign => each(&|a, _, _| if a == 0.0 { 0.0 } else { a.signum() }),
                Operation::Floor => each(&|a, _, _| a.floor()),
                Operation::Ceil => each(&|a, _, _| a.ceil()),
                Operation::Fract => each(&|a, _, _| a - a.floor()),
                Operation::Sqrt => each(&|a, _, _| a.max(0.0).sqrt()),
                Operation::Exp => each(&|a, _, _| a.min(80.0).exp()),
                Operation::Log => each(&|a, _, _| a.max(1e-30).ln()),
                Operation::Sin => each(&|a, _, _| a.sin()),
                Operation::Cos => each(&|a, _, _| a.cos()),
                Operation::Pow => each(&|a, b, _| if a > 0.0 { a.powf(b) } else { 0.0 }),
                Operation::Atan2 => each(&|a, b, _| a.atan2(b)),
                Operation::Step => each(&|a, b, _| truth(b >= a)),
                Operation::Clamp => each(&|a, b, c| a.max(b).min(c)),
                Operation::Mix => each(&|a, b, c| a + (b - a) * c),
                Operation::Smoothstep => each(&|a, b, c| {
                    let t = divide(c - a, b - a).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                }),
                Operation::Dot => [sum(b); 4],
                Operation::Length => [sum(a).sqrt(); 4],
                Operation::Less => each(&|a, b, _| truth(a < b)),
                Operation::Equal => each(&|a, b, _| truth(a == b)),
                Operation::Select => each(&|a, b, c| if c == 0.0 { a } else { b }),
                Operation::Pack => {
                    let part = |i: u32| usize::from(parts >> (2 * i) & 3);
                    [a[part(0)], b[part(1)], c[part(2)], d[part(3)]]
                }
                Operation::Texture => texture([a[0], a[1]]),
            };
        }
        registers[last].map(|v| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) })
    }
}

fn divide(a: f32, b: f32) -> f32 {
    if b == 0.0 { 0.0 } else { a / b }
}

impl PartialEq for Program {
    /// Only equal if one is a clone of the other.
    fn eq(&self, other: &Self) -> bool {
        self.inner.id == other.inner.id
    }
}

impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.instructions().len();
        write!(f, "Program#{}({count} instructions)", self.inner.id)
    }
}

impl fmt::Display for ProgramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ProgramError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str, params: &[f32], p: [f32; 2]) -> [f32; 4] {
        let program = Program::new(source).unwrap_or_else(|e| panic!("{source}: {e}"));
        program.color_at(&program.values(params), p, |p| [p[0] / 10.0, 0.0, 0.0, 1.0])
    }

    /// The value of an expression, which has to be between 0 and 1.
    fn value(expression: &str) -> f32 {
        run(&format!("return vec4({expression});"), &[], [3.0, 4.0])[0]
    }

    #[test]
    fn expressions_follow_the_usual_order() {
        assert_eq!(value("(1 + 2 * 3) / 14"), 0.5);
        assert_eq!(value("1 - 0.25 - 0.25"), 0.5);
        assert_eq!(value("-0.5 + 1"), 0.5);
        assert_eq!(value("8 / 4 / 4"), 0.5);
        assert_eq!(
            value(
                "select(0.0, 1.0, 1 < 2 && !(3 <= 2) || false_value)
            "
                .replace("false_value", "1 > 2")
                .trim()
            ),
            1.0
        );
        assert_eq!(value("select(0.25, 1.0, 1 == 2 || 2 != 2)"), 0.25);
    }

    #[test]
    fn functions_and_vectors() {
        assert_eq!(value("length(p) / 10"), 0.5);
        assert_eq!(value("distance(p, vec2(3, 0)) / 8"), 0.5);
        assert_eq!(value("dot(vec3(1, 2, 3), vec3(0.1)) - 0.1"), 0.5);
        assert_eq!(value("p.yx.x / 8"), 0.5);
        assert_eq!(value("smoothstep(2, 4, p.x)"), 0.5);
        assert_eq!(value("-0.5 % 1"), 0.5);
        assert_eq!(value("normalize(vec2(5, 0)).x / 2"), 0.5);
        assert_eq!(value("texture(p).r"), 0.3);
        assert_eq!(value("clamp(7, 0, 0.5)"), 0.5);
        let color = run(
            "let c = vec3(0.25, 0.5, 0.75); return vec4(c.zyx, 1);",
            &[],
            [0.0; 2],
        );
        assert_eq!(color, [0.75, 0.5, 0.25, 1.0]);
    }

    #[test]
    fn params_are_taken_in_order() {
        let source = "param size; param tint: vec3; // comment\nreturn vec4(tint * size, 1);";
        let color = run(source, &[0.5, 0.2, 0.4, 1.0], [0.0; 2]);
        assert_eq!(color, [0.1, 0.2, 0.5, 1.0]);
        // Missing ones count as zero instead of causing trouble.
        assert_eq!(run(source, &[], [0.0; 2]), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn strange_numbers_give_usable_colors() {
        for expression in [
            "1 / 0",
            "sqrt(-1)",
            "log(0)",
            "pow(-1, 0.5)",
            "exp(1e9) - exp(1e9)",
        ] {
            assert!((0.0..=1.0).contains(&value(expression)), "{expression}");
        }
    }

    #[test]
    fn mistakes_are_explained() {
        let error = |source: &str| Program::new(source).unwrap_err().to_string();
        assert_eq!(error("let a = 1;\nreturn b;"), "line 2: there is no `b`");
        assert!(error("return vec2(1, 2);").contains("vec4"));
        assert!(error("let a = 1;").contains("return"));
        assert!(error("return vec4(vec2(1, 2) + vec3(1));").contains("vec2"));
        assert!(error("return vec4(p.z);").contains("a vec2 has no `z`"));
        assert!(error("return vec4(sin(1, 2));").contains("sin"));
        assert!(error("return vec4(1").contains("end"));
        assert!(error("return vec4(1); let b = 2;").contains("after"));
        assert!(error("let p = 1; return vec4(1);").contains('p'));
        assert!(error("return vec4(1 $ 2);").contains('$'));
    }

    #[test]
    fn programs_have_limits() {
        // Deep nesting must not use up the stack either.
        let deep = format!(
            "return vec4({}1{});",
            "(".repeat(100_000),
            ")".repeat(100_000)
        );
        assert!(Program::new(&deep).is_err());
        let long = format!("return vec4(p.x{});", " * 1.1 + p.y".repeat(500));
        assert!(Program::new(&long).unwrap_err().message.contains("long"));
        // Every value is needed until the end.
        let mut wide = String::new();
        for i in 0..30 {
            wide += &format!("let a{i} = sin(p.x * {i});\n");
        }
        let sum: Vec<String> = (0..30).rev().map(|i| format!("a{i}")).collect();
        wide += &format!("return vec4({});", sum.join(" + "));
        assert!(Program::new(&wide).unwrap_err().message.contains("time"));
    }

    #[test]
    fn unused_and_repeated_values_cost_nothing() {
        let short = Program::new("return vec4(sin(p.x));").unwrap();
        let source = "let a = sin(p.x); let b = sin(p.x); let c = cos(a); return vec4(b);";
        let same = Program::new(source).unwrap();
        assert_eq!(short.instructions(), same.instructions());
    }
}
