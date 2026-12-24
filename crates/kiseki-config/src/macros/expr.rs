// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The expression language of extended G-code (`docs/config.md`
//! "Macros"): lexer, parser with the type check (at config load) and
//! evaluator (when the line runs).
//!
//! Three types, no implicit conversions: number (an exact decimal,
//! [`Num`]), bool, string.
//! Operators by precedence, lowest first: `c ? a : b`, `or`, `and`, `not`,
//! comparisons (`== != < <= > >=`, not chained), `+ -`, `* / %`, unary
//! `-`. Functions: `min max abs round floor ceil sqrt`. Names: the macro's
//! parameters, its locals and the `printer.` state names.

/// A value's type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// An exact decimal ([`Num`]).
    Number,
    /// `true` / `false`.
    Bool,
    /// Text.
    Str,
}

impl Type {
    /// The name in messages and in the config (`type="number"`).
    pub fn name(self) -> &'static str {
        match self {
            Type::Number => "number",
            Type::Bool => "bool",
            Type::Str => "string",
        }
    }
}

/// A value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Number.
    Number(Num),
    /// Bool.
    Bool(bool),
    /// String.
    Str(String),
}

impl Value {
    /// Its type.
    pub fn ty(&self) -> Type {
        match self {
            Value::Number(_) => Type::Number,
            Value::Bool(_) => Type::Bool,
            Value::Str(_) => Type::Str,
        }
    }

    /// As it is written into a G-code line: a number by
    /// [`Num::line_text`], a bool as `true`/`false`, a string as is.
    pub fn render(&self) -> String {
        match self {
            Value::Number(x) => x.line_text(),
            Value::Bool(b) => if *b { "true" } else { "false" }.into(),
            Value::Str(s) => s.clone(),
        }
    }

    /// A `LET` literal: a number (`1`, `-0.5`), `true` or `false`; anything
    /// else is an error (a quoted value is lexed by `line`).
    pub fn literal(s: &str) -> Result<Value, String> {
        if let Some(x) = Num::parse(s) {
            Ok(Value::Number(x))
        } else if s == "true" {
            Ok(Value::Bool(true))
        } else if s == "false" {
            Ok(Value::Bool(false))
        } else {
            Err(format!(
                "`{s}` is not a value: a number, true, false, \"text\" or a {{expression}}"
            ))
        }
    }

    /// Text as a value of type `ty` (a macro call's parameter): a number
    /// (plain decimal, finite), a bool (`true` or `false` only), any text.
    pub fn parse_as(s: &str, ty: Type) -> Result<Value, String> {
        match ty {
            Type::Number => Num::parse(s)
                .map(Value::Number)
                .ok_or_else(|| format!("needs a number, found `{s}`")),
            Type::Bool => match s {
                "true" => Ok(Value::Bool(true)),
                "false" => Ok(Value::Bool(false)),
                _ => Err(format!("is a bool: true or false, not `{s}`")),
            },
            Type::Str => Ok(Value::Str(s.to_string())),
        }
    }
}

pub use super::number::Num;

/// A live state name (`printer.`), read when the expression is evaluated.
/// The names are the object model's paths
/// (`docs/dev/09-host.md`, "The object model"): an object's id and one
/// leaf of its kind's schema, so every field of every object is a name.
#[derive(Clone, Debug, PartialEq)]
pub enum StateRef {
    /// `printer.<id>.<path>`: the leaf `path` (`live_position.x`) of the
    /// object `id` (`toolhead`, `toolheads.t0`, `heaters.bed`), of kind
    /// `kind`; its type is the schema's.
    Field {
        /// The object's id.
        id: String,
        /// Its kind.
        kind: kiseki_api::objects::Kind,
        /// The field path (members joined by `.`).
        path: String,
    },
    /// `printer.ext.<name>.<key>`: an extension's value, resolved at
    /// evaluation. Typed by a plugin manifest's `object`;
    /// without one a string: the value's text.
    Ext {
        /// The extension.
        name: String,
        /// Its key.
        key: String,
        /// The manifest's type of the field, or [`Type::Str`].
        ty: Type,
    },
}

impl StateRef {
    /// The name as written in a macro (`printer.heaters.bed.temp`).
    pub fn name(&self) -> String {
        match self {
            StateRef::Field { id, path, .. } => format!("printer.{id}.{path}"),
            StateRef::Ext { name, key, .. } => format!("printer.ext.{name}.{key}"),
        }
    }

    /// The field path's segments (`["live_position", "x"]`); empty for an
    /// extension value.
    pub fn segments(&self) -> Vec<&str> {
        match self {
            StateRef::Field { path, .. } => path.split('.').collect(),
            StateRef::Ext { .. } => Vec::new(),
        }
    }
}

/// Unary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    /// `-`.
    Neg,
    /// `not`.
    Not,
}

/// Binary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `/`.
    Div,
    /// `%`.
    Rem,
    /// `==`.
    Eq,
    /// `!=`.
    Ne,
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
    /// `and` (short-circuit).
    And,
    /// `or` (short-circuit).
    Or,
}

/// Functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Func {
    /// `min(a, b, ...)`.
    Min,
    /// `max(a, b, ...)`.
    Max,
    /// `abs(x)`.
    Abs,
    /// `round(x)` / `round(x, digits)`.
    Round,
    /// `floor(x)`.
    Floor,
    /// `ceil(x)`.
    Ceil,
    /// `sqrt(x)`.
    Sqrt,
}

const FUNCS: &[(&str, Func)] = &[
    ("min", Func::Min),
    ("max", Func::Max),
    ("abs", Func::Abs),
    ("round", Func::Round),
    ("floor", Func::Floor),
    ("ceil", Func::Ceil),
    ("sqrt", Func::Sqrt),
];

/// A type-checked expression.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    /// A constant (literals and `printer.config.*` facts).
    Const(Value),
    /// The macro's parameter by index.
    Param(usize),
    /// A local by slot (named for the "not set" message).
    Local(usize, String),
    /// `{args}`: the call's arguments the macro does not declare, written
    /// out ([`Env::args`]); a string.
    Args,
    /// Live state.
    State(StateRef),
    /// Unary.
    Unary(UnOp, Box<Expr>),
    /// Binary.
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// `c ? a : b`.
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    /// Function call.
    Call(Func, Vec<Expr>),
    /// A quoted template value (`"a {x} b"`): each piece rendered as
    /// `ECHO` renders it ([`Value::render`]) and joined; a string.
    Concat(Vec<Expr>),
}

/// What names mean while an expression is checked.
pub trait Scope {
    /// A parameter or local by name: the expression and its type.
    fn name(&self, name: &str) -> Option<(Expr, Type)>;
    /// The parameter and local names (for "did you mean").
    fn names(&self) -> Vec<String>;
    /// A `printer.` path (segments after `printer`): the expression (a
    /// [`StateRef`] or a config constant) and its type, or why not.
    fn state(&self, path: &[String]) -> Result<(Expr, Type), String>;
}

/// What an expression reads when it is evaluated.
pub trait Env {
    /// Parameter `i`.
    fn param(&self, i: usize) -> Value;
    /// Local `slot` (`None`: not set yet).
    fn local(&self, slot: usize) -> Option<Value>;
    /// Live state (an error: the value is absent).
    fn state(&self, r: &StateRef) -> Result<Value, String>;
    /// The call's arguments the macro does not declare itself (`{args}`).
    fn args(&self) -> &[super::line::Arg] {
        &[]
    }
}

/// A load error inside an expression: the character column (0-based, in
/// the expression text) and the message.
#[derive(Clone, Debug, PartialEq)]
pub struct ExprError {
    /// 0-based character offset in the expression text.
    pub at: usize,
    /// What is wrong.
    pub msg: String,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(Num),
    Str(String),
    Ident(String),
    Op(&'static str),
}

fn lex(src: &str) -> Result<Vec<(Tok, usize)>, ExprError> {
    let cs: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let err = |at, msg: String| Err(ExprError { at, msg });
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        // A dot after a value is the path separator (`objects.0`), not the
        // start of a number; `.5` is a number only where one may start.
        let after_value = matches!(
            out.last(),
            Some((Tok::Ident(_) | Tok::Num(_) | Tok::Str(_), _))
        ) || matches!(i.checked_sub(1).map(|j| cs[j]), Some(')' | ']'));
        if c.is_ascii_digit()
            || (c == '.' && !after_value && cs.get(i + 1).is_some_and(char::is_ascii_digit))
        {
            while i < cs.len() && cs[i].is_ascii_digit() {
                i += 1;
            }
            // A dot is the number's decimal point when a digit follows, or
            // (a trailing point, `1.`) when nothing follows that could
            // continue a path: `objects.0.x` is the path `objects`, `0`,
            // `x`, not `0.` and `x`.
            if i < cs.len() && cs[i] == '.' {
                match cs.get(i + 1) {
                    Some(d) if d.is_ascii_digit() => {
                        i += 1;
                        while i < cs.len() && cs[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    Some(n) if n.is_ascii_alphabetic() || *n == '_' => {}
                    _ => i += 1,
                }
            }
            let t: String = cs[start..i].iter().collect();
            match Num::parse(&t).ok_or(()) {
                Ok(x) => out.push((Tok::Num(x), start)),
                Err(_) => return err(start, format!("`{t}` is not a number")),
            }
            if i < cs.len() && (cs[i].is_ascii_alphabetic() || cs[i] == '_') {
                return err(
                    i,
                    "a number runs into a name (write an operator between them)".into(),
                );
            }
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            while i < cs.len() && (cs[i].is_ascii_alphanumeric() || cs[i] == '_') {
                i += 1;
            }
            out.push((Tok::Ident(cs[start..i].iter().collect()), start));
            continue;
        }
        if c == '"' {
            i += 1;
            let mut s = String::new();
            while i < cs.len() && cs[i] != '"' {
                if cs[i] == '\\' {
                    match cs.get(i + 1) {
                        Some(&e @ ('"' | '\\')) => {
                            s.push(e);
                            i += 2;
                            continue;
                        }
                        Some(&e) => {
                            return err(
                                i,
                                format!(
                                    "unknown escape `\\{e}` in a string (only `\\\"` and `\\\\`)"
                                ),
                            );
                        }
                        None => {}
                    }
                }
                s.push(cs[i]);
                i += 1;
            }
            if i >= cs.len() {
                return err(
                    start,
                    "unterminated string (strings are in double quotes)".into(),
                );
            }
            i += 1;
            out.push((Tok::Str(s), start));
            continue;
        }
        let two: String = cs[i..(i + 2).min(cs.len())].iter().collect();
        let op2 = ["==", "!=", "<=", ">="].into_iter().find(|o| *o == two);
        if let Some(o) = op2 {
            out.push((Tok::Op(o), start));
            i += 2;
            continue;
        }
        let one = [
            "+", "-", "*", "/", "%", "<", ">", "(", ")", ",", "?", ":", ".", "[", "]",
        ]
        .into_iter()
        .find(|o| o.starts_with(c));
        match one {
            Some(o) => {
                out.push((Tok::Op(o), start));
                i += 1;
            }
            None => {
                let hint = match c {
                    '&' | '|' => " (write `and`, `or`)",
                    '!' => " (write `not`)",
                    '=' => " (compare with `==`)",
                    _ => "",
                };
                return err(start, format!("unexpected `{c}`{hint}"));
            }
        }
    }
    Ok(out)
}

/// Parse and type-check `src` (the text between `{` and `}`).
pub fn parse(src: &str, scope: &dyn Scope) -> Result<(Expr, Type), ExprError> {
    let toks = lex(src)?;
    let end = src.chars().count();
    let mut p = Parser {
        toks,
        pos: 0,
        end,
        scope,
    };
    if p.toks.is_empty() {
        return Err(ExprError {
            at: 0,
            msg: "empty expression".into(),
        });
    }
    let r = p.cond()?;
    if let Some((t, at)) = p.toks.get(p.pos) {
        return Err(ExprError {
            at: *at,
            msg: format!("unexpected {} after the expression", show(t)),
        });
    }
    Ok(r)
}

/// ` (did you mean `x`?)` or nothing.
pub(crate) fn dym(w: &str, names: &[String]) -> String {
    let d = kiseki_kdl::did_you_mean(w, names.iter().map(String::as_str));
    if d.is_empty() {
        d
    } else {
        format!(" ({})", d.trim_end())
    }
}

fn show(t: &Tok) -> String {
    match t {
        Tok::Num(x) => format!("`{x}`"),
        Tok::Str(s) => format!("\"{s}\""),
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Op(o) => format!("`{o}`"),
    }
}

struct Parser<'a> {
    toks: Vec<(Tok, usize)>,
    pos: usize,
    end: usize,
    scope: &'a dyn Scope,
}

type R = Result<(Expr, Type), ExprError>;

impl Parser<'_> {
    fn at(&self) -> usize {
        self.toks.get(self.pos).map_or(self.end, |t| t.1)
    }
    fn err<T>(&self, at: usize, msg: impl Into<String>) -> Result<T, ExprError> {
        Err(ExprError {
            at,
            msg: msg.into(),
        })
    }
    fn peek_op(&self, o: &str) -> bool {
        matches!(self.toks.get(self.pos), Some((Tok::Op(x), _)) if *x == o)
    }
    fn peek_word(&self, w: &str) -> bool {
        matches!(self.toks.get(self.pos), Some((Tok::Ident(x), _)) if x == w)
    }
    fn expect_op(&mut self, o: &str) -> Result<(), ExprError> {
        if self.peek_op(o) {
            self.pos += 1;
            Ok(())
        } else {
            let found = self
                .toks
                .get(self.pos)
                .map_or("the end".to_string(), |t| show(&t.0));
            self.err(self.at(), format!("expected `{o}`, found {found}"))
        }
    }
    fn want(&self, at: usize, got: Type, want: Type, what: &str) -> Result<(), ExprError> {
        if got == want {
            Ok(())
        } else {
            self.err(
                at,
                format!("{what} needs a {}, this is a {}", want.name(), got.name()),
            )
        }
    }

    fn cond(&mut self) -> R {
        let at = self.at();
        let (c, ct) = self.or()?;
        if !self.peek_op("?") {
            return Ok((c, ct));
        }
        self.want(at, ct, Type::Bool, "the condition of `? :`")?;
        self.pos += 1;
        let (a, at_) = self.cond()?;
        self.expect_op(":")?;
        let bat = self.at();
        let (b, bt) = self.cond()?;
        if at_ != bt {
            return self.err(
                bat,
                format!(
                    "both sides of `? :` need one type: {} and {}",
                    at_.name(),
                    bt.name()
                ),
            );
        }
        Ok((Expr::Cond(Box::new(c), Box::new(a), Box::new(b)), at_))
    }

    fn logic(&mut self, word: &str, op: BinOp, next: fn(&mut Self) -> R) -> R {
        let at = self.at();
        let (mut l, lt) = next(self)?;
        if !self.peek_word(word) {
            return Ok((l, lt));
        }
        self.want(at, lt, Type::Bool, &format!("`{word}`"))?;
        while self.peek_word(word) {
            self.pos += 1;
            let at = self.at();
            let (r, rt) = next(self)?;
            self.want(at, rt, Type::Bool, &format!("`{word}`"))?;
            l = Expr::Binary(op, Box::new(l), Box::new(r));
        }
        Ok((l, Type::Bool))
    }

    fn or(&mut self) -> R {
        self.logic("or", BinOp::Or, Self::and)
    }
    fn and(&mut self) -> R {
        self.logic("and", BinOp::And, Self::not)
    }
    fn not(&mut self) -> R {
        if self.peek_word("not") {
            self.pos += 1;
            let at = self.at();
            let (e, t) = self.not()?;
            self.want(at, t, Type::Bool, "`not`")?;
            return Ok((Expr::Unary(UnOp::Not, Box::new(e)), Type::Bool));
        }
        self.cmp()
    }
    fn cmp(&mut self) -> R {
        let at = self.at();
        let (l, lt) = self.add()?;
        let ops = [
            ("==", BinOp::Eq),
            ("!=", BinOp::Ne),
            ("<", BinOp::Lt),
            ("<=", BinOp::Le),
            (">", BinOp::Gt),
            (">=", BinOp::Ge),
        ];
        let Some((o, op)) = ops.into_iter().find(|(o, _)| self.peek_op(o)) else {
            return Ok((l, lt));
        };
        let oat = self.at();
        self.pos += 1;
        let rat = self.at();
        let (r, rt) = self.add()?;
        if lt != rt {
            return self.err(
                rat,
                format!("`{o}` compares one type: {} and {}", lt.name(), rt.name()),
            );
        }
        if !matches!(op, BinOp::Eq | BinOp::Ne) && lt != Type::Number {
            return self.err(at, format!("`{o}` compares numbers, not {}s", lt.name()));
        }
        if ops.iter().any(|(o, _)| self.peek_op(o)) {
            return self.err(oat, "comparisons do not chain (write `a < b and b < c`)");
        }
        Ok((Expr::Binary(op, Box::new(l), Box::new(r)), Type::Bool))
    }
    fn arith(&mut self, ops: &[(&str, BinOp)], next: fn(&mut Self) -> R) -> R {
        let at = self.at();
        let (mut l, lt) = next(self)?;
        let mut first = true;
        while let Some((o, op)) = ops.iter().find(|(o, _)| self.peek_op(o)) {
            if first {
                self.want(at, lt, Type::Number, &format!("`{o}`"))?;
                first = false;
            }
            self.pos += 1;
            let rat = self.at();
            let (r, rt) = next(self)?;
            self.want(rat, rt, Type::Number, &format!("`{o}`"))?;
            l = Expr::Binary(*op, Box::new(l), Box::new(r));
        }
        Ok((l, if first { lt } else { Type::Number }))
    }
    fn add(&mut self) -> R {
        self.arith(&[("+", BinOp::Add), ("-", BinOp::Sub)], Self::mul)
    }
    fn mul(&mut self) -> R {
        self.arith(
            &[("*", BinOp::Mul), ("/", BinOp::Div), ("%", BinOp::Rem)],
            Self::unary,
        )
    }
    fn unary(&mut self) -> R {
        if self.peek_op("-") {
            self.pos += 1;
            let at = self.at();
            let (e, t) = self.unary()?;
            self.want(at, t, Type::Number, "`-`")?;
            return Ok((Expr::Unary(UnOp::Neg, Box::new(e)), Type::Number));
        }
        self.primary()
    }
    fn primary(&mut self) -> R {
        let at = self.at();
        let Some((t, _)) = self.toks.get(self.pos).cloned() else {
            return self.err(at, "the expression ends too early");
        };
        self.pos += 1;
        match t {
            Tok::Num(x) => Ok((Expr::Const(Value::Number(x)), Type::Number)),
            Tok::Str(s) => Ok((Expr::Const(Value::Str(s)), Type::Str)),
            Tok::Op("(") => {
                let r = self.cond()?;
                self.expect_op(")")?;
                Ok(r)
            }
            Tok::Op(o) => self.err(at, format!("unexpected `{o}`")),
            Tok::Ident(w) => match w.as_str() {
                "true" => Ok((Expr::Const(Value::Bool(true)), Type::Bool)),
                "false" => Ok((Expr::Const(Value::Bool(false)), Type::Bool)),
                "pi" => Ok((Expr::Const(Value::Number(Num::PI)), Type::Number)),
                "and" | "or" | "not" => self.err(at, format!("`{w}` needs a value before it")),
                "printer" => self.state(at),
                _ if self.peek_op("(") => self.call(&w, at),
                _ => self.scope.name(&w).ok_or_else(|| {
                    let names = self.scope.names();
                    ExprError {
                        at,
                        msg: format!("unknown name `{w}`{}", dym(&w, &names)),
                    }
                }),
            },
        }
    }
    fn state(&mut self, at: usize) -> R {
        let mut path = Vec::new();
        loop {
            if self.peek_op(".") {
                self.pos += 1;
                match self.toks.get(self.pos).cloned() {
                    Some((Tok::Ident(s), _)) => path.push(s),
                    // A whole number names an element (`objects.0.x.min`).
                    Some((Tok::Num(n), _)) => {
                        let t = n.to_string();
                        if t.bytes().all(|b| b.is_ascii_digit()) {
                            path.push(t);
                        } else {
                            return self.err(self.at(), "expected a name after `.`");
                        }
                    }
                    _ => return self.err(self.at(), "expected a name after `.`"),
                }
                self.pos += 1;
            } else if self.peek_op("[") {
                self.pos += 1;
                match self.toks.get(self.pos) {
                    Some((Tok::Str(s), _)) => path.push(s.clone()),
                    _ => return self.err(self.at(), "expected a name in quotes after `[`"),
                }
                self.pos += 1;
                self.expect_op("]")?;
            } else {
                break;
            }
        }
        self.scope.state(&path).map_err(|msg| ExprError { at, msg })
    }
    fn call(&mut self, name: &str, at: usize) -> R {
        let Some(f) = FUNCS.iter().find(|(n, _)| *n == name).map(|x| x.1) else {
            let names: Vec<String> = FUNCS.iter().map(|f| f.0.to_string()).collect();
            return self.err(
                at,
                format!(
                    "unknown function `{name}`{} (functions: min, max, abs, round, floor, ceil, sqrt)",
                    dym(name, &names)
                ),
            );
        };
        self.expect_op("(")?;
        let mut args = Vec::new();
        if !self.peek_op(")") {
            loop {
                let aat = self.at();
                let (e, t) = self.cond()?;
                self.want(aat, t, Type::Number, &format!("`{name}`"))?;
                args.push(e);
                if self.peek_op(",") {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        self.expect_op(")")?;
        let ok = match f {
            Func::Min | Func::Max => !args.is_empty(),
            Func::Round => matches!(args.len(), 1 | 2),
            _ => args.len() == 1,
        };
        if !ok {
            let want = match f {
                Func::Min | Func::Max => "one or more numbers",
                Func::Round => "a number and, optionally, the digits",
                _ => "one number",
            };
            return self.err(at, format!("`{name}` takes {want}, given {}", args.len()));
        }
        Ok((Expr::Call(f, args), Type::Number))
    }
}

impl Expr {
    /// Calls `f` with each local it reads (slot, name), however deep.
    pub fn locals(&self, f: &mut dyn FnMut(usize, &str)) {
        match self {
            Expr::Local(slot, name) => f(*slot, name),
            Expr::Const(_) | Expr::Param(_) | Expr::Args | Expr::State(_) => {}
            Expr::Unary(_, a) => a.locals(f),
            Expr::Binary(_, a, b) => {
                a.locals(f);
                b.locals(f);
            }
            Expr::Cond(c, a, b) => {
                c.locals(f);
                a.locals(f);
                b.locals(f);
            }
            Expr::Call(_, args) | Expr::Concat(args) => args.iter().for_each(|a| a.locals(f)),
        }
    }

    /// Evaluate. Errors: division by zero, a non-finite result, an absent
    /// state value, a local not set yet.
    pub fn eval(&self, env: &dyn Env) -> Result<Value, String> {
        let num = |e: &Expr| -> Result<Num, String> {
            match e.eval(env)? {
                Value::Number(x) => Ok(x),
                v => Err(format!("internal: number expected, got {v:?}")),
            }
        };
        let boolean = |e: &Expr| -> Result<bool, String> {
            match e.eval(env)? {
                Value::Bool(x) => Ok(x),
                v => Err(format!("internal: bool expected, got {v:?}")),
            }
        };
        let n = |r: Result<Num, String>| r.map(Value::Number);
        match self {
            Expr::Const(v) => Ok(v.clone()),
            Expr::Param(i) => Ok(env.param(*i)),
            Expr::Args => Ok(Value::Str(super::line::args_text(env.args()))),
            Expr::Local(s, name) => env
                .local(*s)
                .ok_or_else(|| format!("local `{name}` is read before any LET set it")),
            Expr::State(r) => env.state(r),
            Expr::Unary(UnOp::Neg, e) => Ok(Value::Number(num(e)?.negate())),
            Expr::Unary(UnOp::Not, e) => Ok(Value::Bool(!boolean(e)?)),
            Expr::Binary(BinOp::And, a, b) => Ok(Value::Bool(boolean(a)? && boolean(b)?)),
            Expr::Binary(BinOp::Or, a, b) => Ok(Value::Bool(boolean(a)? || boolean(b)?)),
            Expr::Binary(op @ (BinOp::Eq | BinOp::Ne), a, b) => {
                let eq = a.eval(env)? == b.eval(env)?;
                Ok(Value::Bool(eq == (*op == BinOp::Eq)))
            }
            Expr::Binary(op, a, b) => {
                let (x, y) = (num(a)?, num(b)?);
                let o = x.compare(y);
                match op {
                    BinOp::Add => n(x.checked_add(y)),
                    BinOp::Sub => n(x.checked_sub(y)),
                    BinOp::Mul => n(x.checked_mul(y)),
                    BinOp::Div => n(x.checked_div(y)),
                    BinOp::Rem => n(x.checked_rem(y)),
                    BinOp::Lt => Ok(Value::Bool(o.is_lt())),
                    BinOp::Le => Ok(Value::Bool(o.is_le())),
                    BinOp::Gt => Ok(Value::Bool(o.is_gt())),
                    BinOp::Ge => Ok(Value::Bool(o.is_ge())),
                    BinOp::And | BinOp::Or | BinOp::Eq | BinOp::Ne => {
                        Err("internal: operator".into())
                    }
                }
            }
            Expr::Concat(ps) => {
                let mut s = String::new();
                for p in ps {
                    s.push_str(&p.eval(env)?.render());
                }
                Ok(Value::Str(s))
            }
            Expr::Cond(c, a, b) => {
                if boolean(c)? {
                    a.eval(env)
                } else {
                    b.eval(env)
                }
            }
            Expr::Call(f, args) => {
                let xs = args.iter().map(num).collect::<Result<Vec<_>, _>>()?;
                let x = xs.first().copied().unwrap_or(Num::ZERO);
                match f {
                    Func::Min => Ok(Value::Number(xs.iter().copied().min().unwrap_or(x))),
                    Func::Max => Ok(Value::Number(xs.iter().copied().max().unwrap_or(x))),
                    Func::Abs => Ok(Value::Number(x.abs())),
                    Func::Floor => Ok(Value::Number(x.floor())),
                    Func::Ceil => Ok(Value::Number(x.ceil())),
                    Func::Sqrt => n(x.sqrt()),
                    Func::Round => {
                        let d = xs.get(1).copied().unwrap_or(Num::ZERO);
                        let d = d.as_index(28).ok_or_else(|| {
                            format!(
                                "round: digits must be a whole number 0..28, not {}",
                                d.text()
                            )
                        })?;
                        Ok(Value::Number(x.round(d)))
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    struct S;
    impl Scope for S {
        fn name(&self, n: &str) -> Option<(Expr, Type)> {
            match n {
                "A" => Some((Expr::Param(0), Type::Number)),
                "FLAG" => Some((Expr::Param(1), Type::Bool)),
                "x" => Some((Expr::Local(0, "x".into()), Type::Number)),
                _ => None,
            }
        }
        fn names(&self) -> Vec<String> {
            vec!["A".into(), "FLAG".into(), "x".into()]
        }
        fn state(&self, path: &[String]) -> Result<(Expr, Type), String> {
            match path.join(".").as_str() {
                "toolhead.homed.z" => Ok((
                    Expr::State(StateRef::Field {
                        id: "toolhead".into(),
                        kind: kiseki_api::objects::Kind::Toolhead,
                        path: "homed.z".into(),
                    }),
                    Type::Bool,
                )),
                "heaters.hotend.temp" | "heaters.hot-end.temp" => Ok((
                    Expr::State(StateRef::Field {
                        id: "heaters.hotend".into(),
                        kind: kiseki_api::objects::Kind::Heater,
                        path: "temp".into(),
                    }),
                    Type::Number,
                )),
                p => Err(format!("unknown printer name `printer.{p}`")),
            }
        }
    }
    struct E;
    impl Env for E {
        fn param(&self, i: usize) -> Value {
            [Value::Number(Num::int(4)), Value::Bool(true)][i].clone()
        }
        fn local(&self, _: usize) -> Option<Value> {
            None
        }
        fn state(&self, r: &StateRef) -> Result<Value, String> {
            match r.segments().first() {
                Some(&"homed") => Ok(Value::Bool(false)),
                _ => Err("heater `hotend` has no reading".into()),
            }
        }
    }

    fn ev(s: &str) -> Result<Value, String> {
        let (e, _) = parse(s, &S).map_err(|e| format!("{}: {}", e.at, e.msg))?;
        e.eval(&E)
    }
    fn perr(s: &str) -> ExprError {
        parse(s, &S).expect_err(s)
    }

    #[test]
    fn evaluates() {
        assert_eq!(ev("1 + 2 * 3"), Ok(Value::Number(Num::int(7))));
        assert_eq!(ev("(1 + 2) * 3"), Ok(Value::Number(Num::int(9))));
        assert_eq!(ev("-A + 10 % 4"), Ok(Value::Number(Num::int(-2))));
        assert_eq!(ev("A / 8"), Ok(Value::Number(Num::parse("0.5").unwrap())));
        assert_eq!(ev("A > 3 and FLAG"), Ok(Value::Bool(true)));
        assert_eq!(
            ev("not printer.toolhead.homed.z or false"),
            Ok(Value::Bool(true))
        );
        assert_eq!(
            ev("A == 4 ? \"yes\" : \"no\""),
            Ok(Value::Str("yes".into()))
        );
        assert_eq!(
            ev("min(3, A, 2) + max(1, 5)"),
            Ok(Value::Number(Num::int(7)))
        );
        assert_eq!(
            ev("round(0.123456, 3)"),
            Ok(Value::Number(Num::parse("0.123").unwrap()))
        );
        assert_eq!(
            ev("round(2.5) + floor(-0.5) + ceil(0.2) + abs(-2)"),
            Ok(Value::Number(Num::int(5)))
        );
        assert_eq!(ev("sqrt(16)"), Ok(Value::Number(Num::int(4))));
        assert_eq!(ev("\"a\" != \"b\""), Ok(Value::Bool(true)));
        assert!(matches!(ev("pi"), Ok(Value::Number(x)) if x == Num::PI));
        // false and <error> does not evaluate the error side.
        assert_eq!(
            ev("false and printer.heaters.hotend.temp > 0"),
            Ok(Value::Bool(false))
        );
    }

    fn nums(s: &str) -> Vec<String> {
        lex(s)
            .unwrap()
            .into_iter()
            .map(|(t, _)| match t {
                Tok::Num(n) => format!("n{}", n.text()),
                Tok::Ident(i) => format!("i{i}"),
                Tok::Op(o) => o.to_string(),
                Tok::Str(s) => format!("s{s}"),
            })
            .collect()
    }

    #[test]
    fn numbers_and_paths_lex_apart() {
        // A trailing point is part of the number when no path can follow.
        assert_eq!(nums("x * 1."), ["ix", "*", "n1"]);
        assert_eq!(nums("(1.)"), ["(", "n1", ")"]);
        assert_eq!(nums("1. + 2"), ["n1", "+", "n2"]);
        assert_eq!(ev("1. + 2"), Ok(Value::Number(Num::int(3))));
        // `.5` is a number where a value may start.
        assert_eq!(nums(".5"), ["n0.5"]);
        assert_eq!(nums("x * .5"), ["ix", "*", "n0.5"]);
        assert_eq!(nums("(.5)"), ["(", "n0.5", ")"]);
        assert_eq!(nums("-.5"), ["-", "n0.5"]);
        assert_eq!(nums("1.5"), ["n1.5"]);
        // A dot between a digit run and a name is a path separator.
        assert_eq!(nums("objects.0.x"), ["iobjects", ".", "n0", ".", "ix"]);
        let e = ev("printer.job.objects.0.x.min").unwrap_err();
        assert!(
            e.contains("unknown printer name `printer.job.objects.0.x.min`"),
            "{e}"
        );
        // `0.5` after a dot is a number, not a path member: a clean error.
        assert!(ev("printer.job.objects.0.5").is_err());
    }

    #[test]
    fn rounded_values_round_again_instead_of_failing() {
        // Review finding: sqrt(2) was marked exact, so these failed with
        // "more than the 28 significant digits".
        for e in [
            "sqrt(2) * 3.7",
            "sqrt(3) * sqrt(3)",
            "2 / 3 * 3.7 * 1.1",
            "sqrt(2) * 3.7 + 0.0000000000000000000000001",
        ] {
            assert!(ev(e).is_ok(), "{e}: {:?}", ev(e));
        }
        assert_eq!(ev("sqrt(2) * sqrt(2) == 2"), Ok(Value::Bool(true)));
        assert_eq!(ev("1 / 3 * 3 == 1"), Ok(Value::Bool(false)));
        // An exact chain still refuses to lose digits.
        assert!(
            ev("0.000000000000001 * 0.000000000000001")
                .unwrap_err()
                .contains("significant")
        );
    }

    #[test]
    fn run_errors() {
        assert_eq!(ev("A / 0"), Err("division by zero".into()));
        assert_eq!(ev("A % 0"), Err("division by zero".into()));
        assert!(ev("sqrt(-1)").unwrap_err().contains("negative"));
        assert!(
            ev("printer.heaters.hotend.temp + 1")
                .unwrap_err()
                .contains("no reading")
        );
        assert!(ev("x + 1").unwrap_err().contains("before any LET"));
        assert!(ev("round(1, 0.5)").unwrap_err().contains("digits"));
    }

    #[test]
    fn load_errors_with_columns() {
        let e = perr("A + B");
        assert_eq!(e.at, 4);
        assert!(e.msg.contains("unknown name `B`"), "{}", e.msg);
        let e = perr("1 and true");
        assert!(e.msg.contains("needs a bool"), "{}", e.msg);
        assert!(perr("A + FLAG").msg.contains("needs a number"));
        assert!(perr("\"a\" < \"b\"").msg.contains("compares numbers"));
        assert!(perr("A == FLAG").msg.contains("one type"));
        assert!(perr("1 < 2 < 3").msg.contains("chain"));
        let e = perr("mn(1, 2)");
        assert!(
            e.msg.contains("unknown function `mn`") && e.msg.contains("min"),
            "{}",
            e.msg
        );
        assert!(perr("abs(1, 2)").msg.contains("takes one number"));
        assert!(perr("A && FLAG").msg.contains("`and`"));
        assert!(perr("A = 1").msg.contains("=="));
        assert!(perr("FLAG ? 1 : \"x\"").msg.contains("one type"));
        assert!(perr("A ? 1 : 2").msg.contains("needs a bool"));
        assert!(perr("(1 + 2").msg.contains("expected `)`"));
        assert!(perr("1 2").msg.contains("unexpected"));
        assert!(perr("").msg.contains("empty"));
        assert!(perr("\"abc").msg.contains("unterminated"));
        let e = perr("printer.heaters.bed.temp");
        assert_eq!(e.at, 0);
        assert!(e.msg.contains("printer.heaters.bed.temp"));
        // Quoted segment.
        assert!(parse("printer.heaters[\"hot-end\"].temp", &S).is_ok());
        assert!(perr("1e3").msg.contains("runs into a name"));
    }

    /// Decimal arithmetic is exact: loops stepping by a decimal end on
    /// the pass a reader expects.
    #[test]
    fn decimal_loops_end_where_a_reader_expects() {
        struct L(std::cell::RefCell<Value>);
        impl Scope for L {
            fn name(&self, n: &str) -> Option<(Expr, Type)> {
                (n == "pa").then(|| (Expr::Local(0, "pa".into()), Type::Number))
            }
            fn names(&self) -> Vec<String> {
                vec!["pa".into()]
            }
            fn state(&self, _: &[String]) -> Result<(Expr, Type), String> {
                Err("none".into())
            }
        }
        impl Env for L {
            fn param(&self, _: usize) -> Value {
                Value::Bool(false)
            }
            fn local(&self, _: usize) -> Option<Value> {
                Some(self.0.borrow().clone())
            }
            fn state(&self, _: &StateRef) -> Result<Value, String> {
                Err("none".into())
            }
        }
        let l = L(std::cell::RefCell::new(Value::Number(Num::ZERO)));
        // WHILE {pa <= 0.08} ... LET pa={pa + 0.005}: 17 passes, 0 to 0.08.
        let (cond, _) = parse("pa <= 0.08", &l).unwrap();
        let (step, _) = parse("pa + 0.005", &l).unwrap();
        let mut passes = 0;
        while cond.eval(&l).unwrap() == Value::Bool(true) {
            passes += 1;
            let v = step.eval(&l).unwrap();
            *l.0.borrow_mut() = v;
        }
        assert_eq!(passes, 17);
        assert_eq!(l.0.borrow().render(), "0.085");
        // 0.2 added 200 times == 40.
        *l.0.borrow_mut() = Value::Number(Num::ZERO);
        let (add, _) = parse("pa + 0.2", &l).unwrap();
        for _ in 0..200 {
            let v = add.eval(&l).unwrap();
            *l.0.borrow_mut() = v;
        }
        let (is40, _) = parse("pa == 40", &l).unwrap();
        assert_eq!(is40.eval(&l), Ok(Value::Bool(true)));
        assert_eq!(l.0.borrow().render(), "40");
    }

    #[test]
    fn values_as_text() {
        assert_eq!(Value::Bool(true).render(), "true");
        assert_eq!(
            Value::literal("0.5"),
            Ok(Value::Number(Num::parse("0.5").unwrap()))
        );
        assert_eq!(Value::literal("1"), Ok(Value::Number(Num::int(1))));
        assert_eq!(Value::literal("true"), Ok(Value::Bool(true)));
        assert!(Value::literal("1e3").is_err());
        assert!(Value::literal("word").is_err());
        assert!(Value::parse_as("nan", Type::Number).is_err());
        assert!(
            Value::parse_as("1", Type::Bool)
                .unwrap_err()
                .contains("true or false")
        );
        assert_eq!(Value::parse_as("false", Type::Bool), Ok(Value::Bool(false)));
    }
}
