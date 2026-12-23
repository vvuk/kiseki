// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Plugins: the `plugin.kdl` manifest and the printer config's `plugin`
//! node (`docs/config.md` "Plugins").
//!
//! The manifest is read when the config is parsed, before any plugin code
//! runs (nothing here starts a process or loads a library). Its commands
//! use the `gcode-macro` node's `param` grammar (`macros::param`); they
//! are compiled and checked against the macros with the rest of the
//! config (`macros::compile`). Every problem is a config error with the
//! file, line and column of the manifest or of the config node.

use crate::Origin;
use crate::macros::{self, ParamDef, RawParam, Type, Value};
use kiseki_kdl::kdl::{KdlEntry, KdlNode, KdlValue};
use kiseki_kdl::*;
use std::path::{Path, PathBuf};

/// The printer-config node that names a plugin.
pub const NODE: &str = "plugin";

/// The manifest's file name in a plugin's directory.
pub const MANIFEST: &str = "plugin.kdl";

/// The lowest plugin `api` this daemon supports.
pub const API_MIN: i64 = 0;
/// The highest plugin `api` this daemon supports.
pub const API_MAX: i64 = 0;

/// The stream sources a plugin may name in `needs "stream:<source>"`.
pub const STREAM_SOURCES: &[&str] = &["accel"];

/// The stage kinds a manifest may declare.
pub const STAGE_KINDS: &[&str] = &["motor-offset"];

/// What a plugin may call (`needs`): anything else is refused when the
/// extension host calls it. Not a sandbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    /// `motion`: every method that changes the machine (sessions, G-code,
    /// heaters, fans, jobs), except a G-code line that does what another
    /// word is for.
    Motion,
    /// `excite`: the excitation generator (`session.call {excite}`).
    Excite,
    /// `stream:<source>`: sampled data (`stream.open`); the source kind.
    Stream(String),
    /// `files`: a data directory and published artifacts.
    Files,
    /// `driver-registers`: `driver.reg.read` at standstill, and
    /// `STALLGUARD_TUNE`.
    DriverRegisters,
    /// `driver-write`: `driver.reg.write` with the motors released, and
    /// `SET_TMC_FIELD`. Does not include reading.
    DriverWrite,
    /// `stage`: installs a motion stage.
    Stage,
    /// `overlay`: writes calibration results to its overlay file.
    Overlay,
}

/// The words of `needs` (stream sources written out), for messages.
fn need_words() -> String {
    let mut w = vec!["motion", "excite"];
    let streams: Vec<String> = STREAM_SOURCES
        .iter()
        .map(|s| format!("stream:{s}"))
        .collect();
    w.extend(streams.iter().map(String::as_str));
    w.extend([
        "files",
        "driver-registers",
        "driver-write",
        "stage",
        "overlay",
    ]);
    w.join(", ")
}

impl Need {
    /// From a `needs` word.
    pub fn parse(word: &str) -> Option<Need> {
        Some(match word {
            "motion" => Need::Motion,
            "excite" => Need::Excite,
            "files" => Need::Files,
            "driver-registers" => Need::DriverRegisters,
            "driver-write" => Need::DriverWrite,
            "stage" => Need::Stage,
            "overlay" => Need::Overlay,
            _ => {
                let s = word.strip_prefix("stream:")?;
                if !STREAM_SOURCES.contains(&s) {
                    return None;
                }
                Need::Stream(s.to_string())
            }
        })
    }

    /// The word as written in the manifest.
    pub fn word(&self) -> String {
        match self {
            Need::Motion => "motion".into(),
            Need::Excite => "excite".into(),
            Need::Stream(s) => format!("stream:{s}"),
            Need::Files => "files".into(),
            Need::DriverRegisters => "driver-registers".into(),
            Need::DriverWrite => "driver-write".into(),
            Need::Stage => "stage".into(),
            Need::Overlay => "overlay".into(),
        }
    }

    /// What it lets the plugin do, in words (`ks-printer check`).
    pub fn describe(&self) -> String {
        match self {
            Need::Motion => "moves the machine, sets its heaters and fans".into(),
            Need::Excite => "shakes the machine (excitation)".into(),
            Need::Stream(s) if s == "accel" => "reads the accelerometer".into(),
            Need::Stream(s) => format!("reads the {s} stream"),
            Need::Files => "writes files and publishes them".into(),
            Need::DriverRegisters => "reads stepper driver registers".into(),
            Need::DriverWrite => "writes stepper driver registers (a microstep table \
                can heat a motor more than the sine wave of its run-current and \
                stays in the driver until the motor supply is off)"
                .into(),
            Need::Stage => "installs a motion stage".into(),
            Need::Overlay => "writes calibration results".into(),
        }
    }
}

/// The plugin's extension: the program the extension host runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extension {
    /// `python="<module>"`.
    Python(String),
    /// `exec="<path>"`, relative to the plugin's directory.
    Exec(String),
}

/// An API method's class (`method "<verb>" class=`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodClass {
    /// `read`.
    Read,
    /// `queued`: runs in a session the daemon opens.
    Queued,
}

/// `method "<verb>" class=...`: callable as `<plugin>.<verb>` (not served
/// yet).
#[derive(Clone, Debug, PartialEq)]
pub struct Method {
    /// The verb.
    pub verb: String,
    /// Its class.
    pub class: MethodClass,
}

/// A field of the plugin's object `ext.<plugin>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// Its name (`printer.ext.<plugin>.<name>`).
    pub name: String,
    /// Its type.
    pub ty: Type,
}

/// `option "name" type=... [default=] [min=] [max=]`.
#[derive(Clone, Debug, PartialEq)]
pub struct OptionDecl {
    /// Its name (kebab case, as a config node).
    pub name: String,
    /// Its type.
    pub ty: Type,
    /// The value without a config line (`None`: the config must give it).
    pub default: Option<Value>,
    /// Lowest number allowed.
    pub min: Option<macros::Num>,
    /// Highest number allowed.
    pub max: Option<macros::Num>,
}

/// `control "name" default= min= max=` of a stage.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    /// Its name.
    pub name: String,
    /// Value at start.
    pub default: f64,
    /// Lowest value.
    pub min: f64,
    /// Highest value.
    pub max: f64,
}

/// `stage "name" kind=... lib=... { control ... }`. The daemon loads the
/// library (`kiseki_stage::load`), never this crate.
#[derive(Clone, Debug, PartialEq)]
pub struct Stage {
    /// Its name.
    pub name: String,
    /// Its kind (one of [`STAGE_KINDS`]).
    pub kind: String,
    /// The library, relative to the plugin's directory.
    pub lib: String,
    /// Live controls, in manifest order.
    pub controls: Vec<Control>,
}

/// A G-code command a plugin declares.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginCommand {
    /// Upper case.
    pub name: String,
    /// One line for lists and help.
    pub description: String,
    /// Front-end hint: list it.
    pub visible: bool,
    /// Front-end hint: a label to group by.
    pub group: Option<String>,
    /// It promises not to move anything, so it may run beside the motion of
    /// a job: the daemon refuses it everything else.
    pub during_job: bool,
    /// Parameters (compiled with the macros; empty until then).
    pub params: Vec<ParamDef>,
    /// The parameters as written.
    pub(crate) raw: Vec<RawParam>,
    /// The `command` node in the manifest.
    pub origin: Origin,
}

impl PluginCommand {
    /// Bind a call's arguments: every parameter with its value, in
    /// manifest order, by the rules of a macro's
    /// ([`macros::MacroDef::bind`]).
    pub fn bind(
        &self,
        args: &[macros::Arg],
        default: impl FnMut(&macros::Expr) -> Result<Value, String>,
    ) -> Result<Vec<(String, Value)>, String> {
        let v = macros::bind_params(&self.name, &self.params, args, default)?;
        Ok(self.params.iter().map(|p| p.name.clone()).zip(v).collect())
    }
}

/// A parsed `plugin.kdl`.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// The manifest file.
    pub file: PathBuf,
    /// The plugin's name.
    pub name: String,
    /// Its version as written.
    pub version: String,
    /// The plugin interface version it was written for.
    pub api: i64,
    /// Its licence (an SPDX expression as written).
    pub license: String,
    /// The extension, if it has one.
    pub extension: Option<Extension>,
    /// What it may call, in manifest order.
    pub needs: Vec<Need>,
    /// G-code commands.
    pub commands: Vec<PluginCommand>,
    /// API methods.
    pub methods: Vec<Method>,
    /// The fields of `ext.<name>`; `None` without an `object` node.
    pub object: Option<Vec<Field>>,
    /// Options the printer config may set.
    pub options: Vec<OptionDecl>,
    /// Motion stages.
    pub stages: Vec<Stage>,
}

/// A `plugin` node of the printer config with its manifest.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginConfig {
    /// Its name (the manifest's).
    pub name: String,
    /// The plugin's directory as resolved.
    pub dir: PathBuf,
    /// The manifest.
    pub manifest: Manifest,
    /// Every option of the manifest, in manifest order: the config's value
    /// or the default.
    pub options: Vec<(String, Value)>,
    /// The config node.
    pub origin: Origin,
}

impl PluginConfig {
    /// Whether `other` is the same plugin with the same options and
    /// manifest, wherever its nodes now stand in their files.
    pub fn same(&self, other: &Self) -> bool {
        let bare = |p: &Self| {
            let mut p = p.clone();
            p.origin = Origin::default();
            for c in &mut p.manifest.commands {
                c.origin = Origin::default();
            }
            p
        };
        bare(self) == bare(other)
    }

    /// What `ks-printer check` says about it: the plugin, what it may do,
    /// what it declares, its options (several lines, no final newline).
    pub fn summary(&self) -> String {
        let m = &self.manifest;
        let list = |v: Vec<String>| {
            if v.is_empty() {
                "none".to_string()
            } else {
                v.join(", ")
            }
        };
        let mut s = format!(
            "plugin {} {} ({}, api {}) at {}: {}",
            m.name,
            m.version,
            m.license,
            m.api,
            self.dir.display(),
            match &m.extension {
                None => "no extension".to_string(),
                Some(Extension::Python(_)) => {
                    "cannot run: `extension python=` is not supported yet".into()
                }
                Some(Extension::Exec(x)) => match self.exec_problem() {
                    Some(why) => format!("cannot run: {why}"),
                    None => format!("runs {x}"),
                },
            }
        );
        s.push_str(&format!(
            "\n  needs: {}",
            list(m.needs.iter().map(Need::describe).collect())
        ));
        s.push_str(&format!(
            "\n  commands: {}",
            list(m.commands.iter().map(|c| c.name.clone()).collect())
        ));
        if !m.methods.is_empty() {
            let v = m.methods.iter().map(|x| format!("{}.{}", m.name, x.verb));
            s.push_str(&format!("\n  methods: {}", list(v.collect())));
        }
        if !m.stages.is_empty() {
            let v = m.stages.iter().map(|x| match self.stage_problem(x) {
                Some(why) => format!("{} ({}) cannot run: {why}", x.name, x.kind),
                None => format!("{} ({}) from {}", x.name, x.kind, x.lib),
            });
            s.push_str(&format!("\n  stages: {}", list(v.collect())));
        }
        if !self.options.is_empty() {
            let v = self
                .options
                .iter()
                .map(|(n, v)| format!("{n} {}", v.render()));
            s.push_str(&format!("\n  options: {}", list(v.collect())));
        }
        s
    }

    /// The extension's program (`exec=`), as an absolute path.
    pub fn exec_path(&self) -> Option<PathBuf> {
        let Some(Extension::Exec(x)) = &self.manifest.extension else {
            return None;
        };
        Some(self.path(x))
    }

    fn path(&self, x: &str) -> PathBuf {
        let p = self.dir.join(x);
        std::path::absolute(&p).unwrap_or(p)
    }

    /// The library of `stage`, one of the manifest's, as an absolute path.
    pub fn stage_path(&self, stage: &Stage) -> PathBuf {
        self.path(&stage.lib)
    }

    /// Why the library of `stage` cannot be loaded, as far as is known
    /// without running it: whether the file is there. The config loads all
    /// the same ([`Self::exec_problem`]).
    pub fn stage_problem(&self, stage: &Stage) -> Option<String> {
        if !cfg!(target_os = "linux") {
            return Some("plugins run on Linux only".into());
        }
        let p = self.stage_path(stage);
        match std::fs::metadata(&p) {
            Err(e) => Some(format!("{}: {e}", p.display())),
            Ok(m) if !m.is_file() => Some(format!("{} is not a file", p.display())),
            Ok(_) => None,
        }
    }

    /// Why the extension's program cannot be started, as far as its file
    /// tells. Looked at now; the config loads all the same, because it may
    /// be checked on another computer.
    pub fn exec_problem(&self) -> Option<String> {
        use std::os::unix::fs::PermissionsExt as _;
        let p = self.exec_path()?;
        if !cfg!(target_os = "linux") {
            return Some("plugins run on Linux only".into());
        }
        match std::fs::metadata(&p) {
            Err(e) => Some(format!("{}: {e}", p.display())),
            Ok(m) if !m.is_file() => Some(format!("{} is not a file", p.display())),
            Ok(m) if m.permissions().mode() & 0o111 == 0 => {
                Some(format!("{} is not executable (chmod +x)", p.display()))
            }
            Ok(_) => None,
        }
    }

    /// The value of option `name`.
    pub fn option(&self, name: &str) -> Option<&Value> {
        self.options.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

// ------------------------------------------------------------------ names

/// `shaketune`, `phase_correction`: lower case letters, digits and `_`,
/// starting with a letter (it is `printer.ext.<name>` and `<name>.<verb>`).
fn ident(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `results-to-keep`: lower case letters, digits and `-`, as a config node.
fn kebab(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The first segments of the daemon's API methods (`machine`, `job`, ...,
/// from the method table of `kiseki-api`), `ext` and `hosts` (the state
/// document's `ext.hosts`): a plugin's methods are `<plugin>.<verb>`, its
/// object is `printer.ext.<plugin>`.
fn reserved(name: &str) -> bool {
    name == "ext"
        || name == "hosts"
        || kiseki_api::METHODS
            .iter()
            .any(|(m, _)| m.split('.').next() == Some(name))
}

const PLUGIN_NAME_HELP: &str = "a plugin name is lower case letters, digits and `_`, starting with a letter (`shaketune`, `phase_correction`)";

// ------------------------------------------------------------------ manifest

const TOP: &str = "plugin, extension, needs, command, method, object, option, stage";

/// The value of a typed entry (`default=`, a config option's value).
fn typed(ctx: &mut Ctx<'_>, e: &KdlEntry, ty: Type) -> Option<Value> {
    match (e.value(), ty) {
        (KdlValue::String(s), Type::Str) => Some(Value::Str(s.clone())),
        (KdlValue::Bool(b), Type::Bool) => Some(Value::Bool(*b)),
        (KdlValue::Integer(_) | KdlValue::Float(_), Type::Number) => {
            Some(Value::Number(macros::kdl_num(ctx, e)?))
        }
        (v, t) => {
            ctx.err(e.span().offset(), format!("`{v}` is not a {}", t.name()));
            None
        }
    }
}

fn ty_of(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<Type> {
    v_enum(
        ctx,
        e,
        &[
            ("number", Type::Number),
            ("bool", Type::Bool),
            ("string", Type::Str),
        ],
    )
}

/// The largest manifest read.
const MANIFEST_MAX: u64 = 1 << 20;

/// A regular file of at most [`MANIFEST_MAX`] bytes as text (a FIFO or a
/// device would hang the load, a huge file be read whole).
fn read_small_file(file: &Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    let md = std::fs::metadata(file)?;
    if !md.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    if md.len() > MANIFEST_MAX {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("larger than {MANIFEST_MAX} bytes"),
        ));
    }
    let mut s = String::new();
    std::fs::File::open(file)?
        .take(MANIFEST_MAX + 1)
        .read_to_string(&mut s)?;
    if s.len() as u64 > MANIFEST_MAX {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("larger than {MANIFEST_MAX} bytes"),
        ));
    }
    Ok(s)
}

/// Read and parse `<dir>/plugin.kdl`. `at` is the config's `path=` entry,
/// where an unreadable manifest is reported.
fn read_manifest(ctx: &mut Ctx<'_>, at: usize, dir: &Path) -> Option<Manifest> {
    let file = dir.join(MANIFEST);
    let src = match read_small_file(&file) {
        Ok(s) => s,
        Err(e) => {
            ctx.err_help(
                at,
                format!("plugin manifest `{}`: {e}", file.display()),
                Some(format!(
                    "`path` names the plugin's directory, which holds `{MANIFEST}`"
                )),
            );
            return None;
        }
    };
    let mut m = Ctx::new(&file, &src);
    let r = parse_manifest(&mut m);
    let ok = m.errors.is_empty();
    ctx.errors.append(&mut m.errors);
    r.filter(|_| ok)
}

/// Parse a manifest's text (`m.file` is the manifest).
pub(crate) fn parse_manifest(ctx: &mut Ctx<'_>) -> Option<Manifest> {
    let doc = parse_document(ctx)?;
    let mut out = Manifest {
        file: ctx.file().to_path_buf(),
        name: String::new(),
        version: String::new(),
        api: 0,
        license: String::new(),
        extension: None,
        needs: Vec::new(),
        commands: Vec::new(),
        methods: Vec::new(),
        object: None,
        options: Vec::new(),
        stages: Vec::new(),
    };
    let mut seen = Vec::new();
    let mut head = false;
    let mut needs_stage = false;
    let mut stage_at = None;
    let mut serves_at = None;
    for node in doc.nodes() {
        let off = node.span().offset();
        if node.ty().is_some() {
            ctx.err(off, "type annotations are not used in this file format");
        }
        let _: Option<()> = (|| {
            match node.name().value() {
                "plugin" => {
                    if !once(ctx, &mut seen, node) {
                        return None;
                    }
                    shape(ctx, node, 1, &["version", "api", "license"], false);
                    head = true;
                    let name = str_arg(ctx, node, 0, "the plugin's name")?;
                    if !ident(&name) {
                        ctx.err_help(
                            off,
                            format!("invalid plugin name `{name}`"),
                            Some(PLUGIN_NAME_HELP),
                        );
                        return None;
                    }
                    if reserved(&name) {
                        ctx.err_help(
                            off,
                            format!("plugin name `{name}` is a namespace of the daemon's API"),
                            Some("a plugin's methods are `<plugin>.<verb>`: name it so that it cannot shadow a built-in method (`machine`, `job`, `ext`, ...)"),
                        );
                        return None;
                    }
                    out.name = name;
                    let v = req(ctx, node, "version")?;
                    out.version = nonempty(ctx, v, "version")?;
                    let l = req(ctx, node, "license")?;
                    out.license = nonempty(ctx, l, "license")?;
                    let a = req(ctx, node, "api")?;
                    let api: i64 = v_int(ctx, a)?;
                    if !(API_MIN..=API_MAX).contains(&api) {
                        ctx.err_help(
                            a.span().offset(),
                            format!(
                                "plugin api {api} is not supported by this daemon (it supports {})",
                                if API_MIN == API_MAX {
                                    format!("api {API_MIN}")
                                } else {
                                    format!("api {API_MIN} to {API_MAX}")
                                }
                            ),
                            Some("use a version of the plugin written for this daemon"),
                        );
                        return None;
                    }
                    out.api = api;
                }
                "extension" => {
                    if !once(ctx, &mut seen, node) {
                        return None;
                    }
                    shape(ctx, node, 0, &["python", "exec"], false);
                    out.extension = match (prop(node, "python"), prop(node, "exec")) {
                        (Some(p), None) => Some(Extension::Python(nonempty(ctx, p, "python")?)),
                        (None, Some(x)) => Some(Extension::Exec(nonempty(ctx, x, "exec")?)),
                        _ => {
                            ctx.err_help(
                                off,
                                "`extension` takes one of `python=` or `exec=`",
                                Some("extension python=\"shaketune.ext\"  or  extension exec=\"bin/host\""),
                            );
                            return None;
                        }
                    };
                }
                "needs" => {
                    if !once(ctx, &mut seen, node) {
                        return None;
                    }
                    shape(ctx, node, usize::MAX, &[], false);
                    for e in args(node) {
                        let Some(w) = v_str(ctx, e) else { continue };
                        match Need::parse(&w) {
                            Some(n) if out.needs.contains(&n) => {
                                ctx.err(e.span().offset(), format!("`{w}` is named twice"));
                            }
                            Some(n) => {
                                needs_stage |= n == Need::Stage;
                                out.needs.push(n);
                            }
                            None => {
                                let words = need_words();
                                ctx.err_help(
                                    e.span().offset(),
                                    format!("unknown need `{w}`"),
                                    Some(format!(
                                        "{}a plugin may need: {words}",
                                        did_you_mean(&w, words.split(", "))
                                    )),
                                );
                            }
                        }
                    }
                }
                "command" => {
                    serves_at.get_or_insert(off);
                    let c = command(ctx, node, &out.commands)?;
                    out.commands.push(c);
                }
                "method" => {
                    serves_at.get_or_insert(off);
                    shape(ctx, node, 1, &["class"], false);
                    let verb = str_arg(ctx, node, 0, "the method's verb")?;
                    let ok = !verb.is_empty() && verb.split('.').all(ident);
                    if !ok {
                        ctx.err_help(
                            off,
                            format!("invalid method verb `{verb}`"),
                            Some("a verb is lower case words of letters, digits and `_`, joined by `.` (`profile.save`)"),
                        );
                        return None;
                    }
                    if out.methods.iter().any(|m| m.verb == verb) {
                        ctx.err(off, format!("method `{verb}` is declared twice"));
                        return None;
                    }
                    let c = req(ctx, node, "class")?;
                    let class = v_enum(
                        ctx,
                        c,
                        &[("read", MethodClass::Read), ("queued", MethodClass::Queued)],
                    )?;
                    out.methods.push(Method { verb, class });
                }
                "object" => {
                    if !once(ctx, &mut seen, node) {
                        return None;
                    }
                    serves_at.get_or_insert(off);
                    shape(ctx, node, 0, &[], true);
                    let mut fields: Vec<Field> = Vec::new();
                    for c in children(node) {
                        if c.name().value() != "field" {
                            unknown_child(ctx, "object", c, "field");
                            continue;
                        }
                        shape(ctx, c, 1, &["type"], false);
                        let Some(name) = str_arg(ctx, c, 0, "the field's name") else {
                            continue;
                        };
                        if !ident(&name) {
                            ctx.err_help(
                                c.span().offset(),
                                format!("invalid field name `{name}`"),
                                Some("a field name is lower case letters, digits and `_`, starting with a letter (`printer.ext.<plugin>.<field>` reads it)"),
                            );
                            continue;
                        }
                        if name == "stages" {
                            ctx.err_help(
                                c.span().offset(),
                                "field `stages` is the daemon's own",
                                Some("`printer.ext.<plugin>.stages` is the state of the plugin's motion stages"),
                            );
                            continue;
                        }
                        if fields.iter().any(|f| f.name == name) {
                            ctx.err(
                                c.span().offset(),
                                format!("field `{name}` is declared twice"),
                            );
                            continue;
                        }
                        let Some(t) = req(ctx, c, "type") else {
                            continue;
                        };
                        let Some(ty) = ty_of(ctx, t) else { continue };
                        fields.push(Field { name, ty });
                    }
                    out.object = Some(fields);
                }
                "option" => {
                    let o = option(ctx, node, &out.options)?;
                    out.options.push(o);
                }
                "stage" => {
                    stage_at.get_or_insert(off);
                    let s = stage(ctx, node, &out.stages)?;
                    out.stages.push(s);
                }
                t => {
                    ctx.err_help(
                        node.name().span().offset(),
                        format!("unknown node `{t}` in a plugin manifest"),
                        Some(format!(
                            "{}manifest nodes are: {TOP}",
                            did_you_mean(t, TOP.split(", "))
                        )),
                    );
                }
            }
            Some(())
        })();
    }
    if !head {
        ctx.err_help(
            0,
            "the manifest needs a `plugin` node",
            Some("plugin \"<name>\" version=\"1.0.0\" api=0 license=\"<SPDX licence>\""),
        );
        return None;
    }
    if let (Some(at), None) = (serves_at, &out.extension) {
        ctx.err_help(
            at,
            "commands, methods and an object are served by the plugin's extension, and this manifest has none",
            Some("add `extension python=\"<module>\"` or `extension exec=\"<program>\"`"),
        );
    }
    if let Some(at) = stage_at
        && !needs_stage
    {
        ctx.err_help(
            at,
            "the manifest declares a `stage` but does not need `stage`",
            Some("add \"stage\" to `needs`: `check` shows the user what each plugin may do"),
        );
    }
    Some(out)
}

fn nonempty(ctx: &mut Ctx<'_>, e: &KdlEntry, what: &str) -> Option<String> {
    let s = v_str(ctx, e)?;
    if s.trim().is_empty() {
        ctx.err(e.span().offset(), format!("`{what}` is empty"));
        return None;
    }
    Some(s)
}

/// `command "NAME" [group=] [visible=] [during-job=] { description; param ... }`.
fn command(ctx: &mut Ctx<'_>, node: &KdlNode, earlier: &[PluginCommand]) -> Option<PluginCommand> {
    shape(ctx, node, 1, &["group", "visible", "during-job"], true);
    let off = node.span().offset();
    let name = str_arg(ctx, node, 0, "the command's name")?;
    if !macros::command_name_ok(ctx, off, &name, "command") {
        return None;
    }
    // A word the G-code layer skips as harmless would fail every file
    // that carries it while the plugin is down, and never reach the
    // plugin otherwise: not a plugin command's name.
    if macros::HARMLESS_EXTENDED.contains(&name.as_str()) {
        ctx.err_help(
            off,
            format!("command `{name}` has the name of a command the G-code layer skips"),
            Some("give the command a name of its own"),
        );
        return None;
    }
    if earlier.iter().any(|c| c.name == name) {
        ctx.err(off, format!("command `{name}` is declared twice"));
        return None;
    }
    let (visible, group) = macros::hints(ctx, node)?;
    let during_job = match prop(node, "during-job") {
        None => false,
        Some(e) => v_bool(ctx, e)?,
    };
    let mut c = PluginCommand {
        name,
        description: String::new(),
        visible,
        group,
        during_job,
        params: Vec::new(),
        raw: Vec::new(),
        origin: ctx.origin(off),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for ch in children(node) {
        let r: Option<()> = (|| {
            match ch.name().value() {
                "description" => {
                    if once(ctx, &mut seen, ch) {
                        shape(ctx, ch, 1, &[], false);
                        c.description = str_arg(ctx, ch, 0, "the description")?;
                    }
                }
                "param" => c.raw.push(macros::param(ctx, ch, &c.raw)?),
                _ => {
                    unknown_child(ctx, "command", ch, "description, param");
                    return None;
                }
            }
            Some(())
        })();
        ok &= r.is_some();
    }
    ok.then_some(c)
}

/// `option "name" type=... [default=] [min=] [max=]`.
fn option(ctx: &mut Ctx<'_>, node: &KdlNode, earlier: &[OptionDecl]) -> Option<OptionDecl> {
    shape(ctx, node, 1, &["type", "default", "min", "max"], false);
    let off = node.span().offset();
    let name = str_arg(ctx, node, 0, "the option's name")?;
    if !kebab(&name) {
        ctx.err_help(
            off,
            format!("invalid option name `{name}`"),
            Some("an option name is lower case letters, digits and `-`, as a config node (`results-to-keep`)"),
        );
        return None;
    }
    if earlier.iter().any(|o| o.name == name) {
        ctx.err(off, format!("option `{name}` is declared twice"));
        return None;
    }
    let t = req(ctx, node, "type")?;
    let ty = ty_of(ctx, t)?;
    let default = match prop(node, "default") {
        None => None,
        Some(e) => Some(typed(ctx, e, ty)?),
    };
    let mut bound = |k: &str| -> Option<Option<macros::Num>> {
        match prop(node, k) {
            None => Some(None),
            Some(e) if ty == Type::Number => Some(Some(macros::kdl_num(ctx, e)?)),
            Some(e) => {
                ctx.err(e.span().offset(), format!("`{k}` is for number options"));
                None
            }
        }
    };
    let min = bound("min")?;
    let max = bound("max")?;
    let o = OptionDecl {
        name,
        ty,
        default,
        min,
        max,
    };
    if let (Some(a), Some(b)) = (min, max)
        && a > b
    {
        ctx.err(
            off,
            format!("option `{}`: min {a} is above max {b}", o.name),
        );
        return None;
    }
    if let Some(d) = &o.default
        && let Err(m) = in_range(&o, d)
    {
        ctx.err(off, format!("option `{}`: the default {m}", o.name));
        return None;
    }
    Some(o)
}

/// Whether a number is inside the option's range ("x is below ..." if not).
fn in_range(o: &OptionDecl, v: &Value) -> Result<(), String> {
    if let Value::Number(x) = v {
        if let Some(a) = o.min
            && *x < a
        {
            return Err(format!("{x} is below the minimum {a}"));
        }
        if let Some(b) = o.max
            && *x > b
        {
            return Err(format!("{x} is above the maximum {b}"));
        }
    }
    Ok(())
}

/// `stage "name" kind=... lib=... { control "name" default= min= max= }`.
fn stage(ctx: &mut Ctx<'_>, node: &KdlNode, earlier: &[Stage]) -> Option<Stage> {
    shape(ctx, node, 1, &["kind", "lib"], true);
    let off = node.span().offset();
    let name = str_arg(ctx, node, 0, "the stage's name")?;
    if !ident(&name) {
        ctx.err_help(
            off,
            format!("invalid stage name `{name}`"),
            Some("a stage name is lower case letters, digits and `_`, starting with a letter"),
        );
        return None;
    }
    if earlier.iter().any(|s| s.name == name) {
        ctx.err(off, format!("stage `{name}` is declared twice"));
        return None;
    }
    let k = req(ctx, node, "kind")?;
    let kind = v_str(ctx, k)?;
    if !STAGE_KINDS.contains(&kind.as_str()) {
        ctx.err_help(
            k.span().offset(),
            format!("unknown stage kind `{kind}`"),
            Some(format!("stage kinds are: {}", STAGE_KINDS.join(", "))),
        );
        return None;
    }
    let l = req(ctx, node, "lib")?;
    let lib = nonempty(ctx, l, "lib")?;
    let mut controls: Vec<Control> = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if c.name().value() != "control" {
            unknown_child(ctx, "stage", c, "control");
            ok = false;
            continue;
        }
        let r: Option<Control> = (|| {
            shape(ctx, c, 1, &["default", "min", "max"], false);
            let co = c.span().offset();
            let n = str_arg(ctx, c, 0, "the control's name")?;
            if !ident(&n) {
                ctx.err(
                    co,
                    format!("invalid control name `{n}` (lower case letters, digits and `_`)"),
                );
                return None;
            }
            if controls.iter().any(|x| x.name == n) {
                ctx.err(co, format!("control `{n}` is declared twice"));
                return None;
            }
            let mut num = |k: &str| -> Option<f64> {
                let e = req(ctx, c, k)?;
                v_finite(ctx, e)
            };
            let (default, min, max) = (num("default")?, num("min")?, num("max")?);
            if min > max {
                ctx.err(co, format!("control `{n}`: min {min} is above max {max}"));
                return None;
            }
            if !(min..=max).contains(&default) {
                ctx.err(
                    co,
                    format!("control `{n}`: the default {default} is outside min/max"),
                );
                return None;
            }
            Some(Control {
                name: n,
                default,
                min,
                max,
            })
        })();
        match r {
            Some(x) => controls.push(x),
            None => ok = false,
        }
    }
    if controls.len() > kiseki_stage::MAX_CONTROLS {
        ctx.err(
            off,
            format!(
                "stage `{name}` has {} controls, at most {}",
                controls.len(),
                kiseki_stage::MAX_CONTROLS
            ),
        );
        return None;
    }
    ok.then_some(Stage {
        name,
        kind,
        lib,
        controls,
    })
}

// ------------------------------------------------------------------ config node

/// `~/x` with `$HOME`; anything else as written.
fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(h)) => Path::new(&h).join(rest),
        _ if p == "~" => std::env::var_os("HOME").map_or_else(|| PathBuf::from(p), PathBuf::from),
        _ => PathBuf::from(p),
    }
}

/// Parse `plugin "name" path="..." { <option> <value> ... }`: read the
/// manifest from `<path>/plugin.kdl` (relative to the file declaring the
/// node, `~` for the home directory) and check the options against it.
pub(crate) fn plugin_node(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<PluginConfig> {
    let off = node.span().offset();
    if !ident(&name) {
        ctx.err_help(
            off,
            format!("invalid plugin name `{name}`"),
            Some(PLUGIN_NAME_HELP),
        );
        return None;
    }
    let p = req(ctx, node, "path")?;
    let raw = nonempty(ctx, p, "path")?;
    let path = expand_home(&raw);
    let dir = if path.is_absolute() {
        path
    } else {
        // Relative to the file that wrote `path=` (a layered config merges
        // several).
        ctx.file_at(p.span().offset())
            .parent()
            .unwrap_or(Path::new("."))
            .join(path)
    };
    let manifest = read_manifest(ctx, p.span().offset(), &dir)?;
    if manifest.name != name {
        ctx.err_help(
            off,
            format!(
                "the plugin at `{}` is `{}`, not `{name}`",
                dir.display(),
                manifest.name
            ),
            Some("the node's name is the manifest's `plugin` name"),
        );
        return None;
    }
    // Options: each child is `<option> <value>`.
    let mut given: Vec<(String, Value)> = Vec::new();
    let mut ok = true;
    let names: Vec<&str> = manifest.options.iter().map(|o| o.name.as_str()).collect();
    for c in children(node) {
        let r: Option<()> = (|| {
            let n = c.name().value();
            let co = c.span().offset();
            let Some(decl) = manifest.options.iter().find(|o| o.name == n) else {
                ctx.err_help(
                    c.name().span().offset(),
                    format!("plugin {name} has no option `{n}`"),
                    Some(if names.is_empty() {
                        format!("plugin {name} takes no options")
                    } else {
                        format!(
                            "{}its options are: {}",
                            did_you_mean(n, names.iter().copied()),
                            names.join(", ")
                        )
                    }),
                );
                return None;
            };
            if given.iter().any(|(g, _)| g == n) {
                ctx.err(co, format!("option `{n}` is given twice"));
                return None;
            }
            shape(ctx, c, 1, &[], false);
            let e = arg(ctx, c, 0, "the option's value")?;
            let v = typed(ctx, e, decl.ty)?;
            if let Err(m) = in_range(decl, &v) {
                ctx.err(e.span().offset(), format!("option `{n}`: {m}"));
                return None;
            }
            given.push((n.to_string(), v));
            Some(())
        })();
        ok &= r.is_some();
    }
    if !ok {
        return None;
    }
    let mut options = Vec::new();
    for o in &manifest.options {
        match (given.iter().find(|(g, _)| *g == o.name), &o.default) {
            (Some((_, v)), _) => options.push((o.name.clone(), v.clone())),
            (None, Some(d)) => options.push((o.name.clone(), d.clone())),
            (None, None) => {
                ctx.err_help(
                    off,
                    format!(
                        "plugin {name}: option `{}` has no default and is not given",
                        o.name
                    ),
                    Some(format!(
                        "add `{} <{}>` inside the node",
                        o.name,
                        o.ty.name()
                    )),
                );
                ok = false;
            }
        }
    }
    ok.then(|| PluginConfig {
        name,
        dir,
        manifest,
        options,
        origin: ctx.origin(off),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_leading_tilde_is_the_home_directory() {
        let home = std::env::var_os("HOME").expect("HOME is set for the tests");
        assert_eq!(
            expand_home("~/kiseki-plugins/x"),
            Path::new(&home).join("kiseki-plugins/x")
        );
        assert_eq!(expand_home("~"), PathBuf::from(&home));
        // Only a leading `~/` is the home directory.
        assert_eq!(expand_home("a/~/x"), PathBuf::from("a/~/x"));
        assert_eq!(expand_home("~x/y"), PathBuf::from("~x/y"));
    }

    fn parse(src: &str) -> Result<Manifest, Vec<Diagnostic>> {
        let f = PathBuf::from("p/plugin.kdl");
        let mut ctx = Ctx::new(&f, src);
        let m = parse_manifest(&mut ctx);
        if ctx.errors.is_empty() {
            Ok(m.unwrap())
        } else {
            Err(ctx.errors)
        }
    }

    fn err(src: &str) -> String {
        let e = parse(src).unwrap_err();
        e.iter()
            .map(|d| {
                let (l, c) = d.location.unwrap();
                format!("{l}:{c}: {}", d.message)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    const HEAD: &str =
        "plugin \"shaketune\" version=\"1.0.0\" api=0 license=\"GPL-3.0-or-later\"\n";

    #[test]
    fn a_full_manifest_parses() {
        let m = parse(&format!(
            r#"{HEAD}extension python="shaketune.ext"
needs "motion" "excite" "stream:accel" "files" "stage"
command "AXES_SHAPER_CALIBRATION" group="calibration" {{
    description "Sweep"
    param "FREQ_START" type="number" default=5 min=1 max=200
    param "AXIS" type="string" default="all"
}}
command "HIDDEN" visible=#false during-job=#true
method "profile.save" class="queued"
method "status" class="read"
object {{
    field "last_result" type="string"
    field "busy" type="bool"
}}
option "results-to-keep" type="number" default=10 min=1
option "keep-raw-data" type="bool" default=#false
stage "phase" kind="motor-offset" lib="lib/libphase.so" {{
    control "gain" default=1.0 min=0.0 max=1.5
}}
"#
        ))
        .unwrap();
        assert_eq!(m.name, "shaketune");
        assert_eq!(m.api, 0);
        assert_eq!(m.extension, Some(Extension::Python("shaketune.ext".into())));
        assert_eq!(m.needs.len(), 5);
        assert_eq!(m.needs[2], Need::Stream("accel".into()));
        assert_eq!(m.commands.len(), 2);
        assert_eq!(m.commands[0].raw.len(), 2);
        assert_eq!(m.commands[0].group.as_deref(), Some("calibration"));
        assert!(!m.commands[1].visible);
        assert_eq!([0, 1].map(|i| m.commands[i].during_job), [false, true]);
        assert_eq!(m.methods[0].class, MethodClass::Queued);
        assert_eq!(m.object.as_ref().unwrap()[1].ty, Type::Bool);
        assert_eq!(m.options[1].default, Some(Value::Bool(false)));
        assert_eq!(m.stages[0].controls[0].max, 1.5);
    }

    #[test]
    fn manifest_errors_have_positions() {
        assert_eq!(
            err(&format!("{HEAD}needs \"motion\" \"teleport\"")),
            "2:16: unknown need `teleport`"
        );
        assert_eq!(
            err(&format!("{HEAD}needs \"stream:eddy\"")),
            "2:7: unknown need `stream:eddy`"
        );
        assert!(
            err("plugin \"x\" version=\"1\" api=1 license=\"MIT\"").starts_with(
                "1:24: plugin api 1 is not supported by this daemon (it supports api 0)"
            )
        );
        assert_eq!(
            err(&format!(
                "{HEAD}extension python=\"a\"\ncommand \"Z_TILT_ADJUST\""
            )),
            "3:1: command `Z_TILT_ADJUST` has the name of a built-in command"
        );
        assert_eq!(
            err(&format!(
                "{HEAD}extension python=\"a\"\ncommand \"X\" {{\n  param \"a\" type=\"number\"\n}}"
            )),
            "4:3: invalid parameter name `a`"
        );
        assert_eq!(
            err(&format!("{HEAD}command \"CAL\"")),
            "2:1: commands, methods and an object are served by the plugin's extension, and this manifest has none"
        );
        assert_eq!(
            err(&format!(
                "{HEAD}option \"n\" type=\"number\" default=0 min=1"
            )),
            "2:1: option `n`: the default 0 is below the minimum 1"
        );
        assert_eq!(
            err(&format!(
                "{HEAD}needs \"stage\"\nstage \"s\" kind=\"toolhead-map\" lib=\"x.so\""
            )),
            "3:11: unknown stage kind `toolhead-map`"
        );
        assert_eq!(
            err(&format!(
                "{HEAD}stage \"s\" kind=\"motor-offset\" lib=\"x.so\""
            )),
            "2:1: the manifest declares a `stage` but does not need `stage`"
        );
        assert_eq!(
            err(&format!(
                "{HEAD}needs \"stage\"\nstage \"s\" kind=\"motor-offset\" lib=\"x.so\" {{\n  control \"g\" default=2 min=0 max=1\n}}"
            )),
            "4:3: control `g`: the default 2 is outside min/max"
        );
        assert_eq!(
            err(&format!(
                "{HEAD}extension python=\"a\"\nmethod \"Bad\" class=\"read\""
            )),
            "3:1: invalid method verb `Bad`"
        );
        assert_eq!(
            err(&format!(
                "{HEAD}extension python=\"a\"\nobject {{\n  field \"x\" type=\"list\"\n}}"
            )),
            "4:13: unknown value \"list\""
        );
        let nine: String = (0..9)
            .map(|i| format!("  control \"c{i}\" default=0 min=0 max=1\n"))
            .collect();
        assert_eq!(
            err(&format!(
                "{HEAD}needs \"stage\"\nstage \"s\" kind=\"motor-offset\" lib=\"x.so\" {{\n{nine}}}"
            )),
            "3:1: stage `s` has 9 controls, at most 8"
        );
        assert_eq!(
            err(&format!(
                "{HEAD}extension python=\"a\"\nobject {{\n  field \"stages\" type=\"string\"\n}}"
            )),
            "4:3: field `stages` is the daemon's own"
        );
        assert_eq!(
            err("needs \"motion\""),
            "1:1: the manifest needs a `plugin` node"
        );
        assert_eq!(
            err(&format!("{HEAD}hooks")),
            "2:1: unknown node `hooks` in a plugin manifest"
        );
        assert_eq!(
            err("plugin \"Shake\" version=\"1\" api=0 license=\"MIT\""),
            "1:1: invalid plugin name `Shake`"
        );
    }

    #[test]
    fn need_words_round_trip() {
        for w in need_words().split(", ") {
            assert_eq!(Need::parse(w).unwrap().word(), w);
        }
        assert_eq!(Need::parse("stream:"), None);
    }
}
