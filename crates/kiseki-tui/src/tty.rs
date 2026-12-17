// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The terminal's input bytes, read by `ks-tui` itself and decoded into
//! crossterm's [`Event`]s (docs/proposals/tui-proposal.md section 4.2).
//!
//! crossterm's own reader keeps an escape sequence that never ends (an
//! `ESC [ <` with no final byte, pasted, replayed or cut by a slow link)
//! and appends every later byte to it, a Ctrl-\ included, until one ends
//! it; then the whole run fails to parse and is dropped without a word.
//! Its decoder cannot be bounded from outside, so the input thread reads
//! the bytes here, stamps each read with the time it arrived, and
//! [`Decoder`] keeps four invariants (each tested as a property over
//! random byte streams):
//!
//! - **I1. The stop byte is never eaten.** Outside a marked paste that is
//!   within its bound (I2), a 0x1C byte is a stop-key press whatever state
//!   the decoder is in (after `ESC O`, `ESC [ [`, a UTF-8 lead, half a
//!   CSI, inside an X10 mouse report or a control string, while a dropped
//!   unit's rest or an ignored paste's rest is discarded): the pending
//!   bytes are dropped and the press is delivered. `ESC 0x1C` stays one
//!   press (Alt-Ctrl-\), not two.
//! - **I2. A paste is bounded from its first byte.** A marked paste ends
//!   at its end marker (delivered as a paste: text, never keys). One that
//!   passes its bound, [`PASTE_WAIT`] after its start marker arrived (the
//!   time of arrival, not moved by later bytes) or [`PASTE_MAX`] bytes,
//!   is ignored whole: what was collected is dropped, one
//!   [`Side::PasteIgnored`] is reported, and its rest is discarded up to
//!   its end marker or until no byte of it has come for [`SEQ_WAIT`]. A
//!   whole SGR mouse report in the rest is dropped and is no byte of it
//!   (a terminal sends none inside a paste), so mouse motion cannot keep
//!   the discarding going. Nothing of it is delivered but its 0x1C bytes
//!   after the bound, each a stop press (I1), so its Enters and panel
//!   keys never act.
//! - **I3. Nothing is typed in pieces.** A sequence the decoder does not
//!   recognise, one that reaches [`SEQ_MAX`] bytes, or one not ended
//!   [`SEQ_WAIT`] after its first byte is dropped whole; so is a control
//!   string (APC, DCS, OSC, SOS, PM: the answers to the queries of
//!   [`crate::gfx`]) that reaches [`STR_MAX`] bytes or is not ended
//!   [`STR_WAIT`] after its first byte arrived. After dropping its head
//!   the decoder discards its continuation (parameter and intermediate
//!   bytes up to and including one final byte; the rest of an X10 report;
//!   a string's body up to BEL) while those bytes keep coming without a
//!   [`SEQ_WAIT`] gap. A string's rest is discarded for at most
//!   [`REST_MAX`] after the drop (its body can be anything). A CSI or SS3
//!   rest is bounded by its bytes, not by time: it ends at its final
//!   byte, at any ESC (I4), at a byte from 0x80, or after at most
//!   [`SEQ_MAX`] bytes, so a paste start marker or a mouse report whose
//!   bytes trickle in is still a paste or a report, never typed. A
//!   control byte in that state is still its key (I1). The same holds
//!   after an Esc key:
//!   a `[` or `O` within [`SEQ_WAIT`] of it is taken as the rest of a
//!   sequence split after its ESC and discarded with what continues it.
//!   An invalid UTF-8 lead drops itself and its would-be continuation
//!   bytes only.
//! - **I4. An ESC always starts afresh** (outside a marked paste and an
//!   ignored paste's rest, where it is text, I2). An ESC inside an open
//!   control string or a discarded rest ends that string or that
//!   discarding, and decoding starts again at that ESC: `ESC \` is the
//!   string's terminator and is consumed (alone it is no key, never
//!   Alt-\); `ESC` and anything else is whatever it begins (a paste start
//!   marker, a CSI-u Ctrl-\, a mouse report, an Alt key, `ESC 0x1C`). An
//!   ESC that is a string's last byte when the string is dropped starts
//!   afresh too.
//!
//! So a split arrow never types `[` and `A`, a 70-byte CSI never types
//! its tail, `ESC O 5 A` and the Konsole function keys are keys with
//! their modifiers, `ESC ESC [ ...` is the Esc key followed by whatever
//! the second ESC starts (a paste start marker after Esc is honoured),
//! and a paste, a stop key or a mouse report right after an Alt-] or an
//! answer cut by the link is itself. No state swallows input past its
//! bound: an open string [`STR_WAIT`] then its rest [`REST_MAX`] (400 ms
//! in all after an Alt-], Alt-_, Alt-^, Alt-Shift-P or Alt-Shift-X press,
//! which open a string and are no keys), a CSI or SS3 rest its final byte,
//! the next ESC or [`SEQ_MAX`] bytes (mouse motion, which starts with
//! ESC, ends it), an ignored paste's rest [`SEQ_WAIT`] after its last
//! byte. What is still lost: a sequence form of Ctrl-\ (CSI-u,
//! modifyOtherKeys) split by a pause of more than [`SEQ_WAIT`] (the plain
//! 0x1C form never is), a sequence or string whose rest comes more than
//! [`SEQ_WAIT`] after its last byte, a string's rest that comes more than
//! [`REST_MAX`] after the string was dropped, a CSI or SS3 rest past
//! [`SEQ_MAX`] bytes (each such rest is typed), an answer
//! cut right after its first ESC by more than [`SEQ_WAIT`] (the ESC is the
//! Esc key, its tail typed, as for any key so cut), and raw 8-bit C1
//! controls (dropped; what follows is typed).
//!
//! The legacy X10 mouse report (`ESC [ M` and three raw bytes) is
//! dropped whole: its bytes are never keys; a control byte among them
//! cannot be a coordinate and ends it (I1). Everything else decodes as
//! crossterm's reader does or better (keys with their modifiers in every
//! form, the CSI-u and modifyOtherKeys forms, SGR and rxvt mouse, focus,
//! resize), so the stop's rules see the same events
//! ([`crate::input::classify`]).

use kiseki_time::{Clock, Monitor};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// An escape sequence not ended this long after its first byte is
/// dropped; its rest is discarded while it keeps coming within this long.
pub const SEQ_WAIT: Duration = Duration::from_millis(100);

/// An escape sequence of this many bytes without an end is dropped.
pub const SEQ_MAX: usize = 64;

/// A control string (APC, DCS, OSC, SOS, PM: an answer to a query) of
/// this many bytes without its end is dropped.
pub const STR_MAX: usize = 512;

/// A control string not ended this long after its first byte arrived is
/// dropped (not moved by later bytes).
pub const STR_WAIT: Duration = Duration::from_millis(200);

/// The rest of a dropped sequence or string is discarded for at most this
/// long after the drop, however fast its bytes keep coming.
pub const REST_MAX: Duration = Duration::from_millis(200);

/// The longest SGR mouse report looked for in an ignored paste's rest.
const SGR_MAX: usize = 32;

/// A bracketed paste not ended this long after its start marker arrived
/// is ignored.
pub const PASTE_WAIT: Duration = Duration::from_secs(1);

/// A bracketed paste of more than this many bytes is ignored.
pub const PASTE_MAX: usize = 1 << 20;

const ESC: u8 = 0x1b;
const PASTE_END: &[u8] = b"\x1b[201~";

/// What the bytes so far are.
#[derive(Debug, PartialEq)]
enum Unit {
    /// A complete unit: this event.
    Event(Event),
    /// A complete unit that is no event (a cursor report, an X10 mouse
    /// report, a sequence not used): dropped.
    Nothing,
    /// A bracketed paste starts.
    Paste,
    /// A complete answer to a query: no event.
    Reply(Reply),
    /// Not complete yet.
    More,
    /// The last byte cannot continue the unit before it.
    Bad,
    /// The unit (a control string) ends at the ESC before the last byte,
    /// which is not its terminator: it is dropped, and that ESC and the
    /// last byte are decoded afresh (I4).
    Restart,
}

/// A paste under way.
struct Pasting {
    /// What came after the start marker (at most [`PASTE_MAX`] bytes and
    /// a part of the end marker).
    body: Vec<u8>,
    /// When its start marker arrived.
    start: Instant,
    /// When its last byte arrived.
    last: Instant,
}

/// The rest of a paste past its bound, being discarded (I2).
struct Discard {
    /// The last bytes seen (to find the end marker).
    tail: Vec<u8>,
    /// When the last byte of the paste came (an SGR mouse report is no
    /// byte of the paste: mouse motion does not hold the discard open).
    last: Instant,
    /// What may be an SGR mouse report, under way.
    mouse: Vec<u8>,
    /// When its first byte came.
    mouse_at: Instant,
    /// When its last byte came.
    mouse_last: Instant,
}

impl Discard {
    /// Over at `now`: [`SEQ_WAIT`] without a byte of the paste (the bytes
    /// of a report under way count as such until it is whole).
    fn over(&self, now: Instant) -> bool {
        let last = if self.mouse.is_empty() {
            self.last
        } else {
            self.last.max(self.mouse_last)
        };
        now.saturating_duration_since(last) >= SEQ_WAIT
    }
}

/// What the decoder reports beside the events: never a key, never seen
/// by the stop's rules.
#[derive(Debug, Clone, PartialEq)]
pub enum Side {
    /// A marked paste passed its bound and was ignored (I2).
    PasteIgnored,
    /// The terminal's answer to a query ([`crate::gfx`]).
    Reply(Reply),
}

/// A terminal's answer to one of the queries of [`crate::gfx`].
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// Primary device attributes, `CSI ? a ; b ... c` (4: Sixel).
    Da1(Vec<u32>),
    /// XTSMGRAPHICS, `CSI ? item ; status ; values S`.
    Graphics(u32, u32, Vec<u32>),
    /// The size of a character cell in pixels, `CSI 6 ; h ; w t`.
    CellPx(u16, u16),
    /// The text area's size in pixels, `CSI 4 ; h ; w t`.
    WindowPx(u16, u16),
    /// The kitty graphics protocol's answer, `APC G ... ; OK ST`: whether
    /// it is OK.
    Kitty(bool),
    /// XTVERSION, `DCS > | name ST`: the terminal's name and version.
    Version(String),
}

/// The rest of a dropped sequence, being discarded (I3).
struct Skip {
    /// The dropped bytes, and what has been discarded after them, parsed
    /// as one sequence to see where it ends (`[ESC]` after an Esc key:
    /// only `[` or `O` continue it).
    ghost: Vec<u8>,
    /// When it was dropped: a string's rest is discarded for at most
    /// [`REST_MAX`] after.
    start: Instant,
    /// When it was dropped or last took a byte.
    last: Instant,
    /// How many bytes of its rest were discarded (a CSI or SS3 rest ends
    /// at [`SEQ_MAX`]).
    taken: usize,
    /// After `ESC 0x1C`: a string's first byte continues `[ESC]` too.
    strings: bool,
}

impl Skip {
    /// A dropped unit `ghost` at `at`.
    fn new(ghost: Vec<u8>, at: Instant, strings: bool) -> Skip {
        Skip {
            ghost,
            start: at,
            last: at,
            taken: 0,
            strings,
        }
    }

    /// The discarding is over at `now`: [`SEQ_WAIT`] without a byte, or,
    /// for a string's rest, [`REST_MAX`] after the drop. A CSI or SS3 rest
    /// is bounded by its bytes instead (its final byte, an ESC, a byte
    /// from 0x80, [`SEQ_MAX`] bytes of it: [`Decoder::skip_byte`]), so one that
    /// trickles in (a paste start marker, a mouse report) is never typed.
    fn over(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) >= SEQ_WAIT
            || (is_string(&self.ghost) && now.saturating_duration_since(self.start) >= REST_MAX)
    }
}

/// The bytes-to-events decoder, bounded (see the module's text). Pure:
/// the caller gives the time each read arrived.
#[derive(Default)]
pub struct Decoder {
    /// An incomplete unit.
    pend: Vec<u8>,
    /// When its first byte came.
    since: Option<Instant>,
    /// When the last ESC put in it came (where it starts afresh, I4).
    esc_at: Option<Instant>,
    paste: Option<Pasting>,
    discard: Option<Discard>,
    skip: Option<Skip>,
    /// Units dropped as incomplete or not understood (for tests).
    pub dropped: usize,
    /// What was found beside the events, oldest first (taken by the
    /// reader).
    pub side: Vec<Side>,
    /// Until then answers to queries are expected: an ESC alone at the
    /// end of a read waits [`SEQ_WAIT`] for its rest (an answer split
    /// after its ESC is never the Esc key), as at the end of a full read.
    pub patient_until: Option<Instant>,
}

impl Decoder {
    /// A decoder with nothing pending.
    pub fn new() -> Decoder {
        Decoder::default()
    }

    /// The bytes of one read that arrived at `now`; `more`: the read
    /// filled its buffer (more bytes may be waiting), so an ESC at its end
    /// may start a sequence; otherwise it is the Esc key, as crossterm
    /// takes it.
    pub fn feed(&mut self, bytes: &[u8], more: bool, now: Instant) -> Vec<Event> {
        let mut out = self.tick(now);
        for &b in bytes {
            self.byte(b, now, &mut out);
        }
        let patient = self.patient_until.is_some_and(|u| now < u);
        if !more && !patient && self.pend == [ESC] {
            // As if it had run out now: the same window for its rest.
            self.clear();
            self.esc(now + SEQ_WAIT, &mut out);
        }
        out
    }

    /// The bounds at `now`: an incomplete sequence past [`SEQ_WAIT`] is
    /// dropped (a lone ESC is the Esc key), a paste past [`PASTE_WAIT`]
    /// ends.
    pub fn tick(&mut self, now: Instant) -> Vec<Event> {
        let mut out = Vec::new();
        if self.discard.as_ref().is_some_and(|d| d.over(now)) {
            self.end_discard();
        }
        // Twice at most: a string dropped here may leave its last ESC,
        // which starts afresh (I4) and may have run out too.
        while let Some(s) = self.since
            && now.saturating_duration_since(s) >= wait(&self.pend)
        {
            // Dropped when it ran out, whenever this tick runs.
            let at = s + wait(&self.pend);
            let p = std::mem::take(&mut self.pend);
            self.since = None;
            if p == [ESC] {
                self.esc(at, &mut out);
            } else {
                self.dropped += 1;
                if is_string(&p) && p.len() > 2 && p.ends_with(&[ESC]) {
                    // Its last ESC is no part of it (I4).
                    self.pend.push(ESC);
                    self.since = Some(self.esc_at.unwrap_or(at).max(s));
                } else if is_seq(&p) {
                    self.skip = Some(Skip::new(p, at, false));
                }
            }
        }
        if let Some(p) = &self.paste
            && now.saturating_duration_since(p.start) >= PASTE_WAIT
            && let Some(p) = self.paste.take()
        {
            self.overflow(p.last);
        }
        if self.skip.as_ref().is_some_and(|s| s.over(now)) {
            self.skip = None;
        }
        out
    }

    /// When [`Decoder::tick`] next has something to do (`None`: nothing
    /// pending).
    pub fn deadline(&self) -> Option<Instant> {
        let a = self.since.map(|s| s + wait(&self.pend));
        let b = self.paste.as_ref().map(|p| p.start + PASTE_WAIT);
        match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The Esc key, its ESC taken as a whole unit at `at` (its first byte
    /// and [`SEQ_WAIT`]); a `[` or `O` within [`SEQ_WAIT`] after that is
    /// the rest of a sequence split after its ESC (I3).
    fn esc(&mut self, at: Instant, out: &mut Vec<Event>) {
        out.push(key(KeyCode::Esc, KeyModifiers::NONE));
        self.skip = Some(Skip::new(vec![ESC], at, false));
    }

    /// The ignored paste's rest is over: an SGR mouse report under way at
    /// its end is decoded afresh, from the time its first byte came.
    fn end_discard(&mut self) {
        if let Some(d) = self.discard.take()
            && d.mouse.len() >= 3
            && self.pend.is_empty()
        {
            self.pend = d.mouse;
            self.since = Some(d.mouse_at);
            self.esc_at = Some(d.mouse_at);
        }
    }

    fn byte(&mut self, b: u8, now: Instant, out: &mut Vec<Event>) {
        if let Some(p) = &mut self.paste {
            if now.saturating_duration_since(p.start) >= PASTE_WAIT {
                // Past its time bound: ignored, this byte is its rest.
                let last = p.last;
                self.paste = None;
                self.overflow(last);
            } else {
                p.body.push(b);
                p.last = now;
                if p.body.ends_with(PASTE_END) {
                    p.body.truncate(p.body.len() - PASTE_END.len());
                    if let Some(p) = self.paste.take() {
                        out.push(paste_event(p.body));
                    }
                } else if p.body.len() > PASTE_MAX
                    && (p.body.len() >= PASTE_MAX + PASTE_END.len() || !ends_in_marker(&p.body))
                {
                    // Past its size bound: ignored, this byte was its
                    // last collected.
                    self.paste = None;
                    self.overflow(now);
                }
                return;
            }
        }
        if let Some(d) = &mut self.discard {
            if d.over(now) {
                self.end_discard();
            } else {
                // The rest of an ignored paste: only a 0x1C is delivered
                // (a stop press, I1); its end marker ends it.
                d.tail.push(b);
                if d.tail.len() > PASTE_END.len() {
                    d.tail.remove(0);
                }
                if d.tail == PASTE_END {
                    self.discard = None;
                    return;
                }
                if b == 0x1c
                    && let Unit::Event(e) = plain(&[b])
                {
                    out.push(e);
                }
                // A whole SGR mouse report is dropped and is no byte of
                // the paste (a terminal sends none inside one): mouse
                // motion does not keep the discarding going.
                let paste_byte = if d.mouse.is_empty() && b != ESC {
                    true
                } else {
                    if d.mouse.is_empty() {
                        d.mouse_at = now;
                    }
                    d.mouse_last = now;
                    d.mouse.push(b);
                    match sgr_report(&d.mouse) {
                        Some(true) => {
                            d.mouse.clear();
                            false
                        }
                        Some(false) => {
                            d.mouse.clear();
                            if b == ESC {
                                d.mouse.push(ESC);
                                d.mouse_at = now;
                            }
                            true
                        }
                        None => false,
                    }
                };
                if paste_byte {
                    d.last = now;
                }
                return;
            }
        }
        if let Some(s) = &self.skip {
            if s.over(now) {
                self.skip = None;
            } else if self.skip_byte(b, now, out) {
                return;
            }
        }
        if self.pend.is_empty() {
            self.since = Some(now);
        }
        self.pend.push(b);
        if b == ESC {
            self.esc_at = Some(now);
        }
        loop {
            match unit(&self.pend) {
                Unit::More => {
                    if self.pend.len() >= max_len(&self.pend) {
                        self.dropped += 1;
                        let ghost = self.pend[..2].to_vec();
                        let last_esc = self.pend.len() > 2 && b == ESC;
                        self.clear();
                        if last_esc {
                            // A string's last byte, an ESC, is no part of
                            // it: it starts afresh (I4).
                            self.pend.push(ESC);
                            self.since = Some(now);
                        } else {
                            self.skip = Some(Skip::new(ghost, now, false));
                        }
                    }
                    return;
                }
                Unit::Event(e) => {
                    out.push(e);
                    let alt_stop = self.pend == [ESC, 0x1c];
                    self.clear();
                    if alt_stop {
                        // A stop press between an ESC and its rest: the
                        // rest is discarded (I1, I3).
                        self.skip = Some(Skip::new(vec![ESC], now, true));
                    }
                    return;
                }
                Unit::Restart => {
                    // An ESC in a control string not followed by `\`
                    // ends it; that ESC starts afresh (I4).
                    self.dropped += 1;
                    let at = self.esc_at.unwrap_or(now);
                    self.clear();
                    self.pend.extend([ESC, b]);
                    self.since = Some(at);
                    if b == ESC {
                        self.esc_at = Some(now);
                    }
                }
                Unit::Nothing => {
                    self.dropped += 1;
                    self.clear();
                    return;
                }
                Unit::Reply(r) => {
                    self.side.push(Side::Reply(r));
                    self.clear();
                    return;
                }
                Unit::Paste => {
                    self.clear();
                    self.start_paste(now);
                    return;
                }
                Unit::Bad => {
                    // Drop what came before the last byte (an ESC alone
                    // was the Esc key); the rest of a dropped sequence is
                    // discarded, the last byte decoded afresh.
                    let head = self.pend[..self.pend.len() - 1].to_vec();
                    self.clear();
                    if head.is_empty() {
                        // The byte alone is bad (an invalid lead or a lone
                        // continuation byte): dropped.
                        self.dropped += 1;
                        return;
                    }
                    if head == [ESC] {
                        out.push(key(KeyCode::Esc, KeyModifiers::NONE));
                    } else {
                        self.dropped += 1;
                    }
                    if is_seq(&head) {
                        self.skip = Some(Skip::new(head, now, false));
                        if self.skip_byte(b, now, out) {
                            return;
                        }
                    }
                    self.pend.push(b);
                    self.since = Some(now);
                    if b == ESC {
                        self.esc_at = Some(now);
                    }
                }
            }
        }
    }

    /// One byte while a dropped sequence's rest is discarded: `true` when
    /// it was taken (discarded, or a control byte decoded as its key);
    /// `false` when the discarding ends and the byte is to be decoded.
    fn skip_byte(&mut self, b: u8, now: Instant, out: &mut Vec<Event>) -> bool {
        let Some(s) = &mut self.skip else {
            return false;
        };
        let string = is_string(&s.ghost);
        match b {
            // A control string's end (BEL).
            0x07 if string => {
                self.skip = None;
                return true;
            }
            // An ESC always starts afresh (I4); `ESC \`, a string's end,
            // is then dropped as a unit of its own.
            ESC => {
                self.skip = None;
                return false;
            }
            // A string's content.
            0x80..=0xff if string => {}
            0x80..=0xff => {
                self.skip = None;
                return false;
            }
            // A control byte (0x1C too) is its key; the discarding goes on.
            0x00..=0x1f | 0x7f => {
                if let Unit::Event(e) = plain(&[b]) {
                    out.push(e);
                }
                return true;
            }
            _ => {}
        }
        // After `ESC 0x1C` the ESC may have begun a string or been the
        // first byte of a string's end: what continues it is discarded.
        if s.ghost == [ESC] && b != b'[' && b != b'O' && !(s.strings && (intro(b) || b == b'\\')) {
            self.skip = None;
            return false;
        }
        s.ghost.push(b);
        s.last = now;
        s.taken += 1;
        match unit(&s.ghost) {
            Unit::More => {
                if !is_string(&s.ghost) && s.taken >= SEQ_MAX {
                    // A CSI or SS3 rest is bounded by its bytes, not by
                    // time: this one is its last discarded.
                    self.skip = None;
                } else if s.ghost.len() >= SEQ_MAX {
                    s.ghost.truncate(2);
                }
                true
            }
            Unit::Event(_) | Unit::Nothing | Unit::Reply(_) => {
                self.skip = None;
                true
            }
            // The rest completed a paste start marker: a paste (its text
            // is never keys).
            Unit::Paste => {
                self.skip = None;
                self.start_paste(now);
                true
            }
            Unit::Bad | Unit::Restart => {
                self.skip = None;
                false
            }
        }
    }

    fn start_paste(&mut self, now: Instant) {
        self.paste = Some(Pasting {
            body: Vec::new(),
            start: now,
            last: now,
        });
    }

    /// A paste passed its bound, its last byte at `last`: dropped and
    /// reported; its rest is discarded (I2).
    fn overflow(&mut self, last: Instant) {
        self.side.push(Side::PasteIgnored);
        self.discard = Some(Discard {
            tail: Vec::new(),
            last,
            mouse: Vec::new(),
            mouse_at: last,
            mouse_last: last,
        });
    }

    fn clear(&mut self) {
        self.pend.clear();
        self.since = None;
    }
}

/// `ESC [` or `ESC O` and more, or a control string: an escape sequence
/// (whose rest is discarded when it is dropped).
fn is_seq(u: &[u8]) -> bool {
    matches!(u, [ESC, b'[' | b'O', ..]) || is_string(u)
}

/// The byte after ESC that starts a control string: DCS `P`, SOS `X`,
/// OSC `]`, PM `^`, APC `_`.
fn intro(b: u8) -> bool {
    matches!(b, b'P' | b'X' | b']' | b'^' | b'_')
}

/// `ESC` and a string's first byte, and more: a control string.
fn is_string(u: &[u8]) -> bool {
    matches!(u, [ESC, i, ..] if intro(*i))
}

/// How long the unit `u` may grow before it is dropped.
fn max_len(u: &[u8]) -> usize {
    if is_string(u) { STR_MAX } else { SEQ_MAX }
}

/// How long after its first byte the unit `u` is dropped unfinished.
fn wait(u: &[u8]) -> Duration {
    if is_string(u) { STR_WAIT } else { SEQ_WAIT }
}

/// Whether `u` is an SGR mouse report, `ESC [ <` and three numbers
/// separated by `;` and `M` or `m`: `Some(true)` a whole one, `None` the
/// start of one, `Some(false)` none.
fn sgr_report(u: &[u8]) -> Option<bool> {
    const HEAD: &[u8] = b"\x1b[<";
    if u.len() <= HEAD.len() {
        return if HEAD.starts_with(u) {
            None
        } else {
            Some(false)
        };
    }
    if !u.starts_with(HEAD) || u.len() > SGR_MAX {
        return Some(false);
    }
    let (last, params) = u[HEAD.len()..].split_last()?;
    if !params.iter().all(|c| c.is_ascii_digit() || *c == b';') {
        return Some(false);
    }
    match last {
        b'0'..=b'9' | b';' => {
            let semis = params.iter().filter(|c| **c == b';').count() + usize::from(*last == b';');
            if semis <= 2 { None } else { Some(false) }
        }
        b'M' | b'm' => {
            let n = params
                .split(|c| *c == b';')
                .filter(|x| !x.is_empty())
                .count();
            let semis = params.iter().filter(|c| **c == b';').count();
            Some(n == 3 && semis == 2)
        }
        _ => Some(false),
    }
}

/// A control string, `ESC` and its first byte, its body, and its end:
/// ST (`ESC \`) or BEL. An ESC in it not followed by `\` ends it there
/// and starts afresh (I4); a control byte (0x1C too, I1) is no part of
/// it.
fn string(u: &[u8]) -> Unit {
    let body = &u[2..];
    let n = body.len();
    let Some(&last) = body.last() else {
        return Unit::More;
    };
    let after_esc = n >= 2 && body[n - 2] == ESC;
    match last {
        b'\\' if after_esc => reply(u[1], &body[..n - 2]),
        _ if after_esc => Unit::Restart,
        0x07 => reply(u[1], &body[..n - 1]),
        ESC => Unit::More,
        0x00..=0x1f | 0x7f => Unit::Bad,
        _ => Unit::More,
    }
}

/// A complete control string's meaning: the kitty graphics answer
/// (APC `G`), XTVERSION (DCS `>|`); anything else is dropped.
fn reply(intro: u8, body: &[u8]) -> Unit {
    match (intro, body) {
        (b'_', [b'G', rest @ ..]) => {
            let text = String::from_utf8_lossy(rest);
            let msg = text.split_once(';').map_or("", |(_, m)| m);
            Unit::Reply(Reply::Kitty(msg == "OK"))
        }
        (b'P', [b'>', b'|', rest @ ..]) => {
            let name: String = String::from_utf8_lossy(rest)
                .chars()
                .filter(|c| !c.is_control())
                .take(64)
                .collect();
            Unit::Reply(Reply::Version(name))
        }
        _ => Unit::Nothing,
    }
}

/// The paste's bytes end in the start of an end marker.
fn ends_in_marker(body: &[u8]) -> bool {
    (1..PASTE_END.len()).any(|k| body.ends_with(&PASTE_END[..k]))
}

fn paste_event(body: Vec<u8>) -> Event {
    let mut body = body;
    body.truncate(PASTE_MAX);
    Event::Paste(String::from_utf8_lossy(&body).into_owned())
}

fn key(code: KeyCode, m: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, m))
}

/// What the bytes `u` (an unfinished or finished unit) are.
fn unit(u: &[u8]) -> Unit {
    match u {
        [] => Unit::More,
        [ESC] => Unit::More,
        [ESC, b'[', ..] => csi(u),
        [ESC, b'O', ..] => ss3(u),
        [ESC, i, ..] if intro(*i) => string(u),
        // A string terminator alone (the end of a string dropped or cut
        // before it): dropped, never Alt-\.
        [ESC, b'\\'] => Unit::Nothing,
        // ESC and a key: that key with Alt (ESC ESC is Bad: the first ESC
        // is the Esc key, the second starts afresh).
        [ESC, rest @ ..] => match plain(rest) {
            Unit::Event(Event::Key(mut k)) => {
                k.modifiers |= KeyModifiers::ALT;
                Unit::Event(Event::Key(k))
            }
            other => other,
        },
        _ => plain(u),
    }
}

/// A key that is one byte or one UTF-8 character.
fn plain(u: &[u8]) -> Unit {
    let ctrl = |c: char| Unit::Event(key(KeyCode::Char(c), KeyModifiers::CONTROL));
    match u[0] {
        b'\r' => Unit::Event(key(KeyCode::Enter, KeyModifiers::NONE)),
        b'\t' => Unit::Event(key(KeyCode::Tab, KeyModifiers::NONE)),
        0x7f => Unit::Event(key(KeyCode::Backspace, KeyModifiers::NONE)),
        0 => ctrl(' '),
        // Raw mode: 0x0A is Ctrl-J, 0x08 Ctrl-H, as crossterm has them.
        c @ 0x01..=0x1a => ctrl(char::from(c - 1 + b'a')),
        // 0x1C to 0x1F: Ctrl-4 to Ctrl-7 (0x1C is what Ctrl-\ sends).
        c @ 0x1c..=0x1f => ctrl(char::from(c - 0x1c + b'4')),
        ESC => Unit::Bad,
        lead => {
            let need = match lead {
                0x20..=0x7e => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => return Unit::Bad,
            };
            if u[1..].iter().any(|b| b & 0xc0 != 0x80) {
                return Unit::Bad;
            }
            if u.len() < need {
                return Unit::More;
            }
            match std::str::from_utf8(&u[..need])
                .ok()
                .and_then(|s| s.chars().next())
            {
                Some(c) => {
                    let m = if c.is_uppercase() {
                        KeyModifiers::SHIFT
                    } else {
                        KeyModifiers::NONE
                    };
                    Unit::Event(key(KeyCode::Char(c), m))
                }
                None => Unit::Bad,
            }
        }
    }
}

/// `ESC O`, parameter bytes (old modifier forms: `ESC O 5 A`, Konsole's
/// `ESC O 2 P`, `ESC O 1 ; 5 P`) and a final byte.
fn ss3(u: &[u8]) -> Unit {
    let Some(&fin) = u.get(2..).and_then(|r| r.last()) else {
        return Unit::More;
    };
    match fin {
        0x20..=0x3f => Unit::More,
        0x40..=0x7e => {
            let Some(code) = cursor_or_f1_4(fin) else {
                return Unit::Nothing;
            };
            let Ok(p) = std::str::from_utf8(&u[2..u.len() - 1]) else {
                return Unit::Nothing;
            };
            // The modifiers are the last field, when there is one.
            let m = p.rsplit(';').next().filter(|s| !s.is_empty());
            key_with(code, mods_kind(m))
        }
        _ => Unit::Bad,
    }
}

/// The key of a cursor key's or F1-F4's final byte.
fn cursor_or_f1_4(fin: u8) -> Option<KeyCode> {
    Some(match fin {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        b'P'..=b'S' => KeyCode::F(1 + fin - b'P'),
        _ => return None,
    })
}

/// `ESC [` and what follows.
fn csi(u: &[u8]) -> Unit {
    match u.get(2) {
        None => Unit::More,
        // X10 mouse: three raw bytes follow; dropped. They are never
        // control bytes (each is 32 or more), so one ends it (I1).
        Some(b'M') => {
            if u.len() > 3 && u[u.len() - 1] < 0x20 {
                Unit::Bad
            } else if u.len() < 6 {
                Unit::More
            } else {
                Unit::Nothing
            }
        }
        // The Linux console's F1 to F5.
        Some(b'[') => match u.get(3) {
            None => Unit::More,
            Some(c @ b'A'..=b'E') => Unit::Event(key(KeyCode::F(1 + c - b'A'), KeyModifiers::NONE)),
            Some(0x40..=0x7e) => Unit::Nothing,
            Some(_) => Unit::Bad,
        },
        Some(_) => {
            let last = u[u.len() - 1];
            match last {
                0x20..=0x3f => Unit::More,
                0x40..=0x7e => csi_done(&u[2..u.len() - 1], last),
                _ => Unit::Bad,
            }
        }
    }
}

/// One `;`-separated number (empty: `None`).
fn num(s: Option<&str>) -> Option<u32> {
    s.and_then(|s| s.parse().ok())
}

/// The modifiers and the kind of a `mods[:kind]` field.
fn mods_kind(s: Option<&str>) -> (KeyModifiers, KeyEventKind, KeyEventState) {
    let mut it = s.unwrap_or("").split(':');
    let mask = num(it.next()).unwrap_or(1).saturating_sub(1);
    let mut m = KeyModifiers::NONE;
    for (bit, f) in [
        (1, KeyModifiers::SHIFT),
        (2, KeyModifiers::ALT),
        (4, KeyModifiers::CONTROL),
        (8, KeyModifiers::SUPER),
        (16, KeyModifiers::HYPER),
        (32, KeyModifiers::META),
    ] {
        if mask & bit != 0 {
            m |= f;
        }
    }
    let mut st = KeyEventState::NONE;
    if mask & 64 != 0 {
        st |= KeyEventState::CAPS_LOCK;
    }
    if mask & 128 != 0 {
        st |= KeyEventState::NUM_LOCK;
    }
    let kind = match num(it.next()) {
        Some(2) => KeyEventKind::Repeat,
        Some(3) => KeyEventKind::Release,
        _ => KeyEventKind::Press,
    };
    (m, kind, st)
}

fn key_with(code: KeyCode, (m, kind, st): (KeyModifiers, KeyEventKind, KeyEventState)) -> Unit {
    Unit::Event(Event::Key(KeyEvent::new_with_kind_and_state(
        code, m, kind, st,
    )))
}

/// A complete CSI: its parameter bytes and final byte.
fn csi_done(params: &[u8], fin: u8) -> Unit {
    let Ok(p) = std::str::from_utf8(params) else {
        return Unit::Nothing;
    };
    if let Some(sgr) = p.strip_prefix('<') {
        return match fin {
            b'M' | b'm' => sgr_mouse(sgr, fin == b'm'),
            _ => Unit::Nothing,
        };
    }
    // Private replies: device attributes and XTSMGRAPHICS are answers to
    // the graphics queries; the others (keyboard flags, DA2) are dropped.
    if let Some(q) = p.strip_prefix('?') {
        let nums = || -> Option<Vec<u32>> { q.split(';').map(|x| x.parse().ok()).collect() };
        return match (fin, nums()) {
            (b'c', Some(v)) => Unit::Reply(Reply::Da1(v)),
            (b'S', Some(v)) if v.len() >= 2 => {
                Unit::Reply(Reply::Graphics(v[0], v[1], v[2..].to_vec()))
            }
            _ => Unit::Nothing,
        };
    }
    if p.starts_with(['>', '=']) {
        return Unit::Nothing;
    }
    let mut f = p.split(';');
    let first = f.next().filter(|s| !s.is_empty());
    match fin {
        b'I' if p.is_empty() => Unit::Event(Event::FocusGained),
        b'O' if p.is_empty() => Unit::Event(Event::FocusLost),
        b'Z' => Unit::Event(Event::Key(KeyEvent::new(
            KeyCode::BackTab,
            KeyModifiers::SHIFT,
        ))),
        b'~' => match num(first) {
            Some(200) => Unit::Paste,
            // xterm's modifyOtherKeys: `27 ; mods ; code ~` is the key
            // `code` with `mods` (Ctrl-\ is `27;5;92~`).
            Some(27) => {
                let mods = f.next();
                match f.next() {
                    Some(code) => csi_u(Some(code), mods),
                    None => Unit::Nothing,
                }
            }
            Some(n) => {
                let code = match n {
                    1 | 7 => KeyCode::Home,
                    2 => KeyCode::Insert,
                    3 => KeyCode::Delete,
                    4 | 8 => KeyCode::End,
                    5 => KeyCode::PageUp,
                    6 => KeyCode::PageDown,
                    11..=15 => KeyCode::F((n - 10) as u8),
                    17..=21 => KeyCode::F((n - 11) as u8),
                    23..=26 => KeyCode::F((n - 12) as u8),
                    28..=29 => KeyCode::F((n - 15) as u8),
                    31..=34 => KeyCode::F((n - 17) as u8),
                    _ => return Unit::Nothing,
                };
                key_with(code, mods_kind(f.next()))
            }
            None => Unit::Nothing,
        },
        b'u' => csi_u(first, f.next()),
        // Window reports: the cell's and the text area's size in pixels.
        b't' => {
            let px = |v: Option<&str>| num(v).and_then(|n| u16::try_from(n).ok());
            match (num(first), px(f.next()), px(f.next())) {
                (Some(6), Some(h), Some(w)) => Unit::Reply(Reply::CellPx(w, h)),
                (Some(4), Some(h), Some(w)) => Unit::Reply(Reply::WindowPx(w, h)),
                _ => Unit::Nothing,
            }
        }
        // A cursor position report.
        b'R' if first.is_some() => Unit::Nothing,
        // The rxvt mouse report (`cb;x;y M`).
        b'M' => {
            let cb = num(first).and_then(|c| c.checked_sub(32));
            let x = num(f.next());
            let y = num(f.next());
            match (cb, x, y) {
                (Some(cb), Some(x), Some(y)) => mouse(cb, x, y, false),
                _ => Unit::Nothing,
            }
        }
        b'A' | b'B' | b'C' | b'D' | b'H' | b'F' | b'P' | b'Q' | b'R' | b'S' => {
            let Some(code) = cursor_or_f1_4(fin) else {
                return Unit::Nothing;
            };
            // `1 ; mods`, or a lone first number as the modifiers
            // (`ESC [ 2 A` is Shift-Up, as crossterm reads it).
            let m = f.next().or(first);
            key_with(code, mods_kind(m))
        }
        _ => Unit::Nothing,
    }
}

/// The kitty keyboard protocol's `code[:shifted];mods[:kind] u` (sent by
/// some terminals even with the protocol off).
fn csi_u(code: Option<&str>, mods: Option<&str>) -> Unit {
    let mut cs = code.unwrap_or("").split(':');
    let Some(c) = num(cs.next()) else {
        return Unit::Nothing;
    };
    let (mut m, kind, st) = mods_kind(mods);
    let code = match c {
        27 => KeyCode::Esc,
        13 => KeyCode::Enter,
        9 if m.contains(KeyModifiers::SHIFT) => KeyCode::BackTab,
        9 => KeyCode::Tab,
        127 => KeyCode::Backspace,
        57399..=57408 => KeyCode::Char(char::from(b'0' + (c - 57399) as u8)),
        57414 => KeyCode::Enter,
        57417 => KeyCode::Left,
        57418 => KeyCode::Right,
        57419 => KeyCode::Up,
        57420 => KeyCode::Down,
        57421 => KeyCode::PageUp,
        57422 => KeyCode::PageDown,
        57423 => KeyCode::Home,
        57424 => KeyCode::End,
        57425 => KeyCode::Insert,
        57426 => KeyCode::Delete,
        // Other keys of the private range (media, lone modifiers): a key
        // the TUI does not use.
        57344..=63743 => KeyCode::Null,
        _ => match char::from_u32(c) {
            Some(ch) => {
                let shifted = num(cs.next()).and_then(char::from_u32);
                match shifted {
                    Some(s) if m.contains(KeyModifiers::SHIFT) => {
                        m.remove(KeyModifiers::SHIFT);
                        KeyCode::Char(s)
                    }
                    _ => KeyCode::Char(ch),
                }
            }
            None => return Unit::Nothing,
        },
    };
    key_with(code, (m, kind, st))
}

/// The SGR mouse report `<cb;x;y` and `M` (press) or `m` (release).
fn sgr_mouse(p: &str, release: bool) -> Unit {
    let mut f = p.split(';');
    match (num(f.next()), num(f.next()), num(f.next())) {
        (Some(cb), Some(x), Some(y)) => mouse(cb, x, y, release),
        _ => Unit::Nothing,
    }
}

/// A mouse report: button code, 1-based column and row. A report outside
/// the range (column or row 0, or past 65536) is dropped.
fn mouse(cb: u32, x: u32, y: u32, release: bool) -> Unit {
    let (Some(x), Some(y)) = (
        x.checked_sub(1).and_then(|v| u16::try_from(v).ok()),
        y.checked_sub(1).and_then(|v| u16::try_from(v).ok()),
    ) else {
        return Unit::Nothing;
    };
    let button = (cb & 0b11) | ((cb & 0b1100_0000) >> 4);
    let drag = cb & 0b10_0000 != 0;
    let b = |n| match n {
        0 => MouseButton::Left,
        1 => MouseButton::Middle,
        _ => MouseButton::Right,
    };
    let kind = match (button, drag) {
        (0..=2, false) if release => MouseEventKind::Up(b(button)),
        (0..=2, false) => MouseEventKind::Down(b(button)),
        (0..=2, true) => MouseEventKind::Drag(b(button)),
        (3, false) => MouseEventKind::Up(MouseButton::Left),
        (3..=5, true) => MouseEventKind::Moved,
        (4, false) => MouseEventKind::ScrollUp,
        (5, false) => MouseEventKind::ScrollDown,
        (6, false) => MouseEventKind::ScrollLeft,
        (7, false) => MouseEventKind::ScrollRight,
        _ => return Unit::Nothing,
    };
    let mut m = KeyModifiers::NONE;
    if cb & 4 != 0 {
        m |= KeyModifiers::SHIFT;
    }
    if cb & 8 != 0 {
        m |= KeyModifiers::ALT;
    }
    if cb & 16 != 0 {
        m |= KeyModifiers::CONTROL;
    }
    Unit::Event(Event::Mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: m,
    }))
}

/// What the reader thread hands over.
#[derive(Default)]
struct Inbox {
    /// Reads not taken yet, each with whether it filled the buffer and
    /// when it arrived (stamped under the lock, so in order).
    reads: VecDeque<(Vec<u8>, bool, Instant)>,
    /// The terminal's input ended (end of file or an error).
    ended: bool,
}

/// The size of one read.
const READ: usize = 4096;

/// Where [`Tty`] asks the terminal's size.
pub type SizeFn = Box<dyn FnMut() -> Option<(u16, u16)> + Send>;

/// The process's terminal as an [`crate::input::EventSource`]: a thread
/// blocks reading stdin (the terminal) and hands each read over with the
/// time it arrived; the input thread decodes them at those times
/// ([`Decoder`]), so a stall of the input thread changes nothing, and
/// notices a new size by asking for it at every wait (no signal
/// handler).
pub struct Tty {
    clock: Clock,
    inbox: Arc<Monitor<Inbox>>,
    dec: Decoder,
    queue: VecDeque<Event>,
    size_of: SizeFn,
    size: Option<(u16, u16)>,
    sink: Option<SideSink>,
}

/// Where [`Tty`] hands what the decoder found beside the events.
pub type SideSink = Box<dyn FnMut(Side) + Send>;

impl Tty {
    /// Start reading the terminal (stdin) on a thread of its own.
    pub fn open(clock: &Clock) -> std::io::Result<Tty> {
        use std::os::fd::AsFd as _;
        let fd = std::io::stdin().as_fd().try_clone_to_owned()?;
        Tty::over(clock, std::fs::File::from(fd))
    }

    /// Start reading `file` (the terminal; tests: a pipe) on a thread of
    /// its own; the size is the process's terminal's.
    pub fn over(clock: &Clock, file: impl Read + Send + 'static) -> std::io::Result<Tty> {
        Tty::over_sized(
            clock,
            file,
            Box::new(|| ratatui::crossterm::terminal::size().ok()),
        )
    }

    /// [`Tty::over`] with the size from `size_of`.
    pub fn over_sized(
        clock: &Clock,
        mut file: impl Read + Send + 'static,
        mut size_of: SizeFn,
    ) -> std::io::Result<Tty> {
        let inbox = Arc::new(Monitor::new(clock, Inbox::default()));
        let ib = inbox.clone();
        let c = clock.clone();
        clock.spawn_daemon("ks-tui-tty", move || {
            let mut buf = vec![0u8; READ];
            loop {
                let r = file.read(&mut buf);
                let mut g = ib.lock();
                match r {
                    Ok(n) if n > 0 => g.reads.push_back((buf[..n].to_vec(), n == READ, c.now())),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    _ => {
                        g.ended = true;
                        drop(g);
                        ib.notify_all();
                        return;
                    }
                }
                drop(g);
                ib.notify_all();
            }
        })?;
        let size = size_of();
        Ok(Tty {
            clock: clock.clone(),
            inbox,
            dec: Decoder::new(),
            queue: VecDeque::new(),
            size_of,
            size,
            sink: None,
        })
    }

    /// Answers to queries are expected until `until` ([`Decoder`]'s
    /// `patient_until`).
    pub fn expect_answers(&mut self, until: Instant) {
        self.dec.patient_until = Some(until);
    }

    /// Hand what the decoder finds beside the events (answers to queries,
    /// an ignored paste) to `sink`, on the input thread.
    pub fn set_sink(&mut self, sink: SideSink) {
        self.sink = Some(sink);
    }
}

impl crate::input::EventSource for Tty {
    fn next(&mut self, wait: Duration) -> Option<Event> {
        if let Some(e) = self.queue.pop_front() {
            return Some(e);
        }
        let size = (self.size_of)();
        if size.is_some() && size != self.size {
            self.size = size;
            if let Some((w, h)) = size {
                return Some(Event::Resize(w, h));
            }
        }
        let now = self.clock.now();
        let mut until = now + wait;
        if let Some(d) = self.dec.deadline() {
            until = until.min(d.max(now));
        }
        let _ = self
            .inbox
            .wait_until(Some(until), |ib| (!ib.reads.is_empty()).then_some(()));
        // The reads and the time together, under the lock: every read not
        // taken arrives after `now`.
        let (reads, now) = {
            let mut g = self.inbox.lock();
            (std::mem::take(&mut g.reads), self.clock.now())
        };
        for (bytes, more, at) in reads {
            self.queue.extend(self.dec.feed(&bytes, more, at));
        }
        self.queue.extend(self.dec.tick(now));
        let side = std::mem::take(&mut self.dec.side);
        if let Some(sink) = &mut self.sink {
            for x in side {
                sink(x);
            }
        }
        self.queue.pop_front()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::input::{InEvent, classify};

    fn t0() -> Instant {
        kiseki_time::World::new(1).now()
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// The bytes as one read (nothing more waiting).
    fn all(b: &[u8]) -> Vec<Event> {
        Decoder::new().feed(b, false, t0())
    }

    fn k(c: KeyCode, m: KeyModifiers) -> Event {
        key(c, m)
    }

    fn ctrl(c: char) -> Event {
        k(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn stops(evs: &[Event]) -> usize {
        evs.iter()
            .filter(|e| classify(e) == Some(InEvent::StopKey))
            .count()
    }

    /// Every form of Ctrl-\ the stop takes (section 4.2) is the stop key:
    /// 0x1C, ESC 0x1C (Alt-Ctrl-\), the CSI-u forms of Ctrl-\ and Ctrl-4,
    /// a CSI-u repeat, xterm's modifyOtherKeys forms with any modifiers
    /// that hold Ctrl; a CSI-u release is nothing at all.
    #[test]
    fn every_ctrl_backslash_is_the_stop_key() {
        for b in [
            &b"\x1c"[..],
            b"\x1b\x1c",
            b"\x1b[92;5u",
            b"\x1b[52;5u",
            b"\x1b[92;5:2u",
            b"\x1b[92;7u",
            b"\x1b[27;5;92~",
            b"\x1b[27;5;52~",
            b"\x1b[27;6;92~",
            b"\x1b[27;7;92~",
            b"\x1b[27;13;92~",
            b"\x1b[27;133;92~",
        ] {
            let e = all(b);
            assert_eq!(e.len(), 1, "{b:?}: {e:?}");
            assert_eq!(classify(&e[0]), Some(InEvent::StopKey), "{b:?}: {e:?}");
        }
        assert_eq!(all(b"\x1c"), vec![ctrl('4')]);
        let rel = all(b"\x1b[92;5:3u");
        assert_eq!(rel.len(), 1);
        assert_eq!(classify(&rel[0]), None, "{rel:?}");
        assert_eq!(stops(&all(b"\x1c\x1c\x1c")), 3);
    }

    /// 0x1C inside a bracketed paste is paste text, never the stop key,
    /// in one read or split anywhere across reads.
    #[test]
    fn a_marked_paste_never_holds_the_stop_key() {
        let bytes = b"\x1b[200~M104\x1c\x1c S0\x1b[201~";
        assert_eq!(all(bytes), vec![Event::Paste("M104\x1c\x1c S0".into())]);
        for cut in 1..bytes.len() {
            let mut d = Decoder::new();
            let t = t0();
            let mut e = d.feed(&bytes[..cut], true, t);
            e.extend(d.feed(&bytes[cut..], false, t + ms(5)));
            assert_eq!(e, vec![Event::Paste("M104\x1c\x1c S0".into())], "cut {cut}");
        }
        // A paste whose end never comes is ignored 1 s after its start
        // marker came (its 0x1C before that stay text, and are dropped);
        // after a pause of 100 ms what comes is keys again.
        let mut d = Decoder::new();
        let t = t0();
        assert_eq!(d.feed(b"\x1b[200~ab\x1c", false, t), vec![]);
        assert_eq!(d.feed(b"c", false, t + ms(900)), vec![]);
        assert_eq!(d.deadline(), Some(t + PASTE_WAIT));
        assert_eq!(d.tick(t + PASTE_WAIT - ms(1)), vec![]);
        assert_eq!(d.tick(t + PASTE_WAIT), vec![]);
        assert_eq!(d.side, vec![Side::PasteIgnored]);
        // Its last byte came at 900 ms: its rest is what comes within
        // 100 ms of the byte before (a 0x1C there is a stop press).
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"\x1b[200~ab\x1c", false, t), vec![]);
        assert_eq!(d.feed(b"c", false, t + ms(950)), vec![]);
        assert_eq!(d.tick(t + PASTE_WAIT), vec![]);
        assert_eq!(stops(&d.feed(b"\x1c", false, t + ms(1010))), 1);
        assert_eq!(d.feed(b"x\r", false, t + ms(1050)), vec![]);
        assert_eq!(
            d.feed(b"q", false, t + ms(1200)),
            vec![k(KeyCode::Char('q'), KeyModifiers::NONE)]
        );
        // A paste of more than PASTE_MAX bytes is ignored: its rest up to
        // its end marker is discarded (only a 0x1C in it is delivered, a
        // stop press); what follows the marker is input.
        let mut long = b"\x1b[200~".to_vec();
        long.extend(std::iter::repeat_n(b'x', PASTE_MAX + 100));
        long.extend(b"\r\x1c\rq");
        long.extend(PASTE_END);
        long.push(0x1c);
        let mut d = Decoder::new();
        let e = d.feed(&long, false, t0());
        assert_eq!(stops(&e), 2, "{}", e.len());
        assert_eq!(e.len(), 2);
        assert_eq!(d.side, vec![Side::PasteIgnored]);
        // Exactly PASTE_MAX bytes, and an end marker that straddles the
        // bound, are a paste.
        for n in [PASTE_MAX, PASTE_MAX - 2] {
            let mut edge = b"\x1b[200~".to_vec();
            edge.extend(std::iter::repeat_n(b'x', n));
            edge.extend(PASTE_END);
            let e = all(&edge);
            assert!(
                matches!(&e[..], [Event::Paste(p)] if p.len() == n),
                "{}",
                e.len()
            );
        }
    }

    /// The answers to the graphics queries, and what each is.
    fn answers() -> Vec<(&'static [u8], Option<Reply>)> {
        vec![
            (b"\x1b[?62;4;22c", Some(Reply::Da1(vec![62, 4, 22]))),
            (b"\x1b[?1;0;256S", Some(Reply::Graphics(1, 0, vec![256]))),
            (b"\x1b[6;20;10t", Some(Reply::CellPx(10, 20))),
            (b"\x1b[4;480;800t", Some(Reply::WindowPx(800, 480))),
            (b"\x1b_Gi=31;OK\x1b\\", Some(Reply::Kitty(true))),
            (
                b"\x1b_Gi=31;EINVAL:Zero width/height not allowed\x1b\\",
                Some(Reply::Kitty(false)),
            ),
            (
                b"\x1bP>|XTerm(390)\x1b\\",
                Some(Reply::Version("XTerm(390)".into())),
            ),
            (
                b"\x1bP>|WezTerm 20240203\x07",
                Some(Reply::Version("WezTerm 20240203".into())),
            ),
            (b"\x1b]11;rgb:0000/0000/0000\x07", None),
            (b"\x1b]11;rgb:0000/0000/0000\x1b\\", None),
            (b"\x1b[>41;390;0c", None),
        ]
    }

    fn replies(d: &mut Decoder) -> Vec<Reply> {
        std::mem::take(&mut d.side)
            .into_iter()
            .filter_map(|s| match s {
                Side::Reply(r) => Some(r),
                Side::PasteIgnored => None,
            })
            .collect()
    }

    /// Every answer, whole or cut at every byte into two reads up to
    /// 99 ms apart, is consumed: no event, its reply reported; a key after
    /// it is that key; a Ctrl-\ right after it is one stop press.
    #[test]
    fn query_answers_are_consumed_never_typed() {
        for (bytes, want) in answers() {
            let want: Vec<Reply> = want.into_iter().collect();
            for gap in [0u64, 5, 99] {
                for cut in 0..bytes.len() {
                    let mut d = Decoder::new();
                    let t = t0();
                    let mut e = d.feed(&bytes[..cut], true, t);
                    e.extend(d.feed(&bytes[cut..], false, t + ms(gap)));
                    e.extend(d.tick(t + ms(gap + 300)));
                    assert_eq!(e, vec![], "{bytes:?} cut {cut} gap {gap}");
                    assert_eq!(replies(&mut d), want, "{bytes:?} cut {cut}");
                }
            }
            let mut b = bytes.to_vec();
            b.extend(b"q\x1c");
            let mut d = Decoder::new();
            let e = d.feed(&b, false, t0());
            assert_eq!(e[0], k(KeyCode::Char('q'), KeyModifiers::NONE), "{bytes:?}");
            assert_eq!(e.len(), 2);
            assert_eq!(classify(&e[1]), Some(InEvent::StopKey));
        }
    }

    /// A 0x1C anywhere inside an answer is one stop press, and nothing of
    /// the answer is typed (its rest is discarded, I1 and I3).
    #[test]
    fn a_stop_byte_inside_an_answer_is_a_press() {
        for (bytes, _) in answers() {
            for at in 1..bytes.len() {
                let mut b = bytes[..at].to_vec();
                b.push(0x1c);
                b.extend(&bytes[at..]);
                let mut d = Decoder::new();
                let e = d.feed(&b, false, t0());
                assert_eq!(stops(&e), 1, "{b:?}: {e:?}");
                assert!(
                    e.iter().all(|e| classify(e) == Some(InEvent::StopKey)),
                    "{b:?}: {e:?}"
                );
            }
        }
    }

    /// Garbage: a string with no end is dropped at STR_MAX bytes or after
    /// 100 ms, its rest discarded up to its end; an answer cut by a pause
    /// of 100 ms has its rest discarded when it comes within 100 ms of the
    /// drop. Nothing is typed either way.
    #[test]
    fn garbage_answers_type_nothing() {
        let mut long = b"\x1b_G".to_vec();
        long.extend(std::iter::repeat_n(b'A', 2000));
        long.extend(b"\x1b\\q");
        let mut d = Decoder::new();
        let e = d.feed(&long, false, t0());
        assert_eq!(e, vec![k(KeyCode::Char('q'), KeyModifiers::NONE)]);
        for (bytes, _) in answers() {
            for cut in 2..bytes.len() {
                let mut d = Decoder::new();
                let t = t0();
                let mut e = d.feed(&bytes[..cut], false, t);
                e.extend(d.tick(t + ms(100)));
                e.extend(d.feed(&bytes[cut..], false, t + ms(150)));
                assert!(e.is_empty(), "{bytes:?} cut {cut}: {e:?}");
            }
        }
        // ESC and a string's first byte alone is dropped (with what
        // continues it within 100 ms), not Alt and that key.
        let mut d = Decoder::new();
        let t = t0();
        assert_eq!(d.feed(b"\x1bP", false, t), vec![]);
        assert_eq!(d.tick(t + ms(100)), vec![]);
        assert_eq!(d.feed(b"x", false, t + ms(150)), vec![]);
    }

    /// I2, the rest of an ignored paste: whatever it holds (Enter, keys,
    /// sequences, a paste start), in reads under 100 ms apart, nothing is
    /// delivered but one stop press per 0x1C, until its end marker or a
    /// pause of 100 ms; the part before the bound is dropped.
    #[test]
    fn an_ignored_paste_types_nothing() {
        let bits: [&[u8]; 10] = [
            b"\r",
            b"q",
            b"\x1c",
            b"\x1b[A",
            b"\x1b",
            b"[",
            b"y",
            b"\x1b[200~",
            b"\x03",
            b"1",
        ];
        let mut stops_seen = 0;
        for seed in 1..400u64 {
            let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let mut d = Decoder::new();
            let t = t0();
            assert!(d.feed(b"\x1b[200~G28\r", false, t).is_empty());
            let mut at = 0;
            // Bytes every 0 to 99 ms, past the 1 s bound.
            while at < 1500 {
                at += r.n(100);
                let mut read = Vec::new();
                for _ in 0..r.n(4) + 1 {
                    read.extend(bits[r.n(bits.len() as u64) as usize]);
                }
                let e = d.feed(&read, false, t + ms(at));
                let want = if at >= 1000 {
                    read.iter().filter(|&&b| b == 0x1c).count()
                } else {
                    0
                };
                assert_eq!(stops(&e), want, "seed {seed} at {at}: {e:?}");
                assert_eq!(e.len(), want, "seed {seed} at {at}: {e:?}");
                stops_seen += want;
            }
            assert_eq!(d.side, vec![Side::PasteIgnored], "seed {seed}");
            // Its end marker ends the discarding.
            assert!(d.feed(PASTE_END, false, t + ms(at + 10)).is_empty());
            assert_eq!(
                d.feed(b"q", false, t + ms(at + 20)),
                vec![k(KeyCode::Char('q'), KeyModifiers::NONE)]
            );
        }
        assert!(stops_seen > 100, "{stops_seen}");
        // A pause of 100 ms ends it too.
        let mut d = Decoder::new();
        let t = t0();
        d.feed(b"\x1b[200~a", false, t);
        for i in 1..=12 {
            assert!(d.feed(b"\r", false, t + ms(90 * i)).is_empty());
        }
        assert!(d.feed(b"\r", false, t + ms(90 * 12 + 99)).is_empty());
        assert_eq!(
            d.feed(b"q", false, t + ms(90 * 12 + 199)),
            vec![k(KeyCode::Char('q'), KeyModifiers::NONE)]
        );
    }

    /// Review finding 3: an escape sequence that never ends does not hold
    /// back what follows. A control byte inside it (0x1C) ends it at once;
    /// printable garbage is dropped after 100 ms or 64 bytes.
    #[test]
    fn an_unfinished_sequence_never_swallows_the_stop_key() {
        // `ESC [ < 0 ; 1 0` then Ctrl-\ twice, 200 ms apart, each its own
        // read: both are the stop key.
        let mut d = Decoder::new();
        let t = t0();
        assert_eq!(d.feed(b"\x1b[<0;10", false, t), vec![]);
        assert_eq!(stops(&d.feed(b"\x1c", false, t + ms(200))), 1);
        assert_eq!(stops(&d.feed(b"\x1c", false, t + ms(400))), 1);
        // The same within one read, and with ESC [ M's three bytes taken.
        assert_eq!(stops(&all(b"\x1b[<0;10\x1c\x1c")), 2);
        // Printable bytes that keep it open: dropped 100 ms after its
        // first byte; the next bytes decode afresh.
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"\x1b[<0;10;", false, t), vec![]);
        assert_eq!(d.feed(b"5", false, t + ms(99)), vec![]);
        assert_eq!(d.deadline(), Some(t + SEQ_WAIT));
        assert_eq!(d.tick(t + ms(100)), vec![]);
        assert_eq!(d.dropped, 1);
        // Its rest within 100 ms of the drop is discarded (I3); a key
        // after a longer pause is a key.
        assert_eq!(d.feed(b"M", false, t + ms(150)), vec![]);
        assert_eq!(
            d.feed(b"M", false, t + ms(250)),
            vec![k(KeyCode::Char('M'), KeyModifiers::SHIFT)]
        );
        // 64 bytes without an end: dropped with its rest, up to its final
        // byte; the next byte is a key.
        let mut seq = b"\x1b[".to_vec();
        seq.extend(std::iter::repeat_n(b'1', SEQ_MAX + 4));
        seq.extend(b"Aq");
        assert_eq!(all(&seq), vec![k(KeyCode::Char('q'), KeyModifiers::NONE)]);
        // An ESC inside a sequence starts a new one.
        assert_eq!(
            all(b"\x1b[<0;1\x1b[A"),
            vec![k(KeyCode::Up, KeyModifiers::NONE)]
        );
    }

    /// The legacy X10 mouse report: dropped whole, its three raw bytes
    /// never keys, never a panic (crossterm subtracts with overflow on a
    /// coordinate byte under 0x21). Its bytes are never control bytes,
    /// so a 0x1C ends it and is the stop key (I1).
    #[test]
    fn an_x10_mouse_report_is_dropped() {
        for b in [&b"\x1b[M\xff\xff\xff"[..], b"\x1b[M #!", b"\x1b[M\x7f\x80!"] {
            assert_eq!(all(b), vec![], "{b:?}");
        }
        assert_eq!(stops(&all(b"\x1b[M\x20\x1c\x1c")), 2);
        assert_eq!(stops(&all(b"\x1b[M\x1c\x1c\x1c")), 3);
        assert_eq!(all(b"\x1b[M\x00!!"), vec![ctrl(' ')]);
        // Split across reads; then a Ctrl-\ is a key again.
        let mut d = Decoder::new();
        let t = t0();
        assert_eq!(d.feed(b"\x1b[M\x20", true, t), vec![]);
        assert_eq!(d.feed(b"!!", false, t + ms(1)), vec![]);
        assert_eq!(stops(&d.feed(b"\x1c", false, t + ms(2))), 1);
        // Cut short: dropped after 100 ms, nothing more.
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"\x1b[M\x20", false, t), vec![]);
        assert_eq!(d.tick(t + ms(100)), vec![]);
        assert_eq!(stops(&d.feed(b"\x1c", false, t + ms(150))), 1);
    }

    /// Keys and reports decode as crossterm decodes them.
    #[test]
    fn keys_and_reports_decode() {
        use KeyCode as C;
        let n = KeyModifiers::NONE;
        let cases: Vec<(&[u8], Event)> = vec![
            (b"a", k(C::Char('a'), n)),
            (b"A", k(C::Char('A'), KeyModifiers::SHIFT)),
            ("é".as_bytes(), k(C::Char('é'), n)),
            ("€".as_bytes(), k(C::Char('€'), n)),
            (b"\r", k(C::Enter, n)),
            (b"\n", ctrl('j')),
            (b"\t", k(C::Tab, n)),
            (b"\x7f", k(C::Backspace, n)),
            (b"\x08", ctrl('h')),
            (b"\x03", ctrl('c')),
            (b"\x00", ctrl(' ')),
            (b"\x1d", ctrl('5')),
            (b"\x1b", k(C::Esc, n)),
            (b"\x1b1", k(C::Char('1'), KeyModifiers::ALT)),
            (b"\x1bx", k(C::Char('x'), KeyModifiers::ALT)),
            (b"\x1b[A", k(C::Up, n)),
            (b"\x1b[B", k(C::Down, n)),
            (b"\x1b[C", k(C::Right, n)),
            (b"\x1b[D", k(C::Left, n)),
            (b"\x1bOA", k(C::Up, n)),
            (b"\x1bOP", k(C::F(1), n)),
            (b"\x1b[H", k(C::Home, n)),
            (b"\x1b[F", k(C::End, n)),
            (b"\x1b[1;5D", k(C::Left, KeyModifiers::CONTROL)),
            (b"\x1b[1;2A", k(C::Up, KeyModifiers::SHIFT)),
            (b"\x1b[2A", k(C::Up, KeyModifiers::SHIFT)),
            (b"\x1b[5A", k(C::Up, KeyModifiers::CONTROL)),
            (b"\x1b[1A", k(C::Up, n)),
            (b"\x1bO5A", k(C::Up, KeyModifiers::CONTROL)),
            (b"\x1bO2P", k(C::F(1), KeyModifiers::SHIFT)),
            (
                b"\x1bO6S",
                k(C::F(4), KeyModifiers::SHIFT | KeyModifiers::CONTROL),
            ),
            (b"\x1bO1;5P", k(C::F(1), KeyModifiers::CONTROL)),
            (b"\x1bO3D", k(C::Left, KeyModifiers::ALT)),
            (b"\x1b[27;5;97~", ctrl('a')),
            (b"\x1b[3~", k(C::Delete, n)),
            (b"\x1b[5~", k(C::PageUp, n)),
            (b"\x1b[6~", k(C::PageDown, n)),
            (b"\x1b[1~", k(C::Home, n)),
            (b"\x1b[4~", k(C::End, n)),
            (b"\x1b[15~", k(C::F(5), n)),
            (b"\x1b[24~", k(C::F(12), n)),
            (b"\x1b[[A", k(C::F(1), n)),
            (
                b"\x1b[Z",
                Event::Key(KeyEvent::new(C::BackTab, KeyModifiers::SHIFT)),
            ),
            (b"\x1b[97;5u", ctrl('a')),
            (b"\x1b[13u", k(C::Enter, n)),
            (b"\x1b[27u", k(C::Esc, n)),
            (b"\x1b[I", Event::FocusGained),
            (b"\x1b[O", Event::FocusLost),
            (b"\x1b[200~x\x1b[201~", Event::Paste("x".into())),
        ];
        for (b, want) in cases {
            assert_eq!(all(b), vec![want], "{b:?}");
        }
        let mouse = |kind, column, row| {
            Event::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: n,
            })
        };
        let left = MouseButton::Left;
        for (b, want) in [
            (
                &b"\x1b[<0;10;5M"[..],
                mouse(MouseEventKind::Down(left), 9, 4),
            ),
            (b"\x1b[<0;10;5m", mouse(MouseEventKind::Up(left), 9, 4)),
            (b"\x1b[<32;3;1M", mouse(MouseEventKind::Drag(left), 2, 0)),
            (b"\x1b[<35;3;1M", mouse(MouseEventKind::Moved, 2, 0)),
            (b"\x1b[<64;1;1M", mouse(MouseEventKind::ScrollUp, 0, 0)),
            (b"\x1b[<65;1;1M", mouse(MouseEventKind::ScrollDown, 0, 0)),
            (
                b"\x1b[<2;1;1M",
                mouse(MouseEventKind::Down(MouseButton::Right), 0, 0),
            ),
            (b"\x1b[32;10;5M", mouse(MouseEventKind::Down(left), 9, 4)),
        ] {
            assert_eq!(all(b), vec![want], "{b:?}");
        }
        // Dropped, never a panic: zero or huge coordinates, cursor reports,
        // private replies, unknown finals, stray paste ends.
        for b in [
            &b"\x1b[<0;0;0M"[..],
            b"\x1b[<0;99999;1M",
            b"\x1b[<255;1;1M",
            b"\x1b[0;0M",
            b"\x1b[12;40R",
            b"\x1b[?1u",
            b"\x1b[?62;22c",
            b"\x1b[201~",
            b"\x1b[99~",
            b"\x1b[5x",
            b"\x1bO\x40",
            b"\x1bO5x",
            b"\x1b[27;5~",
        ] {
            assert_eq!(all(b), vec![], "{b:?}");
        }
        // An ESC at the end of a read that filled its buffer waits for the
        // next read: a sequence split there is completed.
        let mut d = Decoder::new();
        let t = t0();
        assert_eq!(d.feed(b"\x1b", true, t), vec![]);
        assert_eq!(d.feed(b"[A", false, t), vec![k(C::Up, n)]);
        // Left waiting with nothing after: the Esc key after 100 ms.
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"\x1b", true, t), vec![]);
        assert_eq!(d.tick(t + ms(100)), vec![k(C::Esc, n)]);
    }

    /// The whole input path on real threads: bytes written to a pipe
    /// (the terminal), read and decoded, the stop's rule: an unfinished
    /// SGR report, then Ctrl-\ twice 200 ms apart, fires once (here NOT
    /// sent: no daemon); a marked paste holding two 0x1C fires nothing.
    #[test]
    fn garbage_then_ctrl_backslash_twice_fires_through_a_pipe() {
        use crate::input::{InputCore, ToMain, spawn_with};
        use crate::stop::{StopLine, StopNote};
        use std::io::Write as _;
        let clock = Clock::real();
        let (r, mut w) = std::io::pipe().unwrap();
        let tty = Tty::over(&clock, r).unwrap();
        let line = StopLine::new(
            Box::new(|| Err(kiseki_cli::client::Fail::no_daemon("refused (test)"))),
            clock.now(),
        );
        let (tx, rx) = std::sync::mpsc::channel::<ToMain>();
        spawn_with(&clock, Box::new(tty), InputCore::new(line), tx).unwrap();
        let mut got = Vec::new();
        let wait = |n: u64, got: &mut Vec<ToMain>| {
            for _ in 0..n {
                clock.sleep(ms(10));
                while let Ok(m) = rx.try_recv() {
                    got.push(m);
                }
            }
        };
        w.write_all(b"\x1b[200~M104\x1c\x1c S0\x1b[201~").unwrap();
        wait(20, &mut got);
        w.write_all(b"\x1b[<0;10").unwrap();
        wait(20, &mut got);
        w.write_all(b"\x1c").unwrap();
        wait(20, &mut got);
        w.write_all(b"\x1c").unwrap();
        wait(20, &mut got);
        let notes: Vec<&StopNote> = got
            .iter()
            .filter_map(|m| match m {
                ToMain::Stop(n) => Some(n),
                _ => None,
            })
            .collect();
        assert!(
            matches!(
                notes[..],
                [StopNote::Armed { .. }, StopNote::NotSent { .. }]
            ),
            "{got:?}"
        );
        assert!(
            got.iter()
                .any(|m| matches!(m, ToMain::Paste(p, _) if p == "M104\x1c\x1c S0")),
            "{got:?}"
        );
    }

    /// Random bytes in random reads at random times: never a panic, the
    /// pending bytes never past [`SEQ_MAX`], and after every read and 100
    /// ms of quiet nothing but a paste is pending; then a Ctrl-\ is the
    /// stop key.
    #[test]
    fn random_bytes_never_panic_and_never_hold_the_stop_key() {
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let alphabet: &[u8] = b"\x1b[<;0123M m~u?O\x1c\x00\xc3\xa9\xffAZ\r";
        for _ in 0..2000 {
            let mut d = Decoder::new();
            let mut t = t0();
            for _ in 0..rnd(8) + 1 {
                let len = rnd(20) as usize;
                let b: Vec<u8> = (0..len)
                    .map(|_| {
                        if rnd(4) == 0 {
                            rnd(256) as u8
                        } else {
                            alphabet[rnd(alphabet.len() as u64) as usize]
                        }
                    })
                    .collect();
                let more = rnd(3) == 0;
                d.feed(&b, more, t);
                assert!(d.pend.len() < SEQ_MAX);
                t += ms(rnd(150));
            }
            // A paste may be open: it ends after 1 s of quiet.
            t += PASTE_WAIT;
            d.tick(t);
            assert!(d.pend.is_empty() && d.paste.is_none());
            assert_eq!(stops(&d.feed(b"\x1c", false, t)), 1);
        }
    }

    /// A small xorshift for the property tests.
    struct Rng(u64);

    impl Rng {
        fn n(&mut self, k: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % k
        }
    }

    /// I1, every state: 0x1C after each kind of unfinished unit (and in
    /// the states after a drop) is one stop key at once; `ESC 0x1C` is
    /// one press.
    #[test]
    fn i1_the_stop_byte_is_never_eaten() {
        for head in [
            &b""[..],
            b"\x1b",
            b"\x1b[",
            b"\x1bO",
            b"\x1bO5",
            b"\x1b[[",
            b"\x1b[1;",
            b"\x1b[<0;10",
            b"\x1b[M",
            b"\x1b[M ",
            b"\x1b[M !",
            b"\xc3",
            b"\xe2\x82",
            b"\xf0\x9f",
            b"\x1b\xc3",
            b"\x1b\x1b",
            b"\x1b\x1b[",
        ] {
            let mut b = head.to_vec();
            b.push(0x1c);
            assert_eq!(stops(&all(&b)), 1, "{b:?}: {:?}", all(&b));
            // The same with the head in a read of its own, more to come.
            let mut d = Decoder::new();
            let t = t0();
            let mut e = d.feed(head, true, t);
            e.extend(d.feed(b"\x1c", false, t + ms(10)));
            assert_eq!(stops(&e), 1, "{head:?} | 0x1C: {e:?}");
        }
        assert_eq!(
            all(b"\x1b\x1c"),
            vec![k(
                KeyCode::Char('4'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            )]
        );
        // While a dropped sequence's rest is discarded, and after an Esc.
        for (head, rest) in [
            (&b"\x1b[1;"[..], &b"2\x1c5\x1cA"[..]),
            (b"\x1bO", b"2\x1c5\x1cA"),
            (b"\x1b", b"[2\x1c5\x1cA"),
        ] {
            let mut d = Decoder::new();
            let t = t0();
            d.feed(head, false, t);
            d.tick(t + ms(100));
            let e = d.feed(rest, false, t + ms(150));
            assert_eq!(stops(&e), 2, "{head:?}: {e:?}");
            assert!(
                e.iter().all(|e| classify(e) == Some(InEvent::StopKey)
                    || *e == k(KeyCode::Esc, KeyModifiers::NONE)),
                "{head:?}: {e:?}"
            );
        }
    }

    /// I1 and I2 as a property: random bytes from an alphabet that makes
    /// every state (sequences, X10, UTF-8, pastes and their markers), in
    /// random reads at random times. Every 0x1C is one stop key in the
    /// read that holds it, unless a paste was open when it came; a paste
    /// is never open past [`PASTE_WAIT`] after its start nor past
    /// [`PASTE_MAX`] bytes (plus a part of its end marker).
    #[test]
    fn i1_i2_property_over_random_streams() {
        let bits: [&[u8]; 28] = [
            b"\x1b_G",
            b"\x1bP>|",
            b"\x1b\\",
            b"\x07",
            b"\x1b[?62;4c",
            b"\x1b[6;20;10t",
            b"\x1c",
            b"\x1c",
            b"\x1b",
            b"[",
            b"O",
            b"<",
            b"0",
            b"5",
            b";",
            b"M",
            b"~",
            b"u",
            b"A",
            b"x",
            b"\r",
            b"\xc3",
            b"\xa9",
            b"\xff",
            b"\x1b[200~",
            b"\x1b[201~",
            b"\x1b[M",
            b"\x1b[[",
        ];
        let mut seen_paste_stops = 0;
        let mut seen_stops = 0;
        for seed in 1..2000u64 {
            let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let mut d = Decoder::new();
            let t = t0();
            let mut at = 0u64;
            for _ in 0..r.n(10) + 1 {
                let mut read = Vec::new();
                for _ in 0..r.n(16) + 1 {
                    read.extend(bits[r.n(bits.len() as u64) as usize]);
                }
                let more = r.n(4) == 0;
                let now = t + ms(at);
                for (i, &b) in read.iter().enumerate() {
                    let last = i + 1 == read.len();
                    d.tick(now);
                    if let Some(p) = &d.paste {
                        assert!(now.saturating_duration_since(p.start) < PASTE_WAIT);
                        assert!(p.body.len() < PASTE_MAX + PASTE_END.len());
                    }
                    let pasting = d.paste.is_some();
                    let discarding = d
                        .discard
                        .as_ref()
                        .is_some_and(|x| now.saturating_duration_since(x.last) < SEQ_WAIT);
                    let e = d.feed(&[b], more || !last, now);
                    if discarding {
                        // The rest of an ignored paste: only stop presses.
                        assert!(
                            e.iter().all(|e| classify(e) == Some(InEvent::StopKey)),
                            "seed {seed} at {at}: {e:?}"
                        );
                    }
                    if b == 0x1c {
                        let want = usize::from(!pasting);
                        assert_eq!(stops(&e), want, "seed {seed} at {at}: {e:?}");
                        seen_stops += want;
                        seen_paste_stops += usize::from(pasting);
                    }
                    assert!(d.pend.len() < STR_MAX);
                }
                at += [0, 1, 30, 99, 100, 160, 400, 1000, 1200][r.n(9) as usize];
            }
        }
        // Both sides were reached.
        assert!(
            seen_stops > 1000 && seen_paste_stops > 100,
            "{seen_stops} {seen_paste_stops}"
        );
    }

    /// I3: every key and report, cut at every point into two reads with a
    /// pause of 0 to 199 ms, gives its own event or (cut by a pause of
    /// 100 ms or more, or right after its ESC) nothing but Esc: never a
    /// piece of it typed. A paste start cut so is a paste.
    #[test]
    fn i3_nothing_is_typed_in_pieces() {
        let toks: [&[u8]; 16] = [
            b"\x1b[A",
            b"\x1bOA",
            b"\x1b[1;5A",
            b"\x1b[15~",
            b"\x1b[[A",
            b"\x1bO5A",
            b"\x1bO1;5P",
            b"\x1b[97;5u",
            b"\x1b[27;5;97~",
            b"\x1b[<0;10;5M",
            b"\x1b[32;10;5M",
            b"\x1b[M !!",
            b"\x1b[200~ab\x1b[201~",
            b"\x1b[I",
            b"\x1b[>1;10;0c",
            b"\x1b[12;40R",
        ];
        let esc = k(KeyCode::Esc, KeyModifiers::NONE);
        for tok in toks {
            let whole = all(tok);
            for cut in 1..tok.len() {
                for gap in [0u64, 50, 99, 100, 150, 199] {
                    let mut d = Decoder::new();
                    let t = t0();
                    let mut e = d.feed(&tok[..cut], false, t);
                    e.extend(d.tick(t + ms(gap)));
                    e.extend(d.feed(&tok[cut..], false, t + ms(gap)));
                    e.extend(d.tick(t + ms(5000)));
                    let ok = e.iter().all(|x| {
                        whole.contains(x)
                            || *x == esc
                            || (matches!(x, Event::Paste(p) if p == "ab"))
                    });
                    assert!(ok, "{tok:?} cut {cut} gap {gap}: {e:?}");
                    if gap < 100 && cut > 1 {
                        assert_eq!(e, whole, "{tok:?} cut {cut} gap {gap}");
                    }
                }
            }
        }
        // A 70-byte CSI never types its tail; nor in pieces 40 ms apart
        // (its rest is bounded by bytes, not by time).
        let mut long = b"\x1b[".to_vec();
        long.extend(std::iter::repeat_n(b'1', 70));
        long.push(b'A');
        assert_eq!(all(&long), vec![]);
        let mut d = Decoder::new();
        let t = t0();
        let mut e = Vec::new();
        for (i, c) in long.chunks(7).enumerate() {
            e.extend(d.feed(c, false, t + ms(40 * i as u64)));
        }
        assert_eq!(e, vec![]);
        // Unknown sequences with their rest: nothing; an invalid UTF-8 lead
        // drops itself and its continuation bytes only.
        assert_eq!(all(b"\x1bO5x"), vec![]);
        assert_eq!(
            all(b"\xc3A"),
            vec![k(KeyCode::Char('A'), KeyModifiers::SHIFT)]
        );
        assert_eq!(
            all(b"\xff\xa9\xa9b"),
            vec![k(KeyCode::Char('b'), KeyModifiers::NONE)]
        );
    }

    /// I3 as a property: whole keys, reports, pastes, Ctrl-\ and typed
    /// characters (`x`, `y`, `é`) cut into random reads, each read under
    /// 100 ms after the one before: no character but the typed ones is
    /// ever typed, and every 0x1C is one stop key.
    #[test]
    fn i3_property_random_splits() {
        let seqs: [&[u8]; 12] = [
            b"\x1b[A",
            b"\x1bOB",
            b"\x1b[1;5D",
            b"\x1b[5~",
            b"\x1bO2P",
            b"\x1b[97;5u",
            b"\x1b[27;5;97~",
            b"\x1b[<35;10;5M",
            b"\x1b[<0;200;60m",
            b"\x1b[M !!",
            b"\x1b[200~xy\x1c\x1b[201~",
            b"\x1b",
        ];
        let typed: [&[u8]; 3] = [b"x", b"y", "é".as_bytes()];
        for seed in 1..2000u64 {
            let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let mut bytes = Vec::new();
            let mut want = 0;
            for _ in 0..r.n(12) + 2 {
                match r.n(4) {
                    0 => {
                        bytes.push(0x1c);
                        want += 1;
                    }
                    1 => bytes.extend(typed[r.n(3) as usize]),
                    _ => bytes.extend(seqs[r.n(seqs.len() as u64) as usize]),
                }
            }
            let mut d = Decoder::new();
            let t = t0();
            let (mut at, mut i, mut e) = (0u64, 0, Vec::new());
            while i < bytes.len() {
                let j = (i + r.n(9) as usize + 1).min(bytes.len());
                e.extend(d.feed(&bytes[i..j], r.n(5) == 0, t + ms(at)));
                i = j;
                at += [0, 1, 30, 60, 99][r.n(5) as usize];
            }
            e.extend(d.tick(t + ms(at + 5000)));
            for x in &e {
                if let Event::Key(kk) = x
                    && let KeyCode::Char(c) = kk.code
                    && !kk.modifiers.intersects(KeyModifiers::CONTROL)
                {
                    assert!("xyé".contains(c), "seed {seed}: {c:?} typed: {e:?}");
                }
            }
            assert_eq!(stops(&e), want, "seed {seed}: {e:?}");
        }
    }

    /// Item 4 of the delta review: `ESC ESC ...` is the Esc key, then
    /// whatever the second ESC starts: a paste after Esc is a paste, a
    /// mouse report a mouse event, an arrow an arrow.
    #[test]
    fn esc_then_a_sequence_in_one_read() {
        let esc = k(KeyCode::Esc, KeyModifiers::NONE);
        let e = all(b"\x1b\x1b[200~G28\r\x1c\x1cM112\r\x1b[201~");
        assert_eq!(
            e,
            vec![esc.clone(), Event::Paste("G28\r\x1c\x1cM112\r".into())]
        );
        let e = all(b"\x1b\x1b[<35;10;5M");
        assert!(
            matches!(&e[..], [x, Event::Mouse(m)] if *x == esc && m.kind == MouseEventKind::Moved && m.column == 9),
            "{e:?}"
        );
        assert_eq!(
            all(b"\x1b\x1b[A"),
            vec![esc.clone(), k(KeyCode::Up, KeyModifiers::NONE)]
        );
        assert_eq!(all(b"\x1b\x1b"), vec![esc.clone(), esc.clone()]);
        assert_eq!(
            all(b"\x1b\x1b\x1b"),
            vec![esc.clone(), esc.clone(), esc.clone()]
        );
        let e = all(b"\x1b\x1b\x1c");
        assert_eq!(e[0], esc);
        assert_eq!(stops(&e), 1);
        assert_eq!(e.len(), 2);
    }

    /// `feed` applies the bounds at the read's time before its bytes: a
    /// sequence's head that ran out is dropped even when no tick ran
    /// between the reads, and its rest is discarded.
    #[test]
    fn feed_applies_the_bounds_first() {
        let mut d = Decoder::new();
        let t = t0();
        assert_eq!(d.feed(b"\x1b[1", false, t), vec![]);
        assert_eq!(d.feed(b"A", false, t + ms(150)), vec![]);
        assert_eq!(d.dropped, 1);
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"\x1b[200~ab", false, t), vec![]);
        assert_eq!(d.feed(b"\x1c", false, t + PASTE_WAIT), vec![ctrl('4')]);
        assert_eq!(d.side, vec![Side::PasteIgnored]);
    }

    /// A unit started afresh (after a byte that could not continue the one
    /// before) is timed from its own first byte.
    #[test]
    fn a_restarted_unit_times_from_its_own_start() {
        let mut d = Decoder::new();
        let t = t0();
        assert_eq!(d.feed(b"\x1b[1", true, t), vec![]);
        assert_eq!(d.feed(b"\x1b[", true, t + ms(90)), vec![]);
        assert_eq!(d.deadline(), Some(t + ms(190)));
        assert_eq!(d.tick(t + ms(150)), vec![]);
        assert_eq!(
            d.feed(b"B", false, t + ms(160)),
            vec![k(KeyCode::Down, KeyModifiers::NONE)]
        );
    }

    /// The reader: a read that fills its buffer and ends in ESC waits for
    /// the next read, so an arrow cut there is the arrow, not Esc.
    #[test]
    fn a_full_read_ending_in_esc_waits_for_the_next() {
        use crate::input::EventSource as _;
        use std::io::Write as _;
        let clock = Clock::real();
        let (r, mut w) = std::io::pipe().unwrap();
        let mut bytes = vec![b'a'; READ - 1];
        bytes.extend(b"\x1b[A");
        // All in the pipe before the reader starts: its first read is full.
        w.write_all(&bytes).unwrap();
        let mut tty = Tty::over_sized(&clock, r, Box::new(|| None)).unwrap();
        let mut got = Vec::new();
        for _ in 0..READ + 200 {
            if let Some(e) = tty.next(ms(10)) {
                got.push(e);
            }
            if got.len() >= READ {
                break;
            }
        }
        assert_eq!(got.len(), READ, "{:?}", &got[got.len().saturating_sub(3)..]);
        assert_eq!(got[READ - 1], k(KeyCode::Up, KeyModifiers::NONE));
        drop(w);
    }

    /// The reader reports a new size as a resize event, once.
    #[test]
    fn a_new_size_is_a_resize_event() {
        use crate::input::EventSource as _;
        use std::sync::Mutex;
        let clock = Clock::real();
        let (r, w) = std::io::pipe().unwrap();
        let size = Arc::new(Mutex::new((80u16, 24u16)));
        let s2 = size.clone();
        let mut tty =
            Tty::over_sized(&clock, r, Box::new(move || Some(*s2.lock().unwrap()))).unwrap();
        assert_eq!(tty.next(ms(1)), None);
        *size.lock().unwrap() = (100, 30);
        assert_eq!(tty.next(ms(1)), Some(Event::Resize(100, 30)));
        assert_eq!(tty.next(ms(1)), None);
        drop(w);
    }
}
