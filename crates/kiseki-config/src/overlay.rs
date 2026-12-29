// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Config overlays (`docs/config.md`, "Overlays"): named sets of settings
//! on top of the merged config. The merge keeps every `overlay` block as
//! written; [`collect`] gathers and checks them, [`Layers`] applies chosen
//! ones to the config below, each block as a layer of its own.

use crate::parse::{self, MERGE_RULES};
use crate::{Diagnostic, Error, LoadOptions, Origin, PrinterConfig, SCHEMA};
use kiseki_kdl::kdl::{KdlNode, KdlValue};
use kiseki_kdl::schema::{Schema, join};
use kiseki_kdl::{ChildKind, Ctx, DEPENDS_ON, MergeRules, children, did_you_mean, shape, str_arg};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// The node type.
pub(crate) const NODE: &str = "overlay";

/// The name of the saved data as an overlay: no `overlay` node may take it.
pub const SAVED_DATA: &str = "saved-data";

/// The layering rules of an overlay's block.
const BLOCK_RULES: MergeRules = MergeRules {
    overlay: true,
    ..MERGE_RULES
};

const NO_TYPES: &str = "type annotations are not used in this file format";

/// Most overlays in one config. A load checks each one alone, which can
/// take as long as the load without any (the boards are read again); the
/// bound keeps a config written over the API from holding a thread for
/// minutes.
pub const MAX_OVERLAYS: usize = 64;

/// An overlay of a loaded config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayConfig {
    /// Its name, as written.
    pub name: String,
    /// Its other names, as written.
    pub aliases: Vec<String>,
    /// Its first block.
    pub origin: Origin,
}

impl OverlayConfig {
    /// Whether `name` is its name or an alias, without regard to case or
    /// to spaces around it.
    pub fn is_called(&self, name: &str) -> bool {
        let want = fold(name.trim());
        fold(&self.name) == want || self.aliases.iter().any(|a| fold(a) == want)
    }
}

/// An overlay and the content of its blocks, in the order they apply.
#[derive(Clone, Debug)]
pub(crate) struct Overlay {
    pub config: OverlayConfig,
    blocks: Vec<Vec<KdlNode>>,
}

fn fold(name: &str) -> String {
    name.to_lowercase()
}

/// The settings an overlay may change, from the schema's marks
/// ([`Schema::overridable`]).
pub(crate) fn marks() -> Result<&'static [String], String> {
    static MARKS: OnceLock<Result<Vec<String>, String>> = OnceLock::new();
    MARKS
        .get_or_init(|| {
            let files: Vec<_> = SCHEMA.iter().map(|(n, t)| (Path::new(*n), *t)).collect();
            Schema::parse_all(&files)
                .map(|s| s.overridable())
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map(Vec::as_slice)
        .map_err(Clone::clone)
}

/// The overlays in `written` (every `overlay` node, in merge order), their
/// names and content checked against `base`, the config below them.
pub(crate) fn collect(ctx: &mut Ctx<'_>, base: &[KdlNode], written: &[KdlNode]) -> Vec<Overlay> {
    let mut out: Vec<Overlay> = Vec::new();
    if written.is_empty() {
        return out;
    }
    let marks = match marks() {
        Ok(m) => m,
        Err(e) => {
            ctx.err(written[0].span().offset(), format!("overlays: {e}"));
            return out;
        }
    };
    let mut names = Names::new();
    for node in written {
        let off = node.span().offset();
        shape(ctx, node, 1, &[], true);
        let Some(name) = str_arg(ctx, node, 0, "the overlay's name") else {
            continue;
        };
        let i = match out.iter().position(|o| o.config.name == name) {
            Some(i) => i,
            None if out.len() == MAX_OVERLAYS => {
                ctx.err_help(
                    off,
                    format!("more than {MAX_OVERLAYS} overlays"),
                    Some("remove the ones no longer used"),
                );
                break;
            }
            None => {
                claim(ctx, &mut names, &name, "overlay", off);
                out.push(Overlay {
                    config: OverlayConfig {
                        name: name.clone(),
                        aliases: Vec::new(),
                        origin: ctx.origin(off),
                    },
                    blocks: Vec::new(),
                });
                out.len() - 1
            }
        };
        let mut block = Vec::new();
        for c in children(node) {
            match c.name().value() {
                "alias" => {
                    if c.ty().is_some() {
                        ctx.err(c.span().offset(), NO_TYPES);
                    }
                    shape(ctx, c, 1, &[], false);
                    if let Some(a) = str_arg(ctx, c, 0, "the alias") {
                        let what = format!("alias of overlay `{name}`");
                        claim(ctx, &mut names, &a, &what, c.span().offset());
                        out[i].config.aliases.push(a);
                    }
                }
                DEPENDS_ON => ctx.err_help(
                    c.span().offset(),
                    format!("overlay `{name}`: `depends-on` outside a node"),
                    Some("it guards the block it is written in: put it inside that node's block"),
                ),
                _ => {
                    Check {
                        marks,
                        overlay: &name,
                    }
                    .node(ctx, "", "", c, base);
                    block.push(c.clone());
                }
            }
        }
        if !block.is_empty() {
            out[i].blocks.push(block);
        }
    }
    out
}

/// The names and aliases so far, folded: what each is, and where.
type Names = BTreeMap<String, (String, usize)>;

/// Enter `name` (of `what`, written at `off`) into `names`, or report why
/// it cannot be used.
fn claim(ctx: &mut Ctx<'_>, names: &mut Names, name: &str, what: &str, off: usize) {
    let folded = fold(name);
    let spaces = name.trim() != name;
    if name.is_empty() || spaces || name.contains('*') || name.chars().any(char::is_control) {
        ctx.err_help(
            off,
            format!("{what}: invalid name `{}`", name.escape_debug()),
            Some("a name or alias is not empty, has no spaces around it, no `*` and no control characters"),
        );
    } else if folded == SAVED_DATA {
        ctx.err_help(
            off,
            format!("{what}: the name `{name}` is reserved for the saved data"),
            Some("choose another name"),
        );
    } else if let Some((other, at)) = names.get(&folded) {
        let (other, at) = (other.clone(), ctx.origin(*at));
        ctx.err_help(
            off,
            format!("{what}: the name `{name}` is taken already: {other} at {at}"),
            Some(
                "names and aliases of all overlays differ from each other, without regard to case",
            ),
        );
    } else {
        let shown = if what == "overlay" {
            format!("overlay `{name}`")
        } else {
            what.to_string()
        };
        names.insert(folded, (shown, off));
    }
}

/// The check that an overlay changes only what the schema marks.
struct Check<'a> {
    marks: &'static [String],
    overlay: &'a str,
}

impl Check<'_> {
    /// Check `node`, written in the node type at `parent` (shown to the
    /// user as `within`), whose nodes in the config below are `have`.
    fn node(
        &self,
        ctx: &mut Ctx<'_>,
        parent: &str,
        within: &str,
        node: &KdlNode,
        have: &[KdlNode],
    ) {
        let ty = node.name().value();
        if !self.no_remove(ctx, node) || (ty == DEPENDS_ON && !parent.is_empty()) {
            return;
        }
        let path = join(parent, ty);
        if self.marks.contains(&path) {
            return;
        }
        let off = node.span().offset();
        let below = format!("{path}/");
        if !self.marks.iter().any(|m| m.starts_with(&below)) {
            self.refuse(ctx, off, &format!("`{ty}`{within}"));
            return;
        }
        // A node on the way to an overridable setting: it must be there,
        // and nothing of its own may change.
        let parent_type = parent.rsplit('/').next().unwrap_or("");
        let keyed = MERGE_RULES.kind(parent_type, ty) == ChildKind::Keyed;
        let key = node.entries().iter().find(|e| e.name().is_none());
        let key = key.filter(|_| keyed).map(|e| e.value());
        if keyed && key.is_none() {
            ctx.err(
                off,
                format!("overlay `{}`: `{ty}` needs its name", self.overlay),
            );
            return;
        }
        let shown = match key {
            Some(KdlValue::String(k)) => format!("{ty} {}", crate::quoted(k)),
            Some(k) => format!("{ty} {k}"),
            None => ty.to_string(),
        };
        let of_type = || have.iter().filter(|n| n.name().value() == ty);
        let Some(old) = of_type().find(|n| key.is_none() || n.get(0) == key) else {
            let dym = match key.and_then(|k| k.as_string()) {
                Some(k) => did_you_mean(
                    k,
                    of_type().filter_map(|n| n.get(0).and_then(|v| v.as_string())),
                ),
                None => String::new(),
            };
            ctx.err_help(
                off,
                format!(
                    "overlay `{}`: the config has no `{shown}`{within}",
                    self.overlay
                ),
                Some(format!(
                    "{dym}an overlay changes nodes of the config and cannot add one"
                )),
            );
            return;
        };
        // Without a block it would replace the one below whole.
        if !parent.is_empty() && node.children().is_none() {
            self.refuse(ctx, off, &format!("`{shown}`{within}"));
            return;
        }
        let mut args = 0;
        for e in node.entries() {
            let at = e.span().offset();
            if e.ty().is_some() {
                ctx.err(at, NO_TYPES);
            }
            match e.name() {
                Some(k) => {
                    let k = k.value();
                    if !self.marks.contains(&format!("{path}/{k}=")) {
                        self.refuse(ctx, at, &format!("`{k}=` of `{shown}`{within}"));
                    }
                }
                None => {
                    args += 1;
                    if args > usize::from(keyed) {
                        self.refuse(ctx, at, &format!("`{}` of `{shown}`{within}", e.value()));
                    }
                }
            }
        }
        let within = format!(" of `{shown}`{within}");
        for c in children(node) {
            self.node(ctx, &path, &within, c, children(old));
        }
    }

    /// Whether `node` holds no `remove` at any depth; each one is reported.
    fn no_remove(&self, ctx: &mut Ctx<'_>, node: &KdlNode) -> bool {
        if node.name().value() == "remove" {
            ctx.err_help(
                node.span().offset(),
                format!("overlay `{}`: `remove` in an overlay", self.overlay),
                Some("an overlay only sets values"),
            );
            return false;
        }
        let mut ok = true;
        for c in children(node) {
            ok &= self.no_remove(ctx, c);
        }
        ok
    }

    fn refuse(&self, ctx: &mut Ctx<'_>, off: usize, what: &str) {
        let may: Vec<String> = self
            .marks
            .iter()
            .map(|m| format!("`{}`", m.replace('/', " ")))
            .collect();
        ctx.err_help(
            off,
            format!("overlay `{}`: an overlay cannot set {what}", self.overlay),
            Some(format!("an overlay can set: {}", may.join(", "))),
        );
    }
}

/// The merged config before its typed parse, and its overlays: what a
/// config with overlays is computed from.
pub(crate) struct Layers {
    /// The sources and what the merge left, without diagnostics.
    pub ctx: Ctx<'static>,
    /// The merged top-level nodes: the config, its includes and its saved
    /// data.
    pub nodes: Vec<KdlNode>,
    /// The overlays, in the order their first blocks were written.
    pub overlays: Vec<Overlay>,
    /// The merge's warnings.
    pub merge_warnings: Vec<Diagnostic>,
    /// All warnings of the config without overlays.
    pub warnings: HashSet<Diagnostic>,
    /// `PrinterConfig::overridden`.
    pub overridden: Vec<String>,
}

impl Layers {
    /// The overlays `names` (names or aliases) in the order given; one
    /// given twice counts where it was given last. `file`: the config, for
    /// the error about an unknown name.
    pub fn pick(&self, file: &Path, names: &[&str]) -> Result<Vec<&Overlay>, Error> {
        let mut out: Vec<&Overlay> = Vec::new();
        let mut errors = Vec::new();
        for n in names {
            match self.overlays.iter().find(|o| o.config.is_called(n)) {
                Some(o) => {
                    out.retain(|p| p.config.name != o.config.name);
                    out.push(o);
                }
                None => errors.push(self.unknown(file, n)),
            }
        }
        if errors.is_empty() {
            Ok(out)
        } else {
            Err(Error(errors))
        }
    }

    fn unknown(&self, file: &Path, name: &str) -> Diagnostic {
        let all = || {
            self.overlays.iter().flat_map(|o| {
                std::iter::once(o.config.name.as_str())
                    .chain(o.config.aliases.iter().map(String::as_str))
            })
        };
        let folded: Vec<(String, &str)> = all().map(|n| (fold(n), n)).collect();
        let meant = kiseki_kdl::suggest(&fold(name.trim()), folded.iter().map(|f| f.0.as_str()))
            .and_then(|s| folded.iter().find(|f| f.0 == s))
            .map_or(String::new(), |f| format!("did you mean `{}`? ", f.1));
        let help = if self.overlays.is_empty() {
            "the config has no overlays".to_string()
        } else {
            let names: Vec<String> = self
                .overlays
                .iter()
                .map(|o| format!("`{}`", o.config.name))
                .collect();
            format!("{meant}the overlays are: {}", names.join(", "))
        };
        Diagnostic::file(
            file,
            format!("no overlay is called `{}`", name.escape_debug()),
            Some(help),
        )
    }

    /// The merged nodes with `picks` applied in order, and the context
    /// with the warnings of doing so.
    pub fn apply(&self, picks: &[&Overlay]) -> Result<(Ctx<'static>, Vec<KdlNode>), Error> {
        let mut ctx = self.ctx.fork();
        let mut nodes = self.nodes.clone();
        for o in picks {
            let (errors, warnings) = (ctx.errors.len(), ctx.warnings.len());
            for b in &o.blocks {
                let below = "the config and the overlays before it";
                kiseki_kdl::merge_layer(&mut ctx, &BLOCK_RULES, &mut nodes, b.clone(), below);
            }
            let by = label(&[*o]);
            prefix(&by, &mut ctx.errors[errors..]);
            prefix(&by, &mut ctx.warnings[warnings..]);
        }
        if ctx.errors.is_empty() {
            Ok((ctx, nodes))
        } else {
            Err(Error(ctx.errors))
        }
    }

    /// The typed config with `picks` applied in order, fully checked.
    /// Problems the config does not have without them name them.
    pub fn build(
        self: &Arc<Self>,
        path: &Path,
        opts: &LoadOptions,
        picks: &[&Overlay],
    ) -> Result<PrinterConfig, Error> {
        let (mut ctx, nodes) = self.apply(picks)?;
        let mut warnings = self.merge_warnings.clone();
        warnings.append(&mut ctx.warnings);
        let by = label(picks);
        let named = |mut e: Error| {
            prefix(&by, &mut e.0);
            e
        };
        let items = parse::parse_items(&mut ctx, &nodes, parse::Mode::Full);
        if !ctx.errors.is_empty() {
            return Err(named(Error(ctx.errors)));
        }
        let mut cfg = crate::build(path, items, opts).map_err(named)?;
        for mut w in ctx.warnings.into_iter().chain(cfg.warnings) {
            if !self.warnings.contains(&w) {
                prefix(&by, std::slice::from_mut(&mut w));
            }
            warnings.push(w);
        }
        cfg.warnings = warnings;
        cfg.overridden = self.overridden.clone();
        cfg.set_layers(self);
        Ok(cfg)
    }
}

/// "overlay `a`: ", or "overlays `a`, `b`: "; empty for none.
fn label(picks: &[&Overlay]) -> String {
    let names: Vec<String> = picks
        .iter()
        .map(|o| format!("`{}`", o.config.name))
        .collect();
    match names.len() {
        0 => String::new(),
        1 => format!("overlay {}: ", names[0]),
        _ => format!("overlays {}: ", names.join(", ")),
    }
}

fn prefix(by: &str, diags: &mut [Diagnostic]) {
    for d in diags {
        d.message.insert_str(0, by);
    }
}
