// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The console on a terminal: the line editor (`editor.rs`) in raw mode
//! with output that never lands on the prompt. Every output line clears
//! the prompt line, is printed, and the prompt is drawn again with the
//! typed text and the cursor where they were. Also the pieces the TUI
//! shares: key conversion, colour choice, signals, terminal restore.

use crate::client::{COMMANDS, Fail, Res};
use crate::console::{Front, Input, Kind};
use crate::editor::{self, Action, ConsoleCompleter, Editor, Key};
use kiseki_api::Level;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;

/// A terminal event, as the front ends see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermEvent {
    /// A key the editor or the front end knows.
    Key(Key),
    /// Page up (TUI scrollback).
    PageUp,
    /// Shift-Tab (the TUI's previous panel).
    BackTab,
    /// Page down.
    PageDown,
    /// Shift-Up: one line back.
    ShiftUp,
    /// Shift-Down.
    ShiftDown,
    /// The terminal changed size.
    Resize,
}

/// A crossterm key as a [`TermEvent`] (`None`: not one we use).
pub fn convert(k: KeyEvent) -> Option<TermEvent> {
    if !matches!(k.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return None;
    }
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let shift = k.modifiers.contains(KeyModifiers::SHIFT);
    let key = match k.code {
        KeyCode::Char(c) if ctrl => Key::Ctrl(c.to_ascii_lowercase()),
        KeyCode::Char(c) if alt => Key::Alt(c.to_ascii_lowercase()),
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Left if ctrl || alt => Key::CtrlLeft,
        KeyCode::Right if ctrl || alt => Key::CtrlRight,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up if shift => return Some(TermEvent::ShiftUp),
        KeyCode::Down if shift => return Some(TermEvent::ShiftDown),
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::Tab => Key::Tab,
        KeyCode::Esc => Key::Esc,
        KeyCode::PageUp => return Some(TermEvent::PageUp),
        KeyCode::BackTab => return Some(TermEvent::BackTab),
        KeyCode::PageDown => return Some(TermEvent::PageDown),
        _ => return None,
    };
    Some(TermEvent::Key(key))
}

/// Terminal events without waiting.
pub trait TermEvents {
    /// The next event, if one is there.
    fn next(&mut self) -> Option<TermEvent>;
}

/// The process's terminal (crossterm, polled with no wait).
pub struct Crossterm;

impl TermEvents for Crossterm {
    fn next(&mut self) -> Option<TermEvent> {
        while event::poll(Duration::ZERO).unwrap_or(false) {
            match event::read() {
                Ok(Event::Key(k)) => {
                    if let Some(e) = convert(k) {
                        return Some(e);
                    }
                }
                Ok(Event::Resize(..)) => return Some(TermEvent::Resize),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }
}

/// Colours on: a terminal, and `NO_COLOR` unset or empty.
pub fn colour_wanted() -> bool {
    std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// SIGTERM, SIGHUP (and a SIGINT not from the keyboard: raw mode turns
/// Ctrl-C into a key) to a terminal front end: a flag it polls, so it
/// leaves through its own restore.
pub fn signal_flag() -> Arc<AtomicBool> {
    let f = Arc::new(AtomicBool::new(false));
    let f2 = f.clone();
    let _ = ctrlc::set_handler(move || f2.store(true, Ordering::SeqCst));
    f
}

/// Put the terminal back (raw mode off, main screen, cursor shown).
pub fn restore_terminal() {
    let _ = terminal::disable_raw_mode();
    let mut o = std::io::stdout();
    let _ = ratatui::crossterm::execute!(
        o,
        terminal::LeaveAlternateScreen,
        ratatui::crossterm::cursor::Show
    );
}

/// The line console never entered the alternate screen: raw mode off and
/// the cursor shown only.
pub fn restore_line_terminal() {
    let _ = terminal::disable_raw_mode();
    let _ = ratatui::crossterm::execute!(std::io::stdout(), ratatui::crossterm::cursor::Show);
}

/// A panic restores the terminal before its message (once per process).
pub fn restore_on_panic() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |i| {
            restore_terminal();
            prev(i);
        }));
    });
}

/// ANSI colour of an output line in the line console.
fn sgr(kind: Kind) -> &'static str {
    match kind {
        Kind::Out | Kind::Echo => "",
        Kind::Info => "\x1b[2m",
        Kind::Error => "\x1b[31m",
        Kind::Event(Level::Error) => "\x1b[1;31m",
        Kind::Event(Level::Warn) => "\x1b[33m",
        Kind::Event(Level::Info) => "\x1b[34m",
        Kind::Progress => "\x1b[36m",
    }
}

/// The completion of the console.
pub fn completer() -> ConsoleCompleter {
    ConsoleCompleter {
        words: COMMANDS
            .iter()
            .copied()
            .filter(|w| !matches!(*w, "console" | "tui"))
            .collect(),
    }
}

/// The console's prompt.
pub const PROMPT: &str = "kiseki> ";

/// The line console on the process's terminal.
pub struct LineFront {
    ed: Editor,
    comp: ConsoleCompleter,
    events: Box<dyn TermEvents>,
    sig: Arc<AtomicBool>,
    hist: Option<PathBuf>,
    colour: bool,
    busy: bool,
}

impl LineFront {
    /// Raw mode on, the history loaded.
    pub fn new() -> Res<LineFront> {
        restore_on_panic();
        let hist = editor::history_path();
        let sig = signal_flag();
        terminal::enable_raw_mode().map_err(|e| Fail::failed(format!("terminal: {e}")))?;
        let f = LineFront {
            ed: Editor::new(editor::load_history(hist.as_deref())),
            comp: completer(),
            events: Box::new(Crossterm),
            sig,
            hist,
            colour: colour_wanted(),
            busy: false,
        };
        Ok(f)
    }

    fn width() -> usize {
        terminal::size().map_or(80, |(w, _)| w as usize)
    }

    fn prompt_text(&self) -> String {
        self.ed
            .search_prompt()
            .unwrap_or_else(|| PROMPT.to_string())
    }

    /// The prompt line, redrawn in place.
    fn redraw(&self) {
        let p = self.prompt_text();
        let pw = ratatui::text::Span::raw(p.clone()).width();
        let (v, col) = self.ed.view(Self::width().saturating_sub(pw + 1));
        let (a, z) = match (self.colour, self.busy) {
            (false, _) => ("", ""),
            (true, false) => ("\x1b[1;36m", "\x1b[0m"),
            (true, true) => ("\x1b[2;36m", "\x1b[0m"),
        };
        let mut o = std::io::stdout().lock();
        let _ = write!(o, "\r\x1b[2K{a}{p}{z}{v}\r");
        if pw + col > 0 {
            let _ = write!(o, "\x1b[{}C", pw + col);
        }
        let _ = o.flush();
    }

    fn print(&self, kind: Kind, text: &str) {
        let (a, z) = match sgr(kind) {
            x if self.colour && !x.is_empty() => (x, "\x1b[0m"),
            _ => ("", ""),
        };
        let mut o = std::io::stdout().lock();
        let _ = write!(o, "\r\x1b[2K");
        for l in text.split('\n') {
            let _ = write!(o, "{a}{l}{z}\r\n");
        }
        drop(o);
        self.redraw();
    }
}

/// Completion candidates as one line, escaped like all other text this
/// front writes (they come from the printer config, not from a client, but
/// nothing raw reaches the terminal).
fn candidates_line(c: &[String]) -> String {
    kiseki_api::text::escape_controls(&c.join("  "))
}

impl Drop for LineFront {
    fn drop(&mut self) {
        let _ = write!(std::io::stdout(), "\r\n");
        restore_line_terminal();
    }
}

impl Front for LineFront {
    fn poll(&mut self) -> Option<Input> {
        if self.sig.swap(false, Ordering::SeqCst) {
            return Some(Input::Terminate);
        }
        while let Some(e) = self.events.next() {
            let k = match e {
                TermEvent::Key(k) => k,
                TermEvent::Resize => {
                    self.redraw();
                    continue;
                }
                _ => continue,
            };
            // A running line: Ctrl-C is its abort, whatever is typed.
            if self.busy && k == Key::Ctrl('c') {
                return Some(Input::Interrupt);
            }
            match self.ed.key(k, &self.comp) {
                Action::None => self.redraw(),
                Action::Submit(l) => {
                    // The typed line stays on screen, whole.
                    let mut o = std::io::stdout().lock();
                    let _ = write!(o, "\r\x1b[2K{PROMPT}{l}\r\n");
                    drop(o);
                    editor::append_history(self.hist.as_deref(), &l);
                    self.redraw();
                    return Some(Input::Line(l));
                }
                Action::Eof => return Some(Input::Eof),
                Action::Interrupt => return Some(Input::Interrupt),
                Action::Redraw => {
                    let _ = write!(std::io::stdout(), "\x1b[2J\x1b[H");
                    self.redraw();
                }
                Action::Candidates(c) => self.print(Kind::Info, &candidates_line(&c)),
            }
        }
        None
    }

    fn line(&mut self, kind: Kind, text: &str) {
        self.print(kind, text);
    }

    fn prompt(&mut self) {
        self.redraw();
    }

    fn busy(&mut self, running: Option<&str>) {
        self.busy = running.is_some();
        self.redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_convert() {
        let k = |c, m| convert(KeyEvent::new(c, m));
        assert_eq!(
            k(KeyCode::Char('A'), KeyModifiers::CONTROL),
            Some(TermEvent::Key(Key::Ctrl('a')))
        );
        assert_eq!(
            k(KeyCode::Char('b'), KeyModifiers::ALT),
            Some(TermEvent::Key(Key::Alt('b')))
        );
        assert_eq!(
            k(KeyCode::Left, KeyModifiers::CONTROL),
            Some(TermEvent::Key(Key::CtrlLeft))
        );
        assert_eq!(
            k(KeyCode::Up, KeyModifiers::SHIFT),
            Some(TermEvent::ShiftUp)
        );
        assert_eq!(
            k(KeyCode::PageUp, KeyModifiers::NONE),
            Some(TermEvent::PageUp)
        );
        assert_eq!(k(KeyCode::F(1), KeyModifiers::NONE), None);
    }

    /// Review note 8: completion candidates are escaped before printing.
    #[test]
    fn candidates_are_escaped() {
        let c = ["home".to_string(), "M\u{1b}[2J".to_string()];
        assert_eq!(candidates_line(&c), "home  M\\x1b[2J");
    }
}
