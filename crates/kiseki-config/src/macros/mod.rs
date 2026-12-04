// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `gcode-macro` nodes: extended G-code macros declared in the printer config
//! (`docs/extensions-proposal.md` section 4, `docs/config.md` "Macros").
//!
//! The node is parsed with the rest of the file; once the whole config is
//! built, every body is compiled ([`compile`]): each line is lexed, its
//! `{}` expressions are parsed and type-checked against the parameters,
//! the locals and the `printer.` names this config has, the blocks are
//! matched, the command words are checked and the call graph is searched
//! for recursion. Every problem is a config error with the file and line
//! of the body (the config file, or the file `gcode file=` names). Running
//! a compiled macro is `kiseki-gcode`'s (`macros` module).

mod braces;
pub mod expr;
pub mod number;
pub mod quote;

pub use expr::{Env, Expr, StateRef, Type, Value};
pub use number::Num;

use crate::{Origin, PrinterConfig};
use expr::{ExprError, Scope};
use kiseki_kdl::kdl::{KdlNode, KdlValue};
use kiseki_kdl::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Control words: reserved, never a macro name. Matched without regard to
/// case, as every G-code word.
pub const CONTROL_WORDS: &[&str] = &[
    "IF", "ELSEIF", "ELSE", "END", "WHILE", "LET", "ECHO", "ABORT", "PROGRESS",
];

/// Commands the G-code layer implements (`kiseki-gcode`'s `parse_line`;
/// a test there keeps the two lists equal). A macro may not take one of
/// these names.
pub const BUILTIN_COMMANDS: &[&str] = &[
    "G0",
    "G1",
    "G4",
    "G21",
    "G28",
    "G90",
    "G91",
    "G92",
    "M17",
    "M18",
    "M82",
    "M83",
    "M84",
    "M114",
    "M220",
    "M221",
    "M400",
    "M999",
    "M104",
    "M109",
    "M140",
    "M190",
    "M105",
    "M106",
    "M107",
    "Z_TILT_ADJUST",
    "FORCE_MOVE",
    "G29",
    "BED_MESH_CALIBRATE",
    "BED_MESH_CLEAR",
    "M900",
    "SET_PRESSURE_ADVANCE",
    "SET_INPUT_SHAPER",
    "SET_VELOCITY_LIMIT",
    "SET_LED",
    "SET_FAN",
    "SET_GCODE_OFFSET",
    "GET_GCODE_OFFSET",
];

/// Extended-form names the G-code layer skips as harmless
/// (`kiseki-gcode`'s `HARMLESS`): a body may name them without a load
/// error, and a macro may take one of these names (it then runs instead
/// of being skipped).
pub const HARMLESS_EXTENDED: &[&str] = &[
    "EXCLUDE_OBJECT_DEFINE",
    "EXCLUDE_OBJECT_START",
    "EXCLUDE_OBJECT_END",
    "SET_PRINT_STATS_INFO",
];

/// `WHILE` passes one macro run may make in all, every loop of every
/// macro it calls counted together, before it fails (a tower of a few
/// thousand layers stays far below). One budget for the run, not one per
/// loop, so nested loops cannot multiply it: an empty spin ends after
/// about three times this many steps (a fraction of a second).
pub const MAX_WHILE_PASSES: u32 = 100_000;

/// Macros running inside each other at most (the outermost counts).
pub const MAX_CALL_DEPTH: usize = 8;

/// Whether a macro restores the positioning and extrusion modes
/// (`G90`/`G91`, `M82`/`M83`) when it ends, unless its node says
/// `restore-modes=#false`. ASSUMED (not yet confirmed by the user).
pub const RESTORE_MODES_DEFAULT: bool = true;

/// Split `KEY=VALUE` parameters at whitespace outside `{}` (so an
/// expression may contain spaces). Every word must be `KEY=VALUE` with a
/// key before the `=`; the value may be empty. Shared by the extended
/// commands, macro calls and `LET`.
pub fn key_values(args: &str) -> Result<Vec<(String, String)>, String> {
    kv_pairs(quote::split_words(args)?)
}

/// [`key_values`] of a body line as written (load time): a `{...}` is an
/// expression, kept whole in its value ([`quote::split_words_template`]).
pub fn key_values_template(args: &str) -> Result<Vec<(String, String)>, String> {
    kv_pairs(quote::split_words_template(args)?)
}

fn kv_pairs(words: Vec<String>) -> Result<Vec<(String, String)>, String> {
    words
        .into_iter()
        .map(|w| match w.split_once('=') {
            Some((k, v)) if !k.is_empty() && !k.contains(['{', '"']) => {
                Ok((k.to_string(), v.to_string()))
            }
            _ => Err(format!("`{w}` is not KEY=VALUE")),
        })
        .collect()
}

// ------------------------------------------------------------------ node

/// A parameter's default as written.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RawDefault {
    Value(Value),
    /// `"{expr}"`: evaluated at the call.
    Expr(String, Origin),
    /// A string template (`"a {x}"`): evaluated at the call.
    Template(String, Origin),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawParam {
    name: String,
    ty: Type,
    default: Option<RawDefault>,
    min: Option<Num>,
    max: Option<Num>,
    description: Option<String>,
}

/// A `gcode-macro` node before its body is compiled.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawMacro {
    name: String,
    description: String,
    restore_modes: bool,
    visible: bool,
    group: Option<String>,
    params: Vec<RawParam>,
    body: String,
    /// The file the body lines are in and the line of its first line.
    body_file: PathBuf,
    body_line: usize,
    /// For a body inside the config: the config text (to find each line's
    /// indentation for the column).
    body_src: Option<Arc<str>>,
    origin: Origin,
}

const CHILDREN: &str = "description, param, gcode";

/// The printer-config node that declares a macro. One line to rename it.
pub const NODE: &str = "gcode-macro";

/// The one-word commands of the `kiseki-cli` console (`kiseki-cli`'s
/// `COMMANDS`, checked there by a test). A macro whose name is one of
/// them in upper case loads with a warning: typed in lower case the word
/// runs the client command, typed in upper case the macro.
pub const CLIENT_WORDS: &[&str] = &[
    "status",
    "temps",
    "endstops",
    "mesh",
    "log",
    "gcode",
    "batch",
    "home",
    "enable",
    "disable",
    "recover",
    "reconnect",
    "estop",
    "abort",
    "reload",
    "files",
    "upload",
    "delete",
    "print",
    "pause",
    "resume",
    "cancel",
    "heater",
    "offset",
    "eddy",
    "console",
    "tui",
    "help",
    "sleep",
    "quit",
];

/// The node's properties.
pub(crate) const NODE_PROPS: &[&str] = &["restore-modes", "visible", "group"];

/// Whether `name` is a macro name: upper-case letters, digits and `_`,
/// starting with a letter, not a G/M/T-style number word (`G29`).
fn valid_name(name: &str) -> bool {
    let mut cs = name.chars();
    cs.next().is_some_and(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !number_form(name)
}

/// `G1`, `M104`, `T0`, `G1X`: a letter and digits not followed by `_`.
fn number_form(word: &str) -> bool {
    let mut cs = word.chars();
    if !cs.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let rest = cs.as_str();
    let digits = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .count();
    digits > 0 && !rest[digits..].starts_with('_')
}

/// Parse `gcode-macro "NAME" [restore-modes=#false] [visible=#false] [group="..."] { description; param; gcode }`.
pub(crate) fn macro_node(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawMacro> {
    let off = node.span().offset();
    if !valid_name(&name) {
        ctx.err_help(
            off,
            format!("invalid macro name `{name}`"),
            Some("a macro name is upper case: letters, digits and `_`, starting with a letter, not a G/M/T number (`PA_TOWER`)"),
        );
        return None;
    }
    if CONTROL_WORDS.contains(&name.as_str()) {
        ctx.err(off, format!("`{name}` is a control word, not a macro name"));
        return None;
    }
    if BUILTIN_COMMANDS.contains(&name.as_str()) {
        ctx.err_help(
            off,
            format!("macro `{name}` has the name of a built-in command"),
            Some("give the macro a name of its own"),
        );
        return None;
    }
    let restore_modes = match prop(node, "restore-modes") {
        None => RESTORE_MODES_DEFAULT,
        Some(e) => v_bool(ctx, e)?,
    };
    let visible = match prop(node, "visible") {
        None => true,
        Some(e) => v_bool(ctx, e)?,
    };
    let group = match prop(node, "group") {
        None => None,
        Some(e) => match e.value() {
            KdlValue::String(g) if !g.trim().is_empty() => Some(g.clone()),
            _ => {
                ctx.err(
                    e.span().offset(),
                    "`group` is a non-empty string (`group=\"calibration\"`)",
                );
                return None;
            }
        },
    };
    let mut m = RawMacro {
        name,
        description: String::new(),
        restore_modes,
        visible,
        group,
        params: Vec::new(),
        body: String::new(),
        body_file: ctx.file.to_path_buf(),
        body_line: 1,
        body_src: None,
        origin: ctx.origin(off),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    let mut body = false;
    for c in children(node) {
        let r: Option<()> = (|| {
            match c.name().value() {
                "description" => {
                    if once(ctx, &mut seen, c) {
                        shape(ctx, c, 1, &[], false);
                        m.description = str_arg(ctx, c, 0, "the description")?;
                    }
                }
                "param" => m.params.push(param(ctx, c, &m.params)?),
                "gcode" => {
                    if !once(ctx, &mut seen, c) {
                        return None;
                    }
                    shape(ctx, c, 1, &["file"], false);
                    body = true;
                    let file = prop(c, "file");
                    let arg0 = args(c).next();
                    match (arg0, file) {
                        (Some(e), None) => {
                            m.body = v_str(ctx, e)?;
                            let (l, _) = line_col(ctx.src, e.span().offset());
                            m.body_line = l + 1;
                            m.body_src = Some(Arc::from(ctx.src));
                        }
                        (None, Some(f)) => {
                            let rel = v_str(ctx, f)?;
                            let path = ctx.file.parent().unwrap_or(Path::new(".")).join(&rel);
                            match std::fs::read_to_string(&path) {
                                Ok(t) => {
                                    m.body = t;
                                    m.body_file = path;
                                    m.body_line = 1;
                                }
                                Err(e) => {
                                    ctx.err(
                                        f.span().offset(),
                                        format!("macro body `{}`: {e}", path.display()),
                                    );
                                    return None;
                                }
                            }
                        }
                        _ => {
                            ctx.err_help(
                                c.span().offset(),
                                "`gcode` takes the body as one string or `file=`, not both or neither",
                                Some("gcode \"\"\"\n  G28\n  \"\"\"  or  gcode file=\"macros/start.gcode\""),
                            );
                            return None;
                        }
                    }
                }
                _ => {
                    unknown_child(ctx, NODE, c, CHILDREN);
                    return None;
                }
            }
            Some(())
        })();
        ok &= r.is_some();
    }
    if !body && ok {
        missing(ctx, node, "gcode");
        return None;
    }
    ok.then_some(m)
}

/// A KDL number as an exact decimal (the shortest decimal of the value
/// KDL read: what was written).
fn kdl_num(ctx: &mut Ctx<'_>, e: &kiseki_kdl::kdl::KdlEntry) -> Option<Num> {
    let x = v_finite(ctx, e)?;
    match Num::from_f64(x) {
        Ok(n) => Some(n),
        Err(m) => {
            ctx.err(e.span().offset(), m);
            None
        }
    }
}

fn param(ctx: &mut Ctx<'_>, c: &KdlNode, earlier: &[RawParam]) -> Option<RawParam> {
    shape(
        ctx,
        c,
        1,
        &["type", "default", "min", "max", "required", "description"],
        false,
    );
    let off = c.span().offset();
    let name = str_arg(ctx, c, 0, "the parameter name")?;
    let upper = name
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_uppercase())
        && name
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_');
    if !upper {
        ctx.err_help(
            off,
            format!("invalid parameter name `{name}`"),
            Some("parameter names are upper case (letters, digits, `_`), as in `PA_TOWER START=0`"),
        );
        return None;
    }
    if earlier.iter().any(|p| p.name == name) {
        ctx.err(off, format!("duplicate parameter `{name}`"));
        return None;
    }
    let ty_e = req(ctx, c, "type")?;
    let ty = v_enum(
        ctx,
        ty_e,
        &[
            ("number", Type::Number),
            ("bool", Type::Bool),
            ("string", Type::Str),
        ],
    )?;
    let default = match prop(c, "default") {
        None => None,
        Some(e) => Some(match (e.value(), ty) {
            // A whole `"{expr}"` (spaces around it ignored) is an
            // expression of the declared type; on a string parameter any
            // text with expressions is a string template (the untrimmed
            // text), each expression rendered as `ECHO` renders it.
            (KdlValue::String(s), _) if s.contains(['{', '}']) => match braces::whole(s.trim()) {
                Ok(braces::Whole::Expr(src, _)) if ty != Type::Str => {
                    RawDefault::Expr(src, ctx.origin(e.span().offset()))
                }
                Ok(braces::Whole::Expr(..) | braces::Whole::Mixed) if ty == Type::Str => {
                    RawDefault::Template(s.clone(), ctx.origin(e.span().offset()))
                }
                Ok(braces::Whole::Text(_)) if ty == Type::Str => match braces::whole(s) {
                    Ok(braces::Whole::Text(t)) => RawDefault::Value(Value::Str(t)),
                    _ => RawDefault::Template(s.clone(), ctx.origin(e.span().offset())),
                },
                Ok(braces::Whole::Text(_)) => {
                    ctx.err(
                        e.span().offset(),
                        format!("the default `{s}` is not a {}", ty.name()),
                    );
                    return None;
                }
                Ok(_) => {
                    ctx.err(
                        e.span().offset(),
                        format!(
                            "text with expressions is a string; the default of a {} parameter is one whole `\"{{expr}}\"`",
                            ty.name()
                        ),
                    );
                    return None;
                }
                Err((_, m)) => {
                    ctx.err(e.span().offset(), format!("default: {m}"));
                    return None;
                }
            },
            (KdlValue::String(s), Type::Str) => RawDefault::Value(Value::Str(s.clone())),
            (KdlValue::Bool(b), Type::Bool) => RawDefault::Value(Value::Bool(*b)),
            (KdlValue::Integer(_) | KdlValue::Float(_), Type::Number) => {
                RawDefault::Value(Value::Number(kdl_num(ctx, e)?))
            }
            (v, t) => {
                ctx.err(
                    e.span().offset(),
                    format!(
                        "the default `{v}` is not a {} (or a `\"{{expr}}\"`)",
                        t.name()
                    ),
                );
                return None;
            }
        }),
    };
    // A parameter without a default is required; `required=#true` says so
    // explicitly, and contradicts a default.
    if let Some(e) = prop(c, "required") {
        let req = v_bool(ctx, e)?;
        if req && default.is_some() {
            ctx.err(
                e.span().offset(),
                format!(
                    "parameter `{name}`: `required=#true` and a `default` contradict each other (a parameter with a default is optional)"
                ),
            );
            return None;
        }
        if !req && default.is_none() {
            ctx.err(
                e.span().offset(),
                format!(
                    "parameter `{name}`: `required=#false` needs a `default` (a parameter without one is required)"
                ),
            );
            return None;
        }
    }
    let description = match prop(c, "description") {
        None => None,
        Some(e) => match e.value() {
            KdlValue::String(d) => Some(d.clone()),
            _ => {
                ctx.err(
                    e.span().offset(),
                    "`description` is a string (`description=\"First pressure advance\"`)",
                );
                return None;
            }
        },
    };
    let mut bound = |k: &str| -> Option<Option<Num>> {
        match prop(c, k) {
            None => Some(None),
            Some(e) if ty == Type::Number => Some(Some(kdl_num(ctx, e)?)),
            Some(e) => {
                ctx.err(e.span().offset(), format!("`{k}` is for number parameters"));
                None
            }
        }
    };
    let min = bound("min")?;
    let max = bound("max")?;
    if let (Some(a), Some(b)) = (min, max)
        && a > b
    {
        ctx.err(off, format!("parameter `{name}`: min {a} is above max {b}"));
        return None;
    }
    if let Some(RawDefault::Value(Value::Number(x))) = default
        && (min.is_some_and(|a| x < a) || max.is_some_and(|b| x > b))
    {
        ctx.err(
            off,
            format!("parameter `{name}`: the default {x} is outside min/max"),
        );
        return None;
    }
    Some(RawParam {
        name,
        ty,
        default,
        min,
        max,
        description,
    })
}

// ------------------------------------------------------------------ compiled

/// A part of a line: text, or an expression substituted when the line runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// Literal text.
    Text(String),
    /// `{expr}`.
    Expr(Expr),
    /// `{expr}` inside a quoted value (`T="{msg}"`): its text is escaped
    /// (`"` and `\\`) when rendered, so it arrives intact.
    Quoted(Expr),
    /// `{expr}` outside quoted values on a line with `KEY=VALUE`
    /// parameters (an extended command, a macro call, a computed line):
    /// rendered as is, but a value that would change how the line splits
    /// (whitespace, `;`, `(`, `)`, `*`, `"`, or `=` outside a `KEY=VALUE`
    /// word) is refused, so a substituted
    /// value is never cut or re-read as syntax. Quote it (`T="{v}"`) to
    /// pass such text.
    Bare(Expr),
}

/// A line with `{}` expressions.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Template(pub Vec<Part>);

impl Template {
    /// Its expressions.
    pub fn exprs(&self) -> impl Iterator<Item = &Expr> {
        self.0.iter().filter_map(|p| match p {
            Part::Expr(e) | Part::Quoted(e) | Part::Bare(e) => Some(e),
            Part::Text(_) => None,
        })
    }

    /// The text with every expression evaluated now.
    pub fn render(&self, env: &dyn Env) -> Result<String, String> {
        let mut s = String::new();
        for p in &self.0 {
            let v = match p {
                Part::Text(t) => {
                    s.push_str(t);
                    continue;
                }
                Part::Expr(e) | Part::Quoted(e) | Part::Bare(e) => e.eval(env)?.render(),
            };
            // A line break or other control character would split or
            // garble the yielded line: refused in every substituted
            // value, whatever the line.
            if let Some(c) = v.chars().find(|c| c.is_ascii_control()) {
                return Err(format!(
                    "the value `{}` holds a control character (U+{:04X}): a substituted value must not hold a line break or other control character",
                    v.escape_debug(),
                    c as u32
                ));
            }
            match p {
                Part::Quoted(_) => s.push_str(&quote::escape(&v)),
                Part::Bare(_) => {
                    // `=` is fine inside a `KEY=VALUE` word, but a value
                    // that starts a word must not bring its own `KEY=`.
                    let word = s.rsplit(char::is_whitespace).next().unwrap_or("");
                    let in_pair = word.contains('=');
                    if let Some(c) = v.chars().find(|c| {
                        c.is_whitespace()
                            || matches!(c, ';' | '(' | ')' | '*' | '"')
                            || (*c == '=' && !in_pair)
                    }) {
                        return Err(format!(
                            "the value `{v}` holds {}: outside quotes it would change how the line is read; quote it (`KEY=\"{{...}}\"`)",
                            if c.is_whitespace() {
                                "a space".to_string()
                            } else {
                                format!("`{c}`")
                            }
                        ));
                    }
                    s.push_str(&v);
                }
                _ => s.push_str(&v),
            }
        }
        Ok(s)
    }
}

/// One compiled body line.
#[derive(Clone, Debug, PartialEq)]
pub enum StepKind {
    /// An ordinary G-code line, handed to the interpreter once rendered.
    Command(Template),
    /// A line whose command word is computed (`{cmd} T="a;b"`): always
    /// a macro-syntax line (quoted values, comments outside them). At run
    /// time the rendered line is a macro call if its word names a macro,
    /// otherwise a line lexed with the same rule.
    Computed(Template),
    /// A call of another macro: its name and its parameters' text.
    Call(String, Template),
    /// `LET`: locals (slot) set from literals or expressions, in order.
    Let(Vec<(usize, Expr)>),
    /// `IF`/`ELSEIF`: when the condition is false, go to `else_to`.
    If {
        /// Condition.
        cond: Expr,
        /// The next branch's step, or the step after `END`.
        else_to: usize,
    },
    /// Go to a step (end of a taken branch).
    Jump(usize),
    /// `WHILE`: when false, go to `end` (after the matching `END`).
    While {
        /// Condition.
        cond: Expr,
        /// The step after `END`.
        end: usize,
    },
    /// The `END` of a `WHILE`: back to its head.
    Loop(usize),
    /// `ECHO`.
    Echo(Template),
    /// `ABORT`.
    Abort(Template),
    /// `PROGRESS {fraction} text`.
    Progress(Expr, Template),
}

/// A step with its line in [`MacroDef::file`].
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// 1-based line.
    pub line: usize,
    /// What it does.
    pub kind: StepKind,
}

/// A parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamDef {
    /// Upper case.
    pub name: String,
    /// Type.
    pub ty: Type,
    /// Default (`None`: required); may read `printer.` state.
    pub default: Option<Expr>,
    /// The default as written: a value's text, or `{expr}`.
    pub default_text: Option<String>,
    /// Lowest number allowed.
    pub min: Option<Num>,
    /// Highest number allowed.
    pub max: Option<Num>,
    /// Front-end hint: what the parameter does.
    pub description: Option<String>,
}

impl ParamDef {
    /// A call must give it: it has no default.
    pub fn required(&self) -> bool {
        self.default.is_none()
    }
}

/// A compiled macro.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroDef {
    /// Upper case.
    pub name: String,
    /// One line for lists and help.
    pub description: String,
    /// Restore `G90`/`G91` and `M82`/`M83` when it ends.
    pub restore_modes: bool,
    /// Front-end hint: list it (`visible=#false` hides it in front ends;
    /// it stays callable).
    pub visible: bool,
    /// Front-end hint: a label to group macros by.
    pub group: Option<String>,
    /// Parameters.
    pub params: Vec<ParamDef>,
    /// Locals by slot.
    pub locals: Vec<String>,
    /// Body.
    pub steps: Vec<Step>,
    /// The file the body lines are in.
    pub file: PathBuf,
    /// The `gcode-macro` node.
    pub origin: Origin,
}

impl MacroDef {
    /// Parameters from a call's `KEY=VALUE` text: keys in any case, typed,
    /// range-checked; missing ones from their defaults (evaluated by
    /// `default`). The values by parameter index.
    pub fn bind(
        &self,
        args: &str,
        mut default: impl FnMut(&Expr) -> Result<Value, String>,
    ) -> Result<Vec<Value>, String> {
        let mut vals: Vec<Option<Value>> = vec![None; self.params.len()];
        for (k, v) in key_values(args)? {
            let key = k.to_ascii_uppercase();
            if let Some(i) = self.params.iter().position(|p| p.name == key)
                && vals[i].is_some()
            {
                return Err(format!("{key} is given twice"));
            }
            let Some(i) = self.params.iter().position(|p| p.name == key) else {
                return Err(format!("unknown parameter `{k}` ({})", self.param_list()));
            };
            let p = &self.params[i];
            if v.starts_with('"') && p.ty != Type::Str {
                return Err(quoted_not_text(&key, p.ty));
            }
            let v = quote::unquote(&v).map_err(|e| format!("{key}: {e}"))?;
            let x = Value::parse_as(&v, p.ty).map_err(|e| format!("{key} {e}"))?;
            vals[i] = Some(x);
        }
        let mut out = Vec::with_capacity(vals.len());
        for (p, v) in self.params.iter().zip(vals) {
            let v = match (v, &p.default) {
                (Some(v), _) => v,
                (None, Some(e)) => default(e).map_err(|e| format!("default of {}: {e}", p.name))?,
                (None, None) => {
                    return Err(format!("{} is required ({})", p.name, self.param_list()));
                }
            };
            if let Value::Number(x) = v {
                if let Some(a) = p.min
                    && x < a
                {
                    return Err(format!("{}={} is below its minimum {}", p.name, x, a));
                }
                if let Some(b) = p.max
                    && x > b
                {
                    return Err(format!("{}={} is above its maximum {}", p.name, x, b));
                }
            }
            out.push(v);
        }
        Ok(out)
    }

    fn param_list(&self) -> String {
        if self.params.is_empty() {
            format!("{} takes no parameters", self.name)
        } else {
            let ps: Vec<&str> = self.params.iter().map(|p| p.name.as_str()).collect();
            format!("parameters: {}", ps.join(", "))
        }
    }
}

/// The macros of a config, by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Macros(pub Vec<Arc<MacroDef>>);

impl Macros {
    /// The macro `name` (upper case).
    pub fn get(&self, name: &str) -> Option<&Arc<MacroDef>> {
        self.0.iter().find(|m| m.name == name)
    }

    /// The macro a G-code line calls (its command word, in any case), if
    /// any.
    pub fn called_by(&self, line: &str) -> Option<&Arc<MacroDef>> {
        if self.0.is_empty() {
            return None;
        }
        let t = line.trim_start();
        let t = if t.starts_with(['N', 'n']) && t[1..].starts_with(|c: char| c.is_ascii_digit()) {
            t[1..]
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start()
        } else {
            t
        };
        let word: String = t
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if word.is_empty() || number_form(&word) {
            return None;
        }
        self.get(&word.to_ascii_uppercase())
    }
}

/// `called_by`'s split: the text after the command word, comments
/// removed (quote-aware: a `;` or `(` inside a quoted value is kept); an
/// unterminated quoted value or a bad escape is an error.
pub fn call_args(line: &str) -> Result<String, String> {
    let t = line.trim_start();
    let t = if t.starts_with(['N', 'n']) && t[1..].starts_with(|c: char| c.is_ascii_digit()) {
        t[1..]
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start()
    } else {
        t
    };
    let n = t
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(t.len());
    // A comment ends the parameters, as on any G-code line.
    let rest = &t[n..];
    quote::strip_comments(rest)
}

// ------------------------------------------------------------------ compile

struct Names<'a> {
    cfg: &'a PrinterConfig,
    params: &'a [RawParam],
    locals: &'a [(String, Type)],
}

fn axis_of(a: &str, with_e: bool) -> Option<usize> {
    match a {
        "x" => Some(0),
        "y" => Some(1),
        "z" => Some(2),
        "e" if with_e => Some(3),
        _ => None,
    }
}

impl Scope for Names<'_> {
    fn name(&self, name: &str) -> Option<(Expr, Type)> {
        if let Some(i) = self.params.iter().position(|p| p.name == name) {
            return Some((Expr::Param(i), self.params[i].ty));
        }
        self.locals
            .iter()
            .position(|l| l.0 == name)
            .map(|s| (Expr::Local(s, name.to_string()), self.locals[s].1))
    }
    fn names(&self) -> Vec<String> {
        self.params
            .iter()
            .map(|p| p.name.clone())
            .chain(self.locals.iter().map(|l| l.0.clone()))
            .collect()
    }
    fn state(&self, path: &[String]) -> Result<(Expr, Type), String> {
        let p: Vec<&str> = path.iter().map(String::as_str).collect();
        let full = format!("printer.{}", path.join("."));
        let st = |r: StateRef| {
            let t = r.ty();
            Ok((Expr::State(r), t))
        };
        let named = |kind: &str, names: Vec<&str>, n: &str| -> Result<(), String> {
            if names.contains(&n) {
                Ok(())
            } else {
                Err(format!(
                    "`{full}`: no {kind} named `{n}` ({kind}s: {})",
                    if names.is_empty() {
                        "none".to_string()
                    } else {
                        names.join(", ")
                    }
                ))
            }
        };
        let cfg = self.cfg;
        match p.as_slice() {
            ["position", a] if axis_of(a, true).is_some() => {
                st(StateRef::Position(axis_of(a, true).unwrap_or(0)))
            }
            ["now", "position", a] if axis_of(a, false).is_some() => {
                st(StateRef::NowPosition(axis_of(a, false).unwrap_or(0)))
            }
            ["homed", a] if axis_of(a, false).is_some() => {
                st(StateRef::Homed(axis_of(a, false).unwrap_or(0)))
            }
            ["state"] => st(StateRef::State),
            ["job", "state"] => st(StateRef::JobState),
            ["gcode_offset", a] if axis_of(a, false).is_some() => {
                st(StateRef::GcodeOffset(axis_of(a, false).unwrap_or(0)))
            }
            ["heaters", n, f @ ("temp" | "target")] => {
                named(
                    "heater",
                    cfg.heaters.iter().map(|h| h.name.as_str()).collect(),
                    n,
                )?;
                st(if *f == "temp" {
                    StateRef::HeaterTemp((*n).into())
                } else {
                    StateRef::HeaterTarget((*n).into())
                })
            }
            ["fans", n, "duty"] => {
                named("fan", cfg.fans.iter().map(|f| f.name.as_str()).collect(), n)?;
                st(StateRef::FanDuty((*n).into()))
            }
            ["sensors", n, "temp"] => {
                named(
                    "sensor",
                    cfg.sensors.iter().map(|s| s.name.as_str()).collect(),
                    n,
                )?;
                st(StateRef::SensorTemp((*n).into()))
            }
            ["config", "axes", a, f @ ("min" | "max")] if axis_of(a, false).is_some() => {
                let ax = cfg.axes.iter().find(|x| x.axis.name() == *a);
                let ax = ax.ok_or_else(|| format!("`{full}`: no axis `{a}`"))?;
                let v = if *f == "min" { ax.min } else { ax.max };
                Ok((Expr::Const(Value::Number(Num::from_f64(v)?)), Type::Number))
            }
            [
                "config",
                "extruder",
                f @ ("filament_diameter" | "nozzle_diameter"),
            ] => {
                let x = cfg
                    .extruder
                    .as_ref()
                    .ok_or_else(|| format!("`{full}`: this config has no extruder"))?;
                let v = if *f == "filament_diameter" {
                    x.filament_diameter
                } else {
                    x.nozzle_diameter
                };
                Ok((Expr::Const(Value::Number(Num::from_f64(v)?)), Type::Number))
            }
            _ => Err(format!(
                "unknown printer name `{full}` (printer.position.<x|y|z|e>, now.position.<x|y|z>, homed.<x|y|z>, state, job.state, gcode_offset.<x|y|z>, heaters.<name>.<temp|target>, fans.<name>.duty, sensors.<name>.temp, config.axes.<x|y|z>.<min|max>, config.extruder.<filament_diameter|nozzle_diameter>)"
            )),
        }
    }
}

/// One body line lexed: the code without comments, and where each `{}`
/// is (char offsets in the code; the code keeps the line's columns).
struct Lexed {
    code: String,
}

/// Remove comments (`;` to the end, `( ... )`) outside braces and, on
/// a line quoting applies to ([`quote::quotes_apply`]), outside quoted
/// values; check the braces ([`braces`]) and the quotes. Comment
/// characters are replaced by nothing, so columns of the code before a
/// comment stay those of the line. The code keeps `{{`, `}}` and every
/// `{expr}` as written.
fn lex_line(raw: &str, quoting: bool) -> Result<Lexed, (usize, String)> {
    let cs: Vec<char> = raw.chars().collect();
    let mut code = String::new();
    let mut paren = false;
    let mut q = quote::QScan::default();
    let mut i = 0;
    while i < cs.len() {
        if paren {
            if cs[i] == ')' {
                paren = false;
            }
            i += 1;
            continue;
        }
        let (t, n) = braces::tok(&cs, i)?;
        match t {
            braces::Tok::Expr { .. } => {
                q.expr();
                code.extend(&cs[i..n]);
            }
            braces::Tok::Lit { c, escaped } => {
                let quoted = quoting && q.feed(c).map_err(|e| (i, e))?;
                if !quoted && !escaped && c == ';' {
                    break;
                }
                if !quoted && !escaped && c == '(' {
                    paren = true;
                } else {
                    code.extend(&cs[i..n]);
                }
            }
        }
        i = n;
    }
    if quoting {
        q.finish().map_err(|e| (cs.len(), e))?;
    }
    Ok(Lexed { code })
}

/// Chars of the command word at the start of `code` (up to whitespace
/// outside braces; `{{`/`}}` count two).
fn word_chars(code: &str) -> usize {
    let cs: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < cs.len() && !cs[i].is_whitespace() {
        match braces::tok(&cs, i) {
            Ok((_, n)) => i = n,
            Err(_) => return cs.len(),
        }
    }
    i
}

/// The tokens of the command word of `line` (leading space skipped).
fn word_toks(line: &str) -> Vec<braces::Tok> {
    let t = skip_line_number(line);
    let cs: Vec<char> = t.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    // The word ends at whitespace or a comment (`G{n};c` is `G{n}`).
    while i < cs.len() && !cs[i].is_whitespace() && cs[i] != ';' && cs[i] != '(' {
        match braces::tok(&cs, i) {
            Ok((tk, n)) => {
                out.push(tk);
                i = n;
            }
            Err(_) => break,
        }
    }
    out
}

/// `line` after leading space and an `N<digits>` line number.
fn skip_line_number(line: &str) -> &str {
    let t = line.trim_start();
    if t.starts_with(['N', 'n']) && t[1..].starts_with(|c: char| c.is_ascii_digit()) {
        t[1..]
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start()
    } else {
        t
    }
}

/// `G{n}`: one letter, then one expression, nothing else in the word.
fn classic_computed(line: &str) -> bool {
    matches!(
        word_toks(line).as_slice(),
        [
            braces::Tok::Lit { c, escaped: false },
            braces::Tok::Expr { .. }
        ] if c.is_ascii_alphabetic()
    )
}

/// Whether the command word of a body line is computed: it holds an
/// expression and is not a [`classic_computed`] word. Such a line is
/// always a macro-syntax line.
fn computed_word(line: &str) -> bool {
    // A control word or free-text directive right before a brace
    // (`ECHO{x}`, `IF{c}`) is that word, never a computed one.
    let lead: String = skip_line_number(line)
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if CONTROL_WORDS.contains(&lead.to_ascii_uppercase().as_str()) {
        return false;
    }
    word_toks(line)
        .iter()
        .any(|t| matches!(t, braces::Tok::Expr { .. }))
        && !classic_computed(line)
}

struct BodyCx<'a> {
    file: PathBuf,
    errors: &'a mut Vec<Diagnostic>,
    macro_name: String,
}

impl BodyCx<'_> {
    fn err(&mut self, line: usize, col: usize, msg: impl Into<String>, help: Option<String>) {
        self.errors.push(Diagnostic {
            file: self.file.clone(),
            location: Some((line, col + 1)),
            message: format!("macro {}: {}", self.macro_name, msg.into()),
            help,
        });
    }
}

/// `text {expr} text` into parts; `col0` is the code's column in the
/// line. With `quoting`, an expression inside a quoted value is a
/// [`Part::Quoted`], and a `*` outside quoted values and braces is a
/// load error (it would start a G-code checksum).
fn template(
    code: &str,
    col0: usize,
    scope: &dyn Scope,
    quoting: bool,
) -> Result<Template, (usize, String)> {
    let cs: Vec<char> = code.chars().collect();
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut q = quote::QScan::default();
    let mut i = 0;
    while i < cs.len() {
        let (t, n) = braces::tok(&cs, i).map_err(|(at, m)| (col0 + at, m))?;
        match t {
            braces::Tok::Expr { start, end } => {
                let src: String = cs[start..end].iter().collect();
                let (e, _) = expr::parse(&src, scope)
                    .map_err(|ExprError { at, msg }| (col0 + start + at, msg))?;
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                parts.push(if quoting && q.inside() {
                    Part::Quoted(e)
                } else if quoting {
                    Part::Bare(e)
                } else {
                    Part::Expr(e)
                });
                q.expr();
            }
            braces::Tok::Lit { c, .. } => {
                if quoting {
                    let quoted = q.feed(c).map_err(|e| (col0 + i, e))?;
                    if c == '*' && !quoted {
                        return Err((
                            col0 + i,
                            "`*` outside `{}` starts a G-code checksum and would be dropped; write the arithmetic inside the braces (`X{a * 2}`)".into(),
                        ));
                    }
                }
                text.push(c);
            }
        }
        i = n;
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    Ok(Template(parts))
}

/// A `*` outside `{}` in a command line would start a G-code checksum,
/// which the line parser drops silently (`G1 X{a}*2` moves to `a`): a
/// load error, so arithmetic is written inside the braces. (Lines with
/// quoting check this in [`template`], where quoted values are known.)
fn no_checksum(t: &Template, col0: usize) -> Result<(), (usize, String)> {
    if t.0
        .iter()
        .any(|p| matches!(p, Part::Text(x) if x.contains('*')))
    {
        return Err((
            col0,
            "`*` outside `{}` starts a G-code checksum and would be dropped; write the arithmetic inside the braces (`X{a * 2}`)".into(),
        ));
    }
    Ok(())
}

/// A string template (the inside of a quoted value, or a string
/// default): literal text (`{{`/`}}` undone; with `escapes`, `\\"` and
/// `\\\\` undone and any other `\\` or a bare `"` an error) and any
/// number of `{expr}`, each rendered as `ECHO` renders it. Errors carry
/// the char offset in `s`.
fn str_template(s: &str, scope: &dyn Scope, escapes: bool) -> Result<Expr, (usize, String)> {
    let cs: Vec<char> = s.chars().collect();
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    while i < cs.len() {
        let (t, n) = braces::tok(&cs, i)?;
        match t {
            braces::Tok::Expr { start, end } => {
                let src: String = cs[start..end].iter().collect();
                let (e, _) =
                    expr::parse(&src, scope).map_err(|ExprError { at, msg }| (start + at, msg))?;
                if !text.is_empty() {
                    parts.push(Expr::Const(Value::Str(std::mem::take(&mut text))));
                }
                parts.push(e);
                i = n;
            }
            braces::Tok::Lit { c: '\\', .. } if escapes => match cs.get(n) {
                Some(&e @ ('"' | '\\')) => {
                    text.push(e);
                    i = n + 1;
                }
                _ => {
                    return Err((
                        i,
                        "unknown escape in a quoted value (only `\\\"` and `\\\\`)".into(),
                    ));
                }
            },
            braces::Tok::Lit { c: '"', .. } if escapes => {
                return Err((i, "a `\"` inside a quoted value is written `\\\"`".into()));
            }
            braces::Tok::Lit { c, .. } => {
                text.push(c);
                i = n;
            }
        }
    }
    if !text.is_empty() || parts.is_empty() {
        parts.push(Expr::Const(Value::Str(text)));
    }
    Ok(match parts.as_slice() {
        [Expr::Const(Value::Str(_))] => parts.remove(0),
        _ => Expr::Concat(parts),
    })
}

/// A whole `{expr}` (nothing else) of type `want`.
fn sole_expr(
    rest: &str,
    col0: usize,
    scope: &dyn Scope,
    want: Type,
    word: &str,
) -> Result<Expr, (usize, String)> {
    let t = rest.trim();
    let lead = rest[..rest.len() - rest.trim_start().len()].chars().count();
    let (src, at) = match braces::whole(t).map_err(|(a, m)| (col0 + lead + a, m))? {
        braces::Whole::Expr(src, at) => (src, at),
        _ => {
            return Err((
                col0,
                format!("{word} takes one `{{expression}}`, found `{t}`"),
            ));
        }
    };
    let (e, ty) =
        expr::parse(&src, scope).map_err(|ExprError { at: a, msg }| (col0 + lead + at + a, msg))?;
    if ty != want {
        return Err((
            col0 + lead,
            format!(
                "{word} needs a {} expression, this is a {}",
                want.name(),
                ty.name()
            ),
        ));
    }
    Ok(e)
}

enum Block {
    If {
        line: usize,
        /// The `If` step whose `else_to` is still open.
        open_if: Option<usize>,
        /// Jumps to patch to the step after `END`.
        jumps: Vec<usize>,
        seen_else: bool,
    },
    While {
        line: usize,
        head: usize,
    },
}

/// Compile every macro against the built config. Errors are the body's
/// file and real line.
pub(crate) fn compile(raws: &[RawMacro], cfg: &PrinterConfig) -> Result<Macros, Vec<Diagnostic>> {
    let mut errors = Vec::new();
    let mut defs = Vec::new();
    for m in raws {
        if let Some(d) = compile_one(m, raws, cfg, &mut errors) {
            defs.push(d);
        }
    }
    // Recursion: the call graph of literal calls has no cycle (a call
    // through a computed command word is stopped by the depth limit at
    // run time).
    if errors.is_empty() {
        for d in &defs {
            if let Some(path) = cycle_from(&d.name, &defs, &mut vec![d.name.clone()]) {
                errors.push(d.origin.diag(
                    format!("macro {} calls itself: {}", d.name, path.join(" -> ")),
                    Some(
                        "macros may call other macros, never back into one already running".into(),
                    ),
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(Macros(defs.into_iter().map(Arc::new).collect()))
    } else {
        Err(errors)
    }
}

fn calls(d: &MacroDef) -> impl Iterator<Item = &str> {
    d.steps.iter().filter_map(|s| match &s.kind {
        StepKind::Call(n, _) => Some(n.as_str()),
        _ => None,
    })
}

fn cycle_from(name: &str, defs: &[MacroDef], path: &mut Vec<String>) -> Option<Vec<String>> {
    let d = defs.iter().find(|d| d.name == name)?;
    for c in calls(d) {
        if path.first().is_some_and(|f| f == c) {
            let mut p = path.clone();
            p.push(c.to_string());
            return Some(p);
        }
        if path.iter().any(|p| p == c) || path.len() > defs.len() {
            continue;
        }
        path.push(c.to_string());
        if let Some(p) = cycle_from(c, defs, path) {
            return Some(p);
        }
        path.pop();
    }
    None
}

fn compile_one(
    m: &RawMacro,
    all: &[RawMacro],
    cfg: &PrinterConfig,
    errors: &mut Vec<Diagnostic>,
) -> Option<MacroDef> {
    let n0 = errors.len();
    let mut cx = BodyCx {
        file: m.body_file.clone(),
        errors,
        macro_name: m.name.clone(),
    };
    // Parameter defaults: printer names only.
    let mut params = Vec::new();
    for p in &m.params {
        let default = match &p.default {
            None => None,
            Some(RawDefault::Value(v)) => Some(Expr::Const(v.clone())),
            Some(RawDefault::Template(..)) => None,
            Some(RawDefault::Expr(src, at)) => {
                let scope = Names {
                    cfg,
                    params: &[],
                    locals: &[],
                };
                match expr::parse(src, &scope) {
                    Ok((e, t)) if t == p.ty => Some(e),
                    Ok((_, t)) => {
                        cx.errors.push(at.diag(
                            format!(
                                "macro {}: the default of {} is a {}, the parameter a {}",
                                m.name,
                                p.name,
                                t.name(),
                                p.ty.name()
                            ),
                            None,
                        ));
                        None
                    }
                    Err(ExprError { msg, .. }) => {
                        cx.errors.push(at.diag(
                            format!("macro {}: default of {}: {msg}", m.name, p.name),
                            Some("a default expression may read `printer.` names only".into()),
                        ));
                        None
                    }
                }
            }
        };
        let default = match &p.default {
            Some(RawDefault::Template(src, at)) => {
                let scope = Names {
                    cfg,
                    params: &[],
                    locals: &[],
                };
                match str_template(src, &scope, false) {
                    Ok(e) => Some(e),
                    Err((_, msg)) => {
                        cx.errors.push(at.diag(
                            format!("macro {}: default of {}: {msg}", m.name, p.name),
                            Some("a default expression may read `printer.` names only".into()),
                        ));
                        None
                    }
                }
            }
            _ => default,
        };
        params.push(ParamDef {
            name: p.name.clone(),
            ty: p.ty,
            default,
            default_text: p.default.as_ref().map(|d| match d {
                RawDefault::Value(v) => v.render(),
                RawDefault::Expr(src, _) => format!("{{{src}}}"),
                RawDefault::Template(src, _) => src.clone(),
            }),
            min: p.min,
            max: p.max,
            description: p.description.clone(),
        });
    }
    let src_lines: Option<Vec<&str>> = m.body_src.as_deref().map(|s| s.lines().collect());
    let mut locals: Vec<(String, Type)> = Vec::new();
    let mut steps: Vec<Step> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    for (i, raw) in m.body.lines().enumerate() {
        let line = m.body_line + i;
        // The column of the body line's first character in the file (the
        // KDL string's indentation was removed).
        let indent = src_lines
            .as_ref()
            .and_then(|ls| ls.get(line - 1))
            .and_then(|sl| {
                let body = raw.trim_start();
                if body.is_empty() {
                    return Some(0);
                }
                sl.find(body).map(|at| {
                    sl[..at].chars().count() - (raw.chars().count() - body.chars().count())
                })
            })
            .unwrap_or(0);
        let computed = computed_word(raw);
        // A classic `G{n}` line is lexed as at run time: no quotes.
        let quoting = computed || (!classic_computed(raw) && quote::quotes_apply(raw));
        let lexed = match lex_line(raw, quoting) {
            Ok(l) => l,
            Err((c, msg)) => {
                cx.err(line, indent + c, msg, None);
                continue;
            }
        };
        let code = lexed.code.trim_end();
        let lead = code.len() - code.trim_start().len();
        let code_t = code.trim_start();
        if code_t.is_empty() {
            continue;
        }
        let col0 = indent + code[..lead].chars().count();
        let word: String = code_t
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '{')
            .collect();
        let rest = &code_t[word.len()..];
        let rest_col = col0 + word.chars().count();
        let upper = word.to_ascii_uppercase();
        macro_rules! scope {
            () => {
                Names {
                    cfg,
                    params: &m.params,
                    locals: &locals,
                }
            };
        }
        let here = steps.len();
        let r: Result<Option<StepKind>, (usize, String)> = (|| {
            match upper.as_str() {
                "IF" | "ELSEIF" | "WHILE" => {
                    let cond = sole_expr(rest, rest_col, &scope!(), Type::Bool, &upper)?;
                    match upper.as_str() {
                        "IF" => {
                            blocks.push(Block::If {
                                line,
                                open_if: Some(here),
                                jumps: Vec::new(),
                                seen_else: false,
                            });
                            Ok(Some(StepKind::If { cond, else_to: 0 }))
                        }
                        "WHILE" => {
                            blocks.push(Block::While { line, head: here });
                            Ok(Some(StepKind::While { cond, end: 0 }))
                        }
                        _ => {
                            let Some(Block::If {
                                open_if,
                                jumps,
                                seen_else,
                                ..
                            }) = blocks.last_mut()
                            else {
                                return Err((col0, "ELSEIF without an open IF".into()));
                            };
                            if *seen_else {
                                return Err((col0, "ELSEIF after ELSE".into()));
                            }
                            // The branch before ends with a jump to END; the
                            // open IF goes to this ELSEIF's test.
                            jumps.push(here);
                            if let Some(o) = open_if.take() {
                                set_else(&mut steps, o, here + 1);
                            }
                            *open_if = Some(here + 1);
                            steps.push(Step {
                                line,
                                kind: StepKind::Jump(0),
                            });
                            Ok(Some(StepKind::If { cond, else_to: 0 }))
                        }
                    }
                }
                "ELSE" | "END" if !rest.trim().is_empty() => Err((
                    rest_col,
                    format!("{upper} takes nothing after it, found `{}`", rest.trim()),
                )),
                "ELSE" => {
                    let Some(Block::If {
                        open_if,
                        jumps,
                        seen_else,
                        ..
                    }) = blocks.last_mut()
                    else {
                        return Err((col0, "ELSE without an open IF".into()));
                    };
                    if *seen_else {
                        return Err((col0, "a second ELSE".into()));
                    }
                    *seen_else = true;
                    jumps.push(here);
                    if let Some(o) = open_if.take() {
                        set_else(&mut steps, o, here + 1);
                    }
                    Ok(Some(StepKind::Jump(0)))
                }
                "END" => match blocks.pop() {
                    None => Err((col0, "END without an open IF or WHILE".into())),
                    Some(Block::If { open_if, jumps, .. }) => {
                        if let Some(o) = open_if {
                            set_else(&mut steps, o, here);
                        }
                        for j in jumps {
                            steps[j].kind = StepKind::Jump(here);
                        }
                        Ok(None)
                    }
                    Some(Block::While { head, .. }) => {
                        if let StepKind::While { end, .. } = &mut steps[head].kind {
                            *end = here + 1;
                        }
                        Ok(Some(StepKind::Loop(head)))
                    }
                },
                "LET" => {
                    let t = rest.trim();
                    if t.is_empty() {
                        return Err((col0, "LET needs name={value}".into()));
                    }
                    let kvs = key_values_template(t).map_err(|e| {
                        let outside: String = {
                            let mut d = 0usize;
                            t.chars()
                                .filter(|c| {
                                    match c {
                                        '{' => d += 1,
                                        '}' => d = d.saturating_sub(1),
                                        _ => return d == 0,
                                    }
                                    false
                                })
                                .collect()
                        };
                        if outside.contains(" =") || outside.contains("= ") {
                            (rest_col, "LET: remove the spaces around `=` (write `LET name={value}`, as a G-code parameter)".to_string())
                        } else {
                            (rest_col, format!("LET: {e}"))
                        }
                    })?;
                    let mut sets = Vec::new();
                    for (k, v) in kvs {
                        let ident = k.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                            && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                        if !ident {
                            return Err((
                                rest_col,
                                format!("LET: `{k}` is not a name (letters, digits, `_`)"),
                            ));
                        }
                        if m.params.iter().any(|p| p.name == k) {
                            return Err((
                                rest_col,
                                format!(
                                    "LET: `{k}` is a parameter; parameters do not change (use a local, lower case by convention)"
                                ),
                            ));
                        }
                        if ["printer", "pi", "true", "false", "and", "or", "not"]
                            .contains(&k.as_str())
                        {
                            return Err((rest_col, format!("LET: `{k}` is reserved")));
                        }
                        let vt = v.trim();
                        let at = rest_col + code_t[word.len()..].find(vt).unwrap_or(0);
                        let (e, ty) = if vt.starts_with('"') {
                            // A quoted value is always a string: a template
                            // of text and expressions.
                            let inner = vt
                                .strip_prefix('"')
                                .and_then(|x| x.strip_suffix('"'))
                                .filter(|_| vt.len() >= 2)
                                .ok_or_else(|| {
                                    (at, format!("LET: the value of `{k}` is not a quoted value"))
                                })?;
                            let e = str_template(inner, &scope!(), true)
                                .map_err(|(a, m)| (at + 1 + a, format!("LET {k}: {m}")))?;
                            (e, Type::Str)
                        } else {
                            match braces::whole(vt).map_err(|(a, m)| (at + a, m))? {
                                braces::Whole::Expr(src, s0) => expr::parse(&src, &scope!())
                                    .map_err(|ExprError { at: a, msg }| (at + s0 + a, msg))?,
                                braces::Whole::Mixed => {
                                    return Err((
                                        at,
                                        format!(
                                            "LET: the unquoted value of `{k}` is a literal or one whole `{{expression}}`; quote text with expressions (`{k}=\"a {{x}} b\"`)"
                                        ),
                                    ));
                                }
                                braces::Whole::Text(lit) => {
                                    let v = Value::literal(&lit)
                                        .map_err(|e| (rest_col, format!("LET {k}: {e}")))?;
                                    let t = v.ty();
                                    (Expr::Const(v), t)
                                }
                            }
                        };
                        let slot = match locals.iter().position(|l| l.0 == k) {
                            Some(s) if locals[s].1 != ty => {
                                return Err((
                                    rest_col,
                                    format!(
                                        "LET: `{k}` is a {} (its first LET), not a {}",
                                        locals[s].1.name(),
                                        ty.name()
                                    ),
                                ));
                            }
                            Some(s) => s,
                            None => {
                                locals.push((k.clone(), ty));
                                locals.len() - 1
                            }
                        };
                        sets.push((slot, e));
                    }
                    Ok(Some(StepKind::Let(sets)))
                }
                "ECHO" | "ABORT" => {
                    let t = rest.trim_start();
                    let tl = template(t, rest_col + rest.len() - t.len(), &scope!(), false)?;
                    Ok(Some(if upper == "ECHO" {
                        StepKind::Echo(tl)
                    } else {
                        StepKind::Abort(tl)
                    }))
                }
                "PROGRESS" => {
                    let t = rest.trim_start();
                    let c1 = rest_col + rest.len() - t.len();
                    if !t.starts_with('{') {
                        return Err((
                            c1,
                            "PROGRESS takes `{fraction}` (0 to 1) and then text".into(),
                        ));
                    }
                    let tcs: Vec<char> = t.chars().collect();
                    let close = match braces::tok(&tcs, 0).map_err(|(a, m)| (c1 + a, m))? {
                        (braces::Tok::Expr { end, .. }, _) => {
                            t.char_indices().nth(end).map_or(t.len() - 1, |(b, _)| b)
                        }
                        _ => {
                            return Err((
                                c1,
                                "PROGRESS takes `{fraction}` (0 to 1) and then text".into(),
                            ));
                        }
                    };
                    let f = sole_expr(&t[..=close], c1, &scope!(), Type::Number, "PROGRESS")?;
                    let after = &t[close + 1..];
                    let a = after.trim_start();
                    let tl = template(a, c1 + close + 1 + after.len() - a.len(), &scope!(), false)?;
                    Ok(Some(StepKind::Progress(f, tl)))
                }
                _ => {
                    if computed {
                        // A line number means nothing in a body: dropped,
                        // so the rendered line starts with its word.
                        let ln = skip_line_number(code_t);
                        let col0 = col0 + code_t[..code_t.len() - ln.len()].chars().count();
                        let code_t = ln;
                        let wc = word_chars(code_t);
                        let wl = code_t
                            .char_indices()
                            .nth(wc)
                            .map_or(code_t.len(), |(b, _)| b);
                        quote::split_words_template(&code_t[wl..]).map_err(|e| (col0 + wc, e))?;
                        let tl = template(code_t, col0, &scope!(), true)?;
                        return Ok(Some(StepKind::Computed(tl)));
                    }
                    if classic_computed(code_t) {
                        // `G{n} X1`: a classic line with a computed number.
                        let tl = template(code_t, col0, &scope!(), false)?;
                        no_checksum(&tl, col0)?;
                        return Ok(Some(StepKind::Command(tl)));
                    }
                    let cw: String = code_t
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    let cwu = cw.to_ascii_uppercase();
                    if !cw.is_empty() && !number_form(&cw) {
                        if let Some(callee) = all.iter().find(|x| x.name == cwu) {
                            let args = &code_t[cw.len()..];
                            check_call_keys(callee, args).map_err(|e| (col0, e))?;
                            let tl = template(args, col0 + cw.chars().count(), &scope!(), true)?;
                            return Ok(Some(StepKind::Call(cwu, tl)));
                        }
                        let known = BUILTIN_COMMANDS.contains(&cwu.as_str())
                            || HARMLESS_EXTENDED.contains(&cwu.as_str());
                        if !known {
                            let mut cands: Vec<&str> = BUILTIN_COMMANDS.to_vec();
                            cands.extend(all.iter().map(|x| x.name.as_str()));
                            cands.extend(CONTROL_WORDS);
                            return Err((
                                col0,
                                format!(
                                    "unknown command `{cw}`{}",
                                    expr::dym(
                                        &cwu,
                                        &cands.iter().map(|s| s.to_string()).collect::<Vec<_>>()
                                    )
                                ),
                            ));
                        }
                    }
                    let quoting = quote::quotes_apply(code_t);
                    let tl = template(code_t, col0, &scope!(), quoting)?;
                    if !quoting {
                        no_checksum(&tl, col0)?;
                    }
                    Ok(Some(StepKind::Command(tl)))
                }
            }
        })();
        match r {
            Ok(Some(kind)) => steps.push(Step { line, kind }),
            Ok(None) => {}
            Err((c, msg)) => cx.err(line, c, msg, None),
        }
    }
    for b in blocks.iter().rev() {
        let (word, line) = match b {
            Block::If { line, .. } => ("IF", *line),
            Block::While { line, .. } => ("WHILE", *line),
        };
        cx.err(
            line,
            0,
            format!("this {word} has no END"),
            Some("close every IF and WHILE with its own END line".into()),
        );
    }
    if cx.errors.len() == n0 {
        for (line, name) in unassigned_reads(&steps, locals.len()) {
            cx.err(
                line,
                0,
                format!("local `{name}` may be read before a LET sets it"),
                Some(
                    "a local is set only on the paths through its LET: one set inside an IF \
                     branch or a WHILE body is not set after it; give it a value first"
                        .into(),
                ),
            );
        }
    }
    let ok = cx.errors.len() == n0;
    ok.then(|| MacroDef {
        name: m.name.clone(),
        description: m.description.clone(),
        restore_modes: m.restore_modes,
        visible: m.visible,
        group: m.group.clone(),
        params,
        locals: locals.into_iter().map(|l| l.0).collect(),
        steps,
        file: m.body_file.clone(),
        origin: m.origin.clone(),
    })
}

/// Definite assignment: every read of a local is reached only through a
/// `LET` of it on every path from the start (a forward data-flow pass
/// over the steps; a `WHILE` body may run no times, an `IF` branch may not
/// be taken). The reads that are not, as (line, name), each once.
fn unassigned_reads(steps: &[Step], n_locals: usize) -> Vec<(usize, String)> {
    let n = steps.len();
    // Definitely set at entry to each step; `None`: not reached yet.
    let mut at: Vec<Option<Vec<bool>>> = vec![None; n + 1];
    if n_locals == 0 {
        return Vec::new();
    }
    at[0] = Some(vec![false; n_locals]);
    let succ = |i: usize| -> Vec<usize> {
        match &steps[i].kind {
            StepKind::If { else_to, .. } => vec![i + 1, *else_to],
            StepKind::While { end, .. } => vec![i + 1, *end],
            StepKind::Jump(t) | StepKind::Loop(t) => vec![*t],
            StepKind::Abort(_) => vec![],
            _ => vec![i + 1],
        }
    };
    let after = |i: usize, set: &[bool]| -> Vec<bool> {
        let mut s = set.to_vec();
        if let StepKind::Let(sets) = &steps[i].kind {
            for (slot, _) in sets {
                s[*slot] = true;
            }
        }
        s
    };
    // Iterate to the fixed point (sets only shrink; bounded by
    // steps x locals changes).
    let mut work: Vec<usize> = vec![0];
    while let Some(i) = work.pop() {
        if i >= n {
            continue;
        }
        let Some(cur) = at[i].clone() else { continue };
        let out = after(i, &cur);
        for t in succ(i) {
            let t = t.min(n);
            let merged = match &at[t] {
                None => out.clone(),
                Some(old) => old.iter().zip(&out).map(|(a, b)| *a && *b).collect(),
            };
            if at[t].as_ref() != Some(&merged) {
                at[t] = Some(merged);
                work.push(t);
            }
        }
    }
    let mut bad = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let Some(set) = &at[i] else { continue };
        let mut set = set.clone();
        let mut check = |e: &Expr, set: &[bool]| {
            e.locals(&mut |slot, name| {
                if !set[slot]
                    && !bad
                        .iter()
                        .any(|(l, nm): &(usize, String)| *l == step.line && nm == name)
                {
                    bad.push((step.line, name.to_string()));
                }
            });
        };
        match &step.kind {
            StepKind::Command(t)
            | StepKind::Computed(t)
            | StepKind::Call(_, t)
            | StepKind::Echo(t)
            | StepKind::Abort(t) => {
                t.exprs().for_each(|e| check(e, &set));
            }
            StepKind::Let(sets) => {
                // In order: `LET a=1 b={a}` reads the `a` just set.
                for (slot, e) in sets {
                    check(e, &set);
                    set[*slot] = true;
                }
            }
            StepKind::If { cond, .. } | StepKind::While { cond, .. } => check(cond, &set),
            StepKind::Progress(f, t) => {
                check(f, &set);
                t.exprs().for_each(|e| check(e, &set));
            }
            StepKind::Jump(_) | StepKind::Loop(_) => {}
        }
    }
    bad
}

fn set_else(steps: &mut [Step], at: usize, to: usize) {
    if let Some(Step {
        kind: StepKind::If { else_to, .. },
        ..
    }) = steps.get_mut(at)
    {
        *else_to = to;
    }
}

/// A call inside a body: its literal keys are parameters of the callee,
/// and every required one is given.
/// A quoted value given to a number or bool parameter: a quoted value
/// is always a string.
fn quoted_not_text(key: &str, ty: Type) -> String {
    format!(
        "{key} is a {} parameter and a quoted value is a string; write it without quotes (`{key}={}`)",
        ty.name(),
        if ty == Type::Bool { "true" } else { "5" }
    )
}

fn check_call_keys(callee: &RawMacro, args: &str) -> Result<(), String> {
    let kvs = key_values_template(args).map_err(|e| format!("{}: {e}", callee.name))?;
    let mut given = Vec::new();
    for (k, v) in &kvs {
        let ku = k.to_ascii_uppercase();
        if !callee.params.iter().any(|p| p.name == ku) {
            let names: Vec<String> = callee.params.iter().map(|p| p.name.clone()).collect();
            return Err(format!(
                "{}: unknown parameter `{k}`{} (parameters: {})",
                callee.name,
                expr::dym(&ku, &names),
                if names.is_empty() {
                    "none".into()
                } else {
                    names.join(", ")
                }
            ));
        }
        if given.contains(&ku) {
            return Err(format!("{}: {ku} is given twice", callee.name));
        }
        if let Some(p) = callee.params.iter().find(|p| p.name == ku)
            && v.starts_with('"')
            && p.ty != Type::Str
        {
            return Err(format!("{}: {}", callee.name, quoted_not_text(&ku, p.ty)));
        }
        given.push(ku);
    }
    for p in &callee.params {
        if p.default.is_none() && !given.contains(&p.name) {
            return Err(format!("{}: {} is required", callee.name, p.name));
        }
    }
    Ok(())
}
