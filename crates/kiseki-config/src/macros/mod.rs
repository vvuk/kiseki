// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `gcode-macro` nodes: extended G-code macros declared in the printer config
//! (`docs/config.md` "Macros").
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
pub mod line;
pub mod number;

pub use expr::{Env, Expr, StateRef, Type, Value};
pub use line::{Arg, ArgValue, Named};
pub use number::Num;

use crate::{Origin, PrinterConfig};
use expr::{ExprError, Scope, dym};
use kiseki_api::objects::{self, Kind};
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
/// a test there keeps the two lists equal). A macro takes one of these
/// names only with `rename-previous=`, and none of [`FIXED_COMMANDS`].
pub const BUILTIN_COMMANDS: &[&str] = &[
    "G0",
    "G1",
    "G2",
    "G3",
    "G4",
    "G17",
    "G18",
    "G19",
    "G21",
    "G28",
    "G90",
    "G91",
    "G92",
    "G10",
    "G11",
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
    "M112",
    "Z_TILT_ADJUST",
    "QUAD_GANTRY_LEVEL",
    "FORCE_MOVE",
    "STEPPER_BUZZ",
    "SET_TMC_FIELD",
    "STALLGUARD_TUNE",
    "LOAD_CELL_READ",
    "LOAD_CELL_CALIBRATE_DELAY",
    "G29",
    "BED_MESH_CALIBRATE",
    "BED_MESH_CLEAR",
    "PROBE",
    "HOME_AXIS",
    "M900",
    "SET_PRESSURE_ADVANCE",
    "SET_INPUT_SHAPER",
    "SET_VELOCITY_LIMIT",
    "SET_LED",
    "SET_FAN_SPEED",
    "SET_GCODE_OFFSET",
    "GET_GCODE_OFFSET",
    "SET_HEATER_TEMPERATURE",
    "TEMPERATURE_WAIT",
    "TURN_OFF_HEATERS",
    "EXCLUDE_OBJECT_DEFINE",
    "EXCLUDE_OBJECT_START",
    "EXCLUDE_OBJECT_END",
    "EXCLUDE_OBJECT",
];

/// The built-in commands no macro may override: the host reads them in a
/// print file by name (the moves, the modes and the object labels: the
/// print's area, its objects, arcs and moves planned as pieces), there are
/// no hooks per move, a macro sets the modes back when it ends, an
/// emergency stop runs nothing first, and `ks-moonraker` makes a typed call
/// of `EXCLUDE_OBJECT`, which would pass by a macro.
pub const FIXED_COMMANDS: &[&str] = &[
    "G0",
    "G1",
    "G2",
    "G3",
    "G90",
    "G91",
    "G92",
    "M82",
    "M83",
    "M112",
    "EXCLUDE_OBJECT_DEFINE",
    "EXCLUDE_OBJECT_START",
    "EXCLUDE_OBJECT_END",
    "EXCLUDE_OBJECT",
];

/// Extended-form names the G-code layer skips as harmless
/// (`kiseki-gcode`'s `HARMLESS`): a body may name them without a load
/// error, and a macro may take one of these names (it then runs instead
/// of being skipped).
pub const HARMLESS_EXTENDED: &[&str] = &["SET_PRINT_STATS_INFO"];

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
/// `restore-modes=#false`. ASSUMED.
pub const RESTORE_MODES_DEFAULT: bool = true;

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

/// A parameter's `min` or `max` as written.
#[derive(Clone, Debug, PartialEq)]
enum RawBound {
    Value(Num),
    /// `"{expr}"`: evaluated once, when the config loads.
    Expr(String, Origin),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RawParam {
    name: String,
    ty: Type,
    default: Option<RawDefault>,
    min: Option<RawBound>,
    max: Option<RawBound>,
    description: Option<String>,
    /// The `param` node.
    origin: Origin,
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
    /// A one-line string body (`"..."`, its lines split by escaped `\n`):
    /// the byte offset in its source line just after the opening quote.
    /// Every body line is then on `body_line`, found from there on.
    body_one_line: Option<usize>,
    /// For a body inside the config: the config text (to find each line's
    /// indentation for the column).
    body_src: Option<Arc<str>>,
    origin: Origin,
    /// `rename-previous=`: the new name of what this macro overrides.
    pub(crate) rename_previous: Option<(String, Origin)>,
    /// The body uses `{args}` (filled in by [`stack`]).
    rest: Option<Rest>,
}

const CHILDREN: &str = "description, param, gcode";

/// The printer-config node that declares a macro. One line to rename it.
pub const NODE: &str = "gcode-macro";

/// The one-word commands of the `ks` console (`ks`'s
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
    "objects",
    "exclude",
    "model",
    "heater",
    "fan",
    "speed",
    "flow",
    "resonance",
    "accel",
    "offset",
    "eddy",
    "console",
    "tui",
    "monitor",
    "help",
    "sleep",
    "quit",
];

/// The property that makes a macro override the one before it (or a
/// built-in command) and gives that one a new name.
pub const RENAME_PREVIOUS: &str = "rename-previous";

/// In the body of a macro with [`RENAME_PREVIOUS`]: the arguments of the
/// call that the macro does not declare itself.
const ARGS: &str = "args";

/// The node's properties.
pub(crate) const NODE_PROPS: &[&str] = &["restore-modes", "visible", "group", RENAME_PREVIOUS];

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
pub(crate) fn number_form(word: &str) -> bool {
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

/// Whether `name` may name a macro or a plugin command (`what`): the
/// extended-command form, not a control word, not a built-in. Reports why
/// not at `off`.
pub(crate) fn command_name_ok(ctx: &mut Ctx<'_>, off: usize, name: &str, what: &str) -> bool {
    if !valid_name(name) {
        ctx.err_help(
            off,
            format!("invalid {what} name `{name}`"),
            Some(format!("a {what} name is upper case: letters, digits and `_`, starting with a letter, not a G/M/T number (`PA_TOWER`)")),
        );
        return false;
    }
    if CONTROL_WORDS.contains(&name) {
        ctx.err(
            off,
            format!("`{name}` is a control word, not a {what} name"),
        );
        return false;
    }
    if BUILTIN_COMMANDS.contains(&name) {
        ctx.err_help(
            off,
            format!("{what} `{name}` has the name of a built-in command"),
            Some(if what == "macro" && !FIXED_COMMANDS.contains(&name) {
                format!("give the macro a name of its own, or override the command: `{NODE} \"{name}\" {RENAME_PREVIOUS}=\"{name}_BASE\"`")
            } else {
                format!("give the {what} a name of its own")
            }),
        );
        return false;
    }
    true
}

/// The front-end hints `visible=` and `group=` of a macro or plugin
/// command node.
pub(crate) fn hints(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<(bool, Option<String>)> {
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
    Some((visible, group))
}

/// Parse `gcode-macro "NAME" [restore-modes=#false] [visible=#false] [group="..."] { description; param; gcode }`.
pub(crate) fn macro_node(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawMacro> {
    let off = node.span().offset();
    let rename_previous = match prop(node, RENAME_PREVIOUS) {
        None => None,
        Some(e) => {
            let at = e.span().offset();
            let new = v_str(ctx, e)?;
            if !command_name_ok(ctx, at, &new, "renamed command") {
                return None;
            }
            Some((new, ctx.origin(at)))
        }
    };
    if FIXED_COMMANDS.contains(&name.as_str()) && rename_previous.is_some() {
        ctx.err_help(
            off,
            format!("the built-in command `{name}` cannot be overridden"),
            Some(format!(
                "these keep their meaning: {}",
                FIXED_COMMANDS.join(", ")
            )),
        );
        return None;
    }
    let overrides = rename_previous.is_some() && BUILTIN_COMMANDS.contains(&name.as_str());
    if rename_previous.is_some() && !overrides && number_form(&name) {
        ctx.err_help(
            off,
            format!("there is no built-in command `{name}` to override"),
            Some(
                "a macro has the name of a G/M/T number only where it overrides a built-in command",
            ),
        );
        return None;
    }
    if !overrides && !command_name_ok(ctx, off, &name, "macro") {
        return None;
    }
    let restore_modes = match prop(node, "restore-modes") {
        None => RESTORE_MODES_DEFAULT,
        Some(e) => v_bool(ctx, e)?,
    };
    let (visible, group) = hints(ctx, node)?;
    let mut m = RawMacro {
        name,
        description: String::new(),
        restore_modes,
        visible,
        group,
        params: Vec::new(),
        body: String::new(),
        body_file: ctx.file_at(off).to_path_buf(),
        body_line: 1,
        body_one_line: None,
        body_src: None,
        origin: ctx.origin(off),
        rename_previous,
        rest: None,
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
                            // The file the body was written in (a layered
                            // config merges several), and the offset in it.
                            let (file, src, at) = ctx.locate(e.span().offset());
                            let (l, _) = line_col(src, at);
                            // A multi-line string (`"""`, raw or not) starts
                            // its body on the next line; a one-line string
                            // is on its own line (the column is found from
                            // the line's text).
                            let lit = src.get(at..).unwrap_or("");
                            let multi = lit.trim_start_matches('#').starts_with("\"\"\"");
                            m.body_line = if multi { l + 1 } else { l };
                            if !multi {
                                let line_start = src[..at].rfind('\n').map_or(0, |p| p + 1);
                                let quote = lit.find('"').unwrap_or(0);
                                m.body_one_line = Some(at - line_start + quote + 1);
                            }
                            m.body_file = file.to_path_buf();
                            m.body_src = Some(Arc::from(src));
                        }
                        (None, Some(f)) => {
                            let rel = v_str(ctx, f)?;
                            let path = ctx
                                .file_at(f.span().offset())
                                .parent()
                                .unwrap_or(Path::new("."))
                                .join(&rel);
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
pub(crate) fn kdl_num(ctx: &mut Ctx<'_>, e: &kiseki_kdl::kdl::KdlEntry) -> Option<Num> {
    let x = v_finite(ctx, e)?;
    match Num::from_f64(x) {
        Ok(n) => Some(n),
        Err(m) => {
            ctx.err(e.span().offset(), m);
            None
        }
    }
}

pub(crate) fn param(ctx: &mut Ctx<'_>, c: &KdlNode, earlier: &[RawParam]) -> Option<RawParam> {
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
    let mut bound = |k: &str| -> Option<Option<RawBound>> {
        let Some(e) = prop(c, k) else {
            return Some(None);
        };
        let at = e.span().offset();
        if ty != Type::Number {
            ctx.err(at, format!("`{k}` is for number parameters"));
            return None;
        }
        let KdlValue::String(s) = e.value() else {
            return Some(Some(RawBound::Value(kdl_num(ctx, e)?)));
        };
        match braces::whole(s.trim()) {
            Ok(braces::Whole::Expr(src, _)) => Some(Some(RawBound::Expr(src, ctx.origin(at)))),
            Ok(_) => {
                ctx.err(
                    at,
                    format!("`{k}` is a number or one whole `\"{{expr}}\"`, not `{s}`"),
                );
                None
            }
            Err((_, m)) => {
                ctx.err(at, format!("{k}: {m}"));
                None
            }
        }
    };
    let min = bound("min")?;
    let max = bound("max")?;
    Some(RawParam {
        name,
        ty,
        default,
        min,
        max,
        description,
        origin: ctx.origin(off),
    })
}

// ------------------------------------------------------------------ compiled

/// A part of a classic line, an `ECHO`/`ABORT`/`PROGRESS` text or a
/// computed command word: text, or an expression substituted when the line
/// runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// Literal text.
    Text(String),
    /// `{expr}`.
    Expr(Expr),
    /// `{expr}` inside a quoted value: `"` and `\` in its value are escaped.
    QuotedExpr(Expr),
}

/// A line with `{}` expressions.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Template(pub Vec<Part>);

impl Template {
    /// Its expressions.
    pub fn exprs(&self) -> impl Iterator<Item = &Expr> {
        self.0.iter().filter_map(|p| match p {
            Part::Expr(e) | Part::QuotedExpr(e) => Some(e),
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
                Part::Expr(e) => substituted(e.eval(env)?)?.render(),
                Part::QuotedExpr(e) => {
                    let v = substituted(e.eval(env)?)?.render();
                    let mut q = String::with_capacity(v.len());
                    for c in v.chars() {
                        if matches!(c, '"' | '\\') {
                            q.push('\\');
                        }
                        q.push(c);
                    }
                    q
                }
            };
            s.push_str(&v);
        }
        Ok(s)
    }
}

/// A value substituted into a body line (a text line, a call's argument,
/// a computed word): one holding a line break or other ASCII control
/// character is refused, on every path. It would split or garble a line,
/// and a value handed on as a value may end up in one.
pub fn substituted(v: Value) -> Result<Value, String> {
    if let Value::Str(s) = &v
        && let Some(c) = s.chars().find(char::is_ascii_control)
    {
        return Err(format!(
            "the value `{}` holds a control character (U+{:04X}): a substituted value must not hold a line break or other control character",
            s.escape_debug(),
            c as u32
        ));
    }
    Ok(v)
}

/// The value of a compiled argument.
#[derive(Clone, Debug, PartialEq)]
pub enum ValueT {
    /// Unquoted text without expressions.
    Text(String),
    /// A quoted value: a string template.
    Quoted(Expr),
    /// One whole unquoted `{expr}`: its typed value.
    Expr(Expr),
    /// Unquoted text with expressions: its text.
    Mixed(Expr),
    /// A bare `{args}` (no key): the call's arguments the macro does not
    /// declare, each as it was given.
    Args,
}

/// A compiled argument: `KEY=VALUE`, or a bare word (`key` `None`; only a
/// computed line or a harmless word keeps one).
#[derive(Clone, Debug, PartialEq)]
pub struct ArgT {
    /// The key as written.
    pub key: Option<String>,
    /// The value.
    pub value: ValueT,
}

/// The command word of a compiled call.
#[derive(Clone, Debug, PartialEq)]
pub enum WordT {
    /// Written out: a macro, a built-in extended command or a harmless
    /// extended word (upper case).
    Named(String),
    /// Holds an expression: what it names is decided when it runs.
    Computed {
        /// The word.
        word: Template,
        /// The rest of the line as written (comments removed, quoted
        /// values with their quotes and escapes): the text when the word
        /// turns out to be `ECHO`, `ABORT`, `PROGRESS` or a classic
        /// command.
        text: Template,
    },
}

/// A body line with `KEY=VALUE` parameters, compiled once: the word and a
/// template per value.
#[derive(Clone, Debug, PartialEq)]
pub struct CallStep {
    /// The command word.
    pub word: WordT,
    /// The arguments.
    pub args: Vec<ArgT>,
}

impl CallStep {
    /// Its expressions.
    pub fn exprs(&self) -> impl Iterator<Item = &Expr> {
        let w: Vec<&Expr> = match &self.word {
            WordT::Computed { word, text } => word.exprs().chain(text.exprs()).collect(),
            WordT::Named(_) => Vec::new(),
        };
        w.into_iter()
            .chain(self.args.iter().filter_map(|a| match &a.value {
                ValueT::Text(_) | ValueT::Args => None,
                ValueT::Quoted(e) | ValueT::Expr(e) | ValueT::Mixed(e) => Some(e),
            }))
    }

    /// The arguments evaluated now: a quoted value is a string, a whole
    /// `{expr}` its typed value, other unquoted text its text (each
    /// [`substituted`]). `{args}` is the arguments it stands for, without
    /// those the line writes out itself.
    pub fn args(&self, env: &dyn Env) -> Result<Vec<Arg>, String> {
        let ev = |e: &Expr| e.eval(env).and_then(substituted);
        let written = |k: &Option<String>| {
            k.as_ref().is_some_and(|k| {
                let mut keys = self.args.iter().filter_map(|a| a.key.as_ref());
                keys.any(|w| w.eq_ignore_ascii_case(k))
            })
        };
        let mut out = Vec::with_capacity(self.args.len());
        for a in &self.args {
            let value = match &a.value {
                ValueT::Text(t) => ArgValue::Text(t.clone()),
                ValueT::Quoted(e) => ArgValue::Quoted(ev(e)?.render()),
                ValueT::Expr(e) => ArgValue::Typed(ev(e)?),
                ValueT::Mixed(e) => ArgValue::Text(ev(e)?.render()),
                ValueT::Args => {
                    out.extend(env.args().iter().filter(|r| !written(&r.key)).cloned());
                    continue;
                }
            };
            out.push(Arg {
                key: a.key.clone(),
                value,
            });
        }
        Ok(out)
    }
}

/// One compiled body line.
#[derive(Clone, Debug, PartialEq)]
pub enum StepKind {
    /// An ordinary G-code line, handed to the interpreter once rendered.
    Command(Template),
    /// A line with `KEY=VALUE` parameters: a macro call, a built-in
    /// extended command, a harmless extended word, or a computed word.
    Call(CallStep),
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

/// What `{args}` holds in a macro whose body uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rest {
    /// The macro's first parameters, the ones its node declares: `{args}`
    /// leaves them out. The parameters after them are the overridden
    /// macro's.
    pub own: usize,
    /// It overrides a built-in command, which declares no parameters: any
    /// other argument is taken as it is, for the command to check.
    pub any: bool,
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
    /// The body uses `{args}`.
    pub rest: Option<Rest>,
}

impl MacroDef {
    /// Parameters from a call's arguments: keys in any case, typed,
    /// range-checked; missing ones from their defaults (evaluated by
    /// `default`). The values by parameter index.
    pub fn bind(
        &self,
        args: &[Arg],
        default: impl FnMut(&Expr) -> Result<Value, String>,
    ) -> Result<Vec<Value>, String> {
        if self.rest.is_some_and(|r| r.any) {
            let known: Vec<Arg> = args
                .iter()
                .filter(|a| takes(&self.params, a))
                .cloned()
                .collect();
            return bind_params(&self.name, &self.params, &known, default);
        }
        bind_params(&self.name, &self.params, args, default)
    }

    /// What `{args}` holds for a call with `args`.
    pub fn rest_args(&self, args: &[Arg]) -> Vec<Arg> {
        let Some(own) = self.rest.and_then(|r| self.params.get(..r.own)) else {
            return Vec::new();
        };
        let mut rest: Vec<Arg> = args.iter().filter(|a| !takes(own, a)).cloned().collect();
        if number_form(&self.name) {
            // `X=10` is `X10` for the command.
            for a in &mut rest {
                if let (Some(k), ArgValue::Text(t)) = (&a.key, &a.value)
                    && k.len() == 1
                {
                    a.value = ArgValue::Word(t.clone());
                }
            }
        }
        rest
    }
}

/// Whether `a` is for one of `params`.
fn takes(params: &[ParamDef], a: &Arg) -> bool {
    let k = a.key.as_deref().unwrap_or("");
    params.iter().any(|p| p.name.eq_ignore_ascii_case(k))
}

/// Bind a call's arguments to the parameters `params` of the macro or
/// plugin command `name`: one value per parameter, in order
/// ([`MacroDef::bind`]).
pub(crate) fn bind_params(
    name: &str,
    params: &[ParamDef],
    args: &[Arg],
    mut default: impl FnMut(&Expr) -> Result<Value, String>,
) -> Result<Vec<Value>, String> {
    let param_list = || {
        if params.is_empty() {
            format!("{name} takes no parameters")
        } else {
            let ps: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
            format!("parameters: {}", ps.join(", "))
        }
    };
    let mut vals: Vec<Option<Value>> = vec![None; params.len()];
    for a in args {
        let Some(k) = &a.key else {
            return Err(format!("`{}` is not KEY=VALUE", a.value.text()));
        };
        let key = k.to_ascii_uppercase();
        let Some(i) = params.iter().position(|p| p.name == key) else {
            return Err(format!("unknown parameter `{k}` ({})", param_list()));
        };
        if vals[i].is_some() {
            return Err(format!("{key} is given twice"));
        }
        let p = &params[i];
        let x = match &a.value {
            ArgValue::Quoted(s) if p.ty != Type::Str => {
                return Err(quoted_not_text(&key, p.ty, Some(s)));
            }
            ArgValue::Typed(v) if v.ty() == p.ty => v.clone(),
            // `G28 X`: the letter is there.
            ArgValue::Word(s) if p.ty == Type::Bool => Value::Bool(s != "false"),
            v => Value::parse_as(&v.text(), p.ty).map_err(|e| format!("{key} {e}"))?,
        };
        vals[i] = Some(x);
    }
    let mut out = Vec::with_capacity(vals.len());
    for (p, v) in params.iter().zip(vals) {
        let v = match (v, &p.default) {
            (Some(v), _) => v,
            (None, Some(e)) => default(e).map_err(|e| format!("default of {}: {e}", p.name))?,
            (None, None) => {
                return Err(format!("{} is required ({})", p.name, param_list()));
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

/// The macros of a config, by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Macros {
    /// The macros. One named as a built-in command runs in its place.
    pub list: Vec<Arc<MacroDef>>,
    /// The overridden built-in commands: the name each has now
    /// (`rename-previous=`) and its own.
    pub renamed: Vec<(String, &'static str)>,
}

impl Macros {
    /// The macro `name` (upper case).
    pub fn get(&self, name: &str) -> Option<&Arc<MacroDef>> {
        self.list.iter().find(|m| m.name == name)
    }

    /// The built-in command `rename-previous=` named `name` (upper case).
    pub fn builtin(&self, name: &str) -> Option<&'static str> {
        let r = self.renamed.iter().find(|r| r.0 == name);
        r.map(|r| r.1)
    }

    /// What a command word (upper case) names here, for
    /// [`line::classify`].
    pub fn named(&self, name: &str) -> Option<Named> {
        match self.builtin(name) {
            Some(b) => Some(Named::Renamed(b)),
            None => self.get(name).map(|_| Named::Macro),
        }
    }

    /// A classic line, from its command word on, that calls an overridden
    /// built-in by its new name: the line with the command's own name
    /// (`G28_BASE X` -> `G28 X`). `None`: any other line.
    pub fn own_name(&self, text: &str) -> Option<String> {
        if self.renamed.is_empty() {
            return None;
        }
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let end = text.find(|c| !word(c)).unwrap_or(text.len());
        let (name, rest) = text.split_at(end);
        let b = self.builtin(&name.to_ascii_uppercase())?;
        Some(format!("{b}{rest}"))
    }
}

// ------------------------------------------------------------------ compile

struct Names<'a> {
    cfg: &'a PrinterConfig,
    params: &'a [RawParam],
    locals: &'a [(String, Type)],
    /// `{args}` is a name here.
    args: bool,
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
        if self.args && name == ARGS {
            return Some((Expr::Args, Type::Str));
        }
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
            .chain(self.args.then(|| ARGS.to_string()))
            .collect()
    }
    fn state(&self, path: &[String]) -> Result<(Expr, Type), String> {
        let p: Vec<&str> = path.iter().map(String::as_str).collect();
        // The old names (`renamed`) are consulted only when nothing
        // else matched.
        resolve_state(self.cfg, &p).map_err(|e| match renamed(&p) {
            Some(new) => format!("`printer.{}` is now `{new}`", p.join(".")),
            None => e,
        })
    }
}

/// Every object of the model a config gives (`docs/dev/09-host.md`, "The
/// object model"), in the model's order: id and kind. The daemon's model has
/// exactly these ids (a test in `ks-printer` checks it); a macro name starts
/// with one of them.
pub fn object_ids(cfg: &PrinterConfig) -> Vec<(String, Kind)> {
    let mut v: Vec<(String, Kind)> = vec![
        ("daemon".into(), Kind::Daemon),
        ("config".into(), Kind::Config),
        ("capabilities".into(), Kind::Capabilities),
        ("machine".into(), Kind::Machine),
        ("motion".into(), Kind::Motion),
    ];
    // Toolhead 0 on every printer, then every other
    // configured toolhead by tool number.
    v.push(("toolheads.t0".into(), Kind::Toolhead));
    v.extend(
        cfg.toolheads
            .iter()
            .filter(|t| t.tool != 0)
            .map(|t| (format!("toolheads.t{}", t.tool), Kind::Toolhead)),
    );
    v.extend([
        (objects::TOOLHEAD_VIEW.into(), Kind::Toolhead),
        ("shaper".into(), Kind::Shaper),
        ("gcode_offset".into(), Kind::GcodeOffset),
        ("factors".into(), Kind::Factors),
    ]);
    let coll = |v: &mut Vec<(String, Kind)>, word: &str, kind: Kind, names: Vec<&str>| {
        v.extend(names.into_iter().map(|n| (format!("{word}.{n}"), kind)));
    };
    coll(
        &mut v,
        "heaters",
        Kind::Heater,
        cfg.heaters.iter().map(|h| h.name.as_str()).collect(),
    );
    coll(
        &mut v,
        "fans",
        Kind::Fan,
        cfg.fans.iter().map(|f| f.name.as_str()).collect(),
    );
    coll(
        &mut v,
        "sensors",
        Kind::Sensor,
        cfg.sensors.iter().map(|s| s.name.as_str()).collect(),
    );
    coll(
        &mut v,
        "leds",
        Kind::Led,
        cfg.leds
            .iter()
            .map(|l| l.name.as_str())
            .chain(cfg.neopixels.iter().map(|n| n.name.as_str()))
            .collect(),
    );
    coll(
        &mut v,
        "devices",
        Kind::Device,
        cfg.devices.iter().map(|d| d.name.as_str()).collect(),
    );
    coll(
        &mut v,
        "steppers",
        Kind::Stepper,
        cfg.steppers.iter().map(|s| s.name.as_str()).collect(),
    );
    let probes = crate::capabilities::probes(cfg);
    coll(
        &mut v,
        "probes",
        Kind::Probe,
        probes.iter().map(|p| p.name.as_str()).collect(),
    );
    coll(
        &mut v,
        "accelerometers",
        Kind::Accelerometer,
        cfg.accelerometers.iter().map(|a| a.name.as_str()).collect(),
    );
    v.push(("job".into(), Kind::Job));
    v.push(("last_job".into(), Kind::JobReport));
    v.push(("files".into(), Kind::Files));
    v.push(("mesh".into(), Kind::Mesh));
    if cfg.eddy_probe.is_some() {
        v.push(("calibration.eddy".into(), Kind::EddyCalibration));
    }
    v.push(("sim".into(), Kind::Sim));
    // As the daemon publishes them: a plugin with stages or fields.
    let shown = |p: &&crate::plugin::PluginConfig| {
        !p.manifest.stages.is_empty() || p.manifest.object.is_some()
    };
    let plugins = cfg.plugins.iter().filter(shown);
    v.extend(plugins.map(|p| (format!("ext.{}", p.name), Kind::Plugin)));
    v
}

/// The macro type of a schema leaf type (`number`, `integer`, `boolean`,
/// `string`); `None` for a structure or an array, which are not macro
/// values.
pub fn leaf_type(schema_type: &str) -> Option<Type> {
    match schema_type {
        "number" | "integer" => Some(Type::Number),
        "boolean" => Some(Type::Bool),
        "string" => Some(Type::Str),
        _ => None,
    }
}

/// The leaves of `kind` a macro can read (`printer.<id>.<leaf>`), in
/// schema order.
pub fn macro_leaves(kind: Kind) -> Vec<&'static str> {
    objects::kind_schema(kind)
        .fields
        .iter()
        .filter(|f| leaf_type(&f.ty).is_some())
        .map(|f| f.path.as_str())
        .collect()
}

/// The derived homed names a macro may read beside the schema's per-axis
/// leaves: `all`, and the pair shortcuts. `printer.homed.<leaf>` (every
/// leaf: x, y, z, the pairs, all) is the short form of
/// `printer.toolhead.homed.<leaf>`; the pair shortcuts also work under the
/// toolhead, and under each toolhead's id (`toolheads.t<n>`).
fn homed_derived(cfg: &PrinterConfig, p: &[&str]) -> Option<(String, String)> {
    let (id, leaf) = match p {
        ["toolhead", "homed", leaf] => ("toolhead".to_string(), *leaf),
        ["toolheads", t, "homed", leaf] => {
            let id = format!("toolheads.{t}");
            object_ids(cfg)
                .iter()
                .any(|(i, _)| *i == id)
                .then_some(())?;
            (id, *leaf)
        }
        ["homed", leaf] => ("homed".to_string(), *leaf),
        _ => return None,
    };
    // The single axes are schema leaves under the toolhead; only the
    // short form needs them here.
    let ok = match leaf {
        "all" | "xy" | "xz" | "yz" => true,
        "x" | "y" | "z" => id == "homed",
        _ => false,
    };
    if !ok {
        return None;
    }
    let path = if id == "homed" {
        leaf.to_string()
    } else {
        format!("homed.{leaf}")
    };
    Some((id, path))
}

/// `printer.job.objects` names, which the job's file supplies and which
/// are not schema leaves (a list): `count`, `all.<x|y|z>.<min|max|center>`
/// and `<index>.<x|y|z>.<min|max|center>` (`docs/user/12-macros.md`).
fn job_objects(p: &[&str]) -> Option<Result<String, String>> {
    if !matches!(p, ["job", "objects", ..]) {
        return None;
    }
    let path = match p {
        ["job", "objects", "count"] => "objects.count".to_string(),
        [
            "job",
            "objects",
            "all",
            a @ ("x" | "y" | "z"),
            e @ ("min" | "max" | "center"),
        ] => {
            format!("objects.all.{a}.{e}")
        }
        [
            "job",
            "objects",
            i,
            a @ ("x" | "y" | "z"),
            e @ ("min" | "max" | "center"),
        ] if i.parse::<usize>().is_ok() => {
            format!("objects.{i}.{a}.{e}")
        }
        _ => {
            return Some(Err(format!(
                "unknown printer name `printer.{}`: read `printer.job.objects.count`, `printer.job.objects.all.<x|y|z>.<min|max|center>` or `printer.job.objects.<index>.<x|y|z>.<min|max|center>`",
                p.join(".")
            )));
        }
    };
    Some(Ok(path))
}

/// Resolve `printer.<p>` through the object model's schema
/// (`docs/dev/09-host.md`, "The object model"): the longest object id `p` starts with, then a leaf of
/// its kind. `config.axes.*` and `config.kinematics.*` are folded to
/// constants (the config is fixed for the macro's life), and so are a
/// heater's limits and a toolhead's diameters: what a parameter's
/// `min`/`max` may read ([`compile_bound`]).
fn resolve_state(cfg: &PrinterConfig, p: &[&str]) -> Result<(Expr, Type), String> {
    let full = if p.is_empty() {
        "printer".to_string()
    } else {
        format!("printer.{}", p.join("."))
    };
    let unknown = |why: String| format!("unknown printer name `{full}`: {why}");
    if p.first() == Some(&"ext") {
        return match p {
            [_, name, key] => {
                // A plugin whose manifest declares an `object`: its fields,
                // typed. Otherwise (no object, or an extension the config
                // does not name) any key, read as text.
                let fields = cfg
                    .plugins
                    .iter()
                    .find(|x| x.name == *name)
                    .and_then(|x| x.manifest.object.as_ref());
                let ty = match fields {
                    None => Type::Str,
                    Some(fs) => match fs.iter().find(|f| f.name == *key) {
                        Some(f) => f.ty,
                        None => {
                            let names: Vec<String> = fs.iter().map(|f| f.name.clone()).collect();
                            return Err(unknown(format!(
                                "plugin {name} declares no field `{key}`{} (fields: {})",
                                dym(key, &names),
                                if names.is_empty() {
                                    "none".into()
                                } else {
                                    names.join(", ")
                                }
                            )));
                        }
                    },
                };
                Ok((
                    Expr::State(StateRef::Ext {
                        name: (*name).into(),
                        key: (*key).into(),
                        ty,
                    }),
                    ty,
                ))
            }
            _ => Err(unknown(
                "an extension's value is `printer.ext.<extension>.<key>`".into(),
            )),
        };
    }
    if let Some((id, path)) = homed_derived(cfg, p) {
        return Ok((
            Expr::State(StateRef::Field {
                id,
                kind: Kind::Toolhead,
                path,
            }),
            Type::Bool,
        ));
    }
    if let Some(path) = job_objects(p) {
        return path.map(|path| {
            (
                Expr::State(StateRef::Field {
                    id: "job".into(),
                    kind: Kind::Job,
                    path,
                }),
                Type::Number,
            )
        });
    }
    let ids = object_ids(cfg);
    let segs = |id: &str| id.split('.').count();
    let found = ids
        .iter()
        .filter(|(id, _)| {
            let n = segs(id);
            p.len() >= n && p[..n].join(".") == *id
        })
        .max_by_key(|(id, _)| segs(id));
    let Some((id, kind)) = found else {
        return Err(no_object(&ids, p, &full));
    };
    let rest = &p[segs(id)..];
    let leaves = macro_leaves(*kind);
    if rest.is_empty() {
        return Err(unknown(format!(
            "`{id}` is an object; read one of its fields ({})",
            leaves.join(", ")
        )));
    }
    let path = rest.join(".");
    let schema = objects::kind_schema(*kind);
    let Some(f) = schema.fields.iter().find(|f| f.path == path) else {
        let names: Vec<String> = leaves.iter().map(|l| (*l).to_string()).collect();
        return Err(unknown(format!(
            "{} `{id}` has no field `{path}`{} (fields: {}; `ks model get {id}` or the API's `objects.schema` shows them)",
            kind.name(),
            dym(&path, &names),
            leaves.join(", ")
        )));
    };
    let Some(ty) = leaf_type(&f.ty) else {
        let members: Vec<&str> = leaves
            .iter()
            .filter_map(|l| l.strip_prefix(path.as_str())?.strip_prefix('.'))
            .collect();
        return Err(if members.is_empty() {
            format!("`{full}` is an {}, not a value a macro can read", f.ty)
        } else {
            format!(
                "`{full}` is a structure; read one of its members ({})",
                members.join(", ")
            )
        });
    };
    match (*kind, rest) {
        (
            Kind::Config,
            [
                "kinematics",
                f @ ("max_velocity" | "max_accel" | "square_corner_velocity"),
            ],
        ) => {
            let k = &cfg.kinematics;
            let v = match *f {
                "max_velocity" => k.max_velocity,
                "max_accel" => k.max_accel,
                _ => k.square_corner_velocity,
            };
            return Ok((Expr::Const(Value::Number(Num::from_f64(v)?)), Type::Number));
        }
        (Kind::Config, ["axes", a, f @ ("min" | "max")]) => {
            let ax = cfg.axes.iter().find(|x| x.axis.name() == *a);
            let ax = ax.ok_or_else(|| format!("`{full}`: no axis `{a}`"))?;
            let v = if *f == "min" { ax.min } else { ax.max };
            return Ok((Expr::Const(Value::Number(Num::from_f64(v)?)), Type::Number));
        }
        (Kind::Toolhead, ["filament_diameter" | "nozzle_diameter"])
            if cfg
                .toolhead_of_id(id)
                .and_then(|t| t.extruder.as_ref())
                .is_none() =>
        {
            return Err(match cfg.toolhead_of_id(id) {
                Some(t) => format!("`{full}`: toolhead `{}` has no extruder", t.name),
                None => format!("`{full}`: this config has no extruder"),
            });
        }
        // `printer.toolhead` is the active toolhead: fixed only when there
        // is one.
        (Kind::Toolhead, [f @ ("filament_diameter" | "nozzle_diameter")])
            if id != objects::TOOLHEAD_VIEW || cfg.toolheads.len() == 1 =>
        {
            if let Some(x) = cfg.toolhead_of_id(id).and_then(|t| t.extruder.as_ref()) {
                let v = if *f == "filament_diameter" {
                    x.filament_diameter
                } else {
                    x.nozzle_diameter
                };
                return Ok((Expr::Const(Value::Number(Num::from_f64(v)?)), Type::Number));
            }
        }
        (Kind::Heater, [f @ ("max_target" | "min_extrude_temp")]) => {
            let h = cfg
                .heaters
                .iter()
                .find(|h| id.strip_prefix("heaters.") == Some(h.name.as_str()));
            let v = h.and_then(|h| match *f {
                "max_target" => Some(h.max_target),
                _ => h.min_extrude_temp,
            });
            // Without one it has no value, as in the object model.
            if let Some(v) = v {
                return Ok((Expr::Const(Value::Number(Num::from_f64(v)?)), Type::Number));
            }
        }
        (Kind::Toolhead, ["name"]) if cfg.toolhead_of_id(id).is_none() => {
            return Err(if id == objects::TOOLHEAD_VIEW {
                format!("`{full}`: this config declares no toolhead")
            } else {
                format!("`{full}`: this config declares no toolhead with tool 0")
            });
        }
        _ => {}
    }
    Ok((
        Expr::State(StateRef::Field {
            id: id.clone(),
            kind: *kind,
            path,
        }),
        ty,
    ))
}

/// Why `printer.<p>` names no object of this config, and what exists.
fn no_object(ids: &[(String, Kind)], p: &[&str], full: &str) -> String {
    let Some(head) = p.first() else {
        return format!(
            "unknown printer name `{full}`: name an object's field (`printer.<object>.<field>`)"
        );
    };
    if objects::COLLECTIONS.contains(head) {
        let names: Vec<&str> = ids
            .iter()
            .filter_map(|(id, _)| id.strip_prefix(head)?.strip_prefix('.'))
            .collect();
        let list = if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        };
        let one = head.strip_suffix('s').unwrap_or(head);
        return match p.get(1) {
            Some(n) => format!("`{full}`: no {one} named `{n}` ({head}: {list})"),
            None => format!("`{full}` is a collection; name one of its {head} ({list})"),
        };
    }
    if let Some(s) = objects::SINGLETONS
        .iter()
        .find(|s| s.split('.').next() == Some(head))
    {
        return format!("unknown printer name `{full}`: this config has no `{s}`");
    }
    // What exists: the singletons, and each collection with its names.
    let mut list: Vec<String> = Vec::new();
    for (id, _) in ids {
        match objects::COLLECTIONS
            .iter()
            .find(|c| id.strip_prefix(**c).is_some_and(|r| r.starts_with('.')))
        {
            Some(c) => {
                let w = format!("{c}.<name>");
                if !list.contains(&w) {
                    list.push(w);
                }
            }
            None => list.push(id.clone()),
        }
    }
    list.retain(|w| !w.starts_with("ext."));
    list.push("ext.<extension>".into());
    let names: Vec<String> = ids.iter().map(|(i, _)| i.clone()).collect();
    format!(
        "unknown printer name `{full}`{} (objects: {}; `ks model list` or the API's `objects.list` lists them)",
        dym(head, &names),
        list.join(", ")
    )
}

/// The new name of a macro state name renamed to the object model's path
/// (`docs/dev/09-host.md`, "The object model"), for the load error;
/// there are no aliases. Only the old leaves that were built map; `None`
/// for anything else, which gets the "unknown printer name" error.
fn renamed(p: &[&str]) -> Option<String> {
    let new = match p {
        ["position", a] if axis_of(a, true).is_some() => format!("toolhead.position.{a}"),
        ["now", "position", a] if axis_of(a, false).is_some() => {
            format!("toolhead.live_position.{a}")
        }
        ["state"] => "machine.state".into(),
        [
            "toolhead",
            f @ ("velocity" | "accel" | "square_corner_velocity"),
        ] => format!("motion.{f}"),
        ["last_move", "cruise"] => "motion.last_move.cruise".into(),
        [
            "config",
            "extruder",
            f @ ("filament_diameter" | "nozzle_diameter"),
        ] => format!("toolhead.{f}"),
        _ => return None,
    };
    Some(format!("printer.{new}"))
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

type At<T> = Result<T, (usize, String)>;

/// Parse the expression `src` that starts at char `at` of the line.
fn parse_at(src: &str, at: usize, scope: &dyn Scope) -> At<(Expr, Type)> {
    expr::parse(src, scope).map_err(|ExprError { at: a, msg }| (at + a, msg))
}

/// Atoms without leading and trailing whitespace.
fn trim(mut a: &[line::Atom]) -> &[line::Atom] {
    let ws = |x: &line::Atom| matches!(x.a, line::A::Lit(c) if c.is_whitespace());
    while a.first().is_some_and(ws) {
        a = &a[1..];
    }
    while a.last().is_some_and(ws) {
        a = &a[..a.len() - 1];
    }
    a
}

/// Text atoms and expressions as a [`Template`]; with `classic`, a `*`
/// outside braces is an error (it would start a checksum). A quoted value
/// keeps its quotes and escapes (the line as written).
fn template(atoms: &[line::Atom], scope: &dyn Scope, classic: bool) -> At<Template> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut inq = false;
    for a in atoms {
        match &a.a {
            line::A::Expr(src) => {
                let (e, _) = parse_at(src, a.at + 1, scope)?;
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                parts.push(if inq {
                    Part::QuotedExpr(e)
                } else {
                    Part::Expr(e)
                });
            }
            line::A::Lit('*') if classic => return Err((a.at, line::STAR.into())),
            line::A::Esc(c @ ('"' | '\\')) if inq => {
                text.push('\\');
                text.push(*c);
            }
            line::A::Lit(c) | line::A::Esc(c) => text.push(*c),
            line::A::Open | line::A::Close => {
                inq = a.a == line::A::Open;
                text.push('"');
            }
        }
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    Ok(Template(parts))
}

/// Text and expressions as one string expression, each expression
/// written as `ECHO` writes it.
fn piece_expr(pieces: &[line::Piece], scope: &dyn Scope) -> At<Expr> {
    let mut parts = Vec::new();
    for p in pieces {
        parts.push(match p {
            line::Piece::Text(t) => Expr::Const(Value::Str(t.clone())),
            line::Piece::Expr(src, at) => parse_at(src, *at, scope)?.0,
        });
    }
    Ok(match parts.len() {
        0 => Expr::Const(Value::Str(String::new())),
        1 if matches!(parts[0], Expr::Const(Value::Str(_))) => parts.remove(0),
        _ => Expr::Concat(parts),
    })
}

/// A string default with braces (`"w {x} {{y}}"`): its template. Errors
/// carry the char offset in `s`.
fn str_template(s: &str, scope: &dyn Scope) -> At<Expr> {
    let cs: Vec<char> = s.chars().collect();
    let mut pieces: Vec<line::Piece> = Vec::new();
    for (i, t) in braces::tokens(s)? {
        match t {
            braces::Tok::Expr { start, end } => {
                pieces.push(line::Piece::Expr(cs[start..end].iter().collect(), i + 1));
            }
            braces::Tok::Lit { c, .. } => match pieces.last_mut() {
                Some(line::Piece::Text(x)) => x.push(c),
                _ => pieces.push(line::Piece::Text(c.to_string())),
            },
        }
    }
    piece_expr(&pieces, scope)
}

/// A compiled argument from a word of a body line.
fn arg_t(w: &line::Word, scope: &dyn Scope) -> At<ArgT> {
    let value = if w.quoted {
        ValueT::Quoted(piece_expr(&w.value, scope)?)
    } else {
        match w.value.as_slice() {
            [] => ValueT::Text(String::new()),
            [line::Piece::Text(t)] => ValueT::Text(t.clone()),
            [line::Piece::Expr(src, at)] => match parse_at(src, *at, scope)?.0 {
                Expr::Args if w.key.is_none() => ValueT::Args,
                e => ValueT::Expr(e),
            },
            ps => ValueT::Mixed(piece_expr(ps, scope)?),
        }
    };
    Ok(ArgT {
        key: w.key.clone(),
        value,
    })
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
/// `cfg.macros.renamed` is already set ([`stack`]).
pub(crate) fn compile(
    raws: &[RawMacro],
    cfg: &PrinterConfig,
) -> Result<Vec<Arc<MacroDef>>, Vec<Diagnostic>> {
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
                let previous = raws
                    .iter()
                    .find(|m| m.name == d.name)
                    .and_then(|m| m.rename_previous.as_ref());
                errors.push(
                    d.origin.diag(
                        format!("macro {} calls itself: {}", d.name, path.join(" -> ")),
                        Some(match previous {
                            Some((new, _)) => format!(
                                "call the {} this macro overrides by its new name, `{new}`",
                                d.name
                            ),
                            None => {
                                "macros may call other macros, never back into one already running"
                                    .into()
                            }
                        }),
                    ),
                );
            }
        }
    }
    if errors.is_empty() {
        Ok(defs.into_iter().map(Arc::new).collect())
    } else {
        Err(errors)
    }
}

/// Whether an expression of the body names [`ARGS`].
fn uses_args(m: &RawMacro) -> bool {
    m.body.lines().any(|l| {
        let cs: Vec<char> = l.chars().collect();
        // Quoted values or not, whichever the line's word makes of them.
        [true, false].into_iter().any(|quoting| {
            line::atoms(&cs, 0, true, quoting)
                .unwrap_or_default()
                .iter()
                .any(|a| match &a.a {
                    line::A::Expr(e) => e
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                        .any(|w| w == ARGS),
                    _ => false,
                })
        })
    })
}

/// The config's macros in the order they are written, each
/// [`RENAME_PREVIOUS`] applied: what has the name at that point gets the
/// new one, a macro under its new name, a built-in command in the returned
/// list. A macro that uses `{args}` takes the parameters of the macro it
/// overrides after its own.
#[allow(clippy::type_complexity)]
pub(crate) fn stack(
    raws: Vec<RawMacro>,
    cfg: &PrinterConfig,
) -> Result<(Vec<RawMacro>, Vec<(String, &'static str)>), Vec<Diagnostic>> {
    let mut errors = Vec::new();
    let mut out: Vec<RawMacro> = Vec::new();
    let mut renamed: Vec<(String, &'static str)> = Vec::new();
    for mut m in raws {
        let Some((new, at)) = m.rename_previous.clone() else {
            out.push(m);
            continue;
        };
        let name = m.name.clone();
        let own = m.params.len();
        // Any other name in the config: `namespace_errors`.
        let taken = if HARMLESS_EXTENDED.contains(&new.as_str()) {
            Some("a command that is skipped as harmless".to_string())
        } else {
            cfg.plugin_command(&new)
                .map(|(p, _)| format!("a command of plugin {}", p.name))
        };
        if let Some(why) = taken {
            errors.push(at.diag(
                format!("macro {name}: {RENAME_PREVIOUS}=\"{new}\" is the name of {why}"),
                Some("choose a name nothing else has".into()),
            ));
            continue;
        }
        let any;
        if let Some(p) = out.iter_mut().find(|o| o.name == name) {
            for q in &p.params {
                if !m.params.iter().any(|x| x.name == q.name) {
                    m.params.push(q.clone());
                }
            }
            any = p.rest.is_some_and(|r| r.any);
            p.name = new;
            // Its caller lists it now.
            p.visible = false;
        } else if let Some(b) = BUILTIN_COMMANDS.iter().find(|b| **b == name) {
            renamed.push((new, b));
            any = true;
        } else {
            let why = if HARMLESS_EXTENDED.contains(&name.as_str()) {
                format!("{name} is skipped as harmless: remove `{RENAME_PREVIOUS}`")
            } else if let Some((p, _)) = cfg.plugin_command(&name) {
                format!(
                    "{name} is a command of plugin {}: a macro cannot override it",
                    p.name
                )
            } else {
                "a macro overrides one written before it, in an included file or above it in the same file, or a built-in command".into()
            };
            errors.push(at.diag(
                format!("macro {name}: {RENAME_PREVIOUS} has nothing to rename: there is no {name} before this one"),
                Some(why),
            ));
            continue;
        }
        if uses_args(&m) {
            m.rest = Some(Rest { own, any });
        } else {
            m.params.truncate(own);
        }
        out.push(m);
    }
    if errors.is_empty() {
        Ok((out, renamed))
    } else {
        Err(errors)
    }
}

/// The plugins' commands: their parameters compiled (as a macro's), and
/// their names against the macros and each other. A macro and a plugin
/// command, or two plugins' commands, with one name are a load error
/// (the
/// manifests are read with the config, so neither shadows the other
/// unseen).
pub(crate) fn compile_plugins(
    raws: &[RawMacro],
    cfg: &mut PrinterConfig,
) -> Result<(), Vec<Diagnostic>> {
    let mut errors = Vec::new();
    let mut compiled = Vec::new();
    let mut seen: Vec<(&str, &str, &Origin)> = Vec::new();
    for p in &cfg.plugins {
        let mut v = Vec::new();
        for c in &p.manifest.commands {
            let who = format!("command {} of plugin {}", c.name, p.name);
            v.push(compile_params(&who, &c.raw, cfg, &mut errors));
            if let Some(m) = raws.iter().find(|m| m.name == c.name) {
                errors.push(m.origin.diag(
                    format!(
                        "macro {} has the name of a command of plugin {} ({})",
                        m.name, p.name, c.origin
                    ),
                    Some(
                        "a macro and a plugin command cannot share a name; rename the macro".into(),
                    ),
                ));
            }
            if let Some((_, q, o)) = seen.iter().find(|(n, ..)| *n == c.name) {
                errors.push(p.origin.diag(
                    format!(
                        "plugin {}: command {} is also a command of plugin {q} ({o})",
                        p.name, c.name
                    ),
                    Some("two plugins cannot declare one command; name only one of them".into()),
                ));
            }
            seen.push((&c.name, &p.name, &c.origin));
        }
        compiled.push(v);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    for (p, v) in cfg.plugins.iter_mut().zip(compiled) {
        for (c, params) in p.manifest.commands.iter_mut().zip(v) {
            c.params = params;
        }
    }
    Ok(())
}

/// The commands a body names, written out: extended words, and the
/// numbered commands of its classic lines.
fn calls(d: &MacroDef) -> impl Iterator<Item = String> {
    d.steps.iter().filter_map(|s| match &s.kind {
        StepKind::Call(CallStep {
            word: WordT::Named(n),
            ..
        }) => Some(n.clone()),
        StepKind::Command(t) => match t.0.as_slice() {
            // An expression may go on with the number (`G2{n}`).
            [Part::Text(t), more @ ..] => line::classic_name(t)
                .filter(|(_, rest)| more.is_empty() || !rest.is_empty())
                .map(|(n, _)| n),
            _ => None,
        },
        _ => None,
    })
}

fn cycle_from(name: &str, defs: &[MacroDef], path: &mut Vec<String>) -> Option<Vec<String>> {
    let d = defs.iter().find(|d| d.name == name)?;
    for c in calls(d) {
        if path.first() == Some(&c) {
            let mut p = path.clone();
            p.push(c);
            return Some(p);
        }
        if path.contains(&c) || path.len() > defs.len() {
            continue;
        }
        path.push(c.clone());
        if let Some(p) = cycle_from(&c, defs, path) {
            return Some(p);
        }
        path.pop();
    }
    None
}

/// What a bound reads: nothing but the constants [`resolve_state`] folds.
struct ConfigOnly;

impl Env for ConfigOnly {
    // `compile_bound` parses with no parameters or locals in scope.
    fn param(&self, _: usize) -> Value {
        Value::Bool(false)
    }
    fn local(&self, _: usize) -> Option<Value> {
        None
    }
    fn state(&self, r: &StateRef) -> Result<Value, String> {
        Err(match r {
            StateRef::Field {
                kind: Kind::Heater,
                path,
                ..
            } if path == "min_extrude_temp" => {
                format!("`{}` has no value: no extruder uses this heater", r.name())
            }
            _ => format!("the config does not fix `{}`", r.name()),
        })
    }
}

/// A parameter's `min` or `max` (`what`, for messages) as the number it is
/// for this config. `Err`: reported.
fn compile_bound(
    what: &str,
    raw: Option<&RawBound>,
    cfg: &PrinterConfig,
    errors: &mut Vec<Diagnostic>,
) -> Result<Option<Num>, ()> {
    let (src, at) = match raw {
        None => return Ok(None),
        Some(RawBound::Value(x)) => return Ok(Some(*x)),
        Some(RawBound::Expr(src, at)) => (src, at),
    };
    let scope = Names {
        cfg,
        params: &[],
        locals: &[],
        args: false,
    };
    let v = expr::parse(src, &scope)
        .map_err(|e| e.msg)
        .and_then(|(e, t)| match t {
            Type::Number => e.eval(&ConfigOnly),
            t => Err(format!("a {}, not a number", t.name())),
        });
    let msg = match v {
        Ok(Value::Number(x)) => return Ok(Some(x)),
        Ok(v) => format!("a {}, not a number", v.ty().name()),
        Err(m) => m,
    };
    errors.push(at.diag(
        format!("{what}: {msg}"),
        Some("a bound is evaluated once, when the config loads: it may read `printer.config.axes.*`, `printer.config.kinematics.*`, a heater's `max_target` and `min_extrude_temp`, and `printer.toolheads.t<n>.nozzle_diameter` and `.filament_diameter`".into()),
    ));
    Err(())
}

/// The parameters of a macro or plugin command (`who`, for messages):
/// their defaults compiled (printer names only), their bounds evaluated.
pub(crate) fn compile_params(
    who: &str,
    raw: &[RawParam],
    cfg: &PrinterConfig,
    errors: &mut Vec<Diagnostic>,
) -> Vec<ParamDef> {
    let mut params = Vec::new();
    for p in raw {
        let default = match &p.default {
            None => None,
            Some(RawDefault::Value(v)) => Some(Expr::Const(v.clone())),
            Some(RawDefault::Template(..)) => None,
            Some(RawDefault::Expr(src, at)) => {
                let scope = Names {
                    cfg,
                    params: &[],
                    locals: &[],
                    args: false,
                };
                match expr::parse(src, &scope) {
                    Ok((e, t)) if t == p.ty => Some(e),
                    Ok((_, t)) => {
                        errors.push(at.diag(
                            format!(
                                "{who}: the default of {} is a {}, the parameter a {}",
                                p.name,
                                t.name(),
                                p.ty.name()
                            ),
                            None,
                        ));
                        None
                    }
                    Err(ExprError { msg, .. }) => {
                        errors.push(at.diag(
                            format!("{who}: default of {}: {msg}", p.name),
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
                    args: false,
                };
                match str_template(src, &scope) {
                    Ok(e) => Some(e),
                    Err((_, msg)) => {
                        errors.push(at.diag(
                            format!("{who}: default of {}: {msg}", p.name),
                            Some("a default expression may read `printer.` names only".into()),
                        ));
                        None
                    }
                }
            }
            _ => default,
        };
        let mut bound = |k: &str, b: &Option<RawBound>| {
            compile_bound(
                &format!("{who}: {k} of {}", p.name),
                b.as_ref(),
                cfg,
                errors,
            )
        };
        let (min, max) = (bound("min", &p.min), bound("max", &p.max));
        let (min, max) = (min.unwrap_or(None), max.unwrap_or(None));
        if let (Some(a), Some(b)) = (min, max)
            && a > b
        {
            errors.push(p.origin.diag(
                format!("{who}: parameter `{}`: min {a} is above max {b}", p.name),
                None,
            ));
        } else if let Some(RawDefault::Value(Value::Number(x))) = &p.default
            && (min.is_some_and(|a| *x < a) || max.is_some_and(|b| *x > b))
        {
            errors.push(p.origin.diag(
                format!(
                    "{who}: parameter `{}`: the default {x} is outside min/max ({} to {})",
                    p.name,
                    min.map_or("any".into(), |a| a.text()),
                    max.map_or("any".into(), |b| b.text()),
                ),
                None,
            ));
        }
        params.push(ParamDef {
            name: p.name.clone(),
            ty: p.ty,
            default,
            default_text: p.default.as_ref().map(|d| match d {
                RawDefault::Value(v) => v.render(),
                RawDefault::Expr(src, _) => format!("{{{src}}}"),
                RawDefault::Template(src, _) => src.clone(),
            }),
            min,
            max,
            description: p.description.clone(),
        });
    }
    params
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
    // The parameters `{args}` takes from the overridden macro are reported
    // there.
    let own = m.rest.map_or(m.params.len(), |r| r.own);
    let (own, taken) = m.params.split_at(own.min(m.params.len()));
    let who = format!("macro {}", m.name);
    let mut params = compile_params(&who, own, cfg, cx.errors);
    params.extend(compile_params(&who, taken, cfg, &mut Vec::new()));
    let src_lines: Option<Vec<&str>> = m.body_src.as_deref().map(|s| s.lines().collect());
    let mut locals: Vec<(String, Type)> = Vec::new();
    let mut steps: Vec<Step> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    // A plugin's command is called like a macro: `NAME=1` glued is a
    // call too, and its arguments are lexed and checked the same way.
    let names = |n: &str| match cfg.macros.builtin(n) {
        Some(b) => Some(Named::Renamed(b)),
        None => (all.iter().any(|x| x.name == n) || cfg.plugin_command(n).is_some())
            .then_some(Named::Macro),
    };
    // A one-line body: where in its source line the next body line's text
    // is looked for (after the opening quote, then after the last match).
    let mut from = m.body_one_line;
    for (i, raw) in m.body.lines().enumerate() {
        let line = if from.is_some() {
            m.body_line
        } else {
            m.body_line + i
        };
        // The column of the body line's first character in the file (the
        // KDL string's indentation was removed).
        let indent = src_lines
            .as_ref()
            .and_then(|ls| ls.get(line - 1))
            .and_then(|sl| {
                let body = raw.trim_start();
                let lead = raw.chars().count() - body.chars().count();
                let start = from.unwrap_or(0).min(sl.len());
                let found = if body.is_empty() {
                    None
                } else {
                    sl.get(start..)
                        .and_then(|t| t.find(body))
                        .map(|k| start + k)
                };
                match (found, from.is_some()) {
                    (Some(at), _) => {
                        if from.is_some() {
                            from = Some(at + body.len());
                        }
                        Some(sl[..at].chars().count().saturating_sub(lead))
                    }
                    // Not found as written (an escape in the source): the
                    // string's start.
                    (None, true) => sl.get(..start).map(|t| t.chars().count()),
                    (None, false) => (body.is_empty()).then_some(0),
                }
            })
            .unwrap_or(0);
        let cs: Vec<char> = raw.chars().collect();
        macro_rules! scope {
            () => {
                Names {
                    cfg,
                    params: &m.params,
                    locals: &locals,
                    args: m.rest.is_some(),
                }
            };
        }
        let here = steps.len();
        let r: At<Option<StepKind>> = (|| {
            let h = line::head(&cs, true)?;
            let class = line::classify(&h.lead, h.next, &names);
            let word_col = h.word_at;
            // A control word or directive right before a brace
            // (`ECHO{x}`) is that word; the brace starts its text.
            let from = match class {
                line::Class::Control(_) | line::Class::Directive(_) => h.word_at + h.lead.len(),
                _ => h.end,
            };
            let rest = line::atoms(&cs, from, true, class.quoting())?;
            let named = match &class {
                line::Class::Macro(n) | line::Class::Extended(n) => Some(n.clone()),
                _ => None,
            };
            let takes_word = match &class {
                // Under the name `rename-previous` gave it too.
                line::Class::Extended(n) => {
                    cfg.macros.builtin(n).unwrap_or(n.as_str()) == "HOME_AXIS"
                }
                // `{args}` over a built-in: any argument, which the command
                // checks when it gets it.
                line::Class::Macro(n) => all
                    .iter()
                    .any(|x| x.name == *n && x.rest.is_some_and(|r| r.any)),
                _ => false,
            };
            let call = |word: WordT, scope: &dyn Scope| -> At<Option<StepKind>> {
                // A lexing error points past the word (where the
                // arguments start).
                let ws = line::words(&rest, true).map_err(|(_, m)| (h.end, m))?;
                // A macro or a built-in takes `KEY=VALUE` only, but for
                // `takes_word`; a computed word may turn out to take text,
                // a harmless word is skipped.
                let is_args = |w: &line::Word| {
                    m.rest.is_some()
                        && matches!(w.value.as_slice(), [line::Piece::Expr(e, _)] if e.trim() == ARGS)
                };
                if !takes_word
                    && let Some(n) = &named
                    && let Some(w) = ws.iter().find(|w| w.key.is_none() && !is_args(w))
                {
                    let src = w.value.iter().map(|p| match p {
                        line::Piece::Text(t) => t.clone(),
                        line::Piece::Expr(e, _) => format!("{{{e}}}"),
                    });
                    return Err((
                        w.at,
                        format!("{n}: `{}` is not KEY=VALUE", src.collect::<String>()),
                    ));
                }
                let args = ws.iter().map(|w| arg_t(w, scope)).collect::<At<Vec<_>>>()?;
                Ok(Some(StepKind::Call(CallStep { word, args })))
            };
            match class {
                line::Class::Classic => {
                    // An extended-style word not followed by a space or a
                    // comment (`FOO=1`): still a word to check.
                    if h.next == line::Next::Other
                        && !h.lead.is_empty()
                        && !number_form(&h.lead)
                        && !known(&h.lead.to_ascii_uppercase())
                    {
                        return Err(unknown_command(&h.lead, all, cfg, word_col));
                    }
                    // From the command word on, without a line number.
                    let at = line::atoms(&cs, h.word_at, true, false)?;
                    let at = trim(&at);
                    if at.is_empty() {
                        return Ok(None);
                    }
                    Ok(Some(StepKind::Command(template(at, &scope!(), true)?)))
                }
                line::Class::Directive(d) => {
                    let t = trim(&rest);
                    if d == "PROGRESS" {
                        let usage = "PROGRESS takes `{fraction}` (0 to 1) and then text";
                        let Some(line::Atom {
                            at,
                            a: line::A::Expr(src),
                        }) = t.first()
                        else {
                            return Err((t.first().map_or(h.end, |a| a.at), usage.into()));
                        };
                        let (f, ty) = parse_at(src, at + 1, &scope!())?;
                        if ty != Type::Number {
                            return Err((
                                *at,
                                format!(
                                    "PROGRESS needs a number expression, this is a {}",
                                    ty.name()
                                ),
                            ));
                        }
                        let tl = template(trim(&t[1..]), &scope!(), false)?;
                        return Ok(Some(StepKind::Progress(f, tl)));
                    }
                    let tl = template(t, &scope!(), false)?;
                    Ok(Some(if d == "ECHO" {
                        StepKind::Echo(tl)
                    } else {
                        StepKind::Abort(tl)
                    }))
                }
                line::Class::Control(c) => {
                    let t = trim(&rest);
                    let after = t.first().map_or(h.end, |a| a.at);
                    match c.as_str() {
                        "IF" | "ELSEIF" | "WHILE" => {
                            let cond = match t {
                                [
                                    line::Atom {
                                        at,
                                        a: line::A::Expr(src),
                                    },
                                ] => {
                                    let (e, ty) = parse_at(src, at + 1, &scope!())?;
                                    if ty != Type::Bool {
                                        return Err((
                                            *at,
                                            format!(
                                                "{c} needs a bool expression, this is a {}",
                                                ty.name()
                                            ),
                                        ));
                                    }
                                    e
                                }
                                _ => {
                                    return Err((
                                        h.end,
                                        format!(
                                            "{c} takes one `{{expression}}`, found `{}`",
                                            line::show(t)
                                        ),
                                    ));
                                }
                            };
                            match c.as_str() {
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
                                        return Err((word_col, "ELSEIF without an open IF".into()));
                                    };
                                    if *seen_else {
                                        return Err((word_col, "ELSEIF after ELSE".into()));
                                    }
                                    // The branch before ends with a jump to END;
                                    // the open IF goes to this ELSEIF's test.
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
                        "ELSE" | "END" if !t.is_empty() => Err((
                            after,
                            format!("{c} takes nothing after it, found `{}`", line::show(t)),
                        )),
                        "ELSE" => {
                            let Some(Block::If {
                                open_if,
                                jumps,
                                seen_else,
                                ..
                            }) = blocks.last_mut()
                            else {
                                return Err((word_col, "ELSE without an open IF".into()));
                            };
                            if *seen_else {
                                return Err((word_col, "a second ELSE".into()));
                            }
                            *seen_else = true;
                            jumps.push(here);
                            if let Some(o) = open_if.take() {
                                set_else(&mut steps, o, here + 1);
                            }
                            Ok(Some(StepKind::Jump(0)))
                        }
                        "END" => match blocks.pop() {
                            None => Err((word_col, "END without an open IF or WHILE".into())),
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
                        _ => {
                            // LET: `KEY=VALUE` words, as a call's.
                            let spaced = rest.windows(2).any(|w| {
                                let sp =
                                    |a: &line::A| matches!(a, line::A::Lit(c) if c.is_whitespace());
                                (sp(&w[0].a) && w[1].a == line::A::Lit('='))
                                    || (w[0].a == line::A::Lit('=') && sp(&w[1].a))
                            });
                            let let_err = |at: usize, m: String| {
                                if spaced {
                                    (h.end, "LET: remove the spaces around `=` (write `LET name={value}`, as a G-code parameter)".to_string())
                                } else {
                                    (at, m)
                                }
                            };
                            let ws = line::words(&rest, true)
                                .map_err(|(at, m)| let_err(at, format!("LET: {m}")))?;
                            if ws.is_empty() {
                                return Err((word_col, "LET needs name={value}".into()));
                            }
                            let mut sets = Vec::new();
                            for w in &ws {
                                let Some(k) = &w.key else {
                                    return Err(let_err(
                                        w.at,
                                        format!(
                                            "LET: `{}` is not KEY=VALUE",
                                            w.text().unwrap_or_default()
                                        ),
                                    ));
                                };
                                let ident =
                                    k.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                                        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                                if !ident {
                                    return Err((
                                        w.at,
                                        format!("LET: `{k}` is not a name (letters, digits, `_`)"),
                                    ));
                                }
                                if m.params.iter().any(|p| &p.name == k) {
                                    return Err((
                                        w.at,
                                        format!(
                                            "LET: `{k}` is a parameter; parameters do not change (use a local, lower case by convention)"
                                        ),
                                    ));
                                }
                                if ["printer", "pi", "true", "false", "and", "or", "not"]
                                    .contains(&k.as_str())
                                {
                                    return Err((w.at, format!("LET: `{k}` is reserved")));
                                }
                                if m.rest.is_some() && k == ARGS {
                                    return Err((
                                        w.at,
                                        format!(
                                            "LET: `{k}` is the call's arguments in a macro with {RENAME_PREVIOUS}; use another name"
                                        ),
                                    ));
                                }
                                let (e, ty) = if w.quoted {
                                    // A quoted value is always a string: a
                                    // template of text and expressions.
                                    let e = piece_expr(&w.value, &scope!())
                                        .map_err(|(a, msg)| (a, format!("LET {k}: {msg}")))?;
                                    (e, Type::Str)
                                } else {
                                    match (w.value.as_slice(), w.text()) {
                                        ([line::Piece::Expr(src, at)], _) => {
                                            parse_at(src, *at, &scope!())?
                                        }
                                        (_, Some(lit)) => {
                                            let v = Value::literal(&lit).map_err(|e| {
                                                (w.value_at, format!("LET {k}: {e}"))
                                            })?;
                                            let t = v.ty();
                                            (Expr::Const(v), t)
                                        }
                                        _ => {
                                            return Err((
                                                w.value_at,
                                                format!(
                                                    "LET: the unquoted value of `{k}` is a literal or one whole `{{expression}}`; quote text with expressions (`{k}=\"a {{x}} b\"`)"
                                                ),
                                            ));
                                        }
                                    }
                                };
                                let slot = match locals.iter().position(|l| &l.0 == k) {
                                    Some(s) if locals[s].1 != ty => {
                                        return Err((
                                            w.at,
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
                    }
                }
                line::Class::Macro(n) => {
                    let r = call(WordT::Named(n.clone()), &scope!())?;
                    if let Some(StepKind::Call(c)) = &r {
                        // A macro, or a plugin's command (checked against
                        // its manifest; at run time it is an unknown word
                        // the dispatch gives the plugin).
                        if let Some(callee) = all.iter().find(|x| x.name == n) {
                            check_call_keys(&n, &callee.params, callee.rest, &c.args, m, cfg)
                                .map_err(|e| (word_col, e))?;
                        } else if let Some((_, pc)) = cfg.plugin_command(&n) {
                            check_call_keys(&n, &pc.raw, None, &c.args, m, cfg)
                                .map_err(|e| (word_col, e))?;
                        }
                    }
                    Ok(r)
                }
                line::Class::Extended(n) => call(WordT::Named(n), &scope!()),
                line::Class::Unknown(n) if HARMLESS_EXTENDED.contains(&n.as_str()) => {
                    call(WordT::Named(n), &scope!())
                }
                line::Class::Unknown(_) => Err(unknown_command(&h.lead, all, cfg, word_col)),
                line::Class::Computed => {
                    let w = line::atoms(&cs[..h.end], word_col, true, false)?;
                    // The same rule as when it runs: letters, digits, `_`
                    // and expressions.
                    if let Some(a) = w.iter().find(|a| match a.a {
                        line::A::Lit(c) => !(c.is_ascii_alphanumeric() || c == '_'),
                        line::A::Expr(_) => false,
                        _ => true,
                    }) {
                        return Err((
                            a.at,
                            "a computed command word is letters, digits, `_` and `{expressions}`, then a space"
                                .into(),
                        ));
                    }
                    let word = template(&w, &scope!(), false)?;
                    let text = template(trim(&rest), &scope!(), false)?;
                    call(WordT::Computed { word, text }, &scope!())
                }
            }
        })();
        match r {
            Ok(Some(kind)) => steps.push(Step { line, kind }),
            Ok(None) => {}
            Err((c, msg)) => cx.err(line, indent + c, msg, None),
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
        rest: m.rest,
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
            StepKind::Command(t) | StepKind::Echo(t) | StepKind::Abort(t) => {
                t.exprs().for_each(|e| check(e, &set));
            }
            StepKind::Call(c) => c.exprs().for_each(|e| check(e, &set)),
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

/// Whether an extended-style word is known (a built-in or a harmless
/// one).
fn known(up: &str) -> bool {
    BUILTIN_COMMANDS.contains(&up) || HARMLESS_EXTENDED.contains(&up)
}

/// The load error of an unknown command word.
fn unknown_command(
    word: &str,
    all: &[RawMacro],
    cfg: &PrinterConfig,
    col: usize,
) -> (usize, String) {
    let mut cands: Vec<String> = BUILTIN_COMMANDS.iter().map(|s| s.to_string()).collect();
    cands.extend(all.iter().map(|x| x.name.clone()));
    cands.extend(cfg.macros.renamed.iter().map(|r| r.0.clone()));
    cands.extend(
        cfg.plugins
            .iter()
            .flat_map(|p| p.manifest.commands.iter().map(|c| c.name.clone())),
    );
    cands.extend(CONTROL_WORDS.iter().map(|s| s.to_string()));
    (
        col,
        format!(
            "unknown command `{word}`{}",
            expr::dym(&word.to_ascii_uppercase(), &cands)
        ),
    )
}

/// A quoted value given to a number or bool parameter: a quoted value
/// is always a string. The example is the user's own value when it is
/// one of the parameter's type.
pub fn quoted_not_text(key: &str, ty: Type, value: Option<&str>) -> String {
    let fits = value.filter(|v| match ty {
        Type::Number => Num::parse(v).is_some(),
        Type::Bool => *v == "true" || *v == "false",
        Type::Str => true,
    });
    match fits {
        Some(v) => format!(
            "{key} is a {} parameter and a quoted value is a string; write it without quotes (`{key}={v}`)",
            ty.name()
        ),
        None => format!(
            "{key} is a {} parameter and a quoted value is a string; write the {} without quotes",
            ty.name(),
            ty.name()
        ),
    }
}

/// A literal call inside a body (to a macro or a plugin command): its
/// keys are parameters of the callee, none twice, no quoted value for a
/// number or bool, a literal value of the parameter's type and in its
/// range, every required one given. `{args}` may give any but those its
/// macro (`caller`) declares itself. A callee whose `rest` is open to any
/// argument has the others checked by the command it hands them to.
fn check_call_keys(
    callee: &str,
    params: &[RawParam],
    rest: Option<Rest>,
    args: &[ArgT],
    caller: &RawMacro,
    cfg: &PrinterConfig,
) -> Result<(), String> {
    // A bound that is itself an error is reported where it is declared.
    let bound =
        |b: &Option<RawBound>| compile_bound("", b.as_ref(), cfg, &mut Vec::new()).unwrap_or(None);
    let mut given = Vec::new();
    // Bare words are refused before (`compile_one`), for a macro and a
    // plugin command alike; where `{args}` takes them, the command that gets
    // them checks them.
    for a in args.iter() {
        let Some(k) = &a.key else { continue };
        let ku = k.to_ascii_uppercase();
        let Some(p) = params.iter().find(|p| p.name == ku) else {
            if rest.is_some_and(|r| r.any) {
                continue;
            }
            let names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
            return Err(format!(
                "{callee}: unknown parameter `{k}`{} (parameters: {})",
                expr::dym(&ku, &names),
                if names.is_empty() {
                    "none".into()
                } else {
                    names.join(", ")
                }
            ));
        };
        if given.contains(&ku) {
            return Err(format!("{callee}: {ku} is given twice"));
        }
        match &a.value {
            ValueT::Quoted(e) if p.ty != Type::Str => {
                let lit = match e {
                    Expr::Const(Value::Str(s)) => Some(s.as_str()),
                    _ => None,
                };
                return Err(format!("{callee}: {}", quoted_not_text(&ku, p.ty, lit)));
            }
            // A literal: what `MacroDef::bind` would refuse at every call.
            ValueT::Text(t) => match Value::parse_as(t, p.ty) {
                Err(e) => return Err(format!("{callee}: {ku} {e}")),
                Ok(Value::Number(x)) => {
                    if let Some(lo) = bound(&p.min)
                        && x < lo
                    {
                        return Err(format!("{callee}: {ku}={x} is below its minimum {lo}"));
                    }
                    if let Some(hi) = bound(&p.max)
                        && x > hi
                    {
                        return Err(format!("{callee}: {ku}={x} is above its maximum {hi}"));
                    }
                }
                Ok(_) => {}
            },
            _ => {}
        }
        given.push(ku);
    }
    // The caller's own parameters, which `{args}` leaves out.
    let own = caller
        .rest
        .filter(|_| args.iter().any(|a| a.value == ValueT::Args))
        .and_then(|r| caller.params.get(..r.own));
    for p in params {
        if p.default.is_none() && !given.contains(&p.name) {
            return Err(match own {
                None => format!("{callee}: {} is required", p.name),
                Some(own) if own.iter().any(|o| o.name == p.name) => format!(
                    "{callee}: {0} is required, and `{{args}}` leaves it out because {1} declares it: write `{0}={{{0}}}`",
                    p.name, caller.name
                ),
                Some(_) => continue,
            });
        }
    }
    Ok(())
}
