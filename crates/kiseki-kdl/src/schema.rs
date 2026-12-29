// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The vocabulary of a file format as data: the schema files
//! (`crates/kiseki-config/schema/printer.schema.kdl`,
//! `crates/kiseki-board/schema/board.schema.kdl`) parsed into a
//! [`Schema`]. The parsers stay the authority on what a file may say; the
//! schema is the guidance (help, units, defaults, examples) the Setup
//! editor shows, and tests hold it against the parsers (module
//! [`crate::recorder`] and [`check`]).
//!
//! A schema file is KDL: one `schema` node, then one `node` per node type:
//!
//! ```kdl
//! schema "printer" version="1"
//! node "stepper" parent="" repeat="keyed" {
//!     help "One motor: its socket on a device and how it moves."
//!     doc "config.md#kinematics-and-steppers"
//!     arg "name" type="name" required=#true help="Name the kinematics refers to"
//!     prop "motor" type="socket" kind="stepper" required=#true help="..."
//!     value "rotation-distance" type="f64" unit="mm" required=#true help="..."
//!     example #"""
//!         stepper "x" motor="main:X" { rotation-distance 40 }
//!         """#
//! }
//! ```
//!
//! `parent` is the path of the parent node type from the top level,
//! `/`-separated (`""` the top level, `"axis/homing"`). A `value` is a
//! child that is a plain value (`microsteps 16`): a leaf with arguments
//! only. A child with properties or children of its own is a `node`.
//!
//! `overridable=#true` on a `node`, `prop` or `value` marks a setting that
//! an overlay may change (`docs/config.md` "Overlays"); on a node it covers
//! everything in it.

use crate::{Ctx, Error, KdlNode, KdlValue, children, prop, shape, str_arg, unknown_child, v_str};
use std::path::Path;

/// The field types a schema may name (a field's `type` is one of these or
/// several joined by `|`, such as `f64|enum` for a number or a word).
pub const TYPES: &[&str] = &[
    "string", "name", "f64", "i64", "u32", "bool", "enum", "socket", "ref", "pin", "duration",
    "gcode", "path", "expr",
];

/// How often a node or value may appear under its parent: the merge rule
/// of the format (`MergeRules`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    /// At most once.
    Single,
    /// Repeated, each identified by its first argument.
    Keyed,
    /// Repeated, an ordered list.
    List,
}

impl Repeat {
    /// The word written in the schema and on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Repeat::Single => "single",
            Repeat::Keyed => "keyed",
            Repeat::List => "list",
        }
    }
}

/// A default value as written in the schema.
#[derive(Clone, Debug, PartialEq)]
pub enum Scalar {
    /// A string.
    Str(String),
    /// An integer.
    Int(i64),
    /// A number with a fraction.
    Float(f64),
    /// `#true` or `#false`.
    Bool(bool),
}

/// One argument, property or value child.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The argument's name (for help only), the property's key or the
    /// value child's node name.
    pub name: String,
    /// One of [`TYPES`], or several joined by `|`.
    pub ty: String,
    /// For `socket` and `ref`: what it names (`stepper`, `heater`, ...).
    pub kind: Option<String>,
    /// Unit of a number (`mm`, `mm/s`, `A`, `C`, `s`).
    pub unit: Option<String>,
    /// The value used when the field is left out.
    pub default: Option<Scalar>,
    /// The allowed words of an `enum`.
    pub options: Vec<String>,
    /// Allowed range of a number: low and high bound, either open.
    pub range: Option<(Option<f64>, Option<f64>)>,
    /// The field must be written.
    pub required: bool,
    /// One line of help.
    pub help: String,
    /// For a value child: how many arguments it takes (default 1).
    pub count: u32,
    /// The field takes any number of further values (an `arg`: this and
    /// every later argument; a `value`: one or more arguments).
    pub many: bool,
    /// For a value child: how often it may appear.
    pub repeat: Repeat,
    /// A property or value child an overlay may change.
    pub overridable: bool,
}

/// One node type.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemaNode {
    /// Node name.
    pub name: String,
    /// Path of the parent node type (`""` the top level).
    pub parent: String,
    /// How often it may appear under its parent.
    pub repeat: Repeat,
    /// The parent needs one.
    pub required: bool,
    /// It takes children the schema does not list (a plugin's own
    /// settings).
    pub open: bool,
    /// An overlay may change it, with everything in it.
    pub overridable: bool,
    /// Left out of the generated test fixture (`include`, `based-on`:
    /// they name other files).
    pub fixture: bool,
    /// One line (or a short paragraph) of help.
    pub help: String,
    /// `<doc file>#<heading anchor>` under `docs/`.
    pub doc: Option<String>,
    /// Arguments, in order.
    pub args: Vec<Field>,
    /// Properties.
    pub props: Vec<Field>,
    /// Plain value children.
    pub values: Vec<Field>,
    /// KDL text of one such node.
    pub example: String,
    /// Line of the node in the schema file.
    pub line: usize,
}

impl SchemaNode {
    /// The node's own path (`"axis/homing"`).
    pub fn path(&self) -> String {
        join(&self.parent, &self.name)
    }

    /// The value child `name`.
    pub fn value(&self, name: &str) -> Option<&Field> {
        self.values.iter().find(|f| f.name == name)
    }

    /// The property `key`.
    pub fn prop(&self, key: &str) -> Option<&Field> {
        self.props.iter().find(|f| f.name == key)
    }

    /// Most arguments it takes (`usize::MAX`: no limit).
    pub fn max_args(&self) -> usize {
        if self.args.iter().any(|a| a.many) {
            usize::MAX
        } else {
            self.args.len()
        }
    }
}

impl Field {
    /// Most arguments a value child takes (`usize::MAX`: no limit).
    pub fn max_args(&self) -> usize {
        if self.many {
            usize::MAX
        } else {
            self.count as usize
        }
    }
}

/// `parent/name` (or `name` at the top).
pub fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

/// A parsed schema file.
#[derive(Clone, Debug, PartialEq)]
pub struct Schema {
    /// `printer` or `board`.
    pub kind: String,
    /// The schema's version (changes when the format's vocabulary does).
    pub version: String,
    /// Every node type, in file order.
    pub nodes: Vec<SchemaNode>,
}

impl Schema {
    /// The node type at `path`.
    pub fn node(&self, path: &str) -> Option<&SchemaNode> {
        self.nodes.iter().find(|n| n.path() == path)
    }

    /// The node types whose parent is `path`.
    pub fn children_of<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a SchemaNode> + 'a {
        self.nodes.iter().filter(move |n| n.parent == path)
    }

    /// Every child name allowed under `path`: value children, then node
    /// children.
    pub fn child_names(&self, path: &str) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        if let Some(n) = self.node(path) {
            v.extend(n.values.iter().map(|f| f.name.clone()));
        }
        v.extend(self.children_of(path).map(|n| n.name.clone()));
        v
    }

    /// The settings an overlay may change: the path of each marked node
    /// and value child, and `<path>/<key>=` for a property.
    pub fn overridable(&self) -> Vec<String> {
        let mut out = Vec::new();
        for n in &self.nodes {
            let path = n.path();
            if n.overridable {
                out.push(path.clone());
            }
            for f in n.values.iter().filter(|f| f.overridable) {
                out.push(join(&path, &f.name));
            }
            for f in n.props.iter().filter(|f| f.overridable) {
                out.push(format!("{}=", join(&path, &f.name)));
            }
        }
        out
    }

    /// Parse the schema file `file` with text `src`.
    pub fn parse(file: &Path, src: &str) -> Result<Schema, Error> {
        Schema::parse_all(&[(file, src)])
    }

    /// Parse a schema kept in several files (by topic), each starting
    /// with the same `schema` line; their nodes in the order given.
    pub fn parse_all(files: &[(&Path, &str)]) -> Result<Schema, Error> {
        let mut all: Option<Schema> = None;
        let mut errors = Vec::new();
        for (file, src) in files {
            match Schema::parse_one(file, src) {
                Ok(s) => {
                    match &mut all {
                        None => all = Some(s),
                        Some(a) => {
                            if a.kind != s.kind || a.version != s.version {
                                errors.push(crate::Diagnostic::file(
                                file,
                                format!("schema `{}` version {}, the first file's is `{}` version {}", s.kind, s.version, a.kind, a.version),
                                None,
                            ));
                            }
                            a.nodes.extend(s.nodes);
                        }
                    }
                }
                Err(e) => errors.extend(e.0),
            }
        }
        let schema = all.unwrap_or(Schema {
            kind: String::new(),
            version: String::new(),
            nodes: Vec::new(),
        });
        let file = files.first().map_or(Path::new(""), |f| f.0);
        let problem = |m: String| crate::Diagnostic::file(file, m, None);
        for (i, n) in schema.nodes.iter().enumerate() {
            if schema.nodes[..i].iter().any(|p| p.path() == n.path()) {
                errors.push(problem(format!(
                    "schema node `{}` is defined twice",
                    n.path()
                )));
            }
            if !n.parent.is_empty() && schema.node(&n.parent).is_none() {
                errors.push(problem(format!(
                    "schema node `{}` (line {}): no parent node `{}`",
                    n.name, n.line, n.parent
                )));
            }
            if let Some(p) = schema.node(&n.parent)
                && p.value(&n.name).is_some()
            {
                errors.push(problem(format!(
                    "`{}` is both a value and a node of `{}`",
                    n.name, n.parent
                )));
            }
        }
        if errors.is_empty() {
            Ok(schema)
        } else {
            Err(Error(errors))
        }
    }

    fn parse_one(file: &Path, src: &str) -> Result<Schema, Error> {
        let mut ctx = Ctx::new(file, src);
        let Some(doc) = crate::parse_document(&mut ctx) else {
            return Err(Error(ctx.errors));
        };
        let mut schema = Schema {
            kind: String::new(),
            version: String::new(),
            nodes: Vec::new(),
        };
        for n in doc.nodes() {
            match n.name().value() {
                "schema" => {
                    shape(&mut ctx, n, 1, &["version"], false);
                    schema.kind = str_arg(&mut ctx, n, 0, "the format").unwrap_or_default();
                    schema.version = prop(n, "version")
                        .and_then(|e| v_str(&mut ctx, e))
                        .unwrap_or_default();
                }
                "node" => {
                    if let Some(s) = parse_node(&mut ctx, n) {
                        schema.nodes.push(s);
                    }
                }
                _ => unknown_child(&mut ctx, "schema file", n, "schema, node"),
            }
        }
        if schema.kind.is_empty() {
            ctx.err(0, "a schema file starts with `schema \"<format>\"`");
        }
        if ctx.errors.is_empty() {
            Ok(schema)
        } else {
            Err(Error(ctx.errors))
        }
    }
}

fn repeat_of(ctx: &mut Ctx<'_>, n: &KdlNode) -> Repeat {
    match prop(n, "repeat").and_then(|e| v_str(ctx, e)).as_deref() {
        None | Some("single") => Repeat::Single,
        Some("keyed") => Repeat::Keyed,
        Some("list") => Repeat::List,
        Some(o) => {
            ctx.err(n.span().offset(), format!("unknown repeat `{o}`"));
            Repeat::Single
        }
    }
}

fn bool_prop(ctx: &mut Ctx<'_>, n: &KdlNode, key: &str, default: bool) -> bool {
    match prop(n, key) {
        None => default,
        Some(e) => crate::v_bool(ctx, e).unwrap_or(default),
    }
}

fn str_prop(ctx: &mut Ctx<'_>, n: &KdlNode, key: &str) -> Option<String> {
    prop(n, key).and_then(|e| v_str(ctx, e))
}

fn parse_node(ctx: &mut Ctx<'_>, n: &KdlNode) -> Option<SchemaNode> {
    shape(
        ctx,
        n,
        1,
        &[
            "parent",
            "repeat",
            "required",
            "open",
            "overridable",
            "fixture",
        ],
        true,
    );
    let name = str_arg(ctx, n, 0, "the node name")?;
    let mut s = SchemaNode {
        name,
        parent: str_prop(ctx, n, "parent").unwrap_or_default(),
        repeat: repeat_of(ctx, n),
        required: bool_prop(ctx, n, "required", false),
        open: bool_prop(ctx, n, "open", false),
        overridable: bool_prop(ctx, n, "overridable", false),
        fixture: bool_prop(ctx, n, "fixture", true),
        help: String::new(),
        doc: None,
        args: Vec::new(),
        props: Vec::new(),
        values: Vec::new(),
        example: String::new(),
        line: crate::line_col(ctx.src(), n.span().offset()).0,
    };
    for c in children(n) {
        match c.name().value() {
            "help" => s.help = crate::child_str(ctx, c).unwrap_or_default(),
            "doc" => s.doc = crate::child_str(ctx, c),
            "example" => s.example = crate::child_str(ctx, c).unwrap_or_default(),
            "arg" => s.args.extend(parse_field(ctx, c)),
            "prop" => s.props.extend(parse_field(ctx, c)),
            "value" => s.values.extend(parse_field(ctx, c)),
            _ => unknown_child(ctx, "node", c, "help, doc, example, arg, prop, value"),
        }
    }
    if s.help.is_empty() {
        ctx.err(
            n.span().offset(),
            format!("schema node `{}` has no help", s.name),
        );
    }
    if s.example.is_empty() {
        ctx.err(
            n.span().offset(),
            format!("schema node `{}` has no example", s.name),
        );
    }
    Some(s)
}

fn parse_field(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<Field> {
    let what = c.name().value();
    let field_props: &[&str] = &[
        "type",
        "kind",
        "unit",
        "default",
        "enum",
        "range",
        "required",
        "help",
        "count",
        "many",
        "repeat",
        "overridable",
    ];
    shape(ctx, c, 1, field_props, false);
    let name = str_arg(ctx, c, 0, "the field name")?;
    let off = c.span().offset();
    let ty = str_prop(ctx, c, "type").unwrap_or_default();
    if ty.is_empty() || ty.split('|').any(|t| !TYPES.contains(&t)) {
        ctx.err_help(
            off,
            format!("{what} `{name}`: unknown type `{ty}`"),
            Some(format!("types are: {}", TYPES.join(", "))),
        );
    }
    let default = prop(c, "default").map(|e| match e.value() {
        KdlValue::String(s) => Scalar::Str(s.clone()),
        KdlValue::Integer(i) => Scalar::Int(i64::try_from(*i).unwrap_or(i64::MAX)),
        KdlValue::Float(f) => Scalar::Float(*f),
        KdlValue::Bool(b) => Scalar::Bool(*b),
        KdlValue::Null => Scalar::Str(String::new()),
    });
    let options: Vec<String> = str_prop(ctx, c, "enum")
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    if ty.split('|').any(|t| t == "enum") && options.is_empty() {
        ctx.err(off, format!("{what} `{name}`: an enum needs `enum=`"));
    }
    let range = str_prop(ctx, c, "range").map(|r| {
        let (lo, hi) = r.split_once("..").unwrap_or((&r, ""));
        let num = |s: &str, ctx: &mut Ctx<'_>| {
            let s = s.trim_start_matches('=');
            if s.is_empty() {
                return None;
            }
            let v = s.parse::<f64>().ok();
            if v.is_none() {
                ctx.err(off, format!("{what} `{name}`: bad range `{r}`"));
            }
            v
        };
        (num(lo, ctx), num(hi, ctx))
    });
    let count = match prop(c, "count") {
        None => 1,
        Some(e) => crate::v_int::<u32>(ctx, e).unwrap_or(1),
    };
    let overridable = bool_prop(ctx, c, "overridable", false);
    if overridable && what == "arg" {
        ctx.err_help(
            off,
            format!("arg `{name}`: an argument cannot be `overridable`"),
            Some("mark its node"),
        );
    }
    let help = str_prop(ctx, c, "help").unwrap_or_default();
    if help.is_empty() {
        ctx.err(off, format!("{what} `{name}` has no help"));
    }
    Some(Field {
        name,
        ty,
        kind: str_prop(ctx, c, "kind"),
        unit: str_prop(ctx, c, "unit"),
        default,
        options,
        range,
        required: bool_prop(ctx, c, "required", false),
        help,
        count,
        many: bool_prop(ctx, c, "many", false),
        repeat: repeat_of(ctx, c),
        overridable,
    })
}

/// Checks of a schema against the parser it describes, used by the drift
/// tests of `kiseki-config` and `kiseki-board`. Each returns the problems
/// found, one line each (empty: none).
pub mod check {
    use super::{Schema, join};
    use crate::recorder::{EntryKey, Recording};
    use crate::{ChildKind, KdlDocument, KdlNode, MergeRules};
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    /// The name of the probe child the fixture puts in every node: the
    /// parser reports it as unknown and so tells which children it allows.
    pub const PROBE: &str = "kiseki-schema-probe";

    /// Every node, property and argument of the file `src` is in the
    /// schema: each node at its path is a schema node or a value child
    /// of its parent, each property is one of the node's, and no node has
    /// more arguments than the schema gives it. `remove` below the top
    /// level (allowed at any depth) and whatever is under an `open` node
    /// are skipped.
    pub fn file_coverage(schema: &Schema, file: &Path, src: &str) -> Vec<String> {
        let mut out = Vec::new();
        match crate::parse_kdl(src) {
            Ok(doc) => walk(schema, file, src, "", doc.nodes(), &mut out),
            Err(e) => out.push(format!("{}: does not parse: {e}", file.display())),
        }
        out
    }

    fn walk(
        schema: &Schema,
        file: &Path,
        src: &str,
        parent: &str,
        nodes: &[KdlNode],
        out: &mut Vec<String>,
    ) {
        for n in nodes {
            let name = n.name().value();
            let at = || {
                let (l, c) = crate::line_col(src, n.span().offset());
                format!("{}:{l}:{c}", file.display())
            };
            if name == "remove" && !parent.is_empty() {
                continue;
            }
            let path = join(parent, name);
            let nargs = n.entries().iter().filter(|e| e.name().is_none()).count();
            if let Some(s) = schema.node(&path) {
                if nargs > s.max_args() {
                    out.push(format!(
                        "{}: `{path}` has {nargs} arguments, the schema {}",
                        at(),
                        s.max_args()
                    ));
                }
                for e in n.entries() {
                    if let Some(k) = e.name()
                        && s.prop(k.value()).is_none()
                    {
                        out.push(format!(
                            "{}: property `{}` of `{path}` is not in the schema",
                            at(),
                            k.value()
                        ));
                    }
                }
                if !s.open {
                    walk(schema, file, src, &path, crate::children(n), out);
                }
                continue;
            }
            let value = schema.node(parent).and_then(|p| p.value(name));
            match value {
                Some(v) => {
                    if nargs > v.max_args() {
                        out.push(format!(
                            "{}: value `{path}` has {nargs} arguments, the schema {}",
                            at(),
                            v.max_args()
                        ));
                    }
                    if n.entries().iter().any(|e| e.name().is_some())
                        || !crate::children(n).is_empty()
                    {
                        out.push(format!(
                            "{}: value `{path}` has properties or children: make it a node",
                            at()
                        ));
                    }
                }
                None => out.push(format!("{}: node `{path}` is not in the schema", at())),
            }
        }
    }

    /// A document of every node's example, for the recorder: each
    /// top-level example once, each child node's example put into its
    /// parent's (unless the parent's example already has one), and with
    /// `probe` a [`PROBE`] child in every node and at the top level.
    /// Nodes marked `fixture=#false` and their children are left out.
    pub fn fixture(schema: &Schema, probe: bool) -> String {
        let mut docs: Vec<KdlDocument> = Vec::new();
        for n in schema.children_of("") {
            if !n.fixture {
                continue;
            }
            let Ok(mut d) = crate::parse_kdl(&n.example) else {
                continue;
            };
            if let Some(first) = d.nodes_mut().first_mut() {
                fill(schema, &n.path(), first, probe);
            }
            docs.push(d);
        }
        let mut out = String::new();
        for d in docs {
            out.push_str(&d.to_string());
            out.push('\n');
        }
        if probe {
            out.push_str(PROBE);
            out.push('\n');
        }
        out
    }

    fn fill(schema: &Schema, path: &str, node: &mut KdlNode, probe: bool) {
        let have: BTreeSet<String> = crate::children(node)
            .iter()
            .map(|c| c.name().value().to_string())
            .collect();
        for c in schema.children_of(path) {
            if !c.fixture || have.contains(&c.name) {
                continue;
            }
            if let Ok(d) = crate::parse_kdl(&c.example) {
                for x in d.nodes() {
                    node.ensure_children().nodes_mut().push(x.clone());
                }
            }
        }
        if let Some(kids) = node.children_mut() {
            for k in kids.nodes_mut() {
                let p = join(path, k.name().value());
                if schema.node(&p).is_some() {
                    fill(schema, &p, k, probe);
                }
            }
        }
        let has_children = schema.node(path).is_some_and(|n| {
            !n.open && (!n.values.is_empty() || schema.children_of(path).next().is_some())
        });
        if probe && has_children {
            node.ensure_children().nodes_mut().push(KdlNode::new(PROBE));
        }
        node.autoformat();
    }

    /// The recorded vocabulary equals the schema at every path the
    /// recorder saw: the properties and the argument count `shape` was
    /// given, whether children are allowed, the children the parser
    /// listed for an unknown child, and the words of an enum. Paths
    /// under an `open` node are skipped; a recorded path the schema does
    /// not have is a problem.
    pub fn against_recording(schema: &Schema, rec: &Recording) -> Vec<String> {
        let mut out = Vec::new();
        let open = |p: &str| {
            schema
                .nodes
                .iter()
                .any(|n| n.open && p.starts_with(&format!("{}/", n.path())))
        };
        for (path, s) in &rec.shapes {
            if open(path) || path.ends_with(PROBE) {
                continue;
            }
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            if let Some(n) = schema.node(path) {
                let want: BTreeSet<&str> = n.props.iter().map(|f| f.name.as_str()).collect();
                let got: BTreeSet<&str> = s.props.iter().map(String::as_str).collect();
                if want != got {
                    out.push(format!(
                        "`{path}` properties: parser {got:?}, schema {want:?}"
                    ));
                }
                if s.max_args != n.max_args() {
                    out.push(format!(
                        "`{path}` arguments: parser {}, schema {}",
                        show(s.max_args),
                        show(n.max_args())
                    ));
                }
                let has_children = !n.values.is_empty()
                    || schema.children_of(&n.path()).next().is_some()
                    || n.open;
                if s.children != has_children {
                    out.push(format!(
                        "`{path}` children allowed: parser {}, schema {has_children}",
                        s.children
                    ));
                }
            } else if let Some(v) = schema.node(parent).and_then(|p| p.value(name)) {
                if !s.props.is_empty() || s.children {
                    out.push(format!(
                        "`{path}` takes properties or children in the parser: make it a node"
                    ));
                }
                if s.max_args != v.max_args() {
                    out.push(format!(
                        "value `{path}` arguments: parser {}, schema {}",
                        show(s.max_args),
                        show(v.max_args())
                    ));
                }
            } else {
                out.push(format!("`{path}` is parsed but not in the schema"));
            }
        }
        for (parent, allowed) in &rec.allowed {
            if open(&format!("{parent}/x")) || schema.node(parent).is_some_and(|n| n.open) {
                continue;
            }
            let want: BTreeSet<String> = schema.child_names(parent).into_iter().collect();
            if &want != allowed {
                let missing: Vec<_> = allowed.difference(&want).collect();
                let extra: Vec<_> = want.difference(allowed).collect();
                out.push(format!(
                    "children of `{}`: parser has {missing:?} the schema lacks; schema has {extra:?} the parser does not list",
                    if parent.is_empty() { "<top>" } else { parent }
                ));
            }
        }
        for ((path, key), words) in &rec.enums {
            if open(path) {
                continue;
            }
            let field = match key {
                EntryKey::Prop(k) => schema.node(path).and_then(|n| n.prop(k)),
                EntryKey::Arg(i) => schema
                    .node(path)
                    .and_then(|n| n.args.get(*i).or_else(|| n.args.iter().find(|a| a.many)))
                    .or_else(|| {
                        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
                        schema.node(parent).and_then(|p| p.value(name))
                    }),
            };
            let Some(f) = field else {
                out.push(format!("enum at `{path}` {key:?}: no schema field"));
                continue;
            };
            let want: BTreeSet<&str> = f.options.iter().map(String::as_str).collect();
            let got: BTreeSet<&str> = words.iter().map(String::as_str).collect();
            if want != got {
                out.push(format!(
                    "enum `{path}` {key:?}: parser {got:?}, schema {want:?}"
                ));
            }
        }
        out
    }

    fn show(n: usize) -> String {
        if n == usize::MAX {
            "any".into()
        } else {
            n.to_string()
        }
    }

    /// Every schema node (but those marked `fixture=#false`, and their
    /// children) was seen by the recorder.
    pub fn every_node_seen(schema: &Schema, rec: &Recording) -> Vec<String> {
        let mut out = Vec::new();
        for n in &schema.nodes {
            let skipped = |p: &str| schema.node(p).is_some_and(|x| !x.fixture);
            let mut p = n.path();
            let mut skip = false;
            loop {
                if skipped(&p) {
                    skip = true;
                    break;
                }
                match p.rsplit_once('/') {
                    Some((a, _)) => p = a.to_string(),
                    None => break,
                }
            }
            if !skip && !rec.shapes.contains_key(&n.path()) {
                out.push(format!(
                    "schema node `{}` (line {}) was never parsed: its example does not reach the parser",
                    n.path(),
                    n.line
                ));
            }
        }
        out
    }

    /// Every setting marked `overridable` is one the parser allows where
    /// the schema has it (`rec`: a recording of the probe fixture).
    pub fn marks(schema: &Schema, rec: &Recording) -> Vec<String> {
        let known = |m: &str| {
            let (parent, name) = m.rsplit_once('/').unwrap_or(("", m));
            match name.strip_suffix('=') {
                Some(k) => rec.shapes.get(parent).is_some_and(|s| s.props.contains(k)),
                None => rec.allowed.get(parent).is_some_and(|a| a.contains(name)),
            }
        };
        schema
            .overridable()
            .into_iter()
            .filter(|m| !known(m))
            .map(|m| format!("`{m}` is marked overridable, but the parser does not know it"))
            .collect()
    }

    /// `repeat` of every node and value equals the format's merge rule
    /// for its parent and child type. `skip` lists `(parent, child)`
    /// pairs the merge does not see (a file's own head lines).
    pub fn cardinality(schema: &Schema, rules: &MergeRules, skip: &[(&str, &str)]) -> Vec<String> {
        let mut out = Vec::new();
        let kind = |k: ChildKind| match k {
            ChildKind::Single => super::Repeat::Single,
            ChildKind::Keyed => super::Repeat::Keyed,
            ChildKind::List => super::Repeat::List,
        };
        let mut pairs: Vec<(String, String, super::Repeat)> = Vec::new();
        for n in &schema.nodes {
            pairs.push((n.parent.clone(), n.name.clone(), n.repeat));
            for v in &n.values {
                pairs.push((n.path(), v.name.clone(), v.repeat));
            }
        }
        for (parent, child, repeat) in pairs {
            let ptype = parent.rsplit('/').next().unwrap_or("");
            if skip.contains(&(ptype, child.as_str())) {
                continue;
            }
            let want = kind(rules.kind(ptype, &child));
            if want != repeat {
                out.push(format!(
                    "`{}` repeat: merge rule {}, schema {}",
                    join(&parent, &child),
                    want.as_str(),
                    repeat.as_str()
                ));
            }
        }
        out
    }

    /// Every `doc` link names a file under `docs_dir` and a heading in it
    /// (anchors as GitHub makes them: lower case, spaces to `-`,
    /// punctuation but `-` and `_` dropped).
    pub fn doc_links(schema: &Schema, docs_dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut anchors: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
        for n in &schema.nodes {
            let Some(doc) = &n.doc else {
                continue;
            };
            let (file, anchor) = doc.split_once('#').unwrap_or((doc, ""));
            let set = anchors.entry(file.to_string()).or_insert_with(|| {
                std::fs::read_to_string(docs_dir.join(file))
                    .ok()
                    .map(|t| headings(&t))
            });
            match set {
                None => out.push(format!("`{}`: doc file `{file}` not found", n.path())),
                Some(s) if !anchor.is_empty() && !s.contains(anchor) => {
                    out.push(format!("`{}`: no heading `#{anchor}` in {file}", n.path()));
                }
                Some(_) => {}
            }
        }
        out
    }

    /// The anchors of the headings of a Markdown text.
    pub fn headings(text: &str) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        let mut fence = false;
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                fence = !fence;
            }
            if fence || !line.starts_with('#') {
                continue;
            }
            let title = line.trim_start_matches('#').trim();
            let slug: String = title
                .to_lowercase()
                .chars()
                .filter_map(|c| match c {
                    ' ' => Some('-'),
                    c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
                    _ => None,
                })
                .collect();
            let k = seen.entry(slug.clone()).or_insert(0);
            if *k == 0 {
                set.insert(slug);
            } else {
                set.insert(format!("{slug}-{k}"));
            }
            *k += 1;
        }
        set
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = r##"
schema "test" version="1"
node "stepper" parent="" repeat="keyed" {
    help "A motor."
    doc "config.md#kinematics-and-steppers"
    arg "name" type="name" required=#true help="Its name"
    prop "motor" type="socket" kind="stepper" required=#true help="Socket"
    value "microsteps" type="u32" default=16 enum="1 2 4 8 16" help="Microsteps"
    value "xy" type="f64" count=2 help="Two numbers"
    example #"""
        stepper "x" motor="main:X" { microsteps 16; }
        """#
}
node "homing" parent="stepper" {
    help "Homing."
    value "speed" type="f64" unit="mm/s" range="0.." help="Speed"
    example "homing { speed 5; }"
}
"##;

    #[test]
    fn parses_a_schema() {
        let s = Schema::parse(Path::new("t.kdl"), S).unwrap();
        assert_eq!(s.kind, "test");
        let st = s.node("stepper").unwrap();
        assert_eq!(st.repeat, Repeat::Keyed);
        assert_eq!(
            st.value("microsteps").unwrap().default,
            Some(Scalar::Int(16))
        );
        assert_eq!(st.value("xy").unwrap().count, 2);
        let h = s.node("stepper/homing").unwrap();
        assert_eq!(h.value("speed").unwrap().range, Some((Some(0.0), None)));
        assert_eq!(s.child_names("stepper"), ["microsteps", "xy", "homing"]);
    }

    #[test]
    fn refuses_unknown_types_and_missing_help() {
        let bad = "schema \"t\"\nnode \"a\" { help \"x\"; example \"a\"; value \"v\" type=\"float\" help=\"h\"; }\nnode \"b\" { example \"b\"; }\n";
        let e = Schema::parse(Path::new("t.kdl"), bad).unwrap_err();
        let msgs: Vec<_> = e.0.iter().map(|d| d.message.clone()).collect();
        assert!(
            msgs.iter().any(|m| m.contains("unknown type `float`")),
            "{msgs:?}"
        );
        assert!(
            msgs.iter().any(|m| m.contains("`b` has no help")),
            "{msgs:?}"
        );
    }

    #[test]
    fn coverage_of_a_file() {
        let s = Schema::parse(Path::new("t.kdl"), S).unwrap();
        let f = "stepper \"x\" motor=\"m:X\" speed=1 {\n  microsteps 16\n  bogus 1\n  xy 1 2 3\n  homing { speed 2; remove x; }\n}\n";
        let out = check::file_coverage(&s, Path::new("f.kdl"), f);
        assert_eq!(out.len(), 3, "{out:#?}");
        assert!(out[0].contains("property `speed`"));
        assert!(out[1].contains("`stepper/bogus`"));
        assert!(out[2].contains("3 arguments"));
    }

    #[test]
    fn fixture_puts_children_and_probes_in() {
        let s = Schema::parse(Path::new("t.kdl"), S).unwrap();
        let f = check::fixture(&s, true);
        let doc = crate::parse_kdl(&f).unwrap();
        let st = &doc.nodes()[0];
        let names: Vec<_> = children(st).iter().map(|c| c.name().value()).collect();
        assert_eq!(names, ["microsteps", "homing", check::PROBE]);
        assert_eq!(doc.nodes().last().unwrap().name().value(), check::PROBE);
    }

    #[test]
    fn headings_make_github_anchors() {
        let h = check::headings("# A b\n## The `machine` node\n```\n# not\n```\n## A b\n");
        assert!(h.contains("a-b") && h.contains("a-b-1") && h.contains("the-machine-node"));
        assert!(!h.contains("not"));
    }
}
