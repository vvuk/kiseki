// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The line editor of the console and the TUI: a pure state machine (a
//! key in, the buffer, the cursor and an action out), with history,
//! reverse search and completion. No terminal I/O here: the front ends
//! (`term.rs`, `tui.rs`) turn terminal events into [`Key`]s and draw
//! [`Editor::view`].

use ratatui::text::Span;
use std::path::{Path, PathBuf};

/// A key, as the editor sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A printable character.
    Char(char),
    /// Enter.
    Enter,
    /// Backspace.
    Backspace,
    /// Delete.
    Delete,
    /// Cursor left.
    Left,
    /// Cursor right.
    Right,
    /// Home.
    Home,
    /// End.
    End,
    /// Cursor up.
    Up,
    /// Cursor down.
    Down,
    /// Tab.
    Tab,
    /// Escape.
    Esc,
    /// Ctrl-Left (word left).
    CtrlLeft,
    /// Ctrl-Right (word right).
    CtrlRight,
    /// Ctrl and a letter (lower case).
    Ctrl(char),
    /// Alt and a letter (lower case).
    Alt(char),
}

/// What a key asks the front end to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Redraw the line (or nothing changed).
    None,
    /// Enter: run this line.
    Submit(String),
    /// Ctrl-D on an empty line: end of input.
    Eof,
    /// Ctrl-C on an empty line.
    Interrupt,
    /// Ctrl-L: redraw the screen.
    Redraw,
    /// Tab with several candidates and no common prefix to add: show them.
    Candidates(Vec<String>),
}

/// The most history entries kept (in memory and in the file).
pub const HISTORY_MAX: usize = 1000;

/// Completion candidates for the text before the cursor: (byte start of
/// the word being completed, full replacements for that word).
pub trait Completer {
    /// Candidates for `before` (the line up to the cursor).
    fn complete(&self, before: &str) -> (usize, Vec<String>);
}

/// No completion.
#[cfg_attr(not(test), allow(dead_code))]
pub struct NoCompletion;

impl Completer for NoCompletion {
    fn complete(&self, before: &str) -> (usize, Vec<String>) {
        (before.len(), Vec::new())
    }
}

/// The editor.
#[derive(Debug, Default)]
pub struct Editor {
    buf: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    /// Browsing the history: the entry shown.
    hist_pos: Option<usize>,
    /// The line being typed before browsing started.
    saved: Vec<char>,
    /// Reverse search: the query and the entry matched.
    search: Option<(String, Option<usize>)>,
    /// The last killed text (Ctrl-Y puts it back).
    kill: Vec<char>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    /// An empty editor with this history (oldest first).
    pub fn new(history: Vec<String>) -> Editor {
        let mut e = Editor::default();
        let n = history.len().saturating_sub(HISTORY_MAX);
        e.history = history.into_iter().skip(n).collect();
        e
    }

    /// The line.
    pub fn line(&self) -> String {
        self.buf.iter().collect()
    }

    /// The cursor (in characters).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The history, oldest first (tests).
    #[cfg(test)]
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// The prompt to show instead of the usual one (reverse search).
    pub fn search_prompt(&self) -> Option<String> {
        self.search.as_ref().map(|(q, m)| {
            if m.is_none() && !q.is_empty() {
                format!("(failing search) `{q}': ")
            } else {
                format!("(search) `{q}': ")
            }
        })
    }

    /// Replace the line (cursor at its end).
    pub fn set_line(&mut self, s: &str) {
        self.buf = s.chars().collect();
        self.cursor = self.buf.len();
    }

    fn push_history(&mut self, l: &str) {
        if l.trim().is_empty() || self.history.last().is_some_and(|h| h == l) {
            return;
        }
        self.history.push(l.to_string());
        if self.history.len() > HISTORY_MAX {
            self.history.remove(0);
        }
    }

    fn word_left(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && !is_word(self.buf[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_word(self.buf[i - 1]) {
            i -= 1;
        }
        i
    }

    fn word_right(&self) -> usize {
        let mut i = self.cursor;
        while i < self.buf.len() && !is_word(self.buf[i]) {
            i += 1;
        }
        while i < self.buf.len() && is_word(self.buf[i]) {
            i += 1;
        }
        i
    }

    /// Start of the whitespace-separated word before the cursor (Ctrl-W).
    fn big_word_left(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && self.buf[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.buf[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn kill_range(&mut self, a: usize, b: usize) {
        if a < b {
            self.kill = self.buf.drain(a..b).collect();
            self.cursor = a;
        }
    }

    fn history_to(&mut self, pos: Option<usize>) {
        if self.hist_pos.is_none() {
            self.saved = self.buf.clone();
        }
        self.hist_pos = pos;
        match pos {
            Some(i) => {
                let s = self.history[i].clone();
                self.set_line(&s);
            }
            None => {
                self.buf = std::mem::take(&mut self.saved);
                self.cursor = self.buf.len();
            }
        }
    }

    /// The newest history entry before `before` (exclusive) containing `q`.
    fn find(&self, q: &str, before: usize) -> Option<usize> {
        (0..before.min(self.history.len()))
            .rev()
            .find(|i| self.history[*i].contains(q))
    }

    fn search_key(&mut self, k: Key) -> Option<Action> {
        let (mut q, mut m) = self.search.take()?;
        match k {
            Key::Char(c) => {
                q.push(c);
                m = self.find(&q, m.map_or(self.history.len(), |i| i + 1));
            }
            Key::Backspace => {
                q.pop();
                m = self.find(&q, self.history.len());
            }
            Key::Ctrl('r') => {
                if let Some(n) = self.find(&q, m.unwrap_or(self.history.len())) {
                    m = Some(n);
                }
            }
            Key::Ctrl('g') | Key::Esc | Key::Ctrl('c') => {
                // Cancelled: the line as it was.
                self.buf = std::mem::take(&mut self.saved);
                self.cursor = self.buf.len();
                return Some(Action::None);
            }
            Key::Enter | Key::Ctrl('j') | Key::Ctrl('m') => {
                // Enter never runs a line from a search: it accepts the
                // match into the edit line (a failing search: what was
                // typed), and a second Enter runs it. So text typed into a
                // search is never run as a different line.
                self.accept_search(&q, m);
                return Some(Action::None);
            }
            _ => {
                // Accept the match (a failing search: what was typed),
                // then handle the key as usual.
                self.accept_search(&q, m);
                return None;
            }
        }
        if let Some(i) = m {
            let s = self.history[i].clone();
            self.set_line(&s);
        }
        self.search = Some((q, m));
        Some(Action::None)
    }

    fn accept_search(&mut self, q: &str, m: Option<usize>) {
        match m {
            Some(i) => {
                let s = self.history[i].clone();
                self.set_line(&s);
            }
            None => self.set_line(q),
        }
        self.saved.clear();
    }

    /// One key.
    pub fn key(&mut self, k: Key, comp: &dyn Completer) -> Action {
        if self.search.is_some()
            && let Some(a) = self.search_key(k)
        {
            return a;
        }
        let n = self.buf.len();
        match k {
            Key::Char(c) => {
                if !c.is_control() {
                    self.buf.insert(self.cursor, c);
                    self.cursor += 1;
                }
            }
            Key::Enter | Key::Ctrl('j') | Key::Ctrl('m') => {
                let l = self.line();
                self.push_history(&l);
                self.buf.clear();
                self.cursor = 0;
                self.hist_pos = None;
                self.saved.clear();
                return Action::Submit(l);
            }
            Key::Backspace | Key::Ctrl('h') => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.buf.remove(self.cursor);
                }
            }
            Key::Delete => {
                if self.cursor < n {
                    self.buf.remove(self.cursor);
                }
            }
            Key::Ctrl('d') => {
                if n == 0 {
                    return Action::Eof;
                }
                if self.cursor < n {
                    self.buf.remove(self.cursor);
                }
            }
            Key::Ctrl('c') => {
                if n == 0 {
                    return Action::Interrupt;
                }
                self.buf.clear();
                self.cursor = 0;
                self.hist_pos = None;
                self.saved.clear();
            }
            Key::Left | Key::Ctrl('b') => self.cursor = self.cursor.saturating_sub(1),
            Key::Right | Key::Ctrl('f') => self.cursor = (self.cursor + 1).min(n),
            Key::Home | Key::Ctrl('a') => self.cursor = 0,
            Key::End | Key::Ctrl('e') => self.cursor = n,
            Key::CtrlLeft | Key::Alt('b') => self.cursor = self.word_left(),
            Key::CtrlRight | Key::Alt('f') => self.cursor = self.word_right(),
            Key::Ctrl('k') => self.kill_range(self.cursor, n),
            Key::Ctrl('u') => self.kill_range(0, self.cursor),
            Key::Ctrl('w') => self.kill_range(self.big_word_left(), self.cursor),
            Key::Alt('d') => self.kill_range(self.cursor, self.word_right()),
            Key::Ctrl('y') => {
                let k = self.kill.clone();
                for (i, c) in k.into_iter().enumerate() {
                    self.buf.insert(self.cursor + i, c);
                }
                self.cursor += self.kill.len();
            }
            Key::Ctrl('l') => return Action::Redraw,
            Key::Up | Key::Ctrl('p') => {
                let next = match self.hist_pos {
                    None => self.history.len().checked_sub(1),
                    Some(i) => Some(i.saturating_sub(1)),
                };
                if next.is_some() {
                    self.history_to(next);
                }
            }
            Key::Down | Key::Ctrl('n') => {
                if let Some(i) = self.hist_pos {
                    let next = (i + 1 < self.history.len()).then_some(i + 1);
                    self.history_to(next);
                }
            }
            Key::Ctrl('r') => {
                self.saved = self.buf.clone();
                self.search = Some((String::new(), None));
            }
            Key::Tab => return self.complete(comp),
            _ => {}
        }
        Action::None
    }

    fn complete(&mut self, comp: &dyn Completer) -> Action {
        let before: String = self.buf[..self.cursor].iter().collect();
        let (start, mut cands) = comp.complete(&before);
        cands.sort();
        cands.dedup();
        let start_chars = before[..start.min(before.len())].chars().count();
        let typed: String = self.buf[start_chars..self.cursor].iter().collect();
        let replace = |e: &mut Editor, with: &str| {
            e.buf.drain(start_chars..e.cursor);
            for (i, c) in with.chars().enumerate() {
                e.buf.insert(start_chars + i, c);
            }
            e.cursor = start_chars + with.chars().count();
        };
        match cands.len() {
            0 => Action::None,
            1 => {
                let mut w = cands[0].clone();
                if !w.ends_with('/') && self.cursor == self.buf.len() {
                    w.push(' ');
                }
                replace(self, &w);
                Action::None
            }
            _ => {
                let mut p = cands[0].clone();
                for c in &cands[1..] {
                    while !c.starts_with(&p) {
                        p.pop();
                    }
                }
                if p.chars().count() > typed.chars().count() {
                    replace(self, &p);
                    Action::None
                } else {
                    Action::Candidates(cands)
                }
            }
        }
    }

    /// The visible part of the line in `width` columns and the cursor's
    /// column in it: the line scrolls sideways so the cursor stays in
    /// view; wide characters count their display width.
    pub fn view(&self, width: usize) -> (String, usize) {
        let width = width.max(2);
        let w = |c: &char| Span::raw(c.to_string()).width();
        let mut start = 0;
        let mut before: usize = self.buf[..self.cursor].iter().map(w).sum();
        // Keep the cursor inside, one column left for it.
        while before >= width && start < self.cursor {
            before -= w(&self.buf[start]);
            start += 1;
        }
        let mut s = String::new();
        let mut used = 0;
        for c in &self.buf[start..] {
            let cw = w(c);
            if used + cw > width {
                break;
            }
            used += cw;
            s.push(*c);
        }
        (s, before)
    }
}

/// `~` or `~/...` at the start of a local path: `$HOME` (no shell
/// expands it in the console); anything else unchanged.
pub fn expand_tilde(p: &str) -> PathBuf {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
    match (p, home) {
        ("~", Some(h)) => PathBuf::from(h),
        (p, Some(h)) if p.starts_with("~/") => Path::new(&h).join(&p[2..]),
        _ => PathBuf::from(p),
    }
}

/// The console's completion: the first word from the command words,
/// local paths after `upload` and `batch`.
pub struct ConsoleCompleter {
    /// The words offered for the first word.
    pub words: Vec<&'static str>,
}

/// The commands whose arguments are local files.
pub const LOCAL_FILE_COMMANDS: [&str; 2] = ["upload", "batch"];

impl Completer for ConsoleCompleter {
    fn complete(&self, before: &str) -> (usize, Vec<String>) {
        let start = before.rfind(char::is_whitespace).map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        });
        let word = &before[start..];
        let first = before[..start].split_whitespace().next();
        match first {
            None => (
                start,
                self.words
                    .iter()
                    .filter(|w| w.starts_with(word))
                    .map(|w| w.to_string())
                    .collect(),
            ),
            Some(cmd) if LOCAL_FILE_COMMANDS.contains(&cmd) && !word.starts_with("--") => {
                (start, local_paths(word))
            }
            _ => (start, Vec::new()),
        }
    }
}

/// Local paths starting with `word` (as typed: a leading `~` stays).
pub fn local_paths(word: &str) -> Vec<String> {
    let (dir, name) = match word.rfind('/') {
        Some(i) => (&word[..=i], &word[i + 1..]),
        None if word == "~" => return vec!["~/".into()],
        None => ("", word),
    };
    let real = if dir.is_empty() {
        PathBuf::from(".")
    } else {
        expand_tilde(dir)
    };
    let Ok(rd) = std::fs::read_dir(&real) else {
        return Vec::new();
    };
    let mut v = Vec::new();
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !n.starts_with(name) || (n.starts_with('.') && !name.starts_with('.')) {
            continue;
        }
        let is_dir = e.path().is_dir();
        v.push(format!("{dir}{n}{}", if is_dir { "/" } else { "" }));
    }
    v.sort();
    v
}

/// The history file: `$XDG_STATE_HOME/kiseki/history`, else
/// `~/.local/state/kiseki/history`.
pub fn history_path() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    let base = env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| env("HOME").map(|h| Path::new(&h).join(".local/state")))?;
    Some(base.join("kiseki/history"))
}

/// The history in a file (missing or unreadable: none). A file of more
/// than twice the bound is compacted (temporary file, then rename).
pub fn load_history(p: Option<&Path>) -> Vec<String> {
    // Read lossily: a stray bad byte must not lose the whole history.
    let Some(s) = p
        .and_then(|p| std::fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
    else {
        return Vec::new();
    };
    let v: Vec<String> = s.lines().map(String::from).collect();
    let n = v.len().saturating_sub(HISTORY_MAX);
    let kept: Vec<String> = v.into_iter().skip(n).collect();
    if n > HISTORY_MAX
        && let Some(p) = p
    {
        let mut t = kept.join("\n");
        t.push('\n');
        let tmp = p.with_extension(format!("tmp{}", std::process::id()));
        if std::fs::write(&tmp, t).is_ok() && std::fs::rename(&tmp, p).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    kept
}

/// Append one line to the history file (errors ignored: the history is a
/// convenience). Appending, not rewriting, so two consoles add to each
/// other's history instead of the last one replacing it.
pub fn append_history(p: Option<&Path>, line: &str) {
    use std::io::Write;
    let Some(p) = p else { return };
    if line.trim().is_empty() {
        return;
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn typed(e: &mut Editor, s: &str) {
        for c in s.chars() {
            e.key(Key::Char(c), &NoCompletion);
        }
    }

    fn k(e: &mut Editor, k: Key) -> Action {
        e.key(k, &NoCompletion)
    }

    #[test]
    fn typing_moving_and_deleting() {
        let mut e = Editor::new(vec![]);
        typed(&mut e, "G1 X10");
        assert_eq!((e.line().as_str(), e.cursor()), ("G1 X10", 6));
        k(&mut e, Key::Home);
        k(&mut e, Key::Delete);
        typed(&mut e, "M");
        assert_eq!(e.line(), "M1 X10");
        k(&mut e, Key::Ctrl('e'));
        k(&mut e, Key::Backspace);
        assert_eq!(e.line(), "M1 X1");
        k(&mut e, Key::Ctrl('a'));
        k(&mut e, Key::Ctrl('f'));
        k(&mut e, Key::Right);
        k(&mut e, Key::Ctrl('b'));
        assert_eq!(e.cursor(), 1);
        k(&mut e, Key::Left);
        k(&mut e, Key::Left);
        assert_eq!(e.cursor(), 0);
    }

    #[test]
    fn words_and_kills() {
        let mut e = Editor::new(vec![]);
        typed(&mut e, "upload ~/tmp/cube.gcode now");
        k(&mut e, Key::CtrlLeft);
        assert_eq!(e.cursor(), 24);
        k(&mut e, Key::Alt('b'));
        assert_eq!(e.cursor(), 18);
        k(&mut e, Key::Alt('f'));
        assert_eq!(e.cursor(), 23);
        k(&mut e, Key::CtrlRight);
        assert_eq!(e.cursor(), 27);
        k(&mut e, Key::Ctrl('w'));
        assert_eq!(e.line(), "upload ~/tmp/cube.gcode ");
        k(&mut e, Key::Ctrl('y'));
        assert_eq!(e.line(), "upload ~/tmp/cube.gcode now");
        k(&mut e, Key::Home);
        k(&mut e, Key::Alt('d'));
        assert_eq!(e.line(), " ~/tmp/cube.gcode now");
        k(&mut e, Key::Ctrl('k'));
        assert_eq!(e.line(), "");
        typed(&mut e, "abc def");
        k(&mut e, Key::Left);
        k(&mut e, Key::Ctrl('u'));
        assert_eq!((e.line().as_str(), e.cursor()), ("f", 0));
    }

    #[test]
    fn enter_eof_and_ctrl_c() {
        let mut e = Editor::new(vec![]);
        assert_eq!(k(&mut e, Key::Ctrl('d')), Action::Eof);
        assert_eq!(k(&mut e, Key::Ctrl('c')), Action::Interrupt);
        typed(&mut e, "status");
        assert_eq!(k(&mut e, Key::Ctrl('c')), Action::None);
        assert_eq!(e.line(), "");
        typed(&mut e, "ab");
        k(&mut e, Key::Home);
        assert_eq!(k(&mut e, Key::Ctrl('d')), Action::None);
        assert_eq!(e.line(), "b");
        assert_eq!(k(&mut e, Key::Enter), Action::Submit("b".into()));
        assert_eq!(e.line(), "");
        assert_eq!(k(&mut e, Key::Ctrl('l')), Action::Redraw);
        // Control characters are not inserted.
        k(&mut e, Key::Char('\u{7}'));
        assert_eq!(e.line(), "");
    }

    #[test]
    fn history_keeps_the_line_in_progress() {
        let mut e = Editor::new(vec!["status".into(), "temps".into()]);
        typed(&mut e, "G2");
        k(&mut e, Key::Up);
        assert_eq!(e.line(), "temps");
        k(&mut e, Key::Ctrl('p'));
        assert_eq!(e.line(), "status");
        k(&mut e, Key::Up);
        assert_eq!(e.line(), "status");
        k(&mut e, Key::Down);
        assert_eq!(e.line(), "temps");
        k(&mut e, Key::Ctrl('n'));
        assert_eq!(e.line(), "G2");
        k(&mut e, Key::Down);
        assert_eq!(e.line(), "G2");
        k(&mut e, Key::Enter);
        // Duplicates in a row and blank lines are not kept.
        k(&mut e, Key::Enter);
        typed(&mut e, "G2");
        k(&mut e, Key::Enter);
        assert_eq!(e.history(), ["status", "temps", "G2"]);
    }

    #[test]
    fn history_is_bounded() {
        let mut e = Editor::new((0..HISTORY_MAX + 5).map(|i| i.to_string()).collect());
        assert_eq!(e.history().len(), HISTORY_MAX);
        assert_eq!(e.history()[0], "5");
        typed(&mut e, "x");
        k(&mut e, Key::Enter);
        assert_eq!(e.history().len(), HISTORY_MAX);
        assert_eq!(e.history().last().unwrap(), "x");
    }

    #[test]
    fn reverse_search() {
        let mut e = Editor::new(vec![
            "G28".into(),
            "M104 S200".into(),
            "status".into(),
            "M104 S210".into(),
        ]);
        typed(&mut e, "keep");
        k(&mut e, Key::Ctrl('r'));
        typed(&mut e, "M10");
        assert_eq!(e.line(), "M104 S210");
        assert_eq!(e.search_prompt().unwrap(), "(search) `M10': ");
        k(&mut e, Key::Ctrl('r'));
        assert_eq!(e.line(), "M104 S200");
        k(&mut e, Key::Ctrl('r'));
        assert_eq!(e.line(), "M104 S200");
        // Accept with a movement key.
        k(&mut e, Key::End);
        assert!(e.search_prompt().is_none());
        assert_eq!(e.line(), "M104 S200");
        // Cancel restores the typed line.
        e.set_line("mine");
        k(&mut e, Key::Ctrl('r'));
        typed(&mut e, "zzz");
        assert!(e.search_prompt().unwrap().starts_with("(failing"));
        k(&mut e, Key::Ctrl('g'));
        assert_eq!(e.line(), "mine");
        // Enter accepts; a second Enter submits.
        k(&mut e, Key::Ctrl('r'));
        typed(&mut e, "stat");
        assert_eq!(k(&mut e, Key::Enter), Action::None);
        assert_eq!(k(&mut e, Key::Enter), Action::Submit("status".into()));
    }

    #[test]
    fn view_scrolls_and_counts_wide_characters() {
        let mut e = Editor::new(vec![]);
        typed(&mut e, "0123456789abcdef");
        let (s, c) = e.view(8);
        assert_eq!((s.as_str(), c), ("9abcdef", 7));
        k(&mut e, Key::Home);
        assert_eq!(e.view(8), ("01234567".into(), 0));
        let mut e = Editor::new(vec![]);
        typed(&mut e, "M117 日本語テキスト");
        let (s, c) = e.view(10);
        // Every visible column accounted for; the cursor at the end.
        assert!(Span::raw(s.clone()).width() <= 10, "{s}");
        assert_eq!(c, Span::raw(s).width());
        assert!(c < 10);
    }

    struct Fixed(Vec<&'static str>);
    impl Completer for Fixed {
        fn complete(&self, before: &str) -> (usize, Vec<String>) {
            let start = before.rfind(' ').map_or(0, |i| i + 1);
            (
                start,
                self.0
                    .iter()
                    .filter(|w| w.starts_with(&before[start..]))
                    .map(|w| w.to_string())
                    .collect(),
            )
        }
    }

    #[test]
    fn tab_completes_and_lists() {
        let c = Fixed(vec!["status", "sleep", "skip-dwell", "temps"]);
        let mut e = Editor::new(vec![]);
        e.set_line("te");
        assert_eq!(e.key(Key::Tab, &c), Action::None);
        assert_eq!(e.line(), "temps ");
        e.set_line("s");
        assert_eq!(
            e.key(Key::Tab, &c),
            Action::Candidates(vec!["skip-dwell".into(), "sleep".into(), "status".into()])
        );
        e.set_line("st");
        e.key(Key::Tab, &c);
        assert_eq!(e.line(), "status ");
        e.set_line("sk");
        e.key(Key::Tab, &c);
        assert_eq!(e.line(), "skip-dwell ");
    }

    #[test]
    fn console_completion_of_words_and_paths() {
        let dir = std::env::temp_dir().join(format!("kiseki-cli-comp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("cube.gcode"), "").unwrap();
        std::fs::write(dir.join("cup.gcode"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        let c = ConsoleCompleter {
            words: vec!["upload", "status"],
        };
        assert_eq!(c.complete("up"), (0, vec!["upload".to_string()]));
        let d = format!("{}/", dir.display());
        let (s, v) = c.complete(&format!("upload {d}cu"));
        assert_eq!(s, 7);
        assert_eq!(v, [format!("{d}cube.gcode"), format!("{d}cup.gcode")]);
        let (_, v) = c.complete(&format!("batch {d}"));
        assert_eq!(
            v,
            [
                format!("{d}cube.gcode"),
                format!("{d}cup.gcode"),
                format!("{d}sub/")
            ]
        );
        // G-code and daemon names: nothing.
        assert!(c.complete("G1 X").1.is_empty());
        assert!(c.complete("print cu").1.is_empty());
        let mut e = Editor::new(vec![]);
        e.set_line(&format!("upload {d}cub"));
        e.key(Key::Tab, &c);
        assert_eq!(e.line(), format!("upload {d}cube.gcode "));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tilde_expands_only_at_the_start() {
        let home = std::env::var("HOME").unwrap_or_default();
        if home.is_empty() {
            return;
        }
        assert_eq!(expand_tilde("~"), PathBuf::from(&home));
        assert_eq!(expand_tilde("~/a/b"), Path::new(&home).join("a/b"));
        assert_eq!(expand_tilde("a/~/b"), PathBuf::from("a/~/b"));
        assert_eq!(expand_tilde("~other/x"), PathBuf::from("~other/x"));
        assert_eq!(expand_tilde("/abs"), PathBuf::from("/abs"));
    }

    #[test]
    fn history_file_appends_reads_lossily_and_compacts() {
        let d = std::env::temp_dir().join(format!("kiseki-cli-hist-{}", std::process::id()));
        let p = d.join("h");
        // Two consoles append to one file: both lines are kept.
        append_history(Some(&p), "from console 1");
        append_history(Some(&p), "from console 2");
        append_history(Some(&p), "   ");
        assert_eq!(load_history(Some(&p)), ["from console 1", "from console 2"]);
        // A bad byte costs that line's text, not the history.
        let mut raw = std::fs::read(&p).unwrap();
        raw.extend_from_slice(b"bad \xff byte\nlast\n");
        std::fs::write(&p, raw).unwrap();
        let h = load_history(Some(&p));
        assert_eq!(h.len(), 4);
        assert!(h[2].starts_with("bad ") && h[2].ends_with(" byte"));
        assert_eq!(h[3], "last");
        // Bound and compaction.
        let big: String = (0..HISTORY_MAX * 2 + 3)
            .map(|i| format!("l{i}\n"))
            .collect();
        std::fs::write(&p, big).unwrap();
        let back = load_history(Some(&p));
        assert_eq!(back.len(), HISTORY_MAX);
        assert_eq!(back[0], format!("l{}", HISTORY_MAX + 3));
        assert_eq!(
            std::fs::read_to_string(&p).unwrap().lines().count(),
            HISTORY_MAX
        );
        let _ = std::fs::remove_dir_all(&d);
        assert!(load_history(Some(Path::new("/nonexistent/kiseki/h"))).is_empty());
        append_history(Some(Path::new("/proc/kiseki-no/h")), "x");
    }

    #[test]
    fn enter_in_a_search_never_runs_a_line() {
        let hist = vec!["G1 X100".to_string(), "M105".to_string()];
        // A match: the first Enter puts it on the edit line, the second runs it.
        let mut e = Editor::new(hist.clone());
        k(&mut e, Key::Ctrl('r'));
        typed(&mut e, "X10");
        assert_eq!(k(&mut e, Key::Enter), Action::None);
        assert_eq!(e.line(), "G1 X100");
        assert_eq!(k(&mut e, Key::Enter), Action::Submit("G1 X100".into()));
        // A failing search: what was typed stays, not the last match.
        let mut e = Editor::new(hist);
        k(&mut e, Key::Ctrl('r'));
        typed(&mut e, "X10");
        typed(&mut e, "estop");
        assert_eq!(k(&mut e, Key::Enter), Action::None);
        assert_eq!(e.line(), "X10estop");
        assert_eq!(k(&mut e, Key::Enter), Action::Submit("X10estop".into()));
    }
}
