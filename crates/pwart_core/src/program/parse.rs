//! Turns source code into a list of values that depend on each other. Checks all types on
//! the way, so nothing can go wrong afterwards.

use std::collections::HashMap;

use super::{Operation, Param, ProgramError};

/// Index into [`Parsed::nodes`].
pub(super) type NodeId = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Node {
    /// The point that is being computed.
    Position,
    /// Index into the parameters.
    Param(usize),
    /// Bits of the numbers.
    Constant([u32; 4]),
    /// Unused arguments repeat the first one.
    Compute(Operation, [NodeId; 4], u8),
}

pub(super) struct Parsed {
    pub params: Vec<Param>,
    /// Each only depends on those before it.
    pub nodes: Vec<Node>,
    pub result: NodeId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    Bool,
    /// Number of components.
    Vector(usize),
}

const NUMBER: Type = Type::Vector(1);

impl Type {
    fn name(self) -> String {
        match self {
            Self::Bool => "bool".into(),
            Self::Vector(1) => "f32".into(),
            Self::Vector(size) => format!("vec{size}"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Value {
    node: NodeId,
    ty: Type,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Name(&'a str),
    Number(f32),
    Symbol(&'a str),
    End,
}

type Result<T> = std::result::Result<T, ProgramError>;

/// Parentheses and the like inside of each other.
const MAX_DEPTH: usize = 100;

pub(super) fn parse(source: &str) -> Result<Parsed> {
    let mut parser = Parser {
        tokens: tokens(source)?,
        at: 0,
        depth: 0,
        params: Vec::new(),
        nodes: Vec::new(),
        known: HashMap::new(),
        names: HashMap::new(),
    };
    let position = parser.add(Node::Position);
    let value = Value {
        node: position,
        ty: Type::Vector(2),
    };
    parser.names.insert("p", value);
    let result = parser.program()?;
    Ok(Parsed {
        params: parser.params,
        nodes: parser.nodes,
        result,
    })
}

/// With the line of each.
fn tokens(source: &str) -> Result<Vec<(Token<'_>, usize)>> {
    let mut result = Vec::new();
    let mut last_line = 1;
    for (index, line) in source.lines().enumerate() {
        last_line = index + 1;
        let mut rest = line.split("//").next().unwrap_or("").trim_start();
        while let Some(first) = rest.chars().next() {
            let length = |test: fn(char) -> bool| rest.find(|c| !test(c)).unwrap_or(rest.len());
            let (token, length) = if first.is_ascii_digit() || first == '.' && starts_number(rest) {
                let mut length = length(|c| c.is_ascii_alphanumeric() || c == '.');
                // The sign of an exponent, as in `1e-5`.
                if rest[..length].ends_with(['e', 'E']) && rest[length..].starts_with(['-', '+']) {
                    let after = &rest[length + 1..];
                    let digits = after.find(|c: char| !c.is_ascii_digit());
                    length += 1 + digits.unwrap_or(after.len());
                }
                let number = rest[..length].parse::<f32>().ok().filter(|v| v.is_finite());
                let number = number.ok_or_else(|| ProgramError {
                    line: last_line,
                    message: format!("`{}` is not a number", &rest[..length]),
                })?;
                (Token::Number(number), length)
            } else if first.is_ascii_alphabetic() || first == '_' {
                let length = length(|c| c.is_ascii_alphanumeric() || c == '_');
                (Token::Name(&rest[..length]), length)
            } else {
                let pairs = ["&&", "||", "<=", ">=", "==", "!="];
                let pair = pairs.into_iter().find(|pair| rest.starts_with(pair));
                let is_known = "+-*/%<>!(),;:.=".contains(first);
                let length = pair.map_or(first.len_utf8(), str::len);
                if pair.is_none() && !is_known {
                    return Err(ProgramError {
                        line: last_line,
                        message: format!("`{first}` has no meaning here"),
                    });
                }
                (Token::Symbol(&rest[..length]), length)
            };
            result.push((token, last_line));
            rest = rest[length..].trim_start();
        }
    }
    result.push((Token::End, last_line));
    Ok(result)
}

fn starts_number(rest: &str) -> bool {
    rest[1..].starts_with(|c: char| c.is_ascii_digit())
}

struct Parser<'a> {
    tokens: Vec<(Token<'a>, usize)>,
    at: usize,
    depth: usize,
    params: Vec<Param>,
    nodes: Vec<Node>,
    /// Finds nodes that exist already.
    known: HashMap<Node, NodeId>,
    names: HashMap<&'a str, Value>,
}

impl<'a> Parser<'a> {
    fn program(&mut self) -> Result<NodeId> {
        loop {
            match self.next() {
                Token::Name("param") => {
                    let name = self.new_name()?;
                    let size = if self.accept(":") { self.size()? } else { 1 };
                    self.params.push(Param {
                        name: name.to_owned(),
                        size,
                    });
                    let node = self.add(Node::Param(self.params.len() - 1));
                    let ty = Type::Vector(size);
                    self.names.insert(name, Value { node, ty });
                }
                Token::Name("let") => {
                    let name = self.new_name()?;
                    self.expect("=")?;
                    let value = self.expression()?;
                    self.names.insert(name, value);
                }
                Token::Name("return") => {
                    let value = self.expression()?;
                    if value.ty != Type::Vector(4) {
                        let name = value.ty.name();
                        return self.fail(format!("a color is a vec4, but this is a {name}"));
                    }
                    self.expect(";")?;
                    if self.next() != Token::End {
                        return self.fail("nothing can come after `return`");
                    }
                    return Ok(value.node);
                }
                Token::End => return self.fail("`return` is missing"),
                _ => return self.fail("expected `param`, `let` or `return`"),
            }
            self.expect(";")?;
        }
    }

    fn new_name(&mut self) -> Result<&'a str> {
        match self.next() {
            Token::Name(name) if self.names.contains_key(name) => {
                self.fail(format!("there already is a `{name}`"))
            }
            Token::Name(name) => Ok(name),
            _ => self.fail("expected a name"),
        }
    }

    fn size(&mut self) -> Result<usize> {
        match self.next() {
            Token::Name("f32") => Ok(1),
            Token::Name("vec2") => Ok(2),
            Token::Name("vec3") => Ok(3),
            Token::Name("vec4") => Ok(4),
            _ => self.fail("expected f32, vec2, vec3 or vec4"),
        }
    }

    // ---- Tokens

    fn peek(&self) -> Token<'a> {
        self.tokens[self.at].0
    }

    fn next(&mut self) -> Token<'a> {
        let token = self.peek();
        // Stays at the end.
        self.at = (self.at + 1).min(self.tokens.len() - 1);
        token
    }

    fn accept(&mut self, symbol: &str) -> bool {
        let is_next = matches!(self.peek(), Token::Symbol(s) if s == symbol);
        if is_next {
            self.next();
        }
        is_next
    }

    fn expect(&mut self, symbol: &str) -> Result<()> {
        if self.accept(symbol) {
            return Ok(());
        }
        let found = match self.peek() {
            Token::Name(name) => format!("`{name}`"),
            Token::Number(v) => format!("`{v}`"),
            Token::Symbol(s) => format!("`{s}`"),
            Token::End => "the end".into(),
        };
        self.fail(format!("expected `{symbol}`, but there is {found}"))
    }

    fn fail<T>(&self, message: impl Into<String>) -> Result<T> {
        // The token before is the one that was looked at last.
        Err(ProgramError {
            line: self.tokens[self.at.saturating_sub(1)].1,
            message: message.into(),
        })
    }

    // ---- Expressions, from the operators that bind least to those that bind most

    fn expression(&mut self) -> Result<Value> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail("too many parentheses inside of each other");
        }
        let mut value = self.conjunction()?;
        while self.accept("||") {
            let other = self.conjunction()?;
            value = self.logic(Operation::Max, value, other)?;
        }
        self.depth -= 1;
        Ok(value)
    }

    fn conjunction(&mut self) -> Result<Value> {
        let mut value = self.comparison()?;
        while self.accept("&&") {
            let other = self.comparison()?;
            value = self.logic(Operation::Min, value, other)?;
        }
        Ok(value)
    }

    fn logic(&mut self, operation: Operation, a: Value, b: Value) -> Result<Value> {
        if a.ty != Type::Bool || b.ty != Type::Bool {
            return self.fail("`&&` and `||` need conditions on both sides");
        }
        Ok(self.compute(operation, &[a, b], Type::Bool))
    }

    fn comparison(&mut self) -> Result<Value> {
        let a = self.sum()?;
        // Operation, whether the sides are swapped, and whether the result is reversed.
        let (operation, is_swapped, is_reversed) = match self.peek() {
            Token::Symbol("<") => (Operation::Less, false, false),
            Token::Symbol(">") => (Operation::Less, true, false),
            Token::Symbol("<=") => (Operation::Less, true, true),
            Token::Symbol(">=") => (Operation::Less, false, true),
            Token::Symbol("==") => (Operation::Equal, false, false),
            Token::Symbol("!=") => (Operation::Equal, false, true),
            _ => return Ok(a),
        };
        self.next();
        let b = self.sum()?;
        if a.ty != NUMBER || b.ty != NUMBER {
            return self.fail("only numbers can be compared");
        }
        let sides = if is_swapped { [b, a] } else { [a, b] };
        let value = self.compute(operation, &sides, Type::Bool);
        Ok(if is_reversed { self.not(value) } else { value })
    }

    fn not(&mut self, value: Value) -> Value {
        let one = self.constant(1.0);
        self.compute(Operation::Subtract, &[one, value], Type::Bool)
    }

    fn sum(&mut self) -> Result<Value> {
        let mut value = self.product()?;
        loop {
            let operation = match self.peek() {
                Token::Symbol("+") => Operation::Add,
                Token::Symbol("-") => Operation::Subtract,
                _ => return Ok(value),
            };
            self.next();
            let other = self.product()?;
            value = self.combine(operation, &[value, other])?;
        }
    }

    fn product(&mut self) -> Result<Value> {
        let mut value = self.unary()?;
        loop {
            let operation = match self.peek() {
                Token::Symbol("*") => Operation::Multiply,
                Token::Symbol("/") => Operation::Divide,
                Token::Symbol("%") => Operation::Modulo,
                _ => return Ok(value),
            };
            self.next();
            let other = self.unary()?;
            value = self.combine(operation, &[value, other])?;
        }
    }

    fn unary(&mut self) -> Result<Value> {
        let (mut is_negative, mut is_reversed) = (false, false);
        loop {
            if self.accept("-") {
                is_negative = !is_negative;
            } else if self.accept("!") {
                is_reversed = !is_reversed;
            } else {
                break;
            }
        }
        let mut value = self.postfix()?;
        if is_reversed {
            if value.ty != Type::Bool {
                return self.fail("`!` needs a condition");
            }
            value = self.not(value);
        }
        if is_negative {
            let zero = self.constant(0.0);
            value = self.combine(Operation::Subtract, &[zero, value])?;
        }
        Ok(value)
    }

    fn postfix(&mut self) -> Result<Value> {
        let mut value = match self.next() {
            Token::Number(number) => self.constant(number),
            Token::Symbol("(") => {
                let value = self.expression()?;
                self.expect(")")?;
                value
            }
            Token::Name(name) if self.accept("(") => {
                let mut args = Vec::new();
                while !self.accept(")") {
                    if !args.is_empty() {
                        self.expect(",")?;
                    }
                    args.push(self.expression()?);
                }
                self.call(name, &args)?
            }
            Token::Name(name) => match self.names.get(name) {
                Some(value) => *value,
                None => return self.fail(format!("there is no `{name}`")),
            },
            Token::End => return self.fail("the program ends too early"),
            _ => return self.fail("expected a value"),
        };
        while self.accept(".") {
            let Token::Name(name) = self.next() else {
                return self.fail("expected parts of a vector, such as `.xy`");
            };
            value = self.parts(value, name)?;
        }
        Ok(value)
    }

    fn parts(&mut self, value: Value, name: &str) -> Result<Value> {
        let Type::Vector(size) = value.ty else {
            return self.fail("conditions have no parts");
        };
        let index = |c: char| "xyzw".find(c).or_else(|| "rgba".find(c));
        let parts: Option<Vec<usize>> = name.chars().map(index).collect();
        let is_usable = |parts: &Vec<usize>| parts.len() <= 4 && parts.iter().all(|i| *i < size);
        let Some(parts) = parts.filter(|parts| size > 1 && is_usable(parts)) else {
            return self.fail(format!("a {} has no `{name}`", value.ty.name()));
        };
        let sources: Vec<_> = parts.iter().map(|part| (value, *part)).collect();
        Ok(self.pack(&sources))
    }

    /// A vector from single components of others.
    fn pack(&mut self, sources: &[(Value, usize)]) -> Value {
        // A single number is repeated.
        let source = |i: usize| match sources.len() {
            1 => sources[0],
            _ => *sources.get(i).unwrap_or(&sources[0]),
        };
        let sources_of_four = [0, 1, 2, 3].map(source);
        let mut parts = 0;
        for (i, (_, part)) in sources_of_four.iter().enumerate() {
            parts |= (*part as u8) << (2 * i);
        }
        let nodes = sources_of_four.map(|(value, _)| value.node);
        Value {
            node: self.add(Node::Compute(Operation::Pack, nodes, parts)),
            ty: Type::Vector(sources.len()),
        }
    }

    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value> {
        let (operation, count) = match name {
            "vec2" => return self.vector(2, args),
            "vec3" => return self.vector(3, args),
            "vec4" => return self.vector(4, args),
            "abs" => (Operation::Abs, 1),
            "sign" => (Operation::Sign, 1),
            "floor" => (Operation::Floor, 1),
            "ceil" => (Operation::Ceil, 1),
            "fract" => (Operation::Fract, 1),
            "sqrt" => (Operation::Sqrt, 1),
            "exp" => (Operation::Exp, 1),
            "log" => (Operation::Log, 1),
            "sin" => (Operation::Sin, 1),
            "cos" => (Operation::Cos, 1),
            "min" => (Operation::Min, 2),
            "max" => (Operation::Max, 2),
            "pow" => (Operation::Pow, 2),
            "step" => (Operation::Step, 2),
            "atan2" => (Operation::Atan2, 2),
            "clamp" => (Operation::Clamp, 3),
            "mix" => (Operation::Mix, 3),
            "smoothstep" => (Operation::Smoothstep, 3),
            "dot" => (Operation::Dot, 2),
            "distance" => (Operation::Subtract, 2),
            "length" | "normalize" => (Operation::Length, 1),
            "select" => (Operation::Select, 3),
            "texture" => (Operation::Texture, 1),
            _ => return self.fail(format!("there is no function `{name}`")),
        };
        if args.len() != count {
            return self.fail(format!("`{name}` needs {count} values, not {}", args.len()));
        }
        match name {
            "texture" => {
                if args[0].ty != Type::Vector(2) {
                    return self.fail("`texture` needs a vec2");
                }
                Ok(self.compute(operation, args, Type::Vector(4)))
            }
            "select" => {
                if args[2].ty != Type::Bool {
                    return self.fail("the third value of `select` has to be a condition");
                }
                let ty = self.common_type(&args[..2])?;
                Ok(self.compute(operation, args, ty))
            }
            "dot" => {
                let size = self.common_size(args)?;
                Ok(self.reduce(operation, args, size))
            }
            "distance" => {
                let size = self.common_size(args)?;
                let difference = self.combine(operation, args)?;
                Ok(self.reduce(Operation::Length, &[difference], size))
            }
            "length" | "normalize" => {
                let size = self.common_size(args)?;
                let length = self.reduce(operation, args, size);
                if name == "length" {
                    return Ok(length);
                }
                self.combine(Operation::Divide, &[args[0], length])
            }
            _ => self.combine(operation, args),
        }
    }

    fn vector(&mut self, size: usize, args: &[Value]) -> Result<Value> {
        let mut sources = Vec::new();
        for arg in args {
            let Type::Vector(size) = arg.ty else {
                return self.fail("a condition cannot be part of a vector");
            };
            sources.extend((0..size).map(|part| (*arg, part)));
        }
        if let ([arg], 1) = (args, sources.len()) {
            // All components are the same already.
            return Ok(Value {
                node: arg.node,
                ty: Type::Vector(size),
            });
        }
        if sources.len() != size {
            return self.fail(format!("a vec{size} does not have {} parts", sources.len()));
        }
        Ok(self.pack(&sources))
    }

    // ---- Nodes

    fn constant(&mut self, value: f32) -> Value {
        Value {
            node: self.add(Node::Constant([value.to_bits(); 4])),
            ty: NUMBER,
        }
    }

    /// Component by component. Numbers go along with vectors.
    fn combine(&mut self, operation: Operation, args: &[Value]) -> Result<Value> {
        let size = self.common_size(args)?;
        Ok(self.compute(operation, args, Type::Vector(size)))
    }

    fn common_size(&self, args: &[Value]) -> Result<usize> {
        match self.common_type(args)? {
            Type::Vector(size) => Ok(size),
            Type::Bool => self.fail("this does not work with conditions, use `select`"),
        }
    }

    fn common_type(&self, args: &[Value]) -> Result<Type> {
        let mut common = args[0].ty;
        for arg in &args[1..] {
            common = match (common, arg.ty) {
                (a, b) if a == b => a,
                (NUMBER, Type::Vector(size)) | (Type::Vector(size), NUMBER) => Type::Vector(size),
                (a, b) => {
                    return self.fail(format!("{} and {} do not match", a.name(), b.name()));
                }
            };
        }
        Ok(common)
    }

    /// Makes a single number of the first `size` components.
    fn reduce(&mut self, operation: Operation, args: &[Value], size: usize) -> Value {
        let nodes = [0, 1, 2, 3].map(|i| args.get(i).unwrap_or(&args[0]).node);
        Value {
            node: self.add(Node::Compute(operation, nodes, size as u8)),
            ty: NUMBER,
        }
    }

    fn compute(&mut self, operation: Operation, args: &[Value], ty: Type) -> Value {
        let nodes = [0, 1, 2, 3].map(|i| args.get(i).unwrap_or(&args[0]).node);
        Value {
            node: self.add(Node::Compute(operation, nodes, 0)),
            ty,
        }
    }

    fn add(&mut self, node: Node) -> NodeId {
        *self.known.entry(node).or_insert_with(|| {
            self.nodes.push(node);
            self.nodes.len() - 1
        })
    }
}
