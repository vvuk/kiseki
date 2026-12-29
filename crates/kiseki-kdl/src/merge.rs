// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Layering of KDL trees: one rule for printer configs (`include`) and
//! board files (`based-on`) (user decisions 2026-12-14).
//!
//! The trees are merged before the typed parse, so an override may give
//! only the values it changes. Each layer's nodes are applied in file
//! order to the result so far:
//!
//! * a node with the identity of one already there **merges** into it
//!   (top level: type and, for named types, name; below: type, and the
//!   first argument for keyed children): properties key by key, children
//!   recursively, new children appended in file order; arguments beyond
//!   the identity replace the earlier ones when given, else stay;
//! * a child written **without a block** below the top level is a leaf:
//!   it replaces the earlier one whole;
//! * a **kind** child type (a heater's `control`): one written with another
//!   first argument replaces the earlier one whole, the same kind merges;
//! * a **replaced** child type (an eddy probe's `calibration`): one written
//!   again replaces the earlier one whole, with a block or without;
//! * a **list** child type (`point`): the layer's set replaces the set
//!   below;
//! * a **whole** top-level type (`gcode-macro`) never merges: one written
//!   again replaces the earlier one whole, or, with the type's stacking
//!   property (`rename-previous=`), goes after it and both stay;
//! * an **opaque** top-level type (`overlay`) is not merged at all: every
//!   block written stays, in order and with its content untouched
//!   (`depends-on` lines included), for its reader to apply later;
//! * `remove <type> [<key>]` at any depth removes a node from the result so
//!   far (an error if there is none; a warning if this same file defined
//!   it); a definition after a `remove` defines the node anew;
//! * the same node again in one file merges like a later layer's (a second
//!   block replaces a list set; a blockless child below the top level
//!   replaces whole); a property twice on one node is an error, and type
//!   annotations are refused;
//! * `depends-on <path> [{ <values> }]` inside a block guards it: the
//!   block is skipped with a warning unless the node at `<path>` (the full
//!   path from the top, type and key pairs) exists in the result so far,
//!   with the values named in the optional child block; the line itself
//!   is removed ([`guard`], `docs/config.md` "depends-on"). In a block of
//!   an overlay ([`MergeRules::overlay`]) a skip also takes the replaced
//!   children it holds out of the result ([`unset_skipped`]).
//!
//! The rule tables ([`MergeRules`]) name each format's keyed, list and kind
//! children; every other child type appears at most once.

use crate::{Ctx, did_you_mean, prop};
use kdl::{KdlNode, KdlValue};

/// How a child type is identified among its siblings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildKind {
    /// At most one per parent: identified by its type.
    Single,
    /// Repeated, identified by type and first argument.
    Keyed,
    /// Repeated, an ordered set: a layer's set replaces the one below.
    List,
}

/// A format's rule table.
#[derive(Clone, Copy, Debug)]
pub struct MergeRules {
    /// Top-level node types identified by type and name (first argument).
    pub top_named: &'static [&'static str],
    /// `(parent type, child type)` of keyed children.
    pub keyed: &'static [(&'static str, &'static str)],
    /// `(parent type, child type)` of list children.
    pub lists: &'static [(&'static str, &'static str)],
    /// `(parent type, child type)` of children whose first argument is a
    /// kind with a vocabulary of its own: a layer that writes another kind
    /// replaces the earlier child whole, one that writes the same kind (or
    /// none) merges into it.
    pub kinds: &'static [(&'static str, &'static str)],
    /// `(parent type, child type, what is the case without it)` of children
    /// whose values belong together: one written again replaces the earlier
    /// one whole, and without a block it means that there is none. The text
    /// completes the warning of a skipped overlay block ("the probe is not
    /// calibrated").
    pub replaced: &'static [(&'static str, &'static str, &'static str)],
    /// `(type, property)` of named top-level types that never merge: a
    /// node written again replaces the earlier ones of its name whole.
    /// With the property it is stacked: added after them, and the typed
    /// parse reads all of them, in order.
    pub whole: &'static [(&'static str, &'static str)],
    /// Named top-level types (also in `top_named`) whose blocks are kept
    /// one by one, in order, their content untouched. `remove` takes out
    /// all blocks of a name.
    pub opaque: &'static [&'static str],
    /// The layer is one block of an overlay, not a file. A `replaced` child
    /// in a skipped block then takes the one below out of force, and the
    /// layer ranks by its own nodes ([`Trace::rank`]), not by its file.
    pub overlay: bool,
}

impl MergeRules {
    /// The kind of `child` under a parent of type `parent` (`""`: the top
    /// level).
    pub fn kind(&self, parent: &str, child: &str) -> ChildKind {
        if parent.is_empty() {
            if self.top_named.contains(&child) {
                ChildKind::Keyed
            } else {
                ChildKind::Single
            }
        } else if self.keyed.contains(&(parent, child)) {
            ChildKind::Keyed
        } else if self.lists.contains(&(parent, child)) {
            ChildKind::List
        } else {
            ChildKind::Single
        }
    }

    /// Of a [`Self::replaced`] child: what is the case without it.
    fn without(&self, parent: &str, child: &str) -> Option<&'static str> {
        self.replaced
            .iter()
            .find(|r| r.0 == parent && r.1 == child)
            .map(|r| r.2)
    }
}

/// What a merge leaves in its [`Ctx`] for the typed parse and the checks
/// after it: diagnostics about a merged node then point at the file that
/// wrote the value ([`crate::Spots`], [`Ctx::missing_at`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct Trace {
    /// The file index of each layer, in merge order.
    layers: Vec<usize>,
    /// The span (start, end) of each node of the overlay blocks applied
    /// after the layers, in order.
    overlays: Vec<(usize, usize)>,
    /// `(parent node offset, child type, offset of the remove, name of a
    /// keyed child)`.
    removed: Vec<(usize, String, usize, Option<KdlValue>)>,
    /// `(offset, note)`: a help line for any diagnostic at the offset.
    notes: Vec<(usize, String)>,
}

impl Trace {
    /// The rank in merge order of what is at `offset`, in file `index`
    /// (later layers higher, overlay blocks above all files; 0 when no
    /// merge ran).
    pub(crate) fn rank(&self, index: usize, offset: usize) -> usize {
        let block = |s: &(usize, usize)| (s.0..s.1).contains(&offset);
        match self.overlays.iter().rposition(block) {
            Some(i) => self.layers.len() + i,
            None => self.layers.iter().rposition(|&i| i == index).unwrap_or(0),
        }
    }

    /// The last `remove <child>` that took a node out of the node at
    /// `parent`.
    pub(crate) fn removed_from(&self, parent: usize, child: &str) -> Option<usize> {
        self.removed
            .iter()
            .rev()
            .find(|r| r.0 == parent && r.1 == child)
            .map(|r| r.2)
    }

    /// The `(child type, name, remove offset)` of the removes made in the
    /// node at `parent`, the last first.
    pub(crate) fn removed_under(&self, parent: usize) -> Vec<(String, Option<&KdlValue>, usize)> {
        self.removed
            .iter()
            .rev()
            .filter(|r| r.0 == parent)
            .map(|r| (r.1.clone(), r.3.as_ref(), r.2))
            .collect()
    }

    pub(crate) fn note(&self, offset: usize) -> Option<&str> {
        self.notes
            .iter()
            .rev()
            .find(|n| n.0 == offset)
            .map(|n| n.1.as_str())
    }
}

/// Offset given as the parent of top-level nodes.
const TOP: usize = usize::MAX;

/// Apply one layer (a file's top-level nodes after its `include` or
/// `based-on` lines) to `result`, the merged tree of the layers below.
/// `below` names those layers in messages (`"the included files"`).
/// Problems go to `ctx` (errors and warnings).
pub fn merge_layer(
    ctx: &mut Ctx<'_>,
    rules: &MergeRules,
    result: &mut Vec<KdlNode>,
    layer: Vec<KdlNode>,
    below: &str,
) {
    if rules.overlay {
        let spans = layer.iter().map(|n| {
            let at = n.span().offset();
            (at, at + n.span().len())
        });
        ctx.trace.overlays.extend(spans);
    } else if let Some(n) = layer.first() {
        let i = ctx.file_index(n.span().offset());
        ctx.trace.layers.push(i);
    }
    let mut written = Vec::new();
    merge_children(
        ctx,
        rules,
        "",
        TOP,
        result,
        layer,
        below,
        &mut written,
        None,
    );
}

type Ident = (String, Option<KdlValue>);

fn first_arg(n: &KdlNode) -> Option<KdlValue> {
    n.entries()
        .iter()
        .find(|e| e.name().is_none())
        .map(|e| e.value().clone())
}

fn show_value(v: &KdlValue) -> String {
    match v {
        KdlValue::String(s) => format!("\"{}\"", s.escape_debug()),
        v => v.to_string(),
    }
}

fn what(ty: &str, key: Option<&KdlValue>) -> String {
    match key {
        Some(k) => format!("{ty} {}", show_value(k)),
        None => ty.to_string(),
    }
}

fn matches(n: &KdlNode, ty: &str, key: Option<&KdlValue>) -> bool {
    n.name().value() == ty && key.is_none_or(|k| first_arg(n).as_ref() == Some(k))
}

/// What a layer has written so far, for the warnings of `remove`: the
/// parent's span offset, the identity, and whether the layer created the
/// node (else it merged into one from below). Kept for the whole layer, as
/// a parent may be written more than once.
type Written = Vec<(usize, Ident, bool)>;

/// `parent` is the parent's type (`""` at the top level), `parent_off`
/// its span offset ([`TOP`] at the top level), `up` the levels above
/// (for a `depends-on` path).
#[allow(clippy::too_many_arguments)]
fn merge_children(
    ctx: &mut Ctx<'_>,
    rules: &MergeRules,
    parent: &str,
    parent_off: usize,
    result: &mut Vec<KdlNode>,
    layer: Vec<KdlNode>,
    below: &str,
    written: &mut Written,
    up: Option<&Up<'_>>,
) {
    // The list types this block has started.
    let mut lists: Vec<String> = Vec::new();
    for mut node in layer {
        let ty = node.name().value().to_string();
        let off = node.span().offset();
        if node.ty().is_some() {
            ctx.err(off, "type annotations are not used in this file format");
            continue;
        }
        if ty == "remove" {
            let at = Level {
                parent,
                parent_off,
                below,
            };
            remove(ctx, rules, &at, result, &node, written, &mut lists);
            continue;
        }
        if ty == DEPENDS_ON {
            // Inside a block it was taken out by `guard`.
            ctx.err_help(
                off,
                "`depends-on` at the top level of a file",
                Some("`depends-on` guards the block it is written in: put it inside that block"),
            );
            continue;
        }
        if parent.is_empty() && rules.opaque.contains(&ty.as_str()) {
            let key = first_arg(&node);
            if key.is_some() {
                let created = !result.iter().any(|n| matches(n, &ty, key.as_ref()));
                let id = (ty, key);
                if !written.iter().any(|w| w.0 == parent_off && w.1 == id) {
                    written.push((parent_off, id, created));
                }
            }
            result.push(node);
            continue;
        }
        if !guard(ctx, rules, &mut node, parent, result, up) {
            check_discarded(ctx, &node);
            if rules.overlay {
                unset_skipped(rules, parent, result, &node);
            }
            continue;
        }
        let kind = rules.kind(parent, &ty);
        if kind == ChildKind::List {
            if !lists.contains(&ty) {
                for old in result.iter().filter(|n| n.name().value() == ty) {
                    check_discarded(ctx, old);
                }
                result.retain(|n| n.name().value() != ty);
                written.push((parent_off, (ty.clone(), None), true));
                lists.push(ty);
            }
            push_fresh(ctx, rules, result, node, below, written, up);
            continue;
        }
        let key = if kind == ChildKind::Keyed {
            match first_arg(&node) {
                Some(k) => Some(k),
                // No name: the typed parse reports it.
                None => {
                    push_fresh(ctx, rules, result, node, below, written, up);
                    continue;
                }
            }
        } else {
            None
        };
        let id = (ty, key);
        let pos = result.iter().position(|n| matches(n, &id.0, id.1.as_ref()));
        // Another kind, or a child replaced whole: nothing of the earlier
        // one stays.
        let replaces = rules.without(parent, &id.0).is_some();
        let other_kind = pos.is_some_and(|i| {
            rules.kinds.contains(&(parent, id.0.as_str()))
                && first_arg(&node).is_some_and(|k| first_arg(&result[i]).is_some_and(|o| o != k))
        });
        let ident_args = usize::from(id.1.is_some());
        let whole = rules
            .whole
            .iter()
            .find(|w| parent.is_empty() && w.0 == id.0)
            .map(|w| w.1);
        if let Some(stacks) = whole
            && prop(&node, stacks).is_none()
        {
            for old in result.iter().filter(|n| matches(n, &id.0, id.1.as_ref())) {
                check_discarded(ctx, old);
            }
            result.retain(|n| !matches(n, &id.0, id.1.as_ref()));
        }
        // The first write says whether this layer created the node.
        if !written.iter().any(|w| w.0 == parent_off && w.1 == id) {
            written.push((parent_off, id, pos.is_none() || whole.is_some()));
        }
        if whole.is_some() {
            push_fresh(ctx, rules, result, node, below, written, up);
            continue;
        }
        match pos {
            None => push_fresh(ctx, rules, result, node, below, written, up),
            Some(i) if other_kind || replaces => {
                check_discarded(ctx, &result[i]);
                result.remove(i);
                push_fresh(ctx, rules, result, node, below, written, up);
            }
            Some(i) if parent.is_empty() || node.children().is_some() => {
                merge_node(ctx, rules, result, i, node, ident_args, below, written, up);
            }
            // A leaf child: replaced whole.
            Some(i) => {
                check_discarded(ctx, &result[i]);
                result[i] = node;
            }
        }
    }
}

/// Report a property written twice on one node.
fn duplicate_properties(ctx: &mut Ctx<'_>, node: &KdlNode) {
    let mut seen: Vec<&str> = Vec::new();
    for e in node.entries() {
        let Some(k) = e.name().map(|n| n.value()) else {
            continue;
        };
        if seen.contains(&k) {
            ctx.err(e.span().offset(), format!("duplicate property `{k}`"));
        }
        seen.push(k);
    }
}

/// The typed parse never sees a node the merge drops (replaced or
/// removed), so its properties, and its children's, are checked here.
fn check_discarded(ctx: &mut Ctx<'_>, node: &KdlNode) {
    duplicate_properties(ctx, node);
    for c in node.children().map_or(&[][..], |c| c.nodes()) {
        check_discarded(ctx, c);
    }
}

/// A node new at this point, appended to `result`: its own children still
/// go through the rules (a `remove`, a repeated node or a `depends-on`
/// inside it), with the node already in place for a `depends-on` path.
fn push_fresh(
    ctx: &mut Ctx<'_>,
    rules: &MergeRules,
    result: &mut Vec<KdlNode>,
    mut node: KdlNode,
    below: &str,
    written: &mut Written,
    up: Option<&Up<'_>>,
) {
    let kids = node
        .children_mut()
        .as_mut()
        .map(|c| std::mem::take(c.nodes_mut()));
    result.push(node);
    if let Some(kids) = kids {
        let i = result.len() - 1;
        descend(ctx, rules, result, i, kids, below, written, up);
    }
}

/// Merge `nodes` into the children of `result[i]`. The children are taken
/// out while they are merged, so the levels above stay readable for a
/// `depends-on` path ([`Up`]).
#[allow(clippy::too_many_arguments)]
fn descend(
    ctx: &mut Ctx<'_>,
    rules: &MergeRules,
    result: &mut [KdlNode],
    i: usize,
    nodes: Vec<KdlNode>,
    below: &str,
    written: &mut Written,
    up: Option<&Up<'_>>,
) {
    let ty = result[i].name().value().to_string();
    let off = result[i].span().offset();
    let mut kids = std::mem::take(result[i].ensure_children().nodes_mut());
    let here = Up {
        siblings: result,
        hole: i,
        up,
    };
    merge_children(
        ctx,
        rules,
        &ty,
        off,
        &mut kids,
        nodes,
        below,
        written,
        Some(&here),
    );
    *result[i].ensure_children().nodes_mut() = kids;
}

#[allow(clippy::too_many_arguments)]
fn merge_node(
    ctx: &mut Ctx<'_>,
    rules: &MergeRules,
    result: &mut [KdlNode],
    i: usize,
    mut layer: KdlNode,
    ident_args: usize,
    below: &str,
    written: &mut Written,
    up: Option<&Up<'_>>,
) {
    let base = &mut result[i];
    // Arguments: given beyond the identity, they replace the earlier ones.
    let largs: Vec<_> = layer
        .entries()
        .iter()
        .filter(|e| e.name().is_none())
        .cloned()
        .collect();
    if largs.len() > ident_args {
        let props: Vec<_> = base
            .entries()
            .iter()
            .filter(|e| e.name().is_some())
            .cloned()
            .collect();
        let old: Vec<KdlValue> = base
            .entries()
            .iter()
            .filter(|e| e.name().is_none())
            .map(|e| e.value().clone())
            .collect();
        let new: Vec<KdlValue> = largs.iter().map(|e| e.value().clone()).collect();
        if !old.is_empty() && old != new {
            let at = largs[ident_args].span().offset();
            note_kind_change(ctx, base, ident_args > 0, &old, &new, at);
        }
        *base.entries_mut() = largs;
        base.entries_mut().extend(props);
    }
    // Properties, key by key.
    duplicate_properties(ctx, &layer);
    let mut seen: Vec<String> = Vec::new();
    for e in layer.entries().iter().filter(|e| e.name().is_some()) {
        let k = e.name().map_or("", |n| n.value());
        if seen.iter().any(|s| s == k) {
            continue;
        }
        seen.push(k.to_string());
        match base
            .entries_mut()
            .iter_mut()
            .find(|b| b.name().is_some_and(|n| n.value() == k))
        {
            Some(b) => *b = e.clone(),
            None => base.entries_mut().push(e.clone()),
        }
    }
    // Children, recursively.
    if let Some(mut lc) = layer.children_mut().take() {
        let nodes = std::mem::take(lc.nodes_mut());
        descend(ctx, rules, result, i, nodes, below, written, up);
    }
}

/// A layer changed the arguments (the kind: `control "model"` over
/// `control "bang-bang"`) of a node that has properties or children from
/// below. Those stay under the rule, so an error about one of them gets a
/// note naming the change and the way out.
fn note_kind_change(
    ctx: &mut Ctx<'_>,
    base: &KdlNode,
    keyed: bool,
    old: &[KdlValue],
    new: &[KdlValue],
    at: usize,
) {
    let mut kept: Vec<usize> = base
        .entries()
        .iter()
        .filter(|e| e.name().is_some())
        .map(|e| e.span().offset())
        .collect();
    for c in base.children().map_or(&[][..], |c| c.nodes()) {
        kept.push(c.span().offset());
        kept.push(c.name().span().offset());
    }
    if kept.is_empty() {
        return;
    }
    let show = |v: &[KdlValue]| v.iter().map(show_value).collect::<Vec<_>>().join(" ");
    let ty = base.name().value();
    let note = format!(
        "`{ty}` was changed from {} to {} at {}; the values written for {} stay: to start afresh, write `remove {}` before it",
        show(old),
        show(new),
        ctx.origin(at),
        show(old),
        what(ty, old.first().filter(|_| keyed)),
    );
    for k in kept {
        ctx.trace.notes.push((k, note.clone()));
    }
}

/// The level a `remove` is at.
struct Level<'a> {
    parent: &'a str,
    parent_off: usize,
    below: &'a str,
}

fn remove(
    ctx: &mut Ctx<'_>,
    rules: &MergeRules,
    at: &Level<'_>,
    result: &mut Vec<KdlNode>,
    node: &KdlNode,
    written: &mut Written,
    lists: &mut Vec<String>,
) {
    let (parent, below) = (at.parent, at.below);
    let off = node.span().offset();
    let mut ok = true;
    for e in node.entries() {
        if e.ty().is_some() {
            ctx.err(
                e.span().offset(),
                "type annotations are not used in this file format",
            );
            ok = false;
        }
        if let Some(k) = e.name() {
            ctx.err(
                e.span().offset(),
                format!("`remove` takes no properties (found `{}=`)", k.value()),
            );
            ok = false;
        }
    }
    if node.children().is_some_and(|c| !c.nodes().is_empty()) {
        ctx.err(off, "`remove` takes no children");
        ok = false;
    }
    let args: Vec<&KdlValue> = node
        .entries()
        .iter()
        .filter(|e| e.name().is_none())
        .map(|e| e.value())
        .collect();
    let usage = "write `remove <type>` for a node identified by its type, `remove <type> <name>` for a named one";
    let ty = match args.first() {
        Some(KdlValue::String(s)) => s.clone(),
        Some(v) => {
            ctx.err_help(
                off,
                format!("`remove` needs a node type, found `{}`", show_value(v)),
                Some(usage),
            );
            return;
        }
        None => {
            ctx.err_help(
                off,
                "`remove` needs the type of the node to remove",
                Some(usage),
            );
            return;
        }
    };
    if args.len() > 2 {
        ctx.err_help(
            off,
            "`remove` takes a type and at most one name",
            Some(usage),
        );
        return;
    }
    if !ok {
        return;
    }
    let key = args.get(1).map(|v| (*v).clone());
    let place = if parent.is_empty() {
        "here".to_string()
    } else {
        format!("in this `{parent}`")
    };
    if !result.iter().any(|n| n.name().value() == ty) {
        let mut types: Vec<&str> = result.iter().map(|n| n.name().value()).collect();
        types.dedup();
        ctx.err_help(
            off,
            format!(
                "cannot remove {}: there is no `{ty}` {place} at this point",
                what(&ty, key.as_ref())
            ),
            Some(format!(
                "{}neither {below} nor this file so far defines it; a stale `remove` usually means {below} changed: delete this line",
                did_you_mean(&ty, types.iter().copied())
            )),
        );
        return;
    }
    let kind = rules.kind(parent, &ty);
    match (kind, &key) {
        (ChildKind::Keyed, None) => {
            ctx.err_help(
                off,
                format!("`remove {ty}` needs the name of the {ty} to remove"),
                Some(format!("write `remove {ty} \"<name>\"`")),
            );
            return;
        }
        (ChildKind::Single | ChildKind::List, Some(k)) => {
            ctx.err_help(
                off,
                format!(
                    "`{ty}` is not named {place}: `remove {ty}` takes no name (found {})",
                    show_value(k)
                ),
                Some(format!("write `remove {ty}`")),
            );
            return;
        }
        _ => {}
    }
    let before = result.len();
    if kind == ChildKind::Single {
        // One at most; the first if a bad file has more.
        if let Some(i) = result.iter().position(|n| n.name().value() == ty) {
            check_discarded(ctx, &result.remove(i));
        }
    } else {
        for old in result.iter().filter(|n| matches(n, &ty, key.as_ref())) {
            check_discarded(ctx, old);
        }
        result.retain(|n| !matches(n, &ty, key.as_ref()));
    }
    if result.len() == before {
        let names: Vec<String> = result
            .iter()
            .filter(|n| n.name().value() == ty)
            .filter_map(first_arg)
            .map(|v| show_value(&v))
            .collect();
        ctx.err_help(
            off,
            format!(
                "cannot remove {}: there is none {place} at this point",
                what(&ty, key.as_ref())
            ),
            Some(format!(
                "the {ty} nodes {place} are: {}; a stale `remove` usually means {below} changed: delete this line",
                names.join(", ")
            )),
        );
        return;
    }
    if at.parent_off != TOP {
        ctx.trace
            .removed
            .push((at.parent_off, ty.clone(), off, key.clone()));
    }
    let id = (ty, key);
    // Whether this file wrote the node above: `Some(true)` it created it,
    // `Some(false)` it changed one from below.
    if kind == ChildKind::List {
        lists.retain(|t| *t != id.0);
    }
    let own = written
        .iter()
        .position(|w| w.0 == at.parent_off && w.1 == id)
        .map(|p| written.remove(p).2);
    let w = what(&id.0, id.1.as_ref());
    match own {
        Some(true) => ctx.warn(
            off,
            format!("`remove` takes out {w}, which this file defined above"),
            Some("the node is not used; delete both when it is no longer needed"),
        ),
        Some(false) => ctx.warn(
            off,
            format!("`remove` takes out {w} (from {below}), which this file changed above"),
            Some("the changes above are lost with it: delete them and keep the `remove`"),
        ),
        None => {}
    }
}

// ------------------------------------------------------------------ depends-on

/// The node type of a guard line.
pub const DEPENDS_ON: &str = "depends-on";

/// A level above the one being merged: the parent's siblings, the parent
/// at `hole` (its children are the level below, taken out while they are
/// merged), and the levels above that.
struct Up<'a> {
    siblings: &'a [KdlNode],
    hole: usize,
    up: Option<&'a Up<'a>>,
}

/// One step of a `depends-on` path: a type, and the key of a named or
/// keyed type.
type Step = (String, Option<KdlValue>);

/// Take the `depends-on` lines out of `node`'s block and check them
/// against the result so far (`cur`, the level `node` goes into, and the
/// levels `up` above it). False when the block is to be skipped: a guard
/// does not hold (a warning) or is malformed (an error). A top-level
/// block left empty is dropped (the node merges as one written without a
/// block); below, an empty block stays (without it the node would be a
/// leaf that replaces the one below whole). `parent` is the type of the
/// node's parent (`""` at the top level).
fn guard(
    ctx: &mut Ctx<'_>,
    rules: &MergeRules,
    node: &mut KdlNode,
    parent: &str,
    cur: &[KdlNode],
    up: Option<&Up<'_>>,
) -> bool {
    let Some(c) = node.children_mut().as_mut() else {
        return true;
    };
    if !c.nodes().iter().any(|n| n.name().value() == DEPENDS_ON) {
        return true;
    }
    let (deps, rest): (Vec<KdlNode>, Vec<KdlNode>) = std::mem::take(c.nodes_mut())
        .into_iter()
        .partition(|n| n.name().value() == DEPENDS_ON);
    let empty = rest.is_empty();
    *c.nodes_mut() = rest;
    if empty && parent.is_empty() {
        *node.children_mut() = None;
    }
    let block = what(node.name().value(), first_arg(node).as_ref());
    let mut levels = vec![(cur, None)];
    let mut u = up;
    while let Some(x) = u {
        levels.push((x.siblings, Some(x.hole)));
        u = x.up;
    }
    levels.reverse();
    // What the skip of an overlay's block takes out of force.
    let mut lost = Vec::new();
    if rules.overlay {
        unset_by(rules, parent, node, &mut lost);
    }
    let (lost, unless) = if lost.is_empty() {
        (String::new(), "")
    } else {
        (
            format!("; {}", lost.join(", ")),
            ". What a lower layer has does not count in its place; a block applied later can set it",
        )
    };
    for d in &deps {
        let Some(path) = dep_path(ctx, rules, d) else {
            return false;
        };
        let off = d.span().offset();
        let shown = path
            .iter()
            .map(|(t, k)| what(t, k.as_ref()))
            .collect::<Vec<_>>()
            .join(" ");
        match walk(&levels, &path) {
            Err(dym) => {
                ctx.warn(
                    off,
                    format!(
                        "skipped this `{block}` block: it depends on `{shown}`, which is not defined at this point{lost}"
                    ),
                    Some(format!(
                        "{dym}a node is defined at this point when a lower layer (an included file; for saved data, the config) or this file above defines it; one a later include defines is not there yet. The block stays in the file, unused{unless}"
                    )),
                );
                return false;
            }
            Ok((parent, kids)) => {
                let want = d.children().map_or(&[][..], |c| c.nodes());
                if let Err(diff) = values_match(rules, parent, want, kids) {
                    ctx.warn(
                        off,
                        format!(
                            "skipped this `{block}` block: it depends on `{shown}` with {diff}{lost}"
                        ),
                        Some(format!(
                            "the block was made for other values (a saved result: run it again with these values, or put the values back). The block stays in the file, unused{unless}"
                        )),
                    );
                    return false;
                }
            }
        }
    }
    true
}

/// What is the case without the `replaced` children in `node`, a child of
/// a `parent`, into `out`.
fn unset_by(rules: &MergeRules, parent: &str, node: &KdlNode, out: &mut Vec<&'static str>) {
    let ty = node.name().value();
    if let Some(w) = rules.without(parent, ty) {
        if !out.contains(&w) {
            out.push(w);
        }
        return;
    }
    for c in node.children().map_or(&[][..], |c| c.nodes()) {
        unset_by(rules, ty, c, out);
    }
}

/// An overlay's block `skipped`, a child of a `parent`, does not apply: it
/// was to replace each `replaced` child it holds, so the one in `result` is
/// not the right one either. It becomes the child without a block, at the
/// skipped one's place in its file. Nothing is added to `result`.
fn unset_skipped(rules: &MergeRules, parent: &str, result: &mut [KdlNode], skipped: &KdlNode) {
    let ty = skipped.name().value();
    if rules.without(parent, ty).is_some() {
        if let Some(old) = result.iter_mut().find(|n| n.name().value() == ty) {
            let mut none = skipped.clone();
            none.entries_mut().clear();
            *none.children_mut() = None;
            *old = none;
        }
        return;
    }
    let key = match rules.kind(parent, ty) {
        ChildKind::Single => None,
        ChildKind::Keyed => match first_arg(skipped) {
            Some(k) => Some(k),
            None => return,
        },
        ChildKind::List => return,
    };
    let Some(below) = result
        .iter_mut()
        .find(|n| matches(n, ty, key.as_ref()))
        .and_then(|n| n.children_mut().as_mut())
    else {
        return;
    };
    for c in skipped.children().map_or(&[][..], |c| c.nodes()) {
        unset_skipped(rules, ty, below.nodes_mut(), c);
    }
}

/// The path of a `depends-on` line: its arguments split into type and key
/// pairs by the rules (a named or keyed type takes the next word as its
/// key). `None` after an error.
fn dep_path(ctx: &mut Ctx<'_>, rules: &MergeRules, d: &KdlNode) -> Option<Vec<Step>> {
    let off = d.span().offset();
    let usage = "write the full path from the top: `depends-on <type> [<name>] <child type> [<key>] ...`, e.g. `depends-on eddy-probe \"probe\"`";
    if d.ty().is_some() {
        ctx.err(off, "type annotations are not used in this file format");
        return None;
    }
    let mut ok = true;
    for e in d.entries() {
        if e.ty().is_some() {
            ctx.err(
                e.span().offset(),
                "type annotations are not used in this file format",
            );
            ok = false;
        }
        if let Some(k) = e.name() {
            ctx.err_help(
                e.span().offset(),
                format!("`depends-on` takes no properties (found `{}=`)", k.value()),
                Some(
                    "values that must match go in a block: `depends-on <path> { <child> <value> }`",
                ),
            );
            ok = false;
        }
    }
    if !ok {
        return None;
    }
    let args: Vec<&KdlValue> = d.entries().iter().map(|e| e.value()).collect();
    if args.is_empty() {
        ctx.err_help(off, "`depends-on` needs the path of a node", Some(usage));
        return None;
    }
    let mut path = Vec::new();
    let mut parent = String::new();
    let mut i = 0;
    while let Some(v) = args.get(i) {
        let KdlValue::String(ty) = v else {
            ctx.err_help(
                off,
                format!(
                    "`depends-on`: expected a node type at word {}, found `{}`",
                    i + 1,
                    show_value(v)
                ),
                Some(usage),
            );
            return None;
        };
        i += 1;
        if parent.is_empty() && rules.opaque.contains(&ty.as_str()) {
            ctx.err_help(
                off,
                format!("`depends-on` cannot name `{ty}`"),
                Some("name a node of the config itself"),
            );
            return None;
        }
        let key = if rules.kind(&parent, ty) == ChildKind::Keyed {
            let Some(k) = args.get(i) else {
                ctx.err_help(
                    off,
                    format!("`depends-on`: `{ty}` needs its name after it"),
                    Some(usage),
                );
                return None;
            };
            i += 1;
            Some((*k).clone())
        } else {
            None
        };
        path.push((ty.clone(), key));
        parent = ty.clone();
    }
    Some(path)
}

/// The node at `path` and its children, walking down from the top level
/// (`levels[0]`); along the levels being merged a node's children are the
/// next level. `Err` holds a did-you-mean for the first step not found.
fn walk<'a>(
    levels: &[(&'a [KdlNode], Option<usize>)],
    path: &[Step],
) -> Result<(&'a KdlNode, &'a [KdlNode]), String> {
    let mut vec: &'a [KdlNode] = levels.first().map_or(&[][..], |l| l.0);
    let mut on_chain = Some(0);
    let mut found = None;
    for (ty, key) in path {
        let Some(j) = vec.iter().rposition(|n| matches(n, ty, key.as_ref())) else {
            let same: Vec<String> = vec
                .iter()
                .filter(|n| n.name().value() == ty)
                .filter_map(first_arg)
                .filter_map(|k| k.as_string().map(str::to_owned))
                .collect();
            return Err(match key.as_ref().and_then(KdlValue::as_string) {
                Some(k) if !same.is_empty() => did_you_mean(k, same.iter().map(String::as_str)),
                _ => did_you_mean(ty, vec.iter().map(|n| n.name().value())),
            });
        };
        let n = &vec[j];
        vec = match on_chain {
            Some(d) if levels.get(d).is_some_and(|l| l.1 == Some(j)) => {
                on_chain = Some(d + 1);
                levels.get(d + 1).map_or(&[][..], |l| l.0)
            }
            _ => {
                on_chain = None;
                n.children().map_or(&[][..], |c| c.nodes())
            }
        };
        found = Some(n);
    }
    found.map(|n| (n, vec)).ok_or_else(String::new)
}

/// Two values the same: numbers by value (`15` and `15.0`), the rest
/// exactly.
fn same_value(a: &KdlValue, b: &KdlValue) -> bool {
    let num = |v: &KdlValue| match v {
        KdlValue::Integer(i) => Some(*i as f64),
        KdlValue::Float(f) => Some(*f),
        _ => None,
    };
    match (num(a), num(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// Whether each node of `want` (the values of a `depends-on` block) is
/// matched by a child of the node at the path (`have`, its type
/// `parent`): its arguments, when it gives any, all equal; each property
/// it gives equal; its own block matched the same way. `Err` says what
/// differs.
fn values_match(
    rules: &MergeRules,
    parent: &KdlNode,
    want: &[KdlNode],
    have: &[KdlNode],
) -> Result<(), String> {
    let pty = parent.name().value();
    for w in want {
        let ty = w.name().value();
        let key = (rules.kind(pty, ty) == ChildKind::Keyed)
            .then(|| first_arg(w))
            .flatten();
        let wanted = crate::effective::plain(w);
        let Some(h) = have.iter().find(|n| matches(n, ty, key.as_ref())) else {
            return Err(format!("`{wanted}`, which is not set here"));
        };
        let args = |n: &KdlNode| -> Vec<KdlValue> {
            n.entries()
                .iter()
                .filter(|e| e.name().is_none())
                .map(|e| e.value().clone())
                .collect()
        };
        let (wa, ha) = (args(w), args(h));
        let args_ok = wa.is_empty()
            || (wa.len() == ha.len() && wa.iter().zip(&ha).all(|(a, b)| same_value(a, b)));
        let props_ok = w.entries().iter().filter(|e| e.name().is_some()).all(|e| {
            h.entries()
                .iter()
                .rev()
                .find(|x| x.name().map(|n| n.value()) == e.name().map(|n| n.value()))
                .is_some_and(|x| same_value(x.value(), e.value()))
        });
        let kids_ok = match w.children() {
            None => true,
            Some(c) => h
                .children()
                .is_some_and(|hc| values_match(rules, h, c.nodes(), hc.nodes()).is_ok()),
        };
        if !(args_ok && props_ok && kids_ok) {
            return Err(format!(
                "`{wanted}`, but here it is `{}`",
                crate::effective::plain(h)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SourceMap;
    use std::path::Path;

    const RULES: MergeRules = MergeRules {
        top_named: &["stepper", "heater", "device", "axis", "macro", "set"],
        keyed: &[("device", "jumper"), ("z-tilt", "pivot")],
        lists: &[("z-tilt", "point")],
        kinds: &[("axis", "shape")],
        whole: &[("macro", "over")],
        replaced: &[("axis", "map", "the axis has no map")],
        opaque: &["set"],
        overlay: false,
    };

    fn show_nodes(nodes: &[KdlNode]) -> String {
        nodes.iter().map(show).collect::<Vec<_>>().join("; ")
    }

    fn show(n: &KdlNode) -> String {
        let mut s = n.name().value().to_string();
        for e in n.entries() {
            s.push(' ');
            if let Some(k) = e.name() {
                s.push_str(k.value());
                s.push('=');
            }
            s.push_str(&show_value(e.value()));
        }
        if let Some(c) = n.children() {
            s.push_str(" { ");
            s.push_str(&show_nodes(c.nodes()));
            s.push_str(" }");
        }
        s
    }

    /// Merge the files in order; returns the result and the context.
    fn run(files: &[&str]) -> (String, Ctx<'static>) {
        run_with(files, usize::MAX)
    }

    /// [`run`], the files from `overlays` on being blocks of overlays.
    fn run_with(files: &[&str], overlays: usize) -> (String, Ctx<'static>) {
        let mut map = SourceMap::new();
        let docs: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(i, src)| {
                map.parse(Path::new(&format!("f{i}.kdl")), src)
                    .expect("syntax")
            })
            .collect();
        let mut ctx = Ctx::with_map(map);
        let mut result = Vec::new();
        for (i, mut d) in docs.into_iter().enumerate() {
            let nodes = std::mem::take(d.nodes_mut());
            let rules = MergeRules {
                overlay: i >= overlays,
                ..RULES
            };
            merge_layer(&mut ctx, &rules, &mut result, nodes, "the included files");
        }
        (show_nodes(&result), ctx)
    }

    fn ok(files: &[&str]) -> String {
        let (r, ctx) = run(files);
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
        assert!(ctx.warnings.is_empty(), "{:?}", ctx.warnings);
        r
    }

    fn errors(files: &[&str]) -> Vec<String> {
        run(files)
            .1
            .errors
            .iter()
            .map(|e| e.message.clone())
            .collect()
    }

    #[test]
    fn top_level_nodes_merge_properties_and_children() {
        let r = ok(&[
            "stepper \"x\" motor=\"X\" { microsteps 16; run-current 0.8 }\nstepper \"y\" motor=\"Y\"",
            "stepper \"x\" motor=\"E\" { run-current 1.0; invert-direction #true }\nheater \"bed\"",
        ]);
        assert_eq!(
            r,
            "stepper \"x\" motor=\"E\" { microsteps 16; run-current 1.0; invert-direction #true }; stepper \"y\" motor=\"Y\"; heater \"bed\""
        );
    }

    #[test]
    fn top_level_node_without_a_block_merges_its_properties() {
        let r = ok(&[
            "heater \"bed\" output=\"A\" sensor=\"B\"",
            "heater \"bed\" output=\"C\"",
        ]);
        assert_eq!(r, "heater \"bed\" output=\"C\" sensor=\"B\"");
    }

    #[test]
    fn leaf_children_are_replaced_whole() {
        let r = ok(&[
            "axis \"x\" { endstop \"m:X\" trigger=\"low\" pull=\"up\"; position-max 200 }",
            "axis \"x\" { endstop \"m:Y\" trigger=\"high\" }",
        ]);
        assert_eq!(
            r,
            "axis \"x\" { endstop \"m:Y\" trigger=\"high\"; position-max 200 }"
        );
    }

    #[test]
    fn children_with_a_block_merge_recursively() {
        let r = ok(&[
            "axis \"x\" { homing { speed 5; retract 3 } }",
            "axis \"x\" { homing { retract 2; accel 100 } }",
        ]);
        assert_eq!(r, "axis \"x\" { homing { speed 5; retract 2; accel 100 } }");
    }

    #[test]
    fn keyed_children_merge_by_first_argument() {
        let r = ok(&[
            "device \"m\" { jumper \"A\"; jumper \"B\" note=1; link \"usb\" }",
            "device \"m\" { jumper \"B\" note=2; jumper \"C\" }",
        ]);
        assert_eq!(
            r,
            "device \"m\" { jumper \"A\"; jumper \"B\" note=2; link \"usb\"; jumper \"C\" }"
        );
    }

    #[test]
    fn list_children_are_replaced_as_a_set() {
        let r = ok(&[
            "z-tilt { point 1 1; point 2 2; pivot \"z0\" 0 0; tolerance 0.1 }",
            "z-tilt { point 5 5; point 6 6; point 7 7 }",
        ]);
        assert_eq!(
            r,
            "z-tilt { pivot \"z0\" 0 0; tolerance 0.1; point 5 5; point 6 6; point 7 7 }"
        );
        // A layer without the list keeps it.
        let r = ok(&["z-tilt { point 1 1 }", "z-tilt { tolerance 0.2 }"]);
        assert_eq!(r, "z-tilt { point 1 1; tolerance 0.2 }");
    }

    #[test]
    fn singleton_arguments_may_be_left_out() {
        let base = "kinematics \"corexy\" { max-velocity 300 }";
        assert_eq!(
            ok(&[base, "kinematics { max-velocity 400 }"]),
            "kinematics \"corexy\" { max-velocity 400 }"
        );
        assert_eq!(
            ok(&[base, "kinematics \"cartesian\""]),
            "kinematics \"cartesian\" { max-velocity 300 }"
        );
    }

    #[test]
    fn remove_at_any_depth() {
        let base = "stepper \"z3\" motor=\"A\"\nstepper-mirror { x 1 }\naxis \"z\" { probe-offset 1 2; max-velocity 5 }\ndevice \"m\" { jumper \"M1-DIAG\"; jumper \"M2\" }";
        let r = ok(&[
            base,
            "remove stepper \"z3\"\nremove \"stepper-mirror\"\naxis \"z\" { remove probe-offset }\ndevice \"m\" { remove jumper \"M1-DIAG\" }",
        ]);
        assert_eq!(
            r,
            "axis \"z\" { max-velocity 5 }; device \"m\" { jumper \"M2\" }"
        );
    }

    #[test]
    fn remove_of_a_list_takes_the_whole_set() {
        let r = ok(&[
            "z-tilt { point 1 1; point 2 2; tolerance 1 }",
            "z-tilt { remove point }",
        ]);
        assert_eq!(r, "z-tilt { tolerance 1 }");
    }

    #[test]
    fn remove_key_must_match_the_kind() {
        let base = "stepper \"z3\"\nstepper-mirror";
        let e = errors(&[base, "remove stepper"]);
        assert!(e[0].contains("needs the name"), "{e:?}");
        let e = errors(&[base, "remove stepper-mirror \"x\""]);
        assert!(e[0].contains("is not named"), "{e:?}");
        let e = errors(&[base, "remove stepper \"z4\""]);
        assert!(e[0].contains("cannot remove stepper \"z4\""), "{e:?}");
        let e = errors(&[base, "remove steper \"z3\""]);
        assert!(e[0].contains("no `steper`"), "{e:?}");
        let (_, ctx) = run(&[base, "remove steper \"z3\""]);
        assert!(
            ctx.errors[0]
                .help
                .as_deref()
                .unwrap_or("")
                .contains("did you mean `stepper`"),
            "{:?}",
            ctx.errors
        );
        let e = errors(&[base, "remove stepper \"z3\" x=1"]);
        assert!(e[0].contains("no properties"), "{e:?}");
        let e = errors(&[base, "remove 3"]);
        assert!(e[0].contains("needs a node type"), "{e:?}");
    }

    #[test]
    fn a_whole_type_replaces_or_stacks() {
        let base = "macro \"A\" x=1 { p \"X\"; g \"1\" }\nmacro \"B\" { g \"b\" }";
        // Written again, in another layer or in the same one: replaced.
        let again = "macro \"A\" { g \"2\" }";
        let want = "macro \"B\" { g \"b\" }; macro \"A\" { g \"2\" }";
        assert_eq!(ok(&[base, again]), want);
        assert_eq!(ok(&[&format!("{base}\n{again}")]), want);
        // Stacked: both stay, in order.
        let over = "macro \"A\" over=\"A1\" { g \"2\" }";
        let two = "macro \"A\" x=1 { p \"X\"; g \"1\" }; macro \"B\" { g \"b\" }; \
                   macro \"A\" over=\"A1\" { g \"2\" }";
        assert_eq!(ok(&[base, over]), two);
        // A plain one or a `remove` takes the whole stack.
        assert_eq!(ok(&[base, over, again]), want);
        assert_eq!(
            ok(&[base, over, "remove macro \"A\""]),
            "macro \"B\" { g \"b\" }"
        );
        // A skipped block replaces nothing.
        let (r, ctx) = run(&[base, "macro \"A\" { depends-on stepper \"q\"; g \"2\" }"]);
        assert!(ctx.errors.is_empty() && ctx.warnings.len() == 1);
        assert!(r.starts_with("macro \"A\" x=1"));
        // `depends-on` sees the last one.
        assert_eq!(
            ok(&[
                base,
                over,
                "stepper \"s\" { depends-on macro \"A\" { g \"2\" }; k 1 }"
            ]),
            format!("{two}; stepper \"s\" {{ k 1 }}")
        );
    }

    /// A replaced child never merges, in any layer.
    #[test]
    fn a_replaced_child_replaces_whole() {
        let base = "axis \"x\" { map { a 1; b 2 }; max 3 }";
        for (over, want) in [
            ("map { a 5 }", "axis \"x\" { max 3; map { a 5 } }"),
            ("map {}", "axis \"x\" { max 3; map {  } }"),
            ("map", "axis \"x\" { max 3; map }"),
            ("max 4", "axis \"x\" { map { a 1; b 2 }; max 4 }"),
        ] {
            assert_eq!(ok(&[base, &format!("axis \"x\" {{ {over} }}")]), want);
        }
        assert_eq!(
            ok(&["axis \"x\" { map { a 1 }; map { b 2 } }"]),
            "axis \"x\" { map { b 2 } }"
        );
    }

    /// A skipped overlay block takes out the replaced child it holds,
    /// wherever the guard stands, and nothing else; an ordinary layer's
    /// takes out nothing.
    #[test]
    fn a_skipped_overlay_block_unsets() {
        let base = "axis \"x\" { map { a 1 }; max 3 }; axis \"y\" { map { a 2 } }";
        let y = "axis \"y\" { map { a 2 } }";
        for over in [
            "axis \"x\" { depends-on axis \"q\"; map { a 5 } }",
            "axis \"x\" { map { depends-on axis \"q\"; a 5 } }",
            "axis \"x\" { depends-on axis \"q\"; map }",
            "axis \"x\" { depends-on axis \"x\" { max 4 }; map { a 5 } }",
        ] {
            let (r, ctx) = run_with(&[base, over], 1);
            assert_eq!(r, format!("axis \"x\" {{ map; max 3 }}; {y}"), "{over}");
            let w = &ctx.warnings;
            assert_eq!(w.len(), 1, "{w:?}");
            assert!(w[0].message.ends_with("; the axis has no map"), "{w:?}");
            let (r, ctx) = run(&[base, over]);
            assert_eq!(r, format!("axis \"x\" {{ map {{ a 1 }}; max 3 }}; {y}"));
            assert!(!ctx.warnings[0].message.contains("no map"));
            // A later block sets it again.
            let (r, _) = run_with(&[base, over, "axis \"x\" { map { a 7 } }"], 1);
            assert_eq!(r, format!("axis \"x\" {{ max 3; map {{ a 7 }} }}; {y}"));
        }
        // No such child in the block, and none below.
        let (r, ctx) = run_with(&[base, "axis \"x\" { depends-on axis \"q\"; max 5 }"], 1);
        assert_eq!(r, base);
        assert!(!ctx.warnings[0].message.contains("no map"));
        for none in ["axis \"x\" { max 3 }", "axis \"y\""] {
            let (r, _) = run_with(
                &[none, "axis \"x\" { depends-on axis \"q\"; map { a 5 } }"],
                1,
            );
            assert_eq!(r, none);
        }
    }

    /// An overlay ranks above every file by its own nodes; the rest of its
    /// file keeps its rank.
    #[test]
    fn an_overlay_ranks_by_its_nodes() {
        let block = "axis \"y\" {\n  map { a 5 }\n}";
        let (_, mut ctx) = run_with(&["axis \"x\"; axis \"y\"", block], 1);
        // As if the first file had written the block too, below another.
        let (start, end) = ctx.trace.overlays[0];
        assert!(end - start > block.find("a 5").unwrap(), "{start} {end}");
        ctx.trace.layers = vec![7, 8];
        assert_eq!(ctx.trace.rank(7, 0), 0);
        assert_eq!(ctx.trace.rank(8, 0), 1);
        assert_eq!(ctx.trace.rank(7, start + block.find("a 5").unwrap()), 2);
    }

    /// Blocks of an opaque type stay apart and unread, in the order
    /// written; `remove` takes out all of a name.
    #[test]
    fn opaque_blocks_are_collected() {
        let a = "axis \"x\"; set \"a\" { axis \"x\" { depends-on axis \"q\"; v 1 } }";
        let b = "set \"b\"; set \"a\" { axis \"x\" { v 2 } }";
        assert_eq!(
            ok(&[a, b]),
            "axis \"x\"; set \"a\" { axis \"x\" { depends-on \"axis\" \"q\"; v 1 } }; set \"b\"; set \"a\" { axis \"x\" { v 2 } }"
        );
        assert_eq!(ok(&[a, b, "remove set \"a\""]), "axis \"x\"; set \"b\"");
        let e = errors(&[a, "remove set \"c\"", "remove set"]);
        assert!(e[0].contains("cannot remove set \"c\""), "{e:?}");
        assert!(e[1].contains("needs the name"), "{e:?}");
        let (r, w) = warnings(&["axis \"x\"", "set \"a\"; remove set \"a\""]);
        assert_eq!(r, "axis \"x\"");
        assert!(w[0].0.contains("which this file defined above"), "{w:?}");
        let e = errors(&["set \"a\"; axis \"x\" { depends-on set \"a\" }"]);
        assert!(e[0].contains("cannot name `set`"), "{e:?}");
    }

    #[test]
    fn remove_then_define_defines_anew() {
        let r = ok(&[
            "heater \"bed\" output=\"A\" { max-temp 120; control \"pid\" }",
            "remove heater \"bed\"\nheater \"bed\" output=\"B\" { max-temp 100 }",
        ]);
        assert_eq!(r, "heater \"bed\" output=\"B\" { max-temp 100 }");
    }

    #[test]
    fn remove_after_the_same_files_definition_warns() {
        let (r, ctx) = run(&[
            "heater \"bed\" { max-temp 120 }",
            "heater \"bed\" { max-temp 100 }\nremove heater \"bed\"",
        ]);
        assert_eq!(r, "");
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
        assert_eq!(ctx.warnings.len(), 1);
        assert_eq!(ctx.warnings[0].file, Path::new("f1.kdl"));
        assert_eq!(ctx.warnings[0].location, Some((2, 1)));
        // In one file with no include too; the node may then be defined
        // again.
        let (r, ctx) = run(&["heater \"a\"\nremove heater \"a\"\nheater \"a\" output=\"x\""]);
        assert_eq!(r, "heater \"a\" output=\"x\"");
        assert!(ctx.errors.is_empty());
        assert_eq!(ctx.warnings.len(), 1);
    }

    /// A file that only changed an included node and then removes it is
    /// told its changes are lost, not to delete both (that would bring the
    /// included node back).
    #[test]
    fn remove_after_the_same_files_change_warns_differently() {
        let (r, ctx) = run(&[
            "heater \"bed\" { max-temp 120 }",
            "heater \"bed\" { max-target 100 }\nremove heater \"bed\"",
        ]);
        assert_eq!(r, "");
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
        assert_eq!(ctx.warnings.len(), 1);
        let w = &ctx.warnings[0];
        assert!(
            w.message
                .contains("(from the included files), which this file changed above"),
            "{w:?}"
        );
        let help = w.help.as_deref().unwrap_or("");
        assert!(help.contains("delete them and keep the `remove`"), "{w:?}");
        assert!(!help.contains("delete both"), "{w:?}");
        assert_eq!(w.location, Some((2, 1)));
    }

    /// A changed kind keeps the children from below; an error about one of
    /// them says so and names the way out.
    #[test]
    fn a_changed_kind_notes_the_kept_values() {
        let mut map = SourceMap::new();
        let mut a = map
            .parse(
                Path::new("a.kdl"),
                "heater \"bed\" {\n  control \"bang-bang\" k=1 { hysteresis 1 }\n}\n",
            )
            .unwrap();
        let mut b = map
            .parse(
                Path::new("b.kdl"),
                "heater \"bed\" {\n  control \"model\" { gain 1 }\n}\n",
            )
            .unwrap();
        let mut ctx = Ctx::with_map(map);
        let mut result = Vec::new();
        for d in [&mut a, &mut b] {
            let nodes = std::mem::take(d.nodes_mut());
            merge_layer(&mut ctx, &RULES, &mut result, nodes, "x");
        }
        let control = &result[0].children().unwrap().nodes()[0];
        let hyst = &control.children().unwrap().nodes()[0];
        assert_eq!(hyst.name().value(), "hysteresis");
        crate::unknown_child(&mut ctx, "control \"model\"", hyst, "gain");
        let k = control
            .entries()
            .iter()
            .find(|e| e.name().is_some())
            .unwrap();
        ctx.err(k.span().offset(), "unknown property `k`");
        assert_eq!(ctx.errors.len(), 2);
        for e in &ctx.errors {
            assert_eq!(e.file, Path::new("a.kdl"), "{e:?}");
            let help = e.help.as_deref().unwrap_or("");
            assert!(
                help.contains(
                    "`control` was changed from \"bang-bang\" to \"model\" at b.kdl:2:11"
                ) && help.contains("write `remove control` before it"),
                "{e:?}"
            );
        }
        // The new kind's own children get no note.
        let gain = &control.children().unwrap().nodes()[1];
        ctx.err(gain.span().offset(), "x");
        assert_eq!(ctx.errors[2].help, None);
    }

    /// A `kinds` child of another kind replaces the earlier one whole; of
    /// the same kind, or with its kind left out, it merges.
    #[test]
    fn a_kind_child_of_another_kind_starts_afresh() {
        let base = "axis \"x\" { shape \"a\" p=1 { one 1; two 2 } }";
        let top = |s: &str| ok(&[base, &format!("axis \"x\" {{ {s} }}")]);
        assert_eq!(
            top("shape \"b\" { three 3 }"),
            "axis \"x\" { shape \"b\" { three 3 } }"
        );
        assert_eq!(
            top("shape \"a\" { two 3 }"),
            "axis \"x\" { shape \"a\" p=1 { one 1; two 3 } }"
        );
        assert_eq!(
            top("shape { two 3 }"),
            "axis \"x\" { shape \"a\" p=1 { one 1; two 3 } }"
        );
        // Back again in a third layer: nothing of the first returns.
        assert_eq!(
            ok(&[
                base,
                "axis \"x\" { shape \"b\" { three 3 } }",
                "axis \"x\" { shape \"a\" { one 5 } }"
            ]),
            "axis \"x\" { shape \"a\" { one 5 } }"
        );
    }

    /// `Spots`: a value's diagnostic goes to the file and line that wrote
    /// it; of two values, the later layer's; a removed child is at its
    /// `remove`, and so is a "needs" error of the typed parse.
    #[test]
    fn spots_point_at_the_layer_that_wrote_the_value() {
        let mut map = SourceMap::new();
        // The top file is read (added to the map) before its include, as
        // the config loader does: offsets do not follow the layer order.
        let mut top = map
            .parse(
                Path::new("top.kdl"),
                "stepper \"x\" {\n  run-current 9\n  remove microsteps\n  homing { remove speed }\n}\n",
            )
            .unwrap();
        let mut base = map
            .parse(
                Path::new("base.kdl"),
                "stepper \"x\" {\n  max-current 1\n  microsteps 16\n  homing { speed 5; retract 2 }\n  run-current 0.5\n}\n",
            )
            .unwrap();
        let mut ctx = Ctx::with_map(map);
        let mut result = Vec::new();
        for d in [&mut base, &mut top] {
            let nodes = std::mem::take(d.nodes_mut());
            merge_layer(&mut ctx, &RULES, &mut result, nodes, "x");
        }
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
        let s = crate::Spots::new(&ctx, &result[0]);
        assert_eq!(s.node().to_string(), "base.kdl:1:1");
        assert_eq!(s.at(&["run-current"]).to_string(), "top.kdl:2:3");
        assert_eq!(s.at(&["max-current"]).to_string(), "base.kdl:2:3");
        // The later layer's of two, in either order.
        assert_eq!(
            s.at(&["max-current", "run-current"]).to_string(),
            "top.kdl:2:3"
        );
        assert_eq!(
            s.at(&["run-current", "max-current"]).to_string(),
            "top.kdl:2:3"
        );
        assert_eq!(s.at(&["homing/retract"]).to_string(), "base.kdl:4:21");
        assert_eq!(s.at(&["microsteps"]).to_string(), "top.kdl:3:3");
        assert_eq!(s.at(&["homing/speed"]).to_string(), "top.kdl:4:12");
        assert_eq!(s.at(&["nothing"]).to_string(), "base.kdl:1:1");
        let at = ctx.missing_at(&result[0], "microsteps");
        assert_eq!(ctx.origin(at).to_string(), "top.kdl:3:3");
        let at = ctx.missing_at(&result[0], "driver");
        assert_eq!(ctx.origin(at).to_string(), "base.kdl:1:1");
    }

    #[test]
    fn remove_of_nothing_is_an_error() {
        let e = errors(&["remove heater \"bed\""]);
        assert_eq!(e.len(), 1);
        assert!(e[0].contains("cannot remove heater \"bed\""), "{e:?}");
        let e = errors(&[
            "axis \"z\" { max-velocity 5 }",
            "axis \"z\" { remove probe-offset }",
        ]);
        assert!(e[0].contains("no `probe-offset` in this `axis`"), "{e:?}");
        // Removed twice.
        let e = errors(&[
            "heater \"bed\"",
            "remove heater \"bed\"\nremove heater \"bed\"",
        ]);
        assert_eq!(e.len(), 1, "{e:?}");
    }

    #[test]
    fn the_same_node_twice_in_one_file_merges() {
        assert_eq!(
            ok(&["stepper \"x\" a=1 b=1\nstepper \"x\" b=2 c=2"]),
            "stepper \"x\" a=1 b=2 c=2"
        );
        // Blockless children replace whole, blocks merge, a later block's
        // list replaces the set.
        assert_eq!(
            ok(&["axis \"x\" { max-velocity 1; max-velocity 2 }"]),
            "axis \"x\" { max-velocity 2 }"
        );
        assert_eq!(
            ok(&[
                "axis \"x\" { endstop \"a\" pull=\"up\"; homing { speed 5 } }\naxis \"x\" { endstop \"b\"; homing { retract 2 } }"
            ]),
            "axis \"x\" { endstop \"b\"; homing { speed 5; retract 2 } }"
        );
        assert_eq!(
            ok(&["device \"m\" { jumper \"A\" n=1; jumper \"A\" o=2 }"]),
            "device \"m\" { jumper \"A\" o=2 }"
        );
        assert_eq!(
            ok(&["z-tilt { point 1 1; point 2 2; tolerance 1 }\nz-tilt { point 5 5; point 6 6 }"]),
            "z-tilt { tolerance 1; point 5 5; point 6 6 }"
        );
    }

    /// A `remove` sees what an earlier block of the same parent wrote.
    #[test]
    fn remove_in_a_repeated_parent_warns() {
        for (files, want) in [
            (
                vec!["axis \"x\" { max-velocity 1 }\naxis \"x\" { remove max-velocity }"],
                "which this file defined above",
            ),
            (
                vec![
                    "axis \"x\" { max-velocity 1 }",
                    "axis \"x\" { max-velocity 2 }\naxis \"x\" { remove max-velocity }",
                ],
                "which this file changed above",
            ),
            (
                vec!["z-tilt { point 1 1 }\nz-tilt { remove point }"],
                "which this file defined above",
            ),
        ] {
            let (_, ctx) = run(&files);
            assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
            assert_eq!(ctx.warnings.len(), 1, "{files:?}");
            assert!(ctx.warnings[0].message.contains(want), "{:?}", ctx.warnings);
        }
    }

    #[test]
    fn duplicate_property_on_a_repeated_node() {
        for src in [
            "heater \"bed\" a=1\nheater \"bed\" a=2 a=3",
            "axis \"x\" { endstop a=1 a=2; endstop a=3 }",
            // Nodes the merge discards, at any depth.
            "axis \"x\" { endstop { f a=1 a=2 }; endstop }",
            "axis \"x\" { endstop a=1 a=2 }\naxis \"x\" { remove endstop }",
            "z-tilt { point 1 1 a=1 a=2 }\nz-tilt { point 2 2 }",
        ] {
            let e = errors(&[src]);
            assert_eq!(e, ["duplicate property `a`"], "{src}");
        }
    }

    fn warnings(files: &[&str]) -> (String, Vec<(String, String)>) {
        let (r, ctx) = run(files);
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
        let w = ctx
            .warnings
            .iter()
            .map(|w| (w.message.clone(), w.help.clone().unwrap_or_default()))
            .collect();
        (r, w)
    }

    /// A block whose `depends-on` holds is merged without the line; one
    /// whose node is missing is skipped with a warning and a did-you-mean.
    #[test]
    fn depends_on_skips_a_block_whose_node_is_missing() {
        let base = "heater \"bed\" { max-temp 120 }\naxis \"z\" { max-velocity 5 }";
        assert_eq!(
            ok(&[
                base,
                "heater \"bed\" { depends-on heater \"bed\"; max-temp 100 }"
            ]),
            "heater \"bed\" { max-temp 100 }; axis \"z\" { max-velocity 5 }"
        );
        let (r, w) = warnings(&[
            base,
            "heater \"bed\" { depends-on heater \"bd\"; max-temp 100 }",
        ]);
        assert_eq!(
            r,
            "heater \"bed\" { max-temp 120 }; axis \"z\" { max-velocity 5 }"
        );
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(
            w[0].0.contains("skipped this `heater \"bed\"` block: it depends on `heater \"bd\"`, which is not defined"),
            "{w:?}"
        );
        assert!(w[0].1.contains("did you mean `bed`?"), "{w:?}");
        // A type misspelt.
        let (_, w) = warnings(&[
            base,
            "axis \"z\" { depends-on heatr \"bed\"; max-velocity 9 }",
        ]);
        assert!(w[0].1.contains("did you mean `heater`?"), "{w:?}");
        // A child that is not there.
        let (r, w) = warnings(&[
            base,
            "axis \"z\" { depends-on heater \"bed\" control; max-velocity 9 }",
        ]);
        assert_eq!(
            r,
            "heater \"bed\" { max-temp 120 }; axis \"z\" { max-velocity 5 }"
        );
        assert!(w[0].0.contains("`heater \"bed\" control`"), "{w:?}");
        // The warning is at the `depends-on` line of its file.
        let (_, ctx) = run(&[base, "\naxis \"z\" {\n  depends-on heater \"x\"\n}"]);
        assert_eq!(ctx.warnings[0].file, Path::new("f1.kdl"));
        assert_eq!(ctx.warnings[0].location, Some((3, 3)));
    }

    /// The values a `depends-on` block names must match, only those.
    #[test]
    fn depends_on_values_must_match() {
        let base =
            "device \"m\" { jumper \"A\" on=#true; drive 15; chip \"ldc\" address=0x2a channel=0 }";
        let dep = |v: &str| format!("device \"m\" {{ depends-on device \"m\" {{ {v} }}; flag 1 }}");
        for good in [
            "drive 15",
            "drive 15.0",
            "chip \"ldc\"",
            "chip address=42",
            "jumper \"A\" on=#true",
            "drive 15; chip channel=0",
        ] {
            assert!(ok(&[base, &dep(good)]).contains("flag 1"), "{good}");
        }
        for bad in [
            "drive 16",
            "chip \"other\"",
            "chip address=43",
            "jumper \"B\"",
            "jumper \"A\" on=#false",
            "speed 3",
            "drive 15; chip channel=1",
        ] {
            let (r, w) = warnings(&[base, &dep(bad)]);
            assert!(!r.contains("flag"), "{bad}: {r}");
            assert_eq!(w.len(), 1, "{bad}: {w:?}");
            assert!(
                w[0].0.contains("skipped this `device \"m\"` block"),
                "{w:?}"
            );
        }
        let (_, w) = warnings(&[base, &dep("drive 16")]);
        assert!(
            w[0].0
                .contains("with `drive 16`, but here it is `drive 15`"),
            "{w:?}"
        );
        let (_, w) = warnings(&[base, &dep("speed 3")]);
        assert!(w[0].0.contains("`speed 3`, which is not set here"), "{w:?}");
        // A nested block of values.
        let base = "axis \"x\" { homing { speed 5; retract 2 } }";
        let d = |v: &str| {
            format!("axis \"x\" {{ depends-on axis \"x\" {{ homing {{ {v} }} }}; flag 1 }}")
        };
        assert!(ok(&[base, &d("speed 5")]).contains("flag 1"));
        assert!(warnings(&[base, &d("speed 6")]).1.len() == 1);
    }

    /// The path is always the full path from the top, also inside a
    /// nested block; the node being merged into counts with its values so
    /// far, earlier in the same file included.
    #[test]
    fn depends_on_takes_the_full_path_inside_nested_blocks() {
        let base = "axis \"x\" { homing { speed 5 } }\nheater \"bed\"";
        let r = ok(&[
            base,
            "axis \"x\" { position-max 9; homing { depends-on axis \"x\" position-max; retract 1 } }",
        ]);
        assert_eq!(
            r,
            "axis \"x\" { homing { speed 5; retract 1 }; position-max 9 }; heater \"bed\""
        );
        // Written relative (`homing`, not `axis "x" homing`): no such
        // top-level node, the block is skipped.
        let (r, w) = warnings(&[
            base,
            "axis \"x\" { homing { depends-on homing; retract 1 } }",
        ]);
        assert!(!r.contains("retract"), "{r}");
        assert_eq!(w.len(), 1);
        // A sibling block of this file above, in the node being merged
        // into, and another top-level node of this file above.
        let r = ok(&[
            base,
            "axis \"x\" { homing { retract 2 }; probe { depends-on axis \"x\" homing { retract 2; speed 5 }; a 1 } }",
        ]);
        assert!(r.contains("probe { a 1 }"), "{r}");
        let r = ok(&[
            "stepper \"e\" { run-current 1 }\naxis \"x\" { homing { depends-on stepper \"e\" { run-current 1 }; speed 1 } }",
        ]);
        assert!(r.contains("homing { speed 1 }"), "{r}");
        // A node new in this layer: its values above the block count.
        let r = ok(&["axis \"y\" { max 3; homing { depends-on axis \"y\" { max 3 }; speed 1 } }"]);
        assert_eq!(r, "axis \"y\" { max 3; homing { speed 1 } }");
        // Keyed children take their key from the path.
        let r = ok(&[
            "device \"m\" { jumper \"A\" x=1 }",
            "device \"m\" { z { depends-on device \"m\" jumper \"A\" { } ; q 1 } }",
        ]);
        assert!(r.contains("z { q 1 }"), "{r}");
    }

    /// The order rule: a node is there only once a lower layer or this
    /// file above has defined it; a later layer's node is not.
    #[test]
    fn depends_on_sees_only_what_came_before() {
        // The block before the node in the same file.
        let (r, w) = warnings(&["axis \"x\" { depends-on heater \"bed\"; a 1 }\nheater \"bed\""]);
        assert_eq!(r, "heater \"bed\"");
        assert_eq!(w.len(), 1);
        // A later layer defines it: still skipped.
        let (r, w) = warnings(&[
            "axis \"x\" { depends-on heater \"bed\"; a 1 }",
            "heater \"bed\"",
        ]);
        assert_eq!(r, "heater \"bed\"");
        assert_eq!(w.len(), 1);
        // Removed before it: skipped too.
        let (_, w) = warnings(&[
            "heater \"bed\"",
            "remove heater \"bed\"\naxis \"x\" { depends-on heater \"bed\" }",
        ]);
        assert_eq!(w.len(), 1);
        // A skipped block does not count as a definition of its node.
        let (r, w) = warnings(&[
            "heater \"a\" { depends-on heater \"none\" }\naxis \"x\" { depends-on heater \"a\" }",
        ]);
        assert_eq!(r, "");
        assert_eq!(w.len(), 2);
    }

    #[test]
    fn depends_on_problems_are_errors() {
        let e = errors(&["depends-on heater \"bed\""]);
        assert!(e[0].contains("top level"), "{e:?}");
        let e = errors(&["heater \"bed\"\naxis \"x\" { depends-on heater }"]);
        assert!(e[0].contains("`heater` needs its name"), "{e:?}");
        let e = errors(&["axis \"x\" { depends-on }"]);
        assert!(e[0].contains("needs the path"), "{e:?}");
        let e = errors(&["axis \"x\" { depends-on heater x=1 }"]);
        assert!(e[0].contains("no properties"), "{e:?}");
        let e = errors(&["axis \"x\" { depends-on 3 }"]);
        assert!(e[0].contains("expected a node type"), "{e:?}");
        let e = errors(&["axis \"x\" { (t)depends-on heater \"a\" }"]);
        assert!(e[0].contains("type annotations"), "{e:?}");
    }

    #[test]
    fn duplicate_property_in_a_merging_layer() {
        let e = errors(&["heater \"bed\" a=1", "heater \"bed\" a=2 a=3"]);
        assert!(e[0].contains("duplicate property `a`"), "{e:?}");
    }

    #[test]
    fn type_annotations_are_refused() {
        let e = errors(&["(t)stepper \"x\""]);
        assert!(e[0].contains("type annotations"), "{e:?}");
        let e = errors(&["axis \"x\" { (t)homing { speed 1 } }"]);
        assert!(e[0].contains("type annotations"), "{e:?}");
        let e = errors(&["stepper \"x\"", "remove (t)stepper \"x\""]);
        assert!(e[0].contains("type annotations"), "{e:?}");
    }

    /// Spans keep their file: a diagnostic at a merged entry points at the
    /// file and line it came from.
    #[test]
    fn diagnostics_point_at_the_right_file() {
        let mut map = SourceMap::new();
        let mut a = map
            .parse(Path::new("a.kdl"), "// base\nheater \"bed\" output=\"A\"\n")
            .unwrap();
        let mut b = map
            .parse(
                Path::new("dir/b.kdl"),
                "\n\n  heater \"bed\" sensor=\"S\"\n",
            )
            .unwrap();
        let mut ctx = Ctx::with_map(map);
        let mut result = Vec::new();
        merge_layer(
            &mut ctx,
            &RULES,
            &mut result,
            std::mem::take(a.nodes_mut()),
            "x",
        );
        merge_layer(
            &mut ctx,
            &RULES,
            &mut result,
            std::mem::take(b.nodes_mut()),
            "x",
        );
        let n = &result[0];
        let out = n.entries()[1].span().offset();
        let sen = n.entries()[2].span().offset();
        assert_eq!(ctx.origin(n.span().offset()).to_string(), "a.kdl:2:1");
        assert_eq!(ctx.origin(out).to_string(), "a.kdl:2:14");
        assert_eq!(ctx.origin(sen).to_string(), "dir/b.kdl:3:16");
        assert_eq!(ctx.file_at(sen), Path::new("dir/b.kdl"));
        ctx.err(sen, "bad");
        assert_eq!(ctx.errors[0].file, Path::new("dir/b.kdl"));
        assert_eq!(ctx.errors[0].location, Some((3, 16)));
    }

    #[test]
    fn source_map_locates_offsets() {
        let mut m = SourceMap::new();
        assert!(m.locate(0).is_none());
        assert_eq!(m.add("a".into(), "abc".into()), 0);
        assert_eq!(m.add("b".into(), "de".into()), 4);
        assert_eq!(m.locate(2).map(|l| l.2), Some(2));
        // End of input maps to its file.
        assert_eq!(
            m.locate(3).map(|l| (l.0.to_path_buf(), l.2)),
            Some(("a".into(), 3))
        );
        assert_eq!(
            m.locate(5).map(|l| (l.0.to_path_buf(), l.2)),
            Some(("b".into(), 1))
        );
        assert_eq!(m.locate(99).map(|l| l.2), Some(2));
    }
}
