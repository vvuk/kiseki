// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Terminal graphics (docs/proposals/tui-proposal.md section 8): the bed
//! mesh's heat map and the zoomed charts (temperatures, the resonance
//! plot) as true-pixel images in Sixel, the kitty graphics protocol or
//! iTerm2's inline images, where the terminal says it has one. Every
//! image has its cell form under it, which is what is drawn whenever
//! graphics are off, not decided yet, not wanted there, or fail.
//!
//! - **Detection** never reads the terminal: the queries are written
//!   once at start ([`ASK`]); the answers come back through the TUI's
//!   own decoder ([`crate::tty`]), which recognises and consumes them
//!   (never keys, never seen by the stop) and hands them to the main
//!   thread. Nothing waits for them: cells are drawn until the answer to
//!   the last query (device attributes) comes or [`WAIT`] passes; an
//!   answer after that is consumed and ignored.
//! - **Placement**: a panel asks for an image of a rectangle it drew the
//!   cell form in ([`Want`]); after the whole frame is drawn, an image is
//!   placed only inside the content area and where no overlay (help, the
//!   completion popup, the console line) lies, so never over the top
//!   bar, the STOP chip, a banner or the footer. Its cells are left out of
//!   ratatui's diff; the image is written after the frame. When the set
//!   of placed images changes (a tab, zoom, a resize, an overlay), the
//!   screen is cleared and drawn whole, so no image is left behind.
//! - **Budget**: an image is encoded on the UI thread, again only when
//!   its data or area changes and at most once a second per image (a
//!   changing chart shows its last image until then); at most
//!   [`MAX_PX`] pixels and [`OUT_MAX`] bytes, or it stays cells. Writing
//!   blocks only the UI thread (the stop is on the input thread and its
//!   own socket); a write of images that takes longer than [`SLOW`]
//!   turns graphics off for the run.

use crate::settings::Graphics;
use crate::tty::Reply;
use ratatui::layout::Rect;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// An RGB colour.
pub type Rgb = (u8, u8, u8);

/// A graphics protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proto {
    /// DEC Sixel.
    Sixel,
    /// The kitty graphics protocol.
    Kitty,
    /// iTerm2's inline images (`OSC 1337 ; File`).
    Iterm2,
}

impl Proto {
    /// Its word.
    pub fn word(self) -> &'static str {
        match self {
            Proto::Sixel => "sixel",
            Proto::Kitty => "kitty",
            Proto::Iterm2 => "iterm2",
        }
    }
}

/// The queries, in this order: the kitty graphics query, the number of
/// Sixel colour registers (XTSMGRAPHICS), the cell size in pixels, the
/// terminal's name (XTVERSION), and the primary device attributes last
/// (every terminal answers them, in order, so their answer ends the
/// wait).
pub const ASK: &[u8] =
    b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[?1;1;0S\x1b[16t\x1b[>0q\x1b[c";

/// The queries of a forced protocol: the cell size, then the device
/// attributes.
pub const ASK_SIZE: &[u8] = b"\x1b[16t\x1b[c";

/// How long the answers are waited for (drawing cells meanwhile).
pub const WAIT: Duration = Duration::from_millis(500);

/// The largest image, pixels (a Sixel image larger stays cells; kitty and
/// iTerm2 images are drawn smaller and scaled by the terminal).
pub const MAX_PX: usize = 1_500_000;

/// The largest image written, bytes.
pub const OUT_MAX: usize = 1 << 20;

/// A write of images that takes longer turns graphics off.
pub const SLOW: Duration = Duration::from_millis(500);

/// An image is encoded again at most this often (its area unchanged).
pub const REENCODE: Duration = Duration::from_secs(1);

/// The cell size assumed for a forced protocol when the terminal tells
/// none (kitty and iTerm2 scale the image to the cells anyway).
pub const CELL_GUESS: (u16, u16) = (10, 20);

/// What the environment says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Facts {
    /// Inside tmux (`TMUX`, or `TERM` or `TERM_PROGRAM` saying tmux).
    pub tmux: bool,
    /// Inside GNU screen (`STY`).
    pub screen: bool,
    /// Colour is on (not `NO_COLOR`, not `--colour none`).
    pub colour: bool,
    /// `TERM` names a terminal that parses no queries and may show them
    /// as text (`linux`, `dumb`, the VT100 and VT220 families) or is
    /// unset.
    pub plain: bool,
}

/// `TERM` values whose terminals are not asked on `auto`.
pub fn plain_term(term: Option<&str>) -> bool {
    match term {
        None => true,
        Some(t) => {
            t == "dumb"
                || t == "linux"
                || t.starts_with("linux-")
                || t.starts_with("vt52")
                || t.starts_with("vt1")
                || t.starts_with("vt2")
        }
    }
}

impl Facts {
    /// The process's environment, colour as the theme has it.
    pub fn of_process(colour: bool) -> Facts {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Facts::of(
            var("TMUX").is_some(),
            var("TERM").as_deref(),
            var("TERM_PROGRAM").as_deref(),
            var("STY").is_some(),
            colour,
        )
    }

    /// From the variables' values.
    pub fn of(
        tmux_var: bool,
        term: Option<&str>,
        term_program: Option<&str>,
        sty: bool,
        colour: bool,
    ) -> Facts {
        Facts {
            tmux: tmux_var
                || term.is_some_and(|t| t.starts_with("tmux"))
                || term_program == Some("tmux"),
            screen: sty,
            colour,
            plain: plain_term(term),
        }
    }
}

/// What to do at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Cells, nothing asked: why.
    Cells(&'static str),
    /// Ask the terminal ([`ASK`]).
    Ask,
    /// Use this protocol; ask only the cell size ([`ASK_SIZE`]).
    Force(Proto),
}

/// The plan for setting `mode` in the environment `f`.
pub fn plan(mode: Graphics, f: &Facts) -> Plan {
    if mode == Graphics::Off {
        return Plan::Cells("graphics off");
    }
    if !f.colour {
        return Plan::Cells("no colour");
    }
    match mode {
        Graphics::Sixel => Plan::Force(Proto::Sixel),
        Graphics::Kitty => Plan::Force(Proto::Kitty),
        Graphics::Iterm2 => Plan::Force(Proto::Iterm2),
        Graphics::Auto if f.tmux => Plan::Cells("inside tmux (graphics on asks there too)"),
        Graphics::Auto if f.screen => Plan::Cells("inside screen (graphics on asks there too)"),
        Graphics::Auto if f.plain => {
            Plan::Cells("TERM names a terminal without graphics (graphics on asks there too)")
        }
        _ => Plan::Ask,
    }
}

/// What the terminal can do, as decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caps {
    /// The protocol.
    pub proto: Proto,
    /// A cell's width and height in pixels.
    pub cell: (u16, u16),
    /// Sixel colour registers.
    pub regs: u16,
    /// Inside tmux: kitty and iTerm2 images go through its passthrough.
    pub tmux: bool,
}

/// The answers seen so far.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    /// The kitty graphics query was answered OK.
    pub kitty: bool,
    /// The device attributes came (the last answer).
    pub da1: Option<Vec<u32>>,
    /// Sixel colour registers.
    pub regs: Option<u16>,
    /// The cell size.
    pub cell: Option<(u16, u16)>,
    /// The text area in pixels.
    pub window: Option<(u16, u16)>,
    /// The terminal's name.
    pub version: Option<String>,
}

impl Seen {
    /// Take one answer.
    pub fn take(&mut self, r: &Reply) {
        match r {
            Reply::Kitty(ok) => self.kitty |= *ok,
            Reply::Da1(v) => self.da1 = Some(v.clone()),
            Reply::Graphics(1, 0, v) => {
                self.regs = v.first().map(|n| (*n).min(1024) as u16);
            }
            Reply::Graphics(..) => {}
            Reply::CellPx(w, h) if *w > 0 && *h > 0 => self.cell = Some((*w, *h)),
            Reply::WindowPx(w, h) if *w > 0 && *h > 0 => self.window = Some((*w, *h)),
            Reply::CellPx(..) | Reply::WindowPx(..) => {}
            Reply::Version(v) => self.version = Some(v.clone()),
        }
    }

    /// The protocol and sizes these answers allow (`force`: that
    /// protocol); `cols_rows`: the terminal's size in cells; `kernel`:
    /// the window's size in pixels as the kernel has it (`TIOCGWINSZ`).
    /// The cell size is the kernel's window size over the cells, else the
    /// terminal's answer, else its text area over the cells, else (for a
    /// forced protocol) [`CELL_GUESS`]; clamped ([`cell_clamp`]). `Err`:
    /// why cells.
    pub fn decide(
        &self,
        force: Option<Proto>,
        tmux: bool,
        cols_rows: Option<(u16, u16)>,
        kernel: Option<(u16, u16)>,
    ) -> Result<Caps, String> {
        let cell = kernel
            .and_then(|k| cell_of(k, cols_rows?))
            .or(self.cell)
            .or_else(|| cell_of(self.window?, cols_rows?))
            .map(cell_clamp);
        // Unknown: 16, the fewest a Sixel terminal has.
        let regs = self.regs.unwrap_or(16).clamp(2, 256);
        let caps = |proto, cell| Caps {
            proto,
            cell,
            regs,
            tmux,
        };
        if let Some(p) = force {
            return Ok(caps(p, cell.unwrap_or(CELL_GUESS)));
        }
        if self.kitty {
            return Ok(caps(Proto::Kitty, cell.unwrap_or(CELL_GUESS)));
        }
        let sixel = self.da1.as_ref().is_some_and(|v| v.contains(&4));
        if sixel {
            return match cell {
                Some(c) if regs >= 16 => Ok(caps(Proto::Sixel, c)),
                Some(_) => Err(format!("Sixel with only {regs} colours")),
                None => Err("Sixel, but the cell size is not told".into()),
            };
        }
        if self
            .version
            .as_deref()
            .is_some_and(|v| v.starts_with("iTerm2") || v.starts_with("WezTerm"))
        {
            return Ok(caps(Proto::Iterm2, cell.unwrap_or(CELL_GUESS)));
        }
        if self.da1.is_none() {
            return Err("the terminal did not answer".into());
        }
        Err("the terminal has no graphics protocol".into())
    }
}

/// The smallest and largest cell side taken, pixels.
pub const CELL_PX: (u16, u16) = (4, 64);

/// A cell size within [`CELL_PX`].
pub fn cell_clamp((w, h): (u16, u16)) -> (u16, u16) {
    (w.clamp(CELL_PX.0, CELL_PX.1), h.clamp(CELL_PX.0, CELL_PX.1))
}

/// A cell's size from a window of `px` pixels over `cells` (rounded
/// down); `None` when either is zero.
pub fn cell_of(px: (u16, u16), cells: (u16, u16)) -> Option<(u16, u16)> {
    let (w, h) = (px.0.checked_div(cells.0)?, px.1.checked_div(cells.1)?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Where detection is.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// Cells: why.
    Cells(String),
    /// Queries written at `since`; the answers so far.
    Asking {
        /// When.
        since: Instant,
        /// A forced protocol.
        force: Option<Proto>,
        /// The answers.
        seen: Seen,
    },
    /// Images.
    On(Caps),
}

/// The image slots: one image each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// The bed mesh's heat map.
    Mesh,
    /// The resonance plot (Input shaper, zoomed).
    Psd,
    /// The temperature chart (zoomed).
    Temps,
}

impl Slot {
    /// The kitty image id.
    fn id(self) -> u32 {
        match self {
            Slot::Mesh => 7101,
            Slot::Psd => 7102,
            Slot::Temps => 7103,
        }
    }
}

/// One line or dot series of a chart.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    /// Its colour.
    pub rgb: Rgb,
    /// Its points (x, y), in the chart's bounds.
    pub pts: Vec<(f64, f64)>,
    /// Dots, not a line.
    pub dots: bool,
}

/// What an image shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Picture {
    /// A heat map: `nx` by `ny` samples, row 0 the lowest Y (drawn at the
    /// bottom), each 0 to 1 or invalid.
    Heat {
        /// Columns.
        nx: usize,
        /// Rows.
        ny: usize,
        /// The samples, `j * nx + i`.
        t: Vec<Option<f32>>,
        /// The cursor's sample.
        cur: Option<(usize, usize)>,
        /// The ramp from 0 to 1, evenly spaced.
        ramp: Vec<Rgb>,
        /// An invalid sample's colour.
        fault: Rgb,
        /// The cursor's colour, and the colour around it.
        mark: (Rgb, Rgb),
    },
    /// A chart: series over x and y bounds on a background.
    Lines {
        /// The background.
        bg: Rgb,
        /// x from, to.
        x: (f64, f64),
        /// y from, to.
        y: (f64, f64),
        /// Drawn in order (later on top).
        series: Vec<Series>,
        /// Ticks where the cell form's axis labels are.
        ticks: Ticks,
    },
}

/// A chart picture's axis ticks, beside the cell form's axis labels.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ticks {
    /// Their colour.
    pub rgb: Rgb,
    /// Along the bottom edge: 0 the left, 1 the right.
    pub x: Vec<f64>,
    /// Along the left edge: 0 the top, 1 the bottom.
    pub y: Vec<f64>,
}

impl Picture {
    fn key(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match self {
            Picture::Heat {
                nx,
                ny,
                t,
                cur,
                ramp,
                fault,
                mark,
            } => {
                (0u8, nx, ny, cur, ramp, fault, mark).hash(&mut h);
                for v in t {
                    v.map(f32::to_bits).hash(&mut h);
                }
            }
            Picture::Lines {
                bg,
                x,
                y,
                series,
                ticks,
            } => {
                (1u8, bg, x.0.to_bits(), x.1.to_bits()).hash(&mut h);
                (y.0.to_bits(), y.1.to_bits(), ticks.rgb).hash(&mut h);
                for v in ticks.x.iter().chain(&ticks.y) {
                    v.to_bits().hash(&mut h);
                }
                for s in series {
                    (s.rgb, s.dots, s.pts.len()).hash(&mut h);
                    for (a, b) in &s.pts {
                        (a.to_bits(), b.to_bits()).hash(&mut h);
                    }
                }
            }
        }
        h.finish()
    }
}

/// A panel's wish: this picture over these cells (which hold its cell
/// form).
#[derive(Debug, Clone, PartialEq)]
pub struct Want {
    /// Which image.
    pub slot: Slot,
    /// The cells.
    pub area: Rect,
    /// What it shows.
    pub pic: Picture,
}

/// An image placed in this frame.
#[derive(Debug, Clone)]
pub struct Placed {
    /// Which image.
    pub slot: Slot,
    /// Its cells.
    pub area: Rect,
    /// The cells it covers ([`covered`]): left out of the frame's diff
    /// (the cell form shows in the rest).
    pub cells: Rect,
    /// Its encoding's number (a new one per encoding).
    pub id: u64,
    /// The bytes that draw it at the cursor.
    pub payload: Rc<Vec<u8>>,
}

struct Entry {
    slot: Slot,
    key: u64,
    area: Rect,
    at: Instant,
    id: u64,
    payload: Option<Rc<Vec<u8>>>,
}

/// What the frame's writer does.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Steps {
    /// Clear the screen and draw it whole first (kitty: delete our images
    /// too).
    pub clear: bool,
    /// Which of the placed images to write.
    pub write: Vec<usize>,
}

/// A kitty image was written this run: the terminal is told to delete
/// them when the TUI leaves ([`leave`]).
static KITTY_USED: AtomicBool = AtomicBool::new(false);

/// The kitty images went through tmux's passthrough: so does their
/// delete.
static KITTY_TMUX: AtomicBool = AtomicBool::new(false);

/// The graphics of one run.
pub struct Gfx {
    /// Where detection is.
    pub state: State,
    tmux: bool,
    cache: Vec<Entry>,
    shown: Vec<(Slot, Rect, u64)>,
    size: Option<(u16, u16)>,
    next: u64,
    /// The window's size in pixels as the kernel last told it.
    kernel: Option<(u16, u16)>,
}

impl Gfx {
    /// Cells for good: why.
    pub fn off(why: &str) -> Gfx {
        Gfx {
            state: State::Cells(why.to_string()),
            tmux: false,
            cache: Vec::new(),
            shown: Vec::new(),
            size: None,
            next: 1,
            kernel: None,
        }
    }

    /// The window's size in pixels as the kernel has it now (`None`: not
    /// told), on a screen of `cols_rows` cells, read before every frame:
    /// once images are on, a new cell size from it (a font size change,
    /// a resize) is taken, every image encoded again and the screen
    /// drawn whole. `true` when the cell size changed.
    pub fn window_px(&mut self, kernel: Option<(u16, u16)>, cols_rows: Option<(u16, u16)>) -> bool {
        self.kernel = kernel.filter(|k| k.0 > 0 && k.1 > 0);
        let Some(cell) = self
            .kernel
            .zip(cols_rows)
            .and_then(|(k, c)| cell_of(k, c))
            .map(cell_clamp)
        else {
            return false;
        };
        match &mut self.state {
            State::On(c) if c.cell != cell => {
                c.cell = cell;
                self.cache.clear();
                self.shown.clear();
                true
            }
            _ => false,
        }
    }

    /// Start: the plan for `mode` in `f`, the queries to write now (none
    /// for cells).
    pub fn start(mode: Graphics, f: &Facts, now: Instant) -> (Gfx, Option<&'static [u8]>) {
        let (state, ask) = match plan(mode, f) {
            Plan::Cells(why) => (State::Cells(why.into()), None),
            Plan::Ask => (
                State::Asking {
                    since: now,
                    force: None,
                    seen: Seen::default(),
                },
                Some(ASK),
            ),
            Plan::Force(p) => (
                State::Asking {
                    since: now,
                    force: Some(p),
                    seen: Seen::default(),
                },
                Some(ASK_SIZE),
            ),
        };
        let mut g = Gfx::off("");
        g.state = state;
        g.tmux = f.tmux;
        (g, ask)
    }

    /// The capabilities, when images are on.
    pub fn caps(&self) -> Option<&Caps> {
        match &self.state {
            State::On(c) => Some(c),
            _ => None,
        }
    }

    /// An answer to a query; a note when it decided.
    pub fn reply(&mut self, r: &Reply, cols_rows: Option<(u16, u16)>) -> Option<String> {
        let State::Asking { seen, .. } = &mut self.state else {
            return None;
        };
        seen.take(r);
        if seen.da1.is_some() {
            return self.decide(cols_rows);
        }
        None
    }

    /// The wait's end at `now`; a note when it decided.
    pub fn tick(&mut self, now: Instant, cols_rows: Option<(u16, u16)>) -> Option<String> {
        match &self.state {
            State::Asking { since, .. } if now.saturating_duration_since(*since) >= WAIT => {
                self.decide(cols_rows)
            }
            _ => None,
        }
    }

    fn decide(&mut self, cols_rows: Option<(u16, u16)>) -> Option<String> {
        let State::Asking { force, seen, .. } = &self.state else {
            return None;
        };
        let (state, note) = match seen.decide(*force, self.tmux, cols_rows, self.kernel) {
            Ok(c) => {
                let n = format!(
                    "graphics: {} (cell {}x{} px)",
                    c.proto.word(),
                    c.cell.0,
                    c.cell.1
                );
                (State::On(c), n)
            }
            Err(why) => (
                State::Cells(why.clone()),
                format!("graphics: cells ({why})"),
            ),
        };
        self.state = state;
        Some(note)
    }

    /// Turn images off for the run: why.
    pub fn turn_off(&mut self, why: String) {
        self.state = State::Cells(why);
        self.cache.clear();
    }

    /// The images of this frame: each wanted image inside `room` and
    /// clear of every rectangle of `covers`, encoded (or its last
    /// encoding, under [`REENCODE`]); one per slot.
    pub fn place(
        &mut self,
        wants: Vec<Want>,
        covers: &[Rect],
        room: Rect,
        now: Instant,
    ) -> Vec<Placed> {
        let Some(caps) = self.caps().cloned() else {
            return Vec::new();
        };
        let mut out: Vec<Placed> = Vec::new();
        for w in wants {
            let a = w.area;
            if a.width == 0
                || a.height == 0
                || a.intersection(room) != a
                || covers.iter().any(|c| c.intersects(a))
                || out.iter().any(|p| p.slot == w.slot || p.area.intersects(a))
            {
                continue;
            }
            let key = w.pic.key();
            let i = self.cache.iter().position(|e| e.slot == w.slot);
            let fresh = match i.map(|i| &self.cache[i]) {
                Some(e) if e.key == key && e.area == a => None,
                Some(e)
                    if e.area == a
                        && e.payload.is_some()
                        && now.saturating_duration_since(e.at) < REENCODE =>
                {
                    None
                }
                _ => Some(Entry {
                    slot: w.slot,
                    key,
                    area: a,
                    at: now,
                    id: {
                        self.next += 1;
                        self.next
                    },
                    payload: encode(&w.pic, a, &caps, w.slot.id()).map(Rc::new),
                }),
            };
            let e = match (fresh, i) {
                (Some(e), Some(i)) => {
                    self.cache[i] = e;
                    &self.cache[i]
                }
                (Some(e), None) => {
                    self.cache.push(e);
                    &self.cache[self.cache.len() - 1]
                }
                (None, Some(i)) => &self.cache[i],
                (None, None) => continue,
            };
            if let Some(p) = &e.payload {
                out.push(Placed {
                    slot: e.slot,
                    area: a,
                    cells: covered(a, caps.proto),
                    id: e.id,
                    payload: p.clone(),
                });
            }
        }
        out
    }

    /// What to write for the images `placed` on a screen of `size`: all
    /// of them after a clear when the set of slots and areas changed (or
    /// the size), else only those encoded again.
    pub fn steps(&mut self, placed: &[Placed], size: (u16, u16)) -> Steps {
        let now: Vec<(Slot, Rect)> = placed.iter().map(|p| (p.slot, p.area)).collect();
        let was: Vec<(Slot, Rect)> = self.shown.iter().map(|s| (s.0, s.1)).collect();
        let resized = self.size.is_some_and(|s| s != size);
        self.size = Some(size);
        let st = if now != was || (resized && !now.is_empty()) {
            Steps {
                clear: !(now.is_empty() && was.is_empty()),
                write: (0..placed.len()).collect(),
            }
        } else {
            Steps {
                clear: false,
                write: placed
                    .iter()
                    .enumerate()
                    .filter(|(i, p)| self.shown.get(*i).is_none_or(|s| s.2 != p.id))
                    .map(|(i, _)| i)
                    .collect(),
            }
        };
        self.shown = placed.iter().map(|p| (p.slot, p.area, p.id)).collect();
        st
    }

    /// The bytes that clear our images before the screen is cleared
    /// (kitty keeps images apart from the text).
    pub fn clear_bytes(&self) -> Vec<u8> {
        kitty_delete()
    }
}

/// Deletes every kitty image this run placed.
const KITTY_DELETE: &[u8] = b"\x1b_Ga=d,d=A,q=2\x1b\\";

/// The delete of every kitty image this run placed (through tmux's
/// passthrough when the images went through it); nothing when none was.
pub fn kitty_delete() -> Vec<u8> {
    if KITTY_USED.load(Ordering::Relaxed) {
        wrap(KITTY_DELETE.to_vec(), KITTY_TMUX.load(Ordering::Relaxed))
    } else {
        Vec::new()
    }
}

/// Write image `p` at its cells: cursor saved, moved, image, restored.
pub fn write_image(out: &mut dyn Write, p: &Placed) -> std::io::Result<()> {
    out.write_all(&image_bytes(p))
}

/// The bytes of [`write_image`].
pub fn image_bytes(p: &Placed) -> Vec<u8> {
    let mut v = format!("\x1b7\x1b[{};{}H", p.area.y + 1, p.area.x + 1).into_bytes();
    v.extend(p.payload.iter());
    v.extend(b"\x1b8");
    v
}

/// What the terminal is told when the TUI leaves (before the main screen
/// comes back): kitty's images deleted when any was written, the screen
/// erased (Sixel and iTerm2 images are erased with it).
pub fn leave(out: &mut impl Write) {
    let _ = out.write_all(&leave_bytes());
    let _ = out.flush();
}

/// The bytes of [`leave`].
pub fn leave_bytes() -> Vec<u8> {
    let mut v = kitty_delete();
    v.extend(b"\x1b[2J");
    v
}

/// The string terminator: ends a picture cut short (a terminal waiting
/// in the middle of one takes what follows as its data).
pub const ST: &[u8] = b"\x1b\\";

/// Where pictures go without blocking: the terminal opened a second time,
/// non-blocking ([`open_nonblocking`]).
pub trait PicOut {
    /// Write what the terminal takes now: `WouldBlock` when nothing.
    fn try_write(&mut self, b: &[u8]) -> std::io::Result<usize>;
}

impl PicOut for std::fs::File {
    fn try_write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        Write::write(self, b)
    }
}

/// The most written in one call.
pub const CHUNK: usize = 16 * 1024;

/// Write `b` to `out` in chunks of [`CHUNK`], waiting (in steps of 2 ms
/// on `clock`) while the terminal takes nothing, until `until`. `Err`:
/// how many bytes were written when the time ran out or the write failed.
pub fn write_within(
    out: &mut dyn PicOut,
    b: &[u8],
    clock: &kiseki_time::Clock,
    until: Instant,
) -> Result<(), usize> {
    let mut off = 0;
    while off < b.len() {
        let end = (off + CHUNK).min(b.len());
        match out.try_write(&b[off..end]) {
            Ok(0) => return Err(off),
            Ok(n) => off += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if clock.now() >= until {
                    return Err(off);
                }
                clock.sleep(Duration::from_millis(2));
            }
            Err(_) => return Err(off),
        }
    }
    Ok(())
}

/// The process's terminal (stdout) opened again for writing, without
/// blocking and with its own file status flags (so stdout's writes still
/// block): `/proc/self/fd/1` where there is one, else `/dev/tty`.
pub fn open_nonblocking() -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let open = |p: &str| {
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(p)
            .ok()
    };
    open("/proc/self/fd/1").or_else(|| open("/dev/tty"))
}

/// A raster image: palette indices.
#[derive(Debug, Clone, PartialEq)]
pub struct Raster {
    /// Width, pixels.
    pub w: usize,
    /// Height, pixels.
    pub h: usize,
    /// The colours (at most 256).
    pub pal: Vec<Rgb>,
    /// `y * w + x`: an index into `pal`.
    pub px: Vec<u8>,
}

impl Raster {
    /// RGB bytes, row by row.
    pub fn rgb(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.w * self.h * 3);
        for &i in &self.px {
            let c = self.pal.get(i as usize).copied().unwrap_or((0, 0, 0));
            v.extend([c.0, c.1, c.2]);
        }
        v
    }
}

/// The cells an image over `area` covers: all of them for kitty and
/// iTerm2 (the terminal scales the image to them); for Sixel, whose size
/// is in pixels, all but the last row, so that a cell size taken too
/// large by up to a row's worth cannot reach past the area (nor, at the
/// screen's foot, scroll the screen).
pub fn covered(area: Rect, proto: Proto) -> Rect {
    match proto {
        Proto::Sixel => Rect {
            height: area.height.saturating_sub(1),
            ..area
        },
        Proto::Kitty | Proto::Iterm2 => area,
    }
}

/// The encoding of `pic` over `area` for `caps` (kitty image `id`), or
/// `None` when it passes [`MAX_PX`] (Sixel) or [`OUT_MAX`]. A Sixel image
/// is the picture drawn for the whole area, cut to the cells it covers
/// ([`covered`]) and to whole six-pixel bands.
pub fn encode(pic: &Picture, area: Rect, caps: &Caps, id: u32) -> Option<Vec<u8>> {
    let (cw, ch) = (usize::from(caps.cell.0), usize::from(caps.cell.1));
    let (mut w, mut h) = (usize::from(area.width) * cw, usize::from(area.height) * ch);
    let keep = if caps.proto == Proto::Sixel {
        if w * h > MAX_PX {
            return None;
        }
        usize::from(covered(area, caps.proto).height) * ch / 6 * 6
    } else {
        // Smaller; the terminal scales it to the cells.
        while w * h > MAX_PX / 2 && w > 1 && h > 1 {
            w /= 2;
            h /= 2;
        }
        h
    };
    if w == 0 || keep == 0 {
        return None;
    }
    let bytes = match caps.proto {
        Proto::Sixel => {
            let mut r = raster(pic, w, h, usize::from(caps.regs));
            r.h = keep;
            r.px.truncate(w * keep);
            sixel(&r)
        }
        Proto::Kitty => {
            KITTY_USED.store(true, Ordering::Relaxed);
            KITTY_TMUX.store(caps.tmux, Ordering::Relaxed);
            let r = raster(pic, w, h, 256);
            wrap(kitty(&r, id, area.width, area.height), caps.tmux)
        }
        Proto::Iterm2 => wrap(
            iterm2(&raster(pic, w, h, 256), area.width, area.height),
            caps.tmux,
        ),
    };
    (bytes.len() <= OUT_MAX).then_some(bytes)
}

/// `b` inside tmux's passthrough (`DCS tmux; ... ST`, every ESC doubled)
/// when `tmux`.
pub fn wrap(b: Vec<u8>, tmux: bool) -> Vec<u8> {
    if !tmux {
        return b;
    }
    let mut v = b"\x1bPtmux;".to_vec();
    for x in b {
        if x == 0x1b {
            v.push(0x1b);
        }
        v.push(x);
    }
    v.extend(b"\x1b\\");
    v
}

/// Draw `pic` at `w` by `h` pixels with at most `colours` colours.
pub fn raster(pic: &Picture, w: usize, h: usize, colours: usize) -> Raster {
    match pic {
        Picture::Heat {
            nx,
            ny,
            t,
            cur,
            ramp,
            fault,
            mark,
        } => heat(*nx, *ny, t, *cur, ramp, *fault, *mark, w, h, colours),
        Picture::Lines {
            bg,
            x,
            y,
            series,
            ticks,
        } => {
            let mut r = lines(*bg, *x, *y, series, ticks, w, h);
            fit(&mut r, colours);
            r
        }
    }
}

/// At most `colours` colours in `r`: colours alike share one entry, and
/// past `colours` each is drawn in the nearest one kept (the earlier
/// entries are kept: the background, then the series in order).
pub fn fit(r: &mut Raster, colours: usize) {
    let colours = colours.clamp(2, 256);
    let mut pal: Vec<Rgb> = Vec::new();
    let near = |pal: &[Rgb], c: Rgb| -> usize {
        let d = |a: Rgb| {
            let e = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
            e(a.0, c.0) + e(a.1, c.1) + e(a.2, c.2)
        };
        (0..pal.len()).min_by_key(|&i| d(pal[i])).unwrap_or(0)
    };
    let map: Vec<u8> = r
        .pal
        .iter()
        .map(|&c| {
            if let Some(i) = pal.iter().position(|&p| p == c) {
                i as u8
            } else if pal.len() < colours {
                pal.push(c);
                (pal.len() - 1) as u8
            } else {
                near(&pal, c) as u8
            }
        })
        .collect();
    for p in &mut r.px {
        *p = map.get(*p as usize).copied().unwrap_or(0);
    }
    if pal.is_empty() {
        pal.push((0, 0, 0));
    }
    r.pal = pal;
}

#[allow(clippy::too_many_arguments)]
fn heat(
    nx: usize,
    ny: usize,
    t: &[Option<f32>],
    cur: Option<(usize, usize)>,
    ramp: &[Rgb],
    fault: Rgb,
    mark: (Rgb, Rgb),
    w: usize,
    h: usize,
    colours: usize,
) -> Raster {
    // fault, mark, around the mark, then the ramp's steps.
    let steps = ramp.len().min(colours.saturating_sub(3)).clamp(2, 253);
    let mut pal = vec![fault, mark.0, mark.1];
    for k in 0..steps {
        let at = k * (ramp.len().max(1) - 1) / (steps - 1).max(1);
        pal.push(ramp.get(at).copied().unwrap_or(fault));
    }
    let mut px = vec![0u8; w * h];
    if nx == 0 || ny == 0 || w == 0 || h == 0 {
        return Raster { w, h, pal, px };
    }
    // Sample (i, jt), jt counted from the top: its value when finite.
    let val = |i: usize, jt: usize| {
        t.get((ny - 1 - jt) * nx + i)
            .copied()
            .flatten()
            .filter(|v| v.is_finite())
    };
    let colour = |v: f32| {
        let k = (f64::from(v.clamp(0.0, 1.0)) * (steps - 1) as f64).round() as usize;
        (3 + k.min(steps - 1)) as u8
    };
    // A sample sits at the middle of its share of the image; between
    // samples the value is interpolated (bilinear), except next to an
    // invalid one: there each pixel takes its nearest sample's value, so
    // nothing is interpolated across an invalid point, which keeps its
    // fault colour around it.
    let at = |p: usize, n: usize, len: usize| -> (usize, usize, f64, usize) {
        let f = ((p as f64 + 0.5) * n as f64 / len as f64 - 0.5).clamp(0.0, (n - 1) as f64);
        let a = f.floor() as usize;
        (a, (a + 1).min(n - 1), f - f.floor(), f.round() as usize)
    };
    for y in 0..h {
        let (j0, j1, ty, jnear) = at(y, ny, h);
        for x in 0..w {
            let (i0, i1, tx, inear) = at(x, nx, w);
            let v = match (val(i0, j0), val(i1, j0), val(i0, j1), val(i1, j1)) {
                (Some(a), Some(b), Some(c), Some(d)) => {
                    let (tx, ty) = (tx as f32, ty as f32);
                    let top = a + (b - a) * tx;
                    let bot = c + (d - c) * tx;
                    Some(top + (bot - top) * ty)
                }
                _ => val(inear, jnear),
            };
            px[y * w + x] = v.map_or(0, colour);
        }
    }
    // A small mark at each measured point.
    let (sw, sh) = (w as f64 / nx as f64, h as f64 / ny as f64);
    let half = ((sw.min(sh) / 16.0) as usize).min(2);
    if sw >= 4.0 && sh >= 4.0 {
        for jt in 0..ny {
            for i in 0..nx {
                let cx = (((i as f64 + 0.5) * sw) as usize).min(w - 1);
                let cy = (((jt as f64 + 0.5) * sh) as usize).min(h - 1);
                for y in cy.saturating_sub(half)..=(cy + half).min(h - 1) {
                    for x in cx.saturating_sub(half)..=(cx + half).min(w - 1) {
                        px[y * w + x] = 2;
                    }
                }
            }
        }
    }
    if let Some((ci, cj)) = cur.filter(|c| c.0 < nx && c.1 < ny) {
        // The sample's pixels, outlined.
        let jt = ny - 1 - cj;
        let x0 = (ci * w).div_ceil(nx);
        let x1 = ((ci + 1) * w).div_ceil(nx).min(w);
        let y0 = (jt * h).div_ceil(ny);
        let y1 = ((jt + 1) * h).div_ceil(ny).min(h);
        let b = ((x1 - x0).min(y1 - y0) / 6).max(1);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = (x - x0).min(x1 - 1 - x).min(y - y0).min(y1 - 1 - y);
                if d < b {
                    px[y * w + x] = 1;
                } else if d < b + 1 {
                    px[y * w + x] = 2;
                }
            }
        }
    }
    Raster { w, h, pal, px }
}

fn lines(
    bg: Rgb,
    xb: (f64, f64),
    yb: (f64, f64),
    series: &[Series],
    ticks: &Ticks,
    w: usize,
    h: usize,
) -> Raster {
    let mut pal = vec![bg];
    let mut px = vec![0u8; w * h];
    let thick = (h.min(w) / 120).clamp(1, 4) as i64;
    if (!ticks.x.is_empty() || !ticks.y.is_empty()) && w > 0 && h > 0 {
        // Short marks on the left and bottom edges, under the series.
        let c = pal.len() as u8;
        pal.push(ticks.rgb);
        let len = (w.min(h) / 40).clamp(3, 12);
        let th = thick as usize;
        for &f in &ticks.y {
            if !f.is_finite() {
                continue;
            }
            let y0 = ((f.clamp(0.0, 1.0) * h as f64) as usize).min(h - 1);
            for y in y0.saturating_sub(th / 2)..(y0.saturating_sub(th / 2) + th).min(h) {
                for x in 0..len.min(w) {
                    px[y * w + x] = c;
                }
            }
        }
        for &f in &ticks.x {
            if !f.is_finite() {
                continue;
            }
            let x0 = ((f.clamp(0.0, 1.0) * (w - 1) as f64).round() as usize).min(w - 1);
            let xa = x0.saturating_sub(th / 2).min(w.saturating_sub(th));
            for y in h.saturating_sub(len)..h {
                for x in xa..(xa + th).min(w) {
                    px[y * w + x] = c;
                }
            }
        }
    }
    let sx = |x: f64| -> f64 { (x - xb.0) / (xb.1 - xb.0) * (w as f64 - 1.0) };
    let sy = |y: f64| -> f64 { (h as f64 - 1.0) - (y - yb.0) / (yb.1 - yb.0) * (h as f64 - 1.0) };
    let dot = |px: &mut Vec<u8>, x: i64, y: i64, c: u8| {
        for dy in 0..thick {
            for dx in 0..thick {
                let (a, b) = (x + dx - thick / 2, y + dy - thick / 2);
                if a >= 0 && b >= 0 && (a as usize) < w && (b as usize) < h {
                    px[b as usize * w + a as usize] = c;
                }
            }
        }
    };
    for s in series.iter().take(250) {
        let c = pal.len() as u8;
        pal.push(s.rgb);
        let pts: Vec<(f64, f64)> = s
            .pts
            .iter()
            .filter(|p| p.0.is_finite() && p.1.is_finite())
            .map(|p| (sx(p.0), sy(p.1)))
            .filter(|p| p.0.is_finite() && p.1.is_finite())
            .map(|p| (p.0.clamp(-1e6, 1e6), p.1.clamp(-1e6, 1e6)))
            .collect();
        if s.dots || pts.len() == 1 {
            for p in &pts {
                dot(&mut px, p.0.round() as i64, p.1.round() as i64, c);
            }
            continue;
        }
        for ab in pts.windows(2) {
            let (a, b) = (ab[0], ab[1]);
            // Only what can be on the image.
            if (a.0 < 0.0 && b.0 < 0.0) || (a.0 > w as f64 && b.0 > w as f64) {
                continue;
            }
            let n =
                ((b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil() as usize).clamp(1, 4 * (w + h));
            for k in 0..=n {
                let f = k as f64 / n as f64;
                let x = a.0 + (b.0 - a.0) * f;
                let y = a.1 + (b.1 - a.1) * f;
                dot(&mut px, x.round() as i64, y.round() as i64, c);
            }
        }
    }
    Raster { w, h, pal, px }
}

/// Sixel: the palette as RGB percentages, then bands of six rows, each
/// colour present in a band as one run-length coded row.
pub fn sixel(r: &Raster) -> Vec<u8> {
    let mut o = format!("\x1bP9;1q\"1;1;{};{}", r.w, r.h).into_bytes();
    let pc = |v: u8| (u32::from(v) * 100 + 127) / 255;
    for (k, c) in r.pal.iter().enumerate() {
        o.extend(format!("#{k};2;{};{};{}", pc(c.0), pc(c.1), pc(c.2)).bytes());
    }
    let flush = |o: &mut Vec<u8>, ch: u8, n: usize| {
        if n >= 4 {
            o.extend(format!("!{n}").bytes());
            o.push(ch);
        } else {
            o.extend(std::iter::repeat_n(ch, n));
        }
    };
    for y0 in (0..r.h).step_by(6) {
        let rows = (r.h - y0).min(6);
        let band = &r.px[y0 * r.w..(y0 + rows) * r.w];
        let mut present = [false; 256];
        for &i in band {
            present[i as usize] = true;
        }
        let mut first = true;
        for c in 0..r.pal.len().min(256) {
            if !present[c] {
                continue;
            }
            if !first {
                o.push(b'$');
            }
            first = false;
            o.extend(format!("#{c}").bytes());
            let (mut run, mut n) = (0u8, 0usize);
            for x in 0..r.w {
                let mut bits = 0u8;
                for dy in 0..rows {
                    if band[dy * r.w + x] as usize == c {
                        bits |= 1 << dy;
                    }
                }
                let ch = 63 + bits;
                if ch == run {
                    n += 1;
                } else {
                    flush(&mut o, run, n);
                    run = ch;
                    n = 1;
                }
            }
            if run != b'?' {
                flush(&mut o, run, n);
            }
        }
        o.push(b'-');
    }
    o.extend(b"\x1b\\");
    o
}

/// The kitty graphics protocol: RGB, compressed, in chunks of 4096
/// base64 bytes, placed at the cursor over `cols` by `rows` cells,
/// replacing image `id`, the cursor not moved, no answers.
pub fn kitty(r: &Raster, id: u32, cols: u16, rows: u16) -> Vec<u8> {
    let data = b64(&zlib(&r.rgb()));
    let mut o = format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\").into_bytes();
    let chunks: Vec<&[u8]> = data.chunks(4096).collect();
    let n = chunks.len().max(1);
    for k in 0..n {
        let more = u8::from(k + 1 < n);
        if k == 0 {
            o.extend(
                format!(
                    "\x1b_Ga=T,f=24,o=z,s={},v={},i={id},c={cols},r={rows},C=1,q=2,m={more};",
                    r.w, r.h
                )
                .bytes(),
            );
        } else {
            o.extend(format!("\x1b_Gm={more};").bytes());
        }
        o.extend(chunks.get(k).copied().unwrap_or(b""));
        o.extend(b"\x1b\\");
    }
    o
}

/// iTerm2's inline image: a PNG stretched over `cols` by `rows` cells,
/// the cursor not moved.
pub fn iterm2(r: &Raster, cols: u16, rows: u16) -> Vec<u8> {
    let p = png(r);
    let mut o = format!(
        "\x1b]1337;File=inline=1;size={};width={cols};height={rows};\
         preserveAspectRatio=0;doNotMoveCursor=1:",
        p.len()
    )
    .into_bytes();
    o.extend(b64(&p));
    o.push(0x07);
    o
}

fn zlib(b: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = z.write_all(b);
    z.finish().unwrap_or_default()
}

/// A PNG file of `r` (8-bit RGB).
pub fn png(r: &Raster) -> Vec<u8> {
    let chunk = |o: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
        o.extend((data.len() as u32).to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        o.extend(kind);
        o.extend(data);
        o.extend(crc.sum().to_be_bytes());
    };
    let mut o = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend((r.w as u32).to_be_bytes());
    ihdr.extend((r.h as u32).to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(&mut o, b"IHDR", &ihdr);
    let rgb = r.rgb();
    let mut raw = Vec::with_capacity(rgb.len() + r.h);
    for row in rgb.chunks(r.w * 3) {
        raw.push(0);
        raw.extend(row);
    }
    chunk(&mut o, b"IDAT", &zlib(&raw));
    chunk(&mut o, b"IEND", b"");
    o
}

/// Base64 (standard alphabet, padded).
pub fn b64(b: &[u8]) -> Vec<u8> {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = Vec::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        o.push(A[(n >> 18) as usize & 63]);
        o.push(A[(n >> 12) as usize & 63]);
        o.push(if c.len() > 1 {
            A[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        o.push(if c.len() > 2 {
            A[n as usize & 63]
        } else {
            b'='
        });
    }
    o
}

/// Where a ratatui chart drawn in `area` of `buf` has its Y axis labels,
/// beside its plot area `plot`: the middle of each row that holds one,
/// as a fraction of the plot's height from its top (for [`Ticks`]).
pub fn label_rows(buf: &ratatui::buffer::Buffer, area: Rect, plot: Rect) -> Vec<f64> {
    (plot.top()..plot.bottom())
        .filter(|&y| {
            (area.left()..plot.left().saturating_sub(1)).any(|x| {
                buf.cell((x, y))
                    .is_some_and(|c| !c.symbol().trim().is_empty())
            })
        })
        .map(|y| (f64::from(y - plot.y) + 0.5) / f64::from(plot.height.max(1)))
        .collect()
}

/// The plot area of a ratatui chart drawn in `area` of `buf`: right of
/// its Y axis and above its X axis (found by the axes' corner, `└`; a
/// chart without a Y axis by its X axis, the lowest row of `─` that
/// reaches the right edge).
pub fn plot_area(buf: &ratatui::buffer::Buffer, area: Rect) -> Option<Rect> {
    let at = |x, y| buf.cell((x, y)).map(|c| c.symbol() == "─");
    let ok = |r: Rect| (r.width > 0 && r.height > 0).then_some(r);
    for y in (area.top()..area.bottom()).rev() {
        for x in area.left()..area.right() {
            if buf.cell((x, y)).is_some_and(|c| c.symbol() == "└") {
                return ok(Rect::new(
                    x + 1,
                    area.y,
                    area.right().saturating_sub(x + 1),
                    y - area.y,
                ));
            }
        }
    }
    let right = area.right().checked_sub(1)?;
    for y in (area.top()..area.bottom()).rev() {
        if at(right, y) == Some(true) {
            let mut x = right;
            while x > area.x && at(x - 1, y) == Some(true) {
                x -= 1;
            }
            return ok(Rect::new(x, area.y, area.right() - x, y - area.y));
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Read as _;

    /// A Sixel decoder of our own: the colour index of every pixel.
    fn unsixel(b: &[u8]) -> (usize, usize, Vec<Option<usize>>) {
        let s = std::str::from_utf8(b).unwrap();
        let s = s.strip_prefix("\x1bP9;1q\"1;1;").unwrap();
        let s = s.strip_suffix("\x1b\\").unwrap();
        let (dims, mut rest) = s.split_at(s.find('#').unwrap());
        let mut d = dims.split(';').map(|x| x.parse::<usize>().unwrap());
        let (w, h) = (d.next().unwrap(), d.next().unwrap());
        let mut px = vec![None; w * h];
        let (mut x, mut y0, mut c) = (0usize, 0usize, 0usize);
        let num = |r: &mut &str| -> usize {
            let n = r.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(r.len());
            let v = r[..n].parse().unwrap();
            *r = &r[n..];
            v
        };
        while let Some(ch) = rest.chars().next() {
            rest = &rest[1..];
            match ch {
                '#' => {
                    c = num(&mut rest);
                    if rest.starts_with(";2;") {
                        rest = &rest[3..];
                        for _ in 0..3 {
                            num(&mut rest);
                            rest = rest.strip_prefix(';').unwrap_or(rest);
                        }
                    }
                }
                '$' => x = 0,
                '-' => {
                    x = 0;
                    y0 += 6;
                }
                '!' | '?'..='~' => {
                    let (n, sx) = if ch == '!' {
                        let n = num(&mut rest);
                        let sx = rest.as_bytes()[0];
                        rest = &rest[1..];
                        (n, sx)
                    } else {
                        (1, ch as u8)
                    };
                    for _ in 0..n {
                        for dy in 0..6 {
                            if (sx - 63) & (1 << dy) != 0 && y0 + dy < h {
                                assert!(px[(y0 + dy) * w + x].is_none(), "set twice");
                                px[(y0 + dy) * w + x] = Some(c);
                            }
                        }
                        x += 1;
                    }
                }
                _ => panic!("{ch:?}"),
            }
        }
        (w, h, px)
    }

    fn mesh(nx: usize, ny: usize) -> Picture {
        Picture::Heat {
            nx,
            ny,
            t: (0..nx * ny)
                .map(|k| (k % 17 != 5).then(|| k as f32 / (nx * ny) as f32))
                .collect(),
            cur: Some((nx / 2, ny / 3)),
            ramp: (0..64u8).map(|k| (k * 4, 255 - k * 4, 128)).collect(),
            fault: (255, 0, 0),
            mark: ((255, 255, 255), (0, 0, 0)),
        }
    }

    fn chart(n: usize) -> Picture {
        Picture::Lines {
            bg: (20, 20, 30),
            x: (-1800.0, 0.0),
            y: (0.0, 300.0),
            series: (0..4)
                .map(|s| Series {
                    rgb: (50 * s as u8, 200, 100),
                    pts: (0..n)
                        .map(|i| {
                            let x = -1800.0 + 1800.0 * i as f64 / n as f64;
                            (x, 150.0 + 100.0 * (x / 60.0 + s as f64).sin())
                        })
                        .collect(),
                    dots: s == 0,
                })
                .collect(),
            ticks: Ticks {
                rgb: (90, 90, 90),
                x: vec![0.0, 1.0],
                y: vec![0.05, 0.5, 0.95],
            },
        }
    }

    /// The Sixel encoding decodes to the raster, pixel for pixel, for a
    /// heat map with its cursor and invalid samples and for a chart.
    #[test]
    fn sixel_decodes_to_the_raster() {
        for (pic, w, h) in [
            (mesh(7, 5), 61, 40),
            (chart(300), 203, 97),
            (mesh(1, 1), 1, 1),
        ] {
            let r = raster(&pic, w, h, 256);
            let (dw, dh, px) = unsixel(&sixel(&r));
            assert_eq!((dw, dh), (w, h));
            for (i, p) in px.iter().enumerate() {
                assert_eq!(*p, Some(r.px[i] as usize), "pixel {i}");
            }
        }
        // A golden: two by two, two colours.
        let r = Raster {
            w: 2,
            h: 2,
            pal: vec![(0, 0, 0), (255, 255, 255)],
            px: vec![0, 1, 1, 0],
        };
        assert_eq!(
            sixel(&r),
            b"\x1bP9;1q\"1;1;2;2#0;2;0;0;0#1;2;100;100;100#0@A$#1A@-\x1b\\".to_vec()
        );
    }

    /// Fewer colour registers: the ramp has fewer steps, never more
    /// colours than registers.
    #[test]
    fn the_palette_fits_the_registers() {
        for regs in [16usize, 64, 256] {
            let r = raster(&mesh(30, 30), 300, 300, regs);
            assert!(r.pal.len() <= regs, "{regs}: {}", r.pal.len());
            assert!(r.px.iter().all(|&i| (i as usize) < r.pal.len()));
        }
    }

    fn unb64(b: &[u8]) -> Vec<u8> {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut o = Vec::new();
        for c in b.chunks(4) {
            let v: Vec<u32> = c
                .iter()
                .filter(|&&x| x != b'=')
                .map(|x| A.iter().position(|a| a == x).unwrap() as u32)
                .collect();
            let n = v.iter().fold(0u32, |a, x| (a << 6) | x) << (6 * (4 - v.len()));
            o.extend(&n.to_be_bytes()[1..v.len()]);
        }
        o
    }

    /// kitty: the old image deleted, chunks of at most 4096 base64 bytes,
    /// placed over the cells without moving the cursor; the data inflates
    /// to the raster's RGB. iTerm2: a PNG whose pixels are the raster's.
    #[test]
    fn kitty_and_iterm2_carry_the_raster() {
        let r = raster(&chart(500), 640, 360, 256);
        let k = kitty(&r, 7103, 64, 18);
        let s = String::from_utf8(k).unwrap();
        assert!(s.starts_with("\x1b_Ga=d,d=I,i=7103,q=2\x1b\\"));
        assert!(s.contains("a=T,f=24,o=z,s=640,v=360,i=7103,c=64,r=18,C=1,q=2,m="));
        let mut data = Vec::new();
        for part in s.split("\x1b_G").skip(2) {
            let (_, payload) = part.split_once(';').unwrap();
            let payload = payload.strip_suffix("\x1b\\").unwrap();
            assert!(payload.len() <= 4096);
            data.extend(payload.bytes());
        }
        let mut z = Vec::new();
        flate2::read::ZlibDecoder::new(&unb64(&data)[..])
            .read_to_end(&mut z)
            .unwrap();
        assert_eq!(z, r.rgb());
        let i = iterm2(&r, 64, 18);
        let s = String::from_utf8(i).unwrap();
        let (head, b) = s.split_once(':').unwrap();
        assert!(head.contains("width=64;height=18;preserveAspectRatio=0;doNotMoveCursor=1"));
        let p = unb64(b.strip_suffix('\x07').unwrap().as_bytes());
        assert!(head.contains(&format!("size={}", p.len())));
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&p[16..24], &[0, 0, 2, 128, 0, 0, 1, 104]);
        let idat = p.windows(4).position(|w| w == b"IDAT").unwrap();
        let len = u32::from_be_bytes(p[idat - 4..idat].try_into().unwrap()) as usize;
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(&p[idat + 4..idat + 4 + len])
            .read_to_end(&mut raw)
            .unwrap();
        let rows: Vec<u8> = raw
            .chunks(640 * 3 + 1)
            .flat_map(|c| c[1..].to_vec())
            .collect();
        assert_eq!(rows, r.rgb());
        assert_eq!(b64(b"ab"), b"YWI=");
        assert_eq!(wrap(b"\x1bx".to_vec(), true), b"\x1bPtmux;\x1b\x1bx\x1b\\");
    }

    /// Who is asked: nothing when off, without colour, or inside tmux or
    /// screen on auto; everything on auto elsewhere and on `on`; the cell
    /// size only for a forced protocol.
    #[test]
    fn the_plan_follows_the_setting_and_the_environment() {
        let plain = Facts::of(false, Some("xterm-256color"), None, false, true);
        let tmux = Facts::of(true, Some("screen-256color"), None, false, true);
        let tmux2 = Facts::of(false, Some("tmux-256color"), None, false, true);
        let screen = Facts::of(false, Some("screen"), None, true, true);
        let mono = Facts::of(false, Some("xterm"), None, false, false);
        assert_eq!(plan(Graphics::Auto, &plain), Plan::Ask);
        for f in [&tmux, &tmux2, &screen] {
            assert!(matches!(plan(Graphics::Auto, f), Plan::Cells(_)), "{f:?}");
            assert_eq!(plan(Graphics::On, f), Plan::Ask);
            assert_eq!(plan(Graphics::Sixel, f), Plan::Force(Proto::Sixel));
        }
        for g in Graphics::WORDS.map(|w| w.1) {
            assert!(matches!(plan(g, &mono), Plan::Cells(_)));
        }
        assert!(matches!(plan(Graphics::Off, &plain), Plan::Cells(_)));
        let t = kiseki_time::World::new(1).now();
        assert_eq!(Gfx::start(Graphics::Off, &plain, t).1, None);
        assert_eq!(Gfx::start(Graphics::Auto, &tmux, t).1, None);
        assert_eq!(Gfx::start(Graphics::Auto, &plain, t).1, Some(ASK));
        assert_eq!(Gfx::start(Graphics::Kitty, &plain, t).1, Some(ASK_SIZE));
    }

    /// The answers decide: kitty first, then Sixel (with a cell size and
    /// 16 registers), then iTerm2 by name; silence or no protocol: cells.
    #[test]
    fn the_answers_decide() {
        let t = kiseki_time::World::new(1).now();
        let f = Facts::of(false, Some("xterm"), None, false, true);
        let run = |rs: &[Reply], wait: bool| {
            let (mut g, _) = Gfx::start(Graphics::Auto, &f, t);
            for r in rs {
                g.reply(r, Some((80, 24)));
            }
            if wait {
                g.tick(t + WAIT, Some((80, 24)));
            }
            g.state
        };
        let da = |v: &[u32]| Reply::Da1(v.to_vec());
        let on = |p, cell, regs| {
            State::On(Caps {
                proto: p,
                cell,
                regs,
                tmux: false,
            })
        };
        assert_eq!(
            run(&[Reply::Kitty(true), da(&[62, 22])], false),
            on(Proto::Kitty, CELL_GUESS, 16)
        );
        assert_eq!(
            run(
                &[
                    Reply::Graphics(1, 0, vec![16]),
                    Reply::CellPx(9, 18),
                    da(&[63, 4])
                ],
                false
            ),
            on(Proto::Sixel, (9, 18), 16)
        );
        assert_eq!(
            run(&[Reply::WindowPx(800, 480), da(&[63, 4])], false),
            on(Proto::Sixel, (10, 20), 16)
        );
        assert!(matches!(run(&[da(&[63, 4])], false), State::Cells(_)));
        assert!(matches!(
            run(
                &[
                    Reply::Graphics(1, 0, vec![8]),
                    Reply::CellPx(9, 18),
                    da(&[4])
                ],
                false
            ),
            State::Cells(_)
        ));
        assert_eq!(
            run(&[Reply::Version("WezTerm 2024".into()), da(&[62])], false),
            on(Proto::Iterm2, CELL_GUESS, 16)
        );
        assert!(matches!(run(&[da(&[62, 22])], false), State::Cells(_)));
        // Silence: still asking until the wait ends, then cells; a late
        // answer changes nothing.
        assert!(matches!(run(&[], false), State::Asking { .. }));
        let mut g = Gfx::start(Graphics::Auto, &f, t).0;
        assert!(g.tick(t + WAIT - Duration::from_millis(1), None).is_none());
        assert!(g.tick(t + WAIT, None).unwrap().contains("did not answer"));
        assert!(g.reply(&Reply::Kitty(true), None).is_none());
        assert!(g.reply(&da(&[4]), None).is_none());
        assert!(matches!(g.state, State::Cells(_)));
    }

    /// Budgets: a 30x30 mesh over 150x50 cells of 10x20 pixels and a
    /// 30-minute chart (1 Hz, four heaters) over 150x40 cells, in every
    /// protocol, stay under OUT_MAX; a Sixel image past MAX_PX is cells.
    #[test]
    fn images_stay_within_their_budgets() {
        let caps = |proto| Caps {
            proto,
            cell: (10, 20),
            regs: 256,
            tmux: false,
        };
        let clock = kiseki_time::Clock::real();
        for p in [Proto::Sixel, Proto::Kitty, Proto::Iterm2] {
            for (pic, area) in [
                (mesh(30, 30), Rect::new(0, 0, 150, 50)),
                (chart(1800), Rect::new(0, 0, 150, 40)),
            ] {
                let t0 = clock.now();
                let b = encode(&pic, area, &caps(p), 1).unwrap();
                // The debug build's time: an upper bound of the release's.
                let took = clock.elapsed(t0);
                assert!(b.len() <= OUT_MAX, "{p:?}: {}", b.len());
                assert!(took < Duration::from_secs(5), "{p:?}: {took:?}");
            }
        }
        assert!(
            encode(
                &mesh(30, 30),
                Rect::new(0, 0, 200, 80),
                &caps(Proto::Sixel),
                1
            )
            .is_none()
        );
        assert!(
            encode(
                &mesh(30, 30),
                Rect::new(0, 0, 200, 80),
                &caps(Proto::Kitty),
                1
            )
            .is_some()
        );
    }

    /// Placement: only inside the room, clear of covers, one per slot;
    /// the same picture and area is not encoded again; a new picture over
    /// the same area within a second keeps the old encoding; a changed set
    /// clears, an unchanged one writes only what was encoded again.
    #[test]
    fn placement_and_redraws() {
        let t = kiseki_time::World::new(1).now();
        let mut g = Gfx::off("");
        g.state = State::On(Caps {
            proto: Proto::Sixel,
            cell: (2, 4),
            regs: 256,
            tmux: false,
        });
        let room = Rect::new(0, 3, 80, 20);
        let want = |slot, area, n| Want {
            slot,
            area,
            pic: chart(n),
        };
        let a = Rect::new(5, 5, 30, 10);
        let p = g.place(
            vec![
                want(Slot::Temps, a, 10),
                want(Slot::Temps, Rect::new(40, 5, 10, 5), 10),
                want(Slot::Mesh, Rect::new(0, 2, 10, 5), 10),
                want(Slot::Psd, Rect::new(40, 5, 10, 5), 10),
            ],
            &[Rect::new(45, 9, 30, 1)],
            room,
            t,
        );
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].area, a);
        let s = g.steps(&p, (80, 24));
        assert_eq!(
            s,
            Steps {
                clear: true,
                write: vec![0]
            }
        );
        let id = p[0].id;
        let p = g.place(vec![want(Slot::Temps, a, 10)], &[], room, t);
        assert_eq!(p[0].id, id);
        assert_eq!(g.steps(&p, (80, 24)), Steps::default());
        let p = g.place(
            vec![want(Slot::Temps, a, 11)],
            &[],
            room,
            t + Duration::from_millis(500),
        );
        assert_eq!(p[0].id, id);
        let p = g.place(vec![want(Slot::Temps, a, 11)], &[], room, t + REENCODE);
        assert_ne!(p[0].id, id);
        assert_eq!(
            g.steps(&p, (80, 24)),
            Steps {
                clear: false,
                write: vec![0]
            }
        );
        assert!(g.steps(&p, (81, 24)).clear);
        assert_eq!(
            g.steps(&[], (81, 24)),
            Steps {
                clear: true,
                write: vec![]
            }
        );
        assert_eq!(g.steps(&[], (81, 24)), Steps::default());
    }
}
