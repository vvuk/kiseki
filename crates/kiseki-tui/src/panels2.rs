// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The panels of stage 2 (docs/proposals/tui-proposal.md sections 6.1 and
//! 6.4): Files, Macros, Objects, Fans and outputs. The Machine panel's
//! advanced form is in [`crate::panels`]. What the daemon does not serve
//! is said, not made up. Daemon text (file, macro, object, fan names,
//! descriptions) is drawn through [`crate::panel::clean`] and cut to its
//! column by width; what is sent is the daemon's text as it came.

use crate::ask::{Question, Target};
use crate::field::{Field, FieldUse, PATH_MAX};
use crate::numbers::{self, fan_spec};
use crate::panel::{
    Cx, Effect, KeyHint, KeyId, Panel, PanelId, Pick, Req, View, clean, fit, pad, show, strong,
    width,
};
use crate::rules::{self, exclude_why};
use crate::theme::{self, Token};
use kiseki_api::{
    Call, ExcludeObjectParams, FanSetParams, FileInfo, FilesDeleteParams, GcodeRunParams,
    JobStartParams, MacroInfo,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

fn why(cx: &Cx) -> rules::Reasons {
    rules::reasons(
        cx.blocked.as_deref(),
        cx.summary,
        cx.job().map(|j| j.state.as_str()),
    )
}

/// A size in bytes for people (`1.2 MB`).
pub fn size(b: u64) -> String {
    let f = b as f64;
    if b < 1000 {
        format!("{b} B")
    } else if f < 1e6 {
        format!("{:.1} kB", f / 1e3)
    } else if f < 1e9 {
        format!("{:.1} MB", f / 1e6)
    } else {
        format!("{:.1} GB", f / 1e9)
    }
}

/// The first row shown of a list of `n` rows in `rows` rows with `sel`
/// picked (the picked row kept in view).
fn first(sel: usize, n: usize, rows: usize) -> usize {
    if rows == 0 || n <= rows {
        return 0;
    }
    sel.saturating_sub(rows - 1).min(n - rows)
}

/// The bar of `f` (0..1) in `w` cells.
fn bar(cx: &Cx, f: f64, w: usize, tok: Token) -> Vec<Span<'static>> {
    let th = cx.th;
    let s = crate::console_tab::bar(f, w);
    let full: String = s.chars().filter(|c| *c != '░').collect();
    let rest: String = s.chars().filter(|c| *c == '░').collect();
    vec![
        Span::styled(full, th.fg(tok)),
        Span::styled(rest, th.fg(theme::SURFACE_2)),
    ]
}

/// The job's file while the job has not ended (the daemon refuses its
/// deletion and an upload over it).
fn job_file<'a>(cx: &'a Cx) -> Option<&'a str> {
    let j = cx.job()?;
    (!matches!(j.state.as_str(), "done" | "cancelled" | "failed"))
        .then_some(j.name.as_deref())
        .flatten()
}

// ------------------------------------------------------------------ Files

/// How the file list is sorted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    /// By name, A to Z.
    #[default]
    Name,
    /// By name, Z to A.
    NameDesc,
    /// Largest first.
    Size,
    /// Smallest first.
    SizeAsc,
}

impl Sort {
    fn next(self) -> Sort {
        match self {
            Sort::Name => Sort::NameDesc,
            Sort::NameDesc => Sort::Size,
            Sort::Size => Sort::SizeAsc,
            Sort::SizeAsc => Sort::Name,
        }
    }
    fn word(self) -> &'static str {
        match self {
            Sort::Name => "name ↑",
            Sort::NameDesc => "name ↓",
            Sort::Size => "size ↓",
            Sort::SizeAsc => "size ↑",
        }
    }
}

/// The daemon's G-code files: name and size, sorted, searched; print,
/// delete (asks), upload from a local path (a field), list again.
#[derive(Debug, Default)]
pub struct FilesPanel {
    /// The file picked, by name.
    pub sel: Pick,
    /// The search changed: pick again from its first match unless the
    /// picked file is among the matches (at the next sync).
    repick: bool,
    /// The order.
    pub sort: Sort,
    /// The search (case ignored; empty: every file).
    pub filter: String,
}

impl FilesPanel {
    /// The files listed now, sorted and searched.
    pub fn list<'a>(&self, cx: &'a Cx) -> Vec<&'a FileInfo> {
        let Some(fs) = cx.files().and_then(|f| f.files.as_ref()) else {
            return Vec::new();
        };
        let q = self.filter.to_lowercase();
        let mut v: Vec<&FileInfo> = fs
            .iter()
            .filter(|f| q.is_empty() || f.name.to_lowercase().contains(&q))
            .collect();
        match self.sort {
            Sort::Name => v.sort_by(|a, b| a.name.cmp(&b.name)),
            Sort::NameDesc => v.sort_by(|a, b| b.name.cmp(&a.name)),
            Sort::Size => v.sort_by(|a, b| b.size.cmp(&a.size).then(a.name.cmp(&b.name))),
            Sort::SizeAsc => v.sort_by(|a, b| a.size.cmp(&b.size).then(a.name.cmp(&b.name))),
        }
        v
    }

    /// The names listed now, in order.
    fn names<'a>(&self, cx: &'a Cx) -> Vec<&'a str> {
        self.list(cx).iter().map(|f| f.name.as_str()).collect()
    }

    /// The file picked now (`None`: none, or the picked one is not
    /// listed any more).
    pub fn picked<'a>(&self, cx: &'a Cx) -> Option<&'a FileInfo> {
        let l = self.list(cx);
        let i = self.sel.idx(&self.names(cx))?;
        l.get(i).copied()
    }

    /// Why nothing is picked.
    fn none_why(&self, cx: &Cx) -> String {
        if self.sel.gone(&self.names(cx)) {
            "The picked file is not listed any more: pick one (↑↓)".into()
        } else {
            "No file picked".into()
        }
    }

    fn move_by(&mut self, cx: &Cx, d: isize) {
        let n = self.names(cx);
        self.sel.step(&n, d);
    }
}

impl Panel for FilesPanel {
    fn id(&self) -> PanelId {
        PanelId::Files
    }
    fn title(&self) -> &'static str {
        "Files"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["files", "job"]
    }
    fn note(&self, cx: &Cx, _view: View) -> Option<String> {
        let all = cx
            .files()
            .and_then(|f| f.files.as_ref())
            .map_or(0, Vec::len);
        let n = self.list(cx).len();
        let files = if all == 1 { "file" } else { "files" };
        Some(if self.filter.is_empty() {
            format!("{all} {files} · {}", self.sort.word())
        } else {
            format!("{n} of {all} · \"{}\"", show(&self.filter, 16))
        })
    }
    fn rows(&self, cx: &Cx) -> u16 {
        self.list(cx).len() as u16 + 3
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        let n = self.names(cx);
        if std::mem::take(&mut self.repick) && self.sel.idx(&n).is_none() {
            self.sel.reset();
        }
        if cx.files().and_then(|f| f.files.as_ref()).is_some() {
            self.sel.pin(&n);
        }
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let w = area.width as usize;
        let mut v: Vec<Line> = Vec::new();
        if let Some(u) = &cx.extra.upload {
            // Bytes handed to the socket, not bytes the daemon has: it
            // says "connecting" (0 %) until connected, "sending", then
            // "sent" while the answer is awaited.
            let f = if u.connecting.is_some() {
                0.0
            } else if u.total == 0 {
                1.0
            } else {
                u.sent as f64 / u.total as f64
            };
            let label = if let Some(addr) = &u.connecting {
                format!(
                    "connecting to {} for {} ",
                    show(addr, w / 4),
                    show(&u.name, w / 4)
                )
            } else if u.sent >= u.total {
                format!("sent {}, awaiting the daemon ", show(&u.name, w / 3))
            } else {
                format!("sending {} ", show(&u.name, w / 3))
            };
            let pct = format!(" {:>3.0}%", (f * 100.0).floor());
            let mut s = vec![Span::styled(label.clone(), th.fg(theme::BUSY))];
            s.extend(bar(
                cx,
                f,
                w.saturating_sub(width(&label) + pct.len()),
                theme::BUSY,
            ));
            s.push(Span::styled(pct, th.bold(th.fg(theme::BUSY))));
            v.push(Line::from(s));
        }
        let files = cx.files();
        let listed = files.and_then(|f| f.files.as_ref());
        let list = self.list(cx);
        let running = job_file(cx);
        if listed.is_none() {
            v.push(Line::styled(
                "not listed yet (g lists the directory)",
                th.dim(),
            ));
        } else if list.is_empty() {
            v.push(Line::styled(
                if self.filter.is_empty() {
                    "no G-code files: u uploads one"
                } else {
                    "no file matches the search"
                },
                th.dim(),
            ));
        }
        // Rows left for the list (the detail rows below when zoomed).
        let extra_rows = if view == View::Zoomed { 4 } else { 0 };
        let names = self.names(cx);
        if self.sel.gone(&names) {
            v.push(Line::styled(
                fit(
                    &format!(
                        "{} is not listed any more: nothing picked (↑↓ picks)",
                        clean(self.sel.name().unwrap_or(""))
                    ),
                    w,
                ),
                th.fg(theme::WARN),
            ));
        }
        let rows = (area.height as usize).saturating_sub(v.len() + extra_rows);
        let i = self.sel.idx(&names);
        let top = first(i.unwrap_or(0), list.len(), rows);
        let sw = 10;
        let nw = w.saturating_sub(2 + sw + 2 + 9);
        for (k, f) in list.iter().enumerate().skip(top).take(rows) {
            let on = Some(k) == i;
            let mark = if running == Some(f.name.as_str()) {
                Span::styled(" printing", th.fg(theme::BUSY))
            } else {
                Span::raw("         ")
            };
            v.push(Line::from(vec![
                Span::styled(if on { "▸ " } else { "  " }, th.fg(theme::ACCENT)),
                Span::styled(
                    pad(&clean(&f.name), nw),
                    if on { strong(th) } else { th.fg(theme::TEXT_2) },
                ),
                Span::styled(format!("  {:>sw$}", size(f.size)), th.fg(theme::TEXT_3)),
                mark,
            ]));
        }
        if view == View::Zoomed {
            v.push(Line::raw(""));
            if let Some(f) = files {
                v.push(Line::from(vec![
                    Span::styled("directory ", th.fg(theme::TEXT_3)),
                    Span::raw(show(&f.dir, w.saturating_sub(10))),
                ]));
            }
            if let Some(f) = self.picked(cx) {
                v.push(Line::from(vec![
                    Span::styled("picked    ", th.fg(theme::TEXT_3)),
                    Span::raw(show(&f.name, w.saturating_sub(10))),
                    Span::styled(format!("  {} bytes", f.size), th.dim()),
                ]));
            }
            v.push(Line::styled(
                "Modified time, print time, filament and thumbnail are not served (K-894).",
                th.dim(),
            ));
        }
        Paragraph::new(v).render(area, buf);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let r = why(cx);
        let f = self.picked(cx);
        let none = || Some(self.none_why(cx));
        let uploading = cx.extra.upload.is_some();
        let mut v = vec![
            KeyHint::many(&[KeyId::Up, KeyId::Down], "↑↓", "file", None),
            KeyHint::many(&[KeyId::PageUp, KeyId::PageDown], "PgUp/Dn", "page", None),
            KeyHint::many(
                &[KeyId::Enter],
                "Enter",
                "print",
                f.map_or_else(none, |_| r.print.clone()),
            ),
            KeyHint::one(
                'd',
                "delete…",
                match f {
                    None => none(),
                    Some(f) => cx.blocked.clone().or_else(|| {
                        (job_file(cx) == Some(f.name.as_str())).then(|| {
                            "The running job prints this file: it cannot be deleted".to_string()
                        })
                    }),
                },
            ),
        ];
        if uploading {
            v.push(KeyHint::one('x', "stop upload", None));
        } else {
            v.push(KeyHint::one('u', "upload…", cx.blocked.clone()));
        }
        v.extend([
            KeyHint::one('/', "search", None),
            KeyHint::one('s', "sort", None),
            KeyHint::one('g', "list again", cx.blocked.clone()),
        ]);
        v
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Up => self.move_by(cx, -1),
            KeyId::Down => self.move_by(cx, 1),
            KeyId::PageUp => self.move_by(cx, -10),
            KeyId::PageDown => self.move_by(cx, 10),
            KeyId::Char('s') => self.sort = self.sort.next(),
            KeyId::Char('/') => {
                return Effect::Field(Field::text(
                    PanelId::Files,
                    "search",
                    FieldUse::Search,
                    64,
                    true,
                ));
            }
            KeyId::Char('u') => {
                return Effect::Field(Field::text(
                    PanelId::Files,
                    "upload local file",
                    FieldUse::Upload,
                    PATH_MAX,
                    false,
                ));
            }
            KeyId::Char('x') => return Effect::StopUpload,
            KeyId::Char('g') => {
                return Effect::Send {
                    call: Call::FilesList,
                    what: "list the files".into(),
                };
            }
            KeyId::Enter => {
                if let Some(f) = self.picked(cx) {
                    return Effect::Send {
                        call: Call::JobStart(JobStartParams {
                            file: f.name.clone(),
                            run: None,
                        }),
                        what: format!("print {}", clean(&f.name)),
                    };
                }
            }
            KeyId::Char('d') => {
                if let Some(f) = self.picked(cx) {
                    return Effect::Ask(Question {
                        panel: PanelId::Files,
                        key: 'd',
                        text: format!(
                            "Delete {} ({}) from the daemon's G-code directory? It cannot be undone.",
                            clean(&f.name),
                            size(f.size)
                        ),
                        yes: "delete".into(),
                        no: "keep it".into(),
                        call: Req::Call(Call::FilesDelete(FilesDeleteParams {
                            name: f.name.clone(),
                        })),
                        what: format!("delete {}", clean(&f.name)),
                        target: Target::File {
                            name: f.name.clone(),
                            size: f.size,
                        },
                        opened: cx.now,
                    });
                }
            }
            _ => {}
        }
        Effect::None
    }

    fn live(&mut self, what: &FieldUse, text: &str) {
        if *what == FieldUse::Search {
            self.filter = text.to_string();
            self.repick = true;
        }
    }

    fn text(&mut self, what: &FieldUse, text: &str, cx: &Cx) -> Effect {
        match what {
            FieldUse::Search => {
                self.filter = text.to_string();
                self.repick = true;
                Effect::None
            }
            FieldUse::Upload => {
                let local = text.to_string();
                let Some(name) = upload_name(&local) else {
                    return Effect::Refuse(format!(
                        "\"{}\" names no file: type the path of a local G-code file",
                        clean(&local)
                    ));
                };
                // Only a regular file, readable, within the daemon's
                // limit (checked again by the upload itself).
                let path = std::path::PathBuf::from(crate::upload::home(&local));
                match kiseki_cli::client::open_upload_source(&path) {
                    Err(e) => return Effect::Refuse(clean(&e.msg)),
                    Ok((_, len)) if len > kiseki_api::MAX_UPLOAD => {
                        return Effect::Refuse(format!(
                            "{} is {}: the daemon takes at most {}",
                            clean(&local),
                            size(len),
                            size(kiseki_api::MAX_UPLOAD)
                        ));
                    }
                    Ok(_) => {}
                }
                // The running job's file cannot be replaced (as the web
                // page; the daemon refuses it too).
                if job_file(cx) == Some(name.as_str()) {
                    return Effect::Refuse(format!(
                        "{} is the file the job prints: it cannot be replaced now",
                        clean(&name)
                    ));
                }
                // A file of that name is replaced: asks, as the web page.
                if let Some(f) = cx
                    .files()
                    .and_then(|f| f.files.as_ref())
                    .and_then(|fs| fs.iter().find(|f| f.name == name))
                {
                    return Effect::Ask(Question {
                        panel: PanelId::Files,
                        key: 'u',
                        text: format!(
                            "Replace {} ({}) in the daemon's G-code directory with {}?",
                            clean(&f.name),
                            size(f.size),
                            clean(&local)
                        ),
                        yes: "replace".into(),
                        no: "keep it".into(),
                        call: Req::Upload {
                            local,
                            name: name.clone(),
                        },
                        what: format!("upload {}", clean(&name)),
                        target: Target::File { name, size: f.size },
                        opened: cx.now,
                    });
                }
                Effect::Upload { local, name }
            }
            _ => Effect::None,
        }
    }
}

/// The name a local path is uploaded as: its last component, as it is
/// (`None`: the path names no file).
pub fn upload_name(local: &str) -> Option<String> {
    if local.is_empty() || local.ends_with('/') {
        return None;
    }
    let n = std::path::Path::new(local).file_name()?.to_str()?;
    (!n.is_empty() && n != "." && n != "..").then(|| n.to_string())
}

// ----------------------------------------------------------------- Macros

/// The config's macros by group (`macros.list`); Enter runs the picked
/// one (a form for its parameters); hidden macros in the zoomed view.
#[derive(Debug, Default)]
pub struct MacrosPanel {
    /// The macro picked, by name.
    pub sel: Pick,
}

/// The macros listed in `view`: visible ones (zoomed: hidden ones too),
/// by group (no group last), then name.
pub fn macro_list<'a>(cx: &'a Cx, view: View) -> Vec<&'a MacroInfo> {
    let Some(Ok(ms)) = &cx.extra.macros else {
        return Vec::new();
    };
    let mut v: Vec<&MacroInfo> = ms
        .iter()
        .filter(|m| m.visible || view == View::Zoomed)
        .collect();
    v.sort_by(|a, b| {
        (a.group.is_none(), &a.group, !a.visible, &a.name).cmp(&(
            b.group.is_none(),
            &b.group,
            !b.visible,
            &b.name,
        ))
    });
    v
}

impl MacrosPanel {
    fn idx(&self, l: &[&MacroInfo]) -> Option<usize> {
        let n: Vec<&str> = l.iter().map(|m| m.name.as_str()).collect();
        self.sel.idx(&n)
    }

    /// The macro picked now (`None`: none, or the picked one is not
    /// listed in this view any more).
    pub fn picked<'a>(&self, cx: &'a Cx, view: View) -> Option<&'a MacroInfo> {
        let l = macro_list(cx, view);
        l.get(self.idx(&l)?).copied()
    }
}

impl Panel for MacrosPanel {
    fn id(&self) -> PanelId {
        PanelId::Macros
    }
    fn title(&self) -> &'static str {
        "Macros"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[]
    }
    fn note(&self, cx: &Cx, view: View) -> Option<String> {
        match &cx.extra.macros {
            None => Some("not read yet".into()),
            Some(Err(_)) => Some("not read".into()),
            Some(Ok(ms)) => {
                let hidden = ms.iter().filter(|m| !m.visible).count();
                Some(match view {
                    View::Basic if hidden > 0 => {
                        format!("{} · {hidden} hidden (z)", ms.len() - hidden)
                    }
                    _ => format!("{}", macro_list(cx, view).len()),
                })
            }
        }
    }
    fn rows(&self, cx: &Cx) -> u16 {
        macro_list(cx, View::Basic).len() as u16 + 2
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let w = area.width as usize;
        let l = macro_list(cx, view);
        let mut v: Vec<Line> = Vec::new();
        match &cx.extra.macros {
            None => v.push(Line::styled("reading macros.list…", th.dim())),
            Some(Err(e)) => v.push(Line::styled(
                show(&format!("macros.list: {e} (g reads again)"), w),
                th.fg(theme::FAULT),
            )),
            Some(Ok(_)) if l.is_empty() => {
                v.push(Line::styled("the config has no macros to show", th.dim()));
            }
            Some(Ok(_)) => {}
        }
        if self.sel.name().is_some() && !l.is_empty() && self.idx(&l).is_none() {
            v.push(Line::styled(
                fit(
                    &format!(
                        "{} is not listed {}: nothing picked (↑↓ picks)",
                        clean(self.sel.name().unwrap_or("")),
                        if view == View::Zoomed {
                            "any more"
                        } else {
                            "here"
                        }
                    ),
                    w,
                ),
                th.fg(theme::WARN),
            ));
        }
        // Rows: a group heading before each group, then the macros.
        let i = self.idx(&l);
        let mut rows: Vec<(Option<usize>, Line)> = Vec::new();
        let mut group: Option<Option<&str>> = None;
        let label = |m: &MacroInfo| {
            if m.params.is_empty() {
                clean(&m.name)
            } else {
                format!("{} ({})", clean(&m.name), m.params.len())
            }
        };
        let nw = l
            .iter()
            .map(|m| width(&label(m)))
            .max()
            .unwrap_or(0)
            .clamp(6, (w / 2).max(6));
        for (k, m) in l.iter().enumerate() {
            let g = m.group.as_deref();
            if group != Some(g) {
                group = Some(g);
                rows.push((
                    None,
                    Line::styled(show(g.unwrap_or("other"), w), th.bold(th.fg(theme::TEXT_3))),
                ));
            }
            let on = Some(k) == i;
            let mut desc = clean(&m.description);
            if !m.visible {
                desc = format!("(hidden) {desc}");
            }
            if let Some(p) = &m.plugin {
                desc = format!("{desc} [plugin {}]", clean(p));
            }
            let head = pad(&label(m), nw);
            let hw = width(&head);
            rows.push((
                Some(k),
                Line::from(vec![
                    Span::styled(if on { "▸ " } else { "  " }, th.fg(theme::ACCENT)),
                    Span::styled(head, if on { strong(th) } else { th.fg(theme::TEXT) }),
                    Span::styled(
                        format!("  {}", fit(&desc, w.saturating_sub(hw + 4))),
                        th.fg(theme::TEXT_3),
                    ),
                ]),
            ));
        }
        let room =
            (area.height as usize).saturating_sub(v.len() + usize::from(view == View::Zoomed) * 3);
        let at = rows
            .iter()
            .position(|(k, _)| i.is_some() && *k == i)
            .unwrap_or(0);
        let top = first(at, rows.len(), room);
        v.extend(rows.into_iter().skip(top).take(room).map(|(_, l)| l));
        if view == View::Zoomed
            && let Some(m) = self.picked(cx, view)
        {
            v.push(Line::raw(""));
            v.push(Line::from(vec![
                Span::styled(show(&m.name, w / 2), strong(th)),
                Span::styled(
                    format!(
                        "  {}",
                        show(&m.description, w.saturating_sub(width(&m.name) + 2))
                    ),
                    th.fg(theme::TEXT_2),
                ),
            ]));
            let ps: Vec<String> = m
                .params
                .iter()
                .map(|p| format!("{}{}", clean(&p.name), if p.required { "*" } else { "" }))
                .collect();
            v.push(Line::styled(
                if ps.is_empty() {
                    "no parameters".to_string()
                } else {
                    fit(&format!("parameters: {} (* required)", ps.join(" ")), w)
                },
                th.dim(),
            ));
        }
        Paragraph::new(v).render(area, buf);
    }

    fn keys(&self, cx: &Cx, view: View) -> Vec<KeyHint> {
        let r = why(cx);
        let m = self.picked(cx, view);
        vec![
            KeyHint::many(&[KeyId::Up, KeyId::Down], "↑↓", "macro", None),
            KeyHint::many(
                &[KeyId::Enter],
                "Enter",
                match m {
                    Some(m) if !m.params.is_empty() => "run (form)",
                    _ => "run",
                },
                match m {
                    None if self.sel.name().is_some() => {
                        Some("The picked macro is not listed here: pick one (↑↓)".into())
                    }
                    None => Some("No macro picked".into()),
                    Some(_) => r.macro_run,
                },
            ),
            KeyHint::one('g', "read again", cx.blocked.clone()),
        ]
    }

    fn sync(&mut self, cx: &Cx, view: View) {
        let n: Vec<&str> = macro_list(cx, view)
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        self.sel.pin(&n);
    }

    fn act(&mut self, key: KeyId, cx: &Cx, view: View) -> Effect {
        let l = macro_list(cx, view);
        let names: Vec<&str> = l.iter().map(|m| m.name.as_str()).collect();
        match key {
            KeyId::Up => self.sel.step(&names, -1),
            KeyId::Down => self.sel.step(&names, 1),
            KeyId::Char('g') => {
                return Effect::Send {
                    call: Call::MacrosList,
                    what: "read the macros".into(),
                };
            }
            KeyId::Enter => {
                if let Some(m) = self.idx(&l).and_then(|i| l.get(i)) {
                    if m.params.is_empty() {
                        return Effect::Send {
                            call: Call::GcodeRun(GcodeRunParams {
                                line: m.name.clone(),
                            }),
                            what: clean(&m.name),
                        };
                    }
                    return Effect::Field(Field::form(PanelId::Macros, m));
                }
            }
            _ => {}
        }
        Effect::None
    }

    fn text(&mut self, what: &FieldUse, text: &str, _cx: &Cx) -> Effect {
        match what {
            FieldUse::Macro(_) => Effect::Send {
                call: Call::GcodeRun(GcodeRunParams {
                    line: text.to_string(),
                }),
                what: clean(text),
            },
            _ => Effect::None,
        }
    }
}

// ---------------------------------------------------------------- Objects

/// The job's labelled objects: the plate drawn in cells and the list, the
/// current one marked, excluded ones dimmed; exclude (asks, naming the
/// object).
#[derive(Debug, Default)]
pub struct ObjectsPanel {
    /// The object picked, by name.
    pub sel: Pick,
    /// Shown also while the job has no objects (the Tune tab).
    pub always: bool,
}

/// One object as the panel shows it.
#[derive(Debug, Clone)]
pub struct Obj<'a> {
    /// Its name.
    pub name: &'a str,
    /// Its outline's box, mm (`None`: the file gave none).
    pub bbox: Option<[f64; 4]>,
    /// Excluded.
    pub excluded: bool,
    /// Being printed.
    pub current: bool,
}

/// The running job's key for its objects (id, else name, and its object
/// count).
pub fn plate_key(cx: &Cx) -> Option<(String, u32)> {
    let j = cx.job()?;
    let k = j.id.clone().or_else(|| j.name.clone())?;
    Some((k, j.object_count.unwrap_or(0)))
}

/// The objects of the running job: `job.objects` when it was read for
/// this job, the current and excluded ones from the job object (live).
pub fn objects<'a>(cx: &'a Cx) -> Vec<Obj<'a>> {
    let Some(j) = cx.job() else {
        return Vec::new();
    };
    let key = plate_key(cx);
    let excl = j.excluded_objects.as_deref().unwrap_or(&[]);
    let cur = j.current_object.as_deref();
    match &cx.extra.plate {
        Some(p) if Some(&p.key.0) == key.as_ref().map(|k| &k.0) => match &p.got {
            Ok(r) => r
                .objects
                .iter()
                .map(|o| {
                    let bbox = (!o.polygon.is_empty()).then(|| {
                        let xs = o.polygon.iter().map(|p| p[0]);
                        let ys = o.polygon.iter().map(|p| p[1]);
                        [
                            xs.clone().fold(f64::INFINITY, f64::min),
                            ys.clone().fold(f64::INFINITY, f64::min),
                            xs.fold(f64::NEG_INFINITY, f64::max),
                            ys.fold(f64::NEG_INFINITY, f64::max),
                        ]
                    });
                    Obj {
                        name: &o.name,
                        bbox: bbox.filter(|b| b.iter().all(|x| x.is_finite())),
                        excluded: o.excluded || excl.iter().any(|e| e == &o.name),
                        current: cur == Some(o.name.as_str()),
                    }
                })
                .collect(),
            Err(_) => Vec::new(),
        },
        _ => Vec::new(),
    }
}

impl ObjectsPanel {
    fn idx(&self, l: &[Obj]) -> Option<usize> {
        let n: Vec<&str> = l.iter().map(|o| o.name).collect();
        self.sel.idx(&n)
    }

    /// The object picked now (`None`: none, or the picked one is not
    /// listed any more).
    pub fn picked<'a>(&self, cx: &'a Cx) -> Option<Obj<'a>> {
        let l = objects(cx);
        l.get(self.idx(&l)?).cloned()
    }

    fn plate(&self, buf: &mut Buffer, area: Rect, cx: &Cx, l: &[Obj]) {
        let th = cx.th;
        let Some(Ok(r)) = cx.extra.plate.as_ref().map(|p| &p.got) else {
            return;
        };
        let [x0, x1, y0, y1] = plate_view(r, l);
        if !(x1 > x0 && y1 > y0) || area.width < 4 || area.height < 3 {
            return;
        }
        let (w, h) = (area.width as f64, area.height as f64);
        buf.set_style(area, th.on(theme::TEXT_3, theme::SURFACE_2));
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                buf[(x, y)].set_symbol("·");
            }
        }
        let sel = self.idx(l).unwrap_or(usize::MAX);
        let col = |c: f64| {
            (area.x as f64 + ((c - x0) / (x1 - x0) * w).floor())
                .clamp(area.x as f64, area.right() as f64 - 1.0) as u16
        };
        // Y up: the bed's back at the top.
        let row = |c: f64| {
            (area.y as f64 + ((y1 - c) / (y1 - y0) * h).floor())
                .clamp(area.y as f64, area.bottom() as f64 - 1.0) as u16
        };
        // The picked one last: drawn over any it overlaps.
        let order = (0..l.len()).filter(|k| *k != sel).chain([sel]);
        for k in order {
            let Some(o) = l.get(k) else { continue };
            let Some(b) = o.bbox else { continue };
            let (tok, sym) = if o.excluded {
                (theme::BORDER, "░")
            } else if o.current {
                (theme::ACCENT, "█")
            } else if k == sel {
                (theme::WARN, "▓")
            } else {
                (theme::TEXT_2, "█")
            };
            let (cx0, cx1) = (col(b[0]), col(b[2]));
            let (ry0, ry1) = (row(b[3]), row(b[1]));
            for y in ry0..=ry1 {
                for x in cx0..=cx1 {
                    let c = &mut buf[(x, y)];
                    c.set_symbol(sym);
                    c.set_style(th.fg(tok));
                }
            }
        }
    }
}

/// The part of the bed the plate shows: the objects with a margin (a
/// quarter of their extent, at least 10 mm), within the bed; the whole
/// bed when no object has an outline.
fn plate_view(r: &kiseki_api::JobObjectsResult, l: &[Obj]) -> [f64; 4] {
    let bed = [r.bed.x[0], r.bed.x[1], r.bed.y[0], r.bed.y[1]];
    let mut v = [
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    for b in l.iter().filter_map(|o| o.bbox) {
        v = [
            v[0].min(b[0]),
            v[1].max(b[2]),
            v[2].min(b[1]),
            v[3].max(b[3]),
        ];
    }
    if !v.iter().all(|x| x.is_finite()) {
        return bed;
    }
    let mx = ((v[1] - v[0]) / 4.0).max(10.0);
    let my = ((v[3] - v[2]) / 4.0).max(10.0);
    [
        (v[0] - mx).max(bed[0]),
        (v[1] + mx).min(bed[1]),
        (v[2] - my).max(bed[2]),
        (v[3] + my).min(bed[3]),
    ]
}

impl Panel for ObjectsPanel {
    fn id(&self) -> PanelId {
        PanelId::Objects
    }
    fn title(&self) -> &'static str {
        "Objects"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["job"]
    }
    fn shown(&self, cx: &Cx) -> bool {
        self.always || cx.job().is_some_and(|j| j.object_count.unwrap_or(0) > 0)
    }
    fn note(&self, cx: &Cx, _view: View) -> Option<String> {
        let l = objects(cx);
        if l.is_empty() {
            return None;
        }
        let live = l.iter().filter(|o| !o.excluded).count();
        Some(format!("{live} of {} printing", l.len()))
    }
    fn rows(&self, cx: &Cx) -> u16 {
        objects(cx).len() as u16 + 2
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let l = objects(cx);
        if l.is_empty() {
            let t = match (cx.job(), &cx.extra.plate) {
                (None, _) => "no job".to_string(),
                (Some(_), Some(p)) if p.got.is_err() => format!(
                    "job.objects: {} (g reads again)",
                    p.got.as_ref().err().map_or("", |e| e.as_str())
                ),
                (Some(j), _) if j.object_count.unwrap_or(0) == 0 => {
                    "the job's file labels no objects".into()
                }
                _ => "reading job.objects…".into(),
            };
            Paragraph::new(Line::styled(clean(&t), th.dim()))
                .wrap(Wrap { trim: false })
                .render(area, buf);
            return;
        }
        // The plate left (zoomed: most of the area), the list right.
        let list_w = if view == View::Zoomed {
            (area.width / 3).max(24)
        } else {
            (area.width * 2 / 5).max(20)
        }
        .min(area.width);
        let plate_w = area.width.saturating_sub(list_w + 1);
        if plate_w >= 8 {
            // A cell is about twice as high as wide: the bed's rows are
            // half its columns (for a square bed), at most the area.
            let bed = match cx.extra.plate.as_ref().map(|p| &p.got) {
                Some(Ok(r)) => {
                    let v = plate_view(r, &l);
                    (v[3] - v[2]) / (v[1] - v[0]).max(1e-9)
                }
                _ => 1.0,
            };
            let mut pw = plate_w;
            let mut h = (f64::from(pw) * bed / 2.0).round() as u16;
            if h > area.height {
                h = area.height;
                pw = ((f64::from(h) * 2.0 / bed.max(1e-3)).round() as u16).min(plate_w);
            }
            self.plate(buf, Rect::new(area.x, area.y, pw, h.max(1)), cx, &l);
        }
        let lr = Rect::new(area.right() - list_w, area.y, list_w, area.height);
        let w = lr.width as usize;
        let i = self.idx(&l);
        let mut v = Vec::new();
        if i.is_none()
            && let Some(n) = self.sel.name()
        {
            v.push(Line::styled(
                fit(&format!("{} is not listed any more: ↑↓ picks", clean(n)), w),
                th.fg(theme::WARN),
            ));
        }
        let rows = (lr.height as usize).saturating_sub(v.len());
        let top = first(i.unwrap_or(0), l.len(), rows);
        for (k, o) in l.iter().enumerate().skip(top).take(rows) {
            let on = Some(k) == i;
            let (dot, tok) = if o.excluded {
                ("✕", theme::TEXT_3)
            } else if o.current {
                ("●", theme::ACCENT)
            } else {
                ("○", theme::TEXT_2)
            };
            let st = if o.excluded {
                th.dim().add_modifier(ratatui::style::Modifier::CROSSED_OUT)
            } else if on {
                strong(th)
            } else {
                th.fg(theme::TEXT)
            };
            v.push(Line::from(vec![
                Span::styled(if on { "▸" } else { " " }, th.fg(theme::ACCENT)),
                Span::styled(format!("{dot} "), th.fg(tok)),
                Span::styled(show(o.name, w.saturating_sub(3)), st),
            ]));
        }
        Paragraph::new(v).render(lr, buf);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let l = objects(cx);
        let live = l.iter().filter(|o| !o.excluded).count();
        let o = self.picked(cx);
        let x = match &o {
            None if self.sel.name().is_some() && !l.is_empty() => {
                Some("The picked object is not listed any more: pick one (↑↓)".into())
            }
            None => Some("No object picked".into()),
            Some(o) if o.excluded => Some("It is excluded already".into()),
            Some(_) => exclude_why(
                cx.blocked.as_deref(),
                cx.job().map(|j| j.state.as_str()),
                live,
            ),
        };
        vec![
            KeyHint::many(&[KeyId::Up, KeyId::Down], "↑↓", "object", None),
            KeyHint::one('x', "exclude…", x),
            KeyHint::one(
                'g',
                "read again",
                cx.blocked
                    .clone()
                    .or_else(|| cx.job().is_none().then(|| "No job".into())),
            ),
        ]
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        let n: Vec<&str> = objects(cx).iter().map(|o| o.name).collect();
        self.sel.pin(&n);
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        let l = objects(cx);
        let names: Vec<&str> = l.iter().map(|o| o.name).collect();
        match key {
            KeyId::Up => self.sel.step(&names, -1),
            KeyId::Down => self.sel.step(&names, 1),
            KeyId::Char('g') => {
                return Effect::Send {
                    call: Call::JobObjects,
                    what: "read the job's objects".into(),
                };
            }
            KeyId::Char('x') => {
                let (Some(o), Some((job, _))) =
                    (self.idx(&l).and_then(|i| l.get(i)), plate_key(cx))
                else {
                    return Effect::None;
                };
                let jname = cx
                    .job()
                    .and_then(|j| j.name.clone())
                    .unwrap_or_else(|| "the job".into());
                let resolved = match cx.extra.plate.as_ref().map(|p| &p.got) {
                    Some(Ok(r)) => r.job.clone(),
                    _ => None,
                };
                return Effect::Ask(Question {
                    panel: PanelId::Objects,
                    key: 'x',
                    text: format!(
                        "Exclude {} from {}? It is not printed from now on; this cannot be undone.",
                        clean(o.name),
                        clean(&jname)
                    ),
                    yes: "exclude".into(),
                    no: "keep printing it".into(),
                    call: Req::Call(Call::JobExcludeObject(ExcludeObjectParams {
                        name: o.name.to_string(),
                        job: resolved,
                    })),
                    what: format!("exclude {}", clean(o.name)),
                    target: Target::Object {
                        job,
                        name: o.name.to_string(),
                    },
                    opened: cx.now,
                });
            }
            _ => {}
        }
        Effect::None
    }
}

// ----------------------------------------------------------- Fans, LEDs

/// Every fan with a bar; a fan set by hand adjustable (←→ by 10 %, held
/// keys act once per run; `e` types the value); a fan set by a rule shows
/// the rule. LEDs shown read-only (`led.set` is not served: K-895).
#[derive(Debug, Default)]
pub struct FansPanel {
    /// The fan picked, by name.
    pub sel: Pick,
}

/// Why the fan `f` cannot be set by hand now.
fn fan_why(cx: &Cx, f: &kiseki_api::objects::FanObj) -> Option<String> {
    why(cx).heat.or_else(|| {
        f.rule
            .as_ref()
            .map(|r| format!("Set by its rule ({})", clean(r)))
    })
}

impl FansPanel {
    fn names<'a>(cx: &'a Cx) -> Vec<&'a str> {
        cx.fans().iter().map(|(n, _)| *n).collect()
    }

    /// The fan picked (`None`: none, or the picked one is gone).
    fn picked<'a>(&self, cx: &'a Cx) -> Option<(&'a str, &'a kiseki_api::objects::FanObj)> {
        let fs = cx.fans();
        fs.get(self.sel.idx(&Self::names(cx))?).copied()
    }
}

fn led_swatch(th: &crate::theme::Theme, c: &[f64; 4]) -> Span<'static> {
    let q = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    // White adds to every channel (an RGBW LED shown as RGB).
    let wv = c[3].clamp(0.0, 1.0);
    let rgb = (
        q((c[0] + wv).min(1.0)),
        q((c[1] + wv).min(1.0)),
        q((c[2] + wv).min(1.0)),
    );
    if th.colour {
        Span::styled(
            "■",
            ratatui::style::Style::new().fg(Color::Rgb(rgb.0, rgb.1, rgb.2)),
        )
    } else {
        Span::raw(if c.iter().any(|x| *x > 0.0) {
            "■"
        } else {
            "□"
        })
    }
}

impl Panel for FansPanel {
    fn id(&self) -> PanelId {
        PanelId::Fans
    }
    fn title(&self) -> &'static str {
        "Fans and outputs"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["fans.", "leds."]
    }
    fn rows(&self, cx: &Cx) -> u16 {
        (cx.fans().len() + cx.leds().len()) as u16 + 3
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let w = area.width as usize;
        let fans = cx.fans();
        let nw = fans
            .iter()
            .map(|(n, _)| width(&clean(n)))
            .chain(cx.leds().iter().map(|(n, _)| width(&clean(n))))
            .max()
            .unwrap_or(0)
            .clamp(6, 18);
        let mut v = Vec::new();
        if fans.is_empty() {
            v.push(Line::styled("no fans", th.dim()));
        }
        if self.sel.gone(&Self::names(cx)) {
            v.push(Line::styled(
                fit(
                    &format!(
                        "{} is not listed any more: ↑↓ picks",
                        clean(self.sel.name().unwrap_or(""))
                    ),
                    w,
                ),
                th.fg(theme::WARN),
            ));
        }
        let sel = self.sel.idx(&Self::names(cx));
        for (i, (name, f)) in fans.iter().enumerate() {
            let on = Some(i) == sel;
            let d = f.duty.unwrap_or(0.0).clamp(0.0, 1.0);
            let how = if let Some(r) = &f.rule {
                format!("rule {}", clean(r))
            } else if f.forced == Some(true) {
                format!(
                    "held on by {}",
                    f.heater.as_deref().map_or("its heater".into(), clean)
                )
            } else if let Some(h) = &f.heater {
                format!("by hand · linked to {}", clean(h))
            } else {
                "by hand".into()
            };
            let bw = w.saturating_sub(2 + nw + 1 + 6 + 2).clamp(4, 24);
            let mut s = vec![
                Span::styled(if on { "▸ " } else { "  " }, th.fg(theme::ACCENT)),
                Span::styled(
                    pad(&clean(name), nw + 1),
                    if on { strong(th) } else { th.fg(theme::TEXT) },
                ),
            ];
            s.extend(bar(
                cx,
                d,
                bw,
                if f.rule.is_some() {
                    theme::TEXT_3
                } else {
                    theme::ACCENT
                },
            ));
            s.push(Span::styled(format!(" {:>4.0}%", d * 100.0), strong(th)));
            let used: usize = s.iter().map(Span::width).sum();
            s.push(Span::styled(
                format!("  {}", fit(&how, w.saturating_sub(used + 2))),
                th.fg(theme::TEXT_3),
            ));
            v.push(Line::from(s));
            if view == View::Zoomed && f.set_duty.is_some() && f.set_duty != f.duty {
                v.push(Line::styled(
                    format!("    set {:.0}%", f.set_duty.unwrap_or(0.0) * 100.0),
                    th.dim(),
                ));
            }
        }
        let leds = cx.leds();
        if !leds.is_empty() {
            v.push(Line::raw(""));
            v.push(Line::styled(
                "LEDs · read-only (K-895)",
                th.fg(theme::TEXT_3),
            ));
            for (name, l) in leds {
                let mut s = vec![
                    Span::raw("  "),
                    Span::styled(pad(&clean(name), nw + 1), th.fg(theme::TEXT)),
                    Span::styled(
                        format!("{:<9}", fit(&clean(&l.kind), 8)),
                        th.fg(theme::TEXT_3),
                    ),
                ];
                match (&l.brightness, &l.colors) {
                    (Some(b), _) => s.push(Span::raw(format!("{:.0}%", b * 100.0))),
                    (None, Some(cs)) => {
                        let room = w.saturating_sub(2 + nw + 1 + 9);
                        for c in cs.iter().take(room.saturating_sub(4)) {
                            s.push(led_swatch(th, c));
                        }
                        if cs.len() > room.saturating_sub(4) {
                            s.push(Span::styled(
                                format!(" +{}", cs.len() - room.saturating_sub(4)),
                                th.dim(),
                            ));
                        }
                    }
                    (None, None) => s.push(Span::styled("—", th.dim())),
                }
                v.push(Line::from(s));
            }
        }
        Paragraph::new(v).render(area, buf);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let n = cx.fans().len();
        let w = match self.picked(cx) {
            None if self.sel.gone(&Self::names(cx)) => {
                Some("The picked fan is not listed any more: pick one (↑↓)".to_string())
            }
            None => Some("No fan".to_string()),
            Some((_, f)) => fan_why(cx, f),
        };
        let mut v = Vec::new();
        if n > 1 {
            v.push(KeyHint::many(&[KeyId::Up, KeyId::Down], "↑↓", "fan", None));
        }
        v.push(KeyHint::many(
            &[KeyId::Left, KeyId::Right],
            "←→",
            "fan −/+10%",
            w.clone(),
        ));
        v.push(KeyHint::one('e', "type value", w));
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Left | KeyId::Right)
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        self.sel.pin(&Self::names(cx));
    }

    fn held_alt(&self, _key: KeyId) -> &'static str {
        "type the value (e)"
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        let names = Self::names(cx);
        match key {
            KeyId::Up => self.sel.step(&names, -1),
            KeyId::Down => self.sel.step(&names, 1),
            KeyId::Left | KeyId::Right => {
                let Some((name, f)) = self.picked(cx) else {
                    return Effect::None;
                };
                let sign = if key == KeyId::Left { -1.0 } else { 1.0 };
                let d = f.set_duty.or(f.duty).unwrap_or(0.0);
                let nd = (((d * 10.0).round() + sign) / 10.0).clamp(0.0, 1.0);
                if (nd - d).abs() < 1e-9 {
                    return Effect::None;
                }
                return fan_send(name, nd);
            }
            KeyId::Char('e') => {
                if let Some((name, _)) = self.picked(cx) {
                    return Effect::Field(Field::new(
                        PanelId::Fans,
                        fan_spec(&clean(name)),
                        FieldUse::Fan(name.to_string()),
                        "",
                    ));
                }
            }
            _ => {}
        }
        Effect::None
    }

    fn field(&mut self, what: &FieldUse, v: Option<f64>, _cx: &Cx) -> Effect {
        match (what, v) {
            (FieldUse::Fan(n), Some(v)) => fan_send(n, v / 100.0),
            _ => Effect::None,
        }
    }
}

fn fan_send(name: &str, duty: f64) -> Effect {
    Effect::Send {
        call: Call::FanSet(FanSetParams {
            fan: name.to_string(),
            duty,
        }),
        what: format!(
            "{} fan {} %",
            clean(name),
            numbers::show((duty * 100.0).round())
        ),
    }
}
