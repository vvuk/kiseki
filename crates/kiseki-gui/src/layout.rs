// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The size classes and the arrangement of panels (proposal sections 6.1
//! and 9.1), pure.
//!
//! The class comes from the picture's size (after rotation): [`class`].
//! `ui/app.slint` computes the same from the window's size; a test keeps
//! the two in step. The shells' sizes are mirrored here ([`area`],
//! [`stop_rect`]) so that a `layout` block can be checked before anything
//! is drawn.
//!
//! A `layout` block (settings file, [`Block`]) names a class or an exact
//! size, a rail, and for Home and Heat a grid: a number of columns and
//! the panels in order, filled row by row; a `tall=#true` panel also
//! takes the cell under it. [`resolve`] picks the block for this display
//! (the exact size first, then the class), lays out its grids in the
//! content area, and leaves out with a problem every panel whose cell is
//! smaller than the panel's least size ([`min_size`]): a panel is never
//! drawn clipped. A block that cannot apply (another display's size, the
//! glance class, a grid that would reach outside the content area or
//! onto the stop) is not used, with a problem, and the built-in
//! arrangement holds. Nothing here can move, shrink or cover the stop:
//! the grids live in the content area, which never meets the stop's
//! place, and the window draws the stop after everything else.
#![forbid(unsafe_code)]

use std::path::PathBuf;

use kiseki_kdl::Diagnostic;

/// A size class (proposal section 6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Under 220 px on both sides: a status display with the stop along
    /// the bottom, no navigation.
    Glance,
    /// Short side 220 to 399, or under 640 wide.
    Small,
    /// At least 640 x 400.
    Medium,
    /// At least 960 x 540: the medium shell, Home in three columns.
    Large,
    /// At least three times as wide as high, and at least 300 high: one
    /// row of panels, the stop over the height at the right.
    Strip,
}

impl Class {
    /// The words of a `layout` block's name.
    pub const WORDS: [(&'static str, Class); 5] = [
        ("glance", Class::Glance),
        ("small", Class::Small),
        ("medium", Class::Medium),
        ("large", Class::Large),
        ("strip", Class::Strip),
    ];

    /// Its word.
    pub fn word(self) -> &'static str {
        match self {
            Class::Glance => "glance",
            Class::Small => "small",
            Class::Medium => "medium",
            Class::Large => "large",
            Class::Strip => "strip",
        }
    }

    /// Its number in `ui/app.slint` (`App.cls`).
    pub fn index(self) -> i32 {
        match self {
            Class::Glance => 0,
            Class::Small => 1,
            Class::Medium => 2,
            Class::Large => 3,
            Class::Strip => 4,
        }
    }
}

/// The class of a picture of `w` x `h` pixels.
pub fn class(w: u32, h: u32) -> Class {
    if w < 220 && h < 220 {
        Class::Glance
    } else if w >= 3 * h && h >= 300 {
        Class::Strip
    } else if w >= 960 && h >= 540 {
        Class::Large
    } else if w >= 640 && h >= 400 {
        Class::Medium
    } else {
        Class::Small
    }
}

/// Where the screens' rail is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rail {
    /// The class's own: left, but a bar at the bottom on a small display
    /// taller than wide.
    Default,
    /// Down the left side.
    Left,
    /// Along the bottom.
    Bottom,
    /// None: Home only (Recover stays on the halt banner).
    None,
}

impl Rail {
    /// The words of `rail`.
    pub const WORDS: [(&'static str, Rail); 3] = [
        ("left", Rail::Left),
        ("bottom", Rail::Bottom),
        ("none", Rail::None),
    ];

    /// Its number in `ui/app.slint` (`Arrange.rail`).
    pub fn index(self) -> i32 {
        match self {
            Rail::Default => 0,
            Rail::Left => 1,
            Rail::Bottom => 2,
            Rail::None => 3,
        }
    }

    /// The rail in force on a picture of `w` x `h` of class `c`.
    pub fn effective(self, c: Class, w: u32, h: u32) -> Rail {
        match (self, c) {
            (_, Class::Glance) => Rail::None,
            (Rail::Default, Class::Small) if h > w => Rail::Bottom,
            (Rail::Default, _) => Rail::Left,
            (r, _) => r,
        }
    }
}

/// A screen a block can arrange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Home.
    Home,
    /// Heat.
    Heat,
}

impl Screen {
    /// The words of a block's children that are screens.
    pub const WORDS: [(&'static str, Screen); 2] = [("home", Screen::Home), ("heat", Screen::Heat)];

    /// The panels it can hold.
    pub fn panels(self) -> &'static [(&'static str, Panel)] {
        match self {
            Screen::Home => &[
                ("job", Panel::Job),
                ("heaters", Panel::Heaters),
                ("live-tune", Panel::LiveTune),
                ("machine", Panel::Machine),
                ("tune-or-machine", Panel::TuneOrMachine),
            ],
            Screen::Heat => &[("heaters", Panel::HeatList), ("target", Panel::Target)],
        }
    }

    /// Its word.
    pub fn word(self) -> &'static str {
        match self {
            Screen::Home => "home",
            Screen::Heat => "heat",
        }
    }
}

/// A built-in panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    /// Home: the job, or Print a file and Preheat while idle.
    Job,
    /// Home: the heaters, one row each.
    Heaters,
    /// Home: the Z offset and the speed, flow and fan tiles.
    LiveTune,
    /// Home: the position, the macro buttons, Home all and Motors off.
    Machine,
    /// Home: the live tune while a job runs, else the machine.
    TuneOrMachine,
    /// Heat: the heaters (a row opens the pad) and All heaters off.
    HeatList,
    /// Heat: the number pad of the heater chosen.
    Target,
}

impl Panel {
    /// Its number in `ui/app.slint` (`Cell.panel`).
    pub fn index(self) -> i32 {
        match self {
            Panel::Job => 0,
            Panel::Heaters => 1,
            Panel::LiveTune => 2,
            Panel::Machine => 3,
            Panel::TuneOrMachine => 4,
            Panel::HeatList => 10,
            Panel::Target => 11,
        }
    }

    /// Its word in a block.
    pub fn word(self) -> &'static str {
        match self {
            Panel::Job => "job",
            Panel::Heaters | Panel::HeatList => "heaters",
            Panel::LiveTune => "live-tune",
            Panel::Machine => "machine",
            Panel::TuneOrMachine => "tune-or-machine",
            Panel::Target => "target",
        }
    }
}

/// The least cell, in pixels, a panel is shown whole in, in every state
/// (a job or none, its questions, halted), with the Home macros
/// (`macros`: how many buttons the settings put on Home). Measured from
/// the panels themselves (tests/minima.rs, which holds this table to
/// what it measures): the job, the heaters, the live tune and Heat's
/// heaters take a compact form in a cell smaller than their full one. With two heaters
/// (the heaters panel takes 37 px more for each further one, 55 in its
/// full form) and four macro buttons of short labels.
pub fn min_size(p: Panel, macros: usize) -> (f32, f32) {
    let machine = if macros > 0 {
        (346.0, 253.0)
    } else {
        (218.0, 168.0)
    };
    match p {
        Panel::Job => (187.0, 97.0),
        Panel::Heaters => (187.0, 81.0),
        Panel::LiveTune => (161.0, 100.0),
        Panel::Machine => machine,
        Panel::TuneOrMachine => (machine.0.max(161.0), machine.1.max(100.0)),
        Panel::HeatList => (255.0, 164.0),
        Panel::Target => (374.0, 314.0),
    }
}

/// Where a part of the settings file is (for its problems later).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The file.
    pub file: PathBuf,
    /// 1-based line and column.
    pub at: (usize, usize),
}

impl Place {
    /// A problem here.
    pub fn problem(&self, message: String, help: Option<String>) -> Diagnostic {
        Diagnostic {
            file: self.file.clone(),
            location: Some(self.at),
            message,
            help,
        }
    }
}

/// A block's name: a class or an exact size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Name {
    /// Every display of the class.
    Class(Class),
    /// A display of exactly this picture size, in pixels.
    Size(u32, u32),
}

impl Name {
    /// As written.
    pub fn text(self) -> String {
        match self {
            Name::Class(c) => c.word().into(),
            Name::Size(w, h) => format!("{w}x{h}"),
        }
    }
}

/// One panel of a grid as the file names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The panel.
    pub panel: Panel,
    /// It takes the cell under it as well.
    pub tall: bool,
    /// Where it is named.
    pub place: Place,
}

/// A screen's grid as the file gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridBlock {
    /// Columns, 1 to [`MAX_COLUMNS`].
    pub columns: u32,
    /// The panels in order (each at most once).
    pub panels: Vec<Named>,
    /// Where the screen is named.
    pub place: Place,
}

/// The most columns a grid may have.
pub const MAX_COLUMNS: u32 = 4;

/// A `layout` block as parsed (its own problems already reported).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Its name.
    pub name: Name,
    /// Its rail (`Default`: not given).
    pub rail: Rail,
    /// Home's grid.
    pub home: Option<GridBlock>,
    /// Heat's grid.
    pub heat: Option<GridBlock>,
    /// Where it starts.
    pub place: Place,
}

/// A panel placed in a grid: its column and row, and the rows it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// The panel.
    pub panel: Panel,
    /// Its column, from 0.
    pub col: u32,
    /// Its row, from 0.
    pub row: u32,
    /// Rows taken (1, or 2 for a tall panel).
    pub rows: u32,
}

/// A screen arranged as a grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    /// Columns.
    pub columns: u32,
    /// Rows.
    pub rows: u32,
    /// The panels shown (those that fit).
    pub cells: Vec<Cell>,
}

/// What the screens are arranged as on this display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrangement {
    /// The class.
    pub class: Class,
    /// The rail in force.
    pub rail: Rail,
    /// Home as a grid (`None`: its built-in screen), for the content
    /// area with no line and no halt banner.
    pub home: Option<Grid>,
    /// Home's grid while a line or the halt banner shows: its last
    /// panels left out until the rest fit ([`lined_area`]); `None`: the
    /// built-in screen meanwhile.
    pub home_lined: Option<Grid>,
    /// Heat as a grid (`None`: its built-in screen), for the content
    /// area with no line and no halt banner.
    pub heat: Option<Grid>,
    /// Heat's grid still fits while a line or the halt banner shows (else
    /// the built-in screen meanwhile).
    pub heat_lined: bool,
    /// The block used, as named (`None`: the built-in arrangement).
    pub from: Option<String>,
}

impl Arrangement {
    /// Whether Heat has a place for the number pad of a heater (else a
    /// heater's pad is a sheet over the screen).
    pub fn heat_has_target(&self) -> bool {
        match &self.heat {
            Some(g) => g.cells.iter().any(|c| c.panel == Panel::Target),
            None => matches!(self.class, Class::Medium | Class::Large),
        }
    }
}

/// A rectangle `(x, y, w, h)` in pixels.
pub type Rect = (f32, f32, f32, f32);

/// The emergency stop's place on a picture of `w` x `h` (as
/// `ui/app.slint` draws it).
pub fn stop_rect(w: u32, h: u32) -> Rect {
    let (wf, hf) = (w as f32, h as f32);
    match class(w, h) {
        Class::Glance => {
            let sh = glance_stop_h(h);
            (0.0, hf - sh, wf, sh)
        }
        Class::Small => (wf - 3.0 - 88.0, 3.0, 88.0, 40.0),
        Class::Medium | Class::Large => (wf - 8.0 - 132.0, 6.0, 132.0, 52.0),
        Class::Strip => (
            wf - 8.0 - STRIP_STOP_W,
            STRIP_STOP_Y,
            STRIP_STOP_W,
            hf - STRIP_STOP_Y - 8.0,
        ),
    }
}

/// The glance stop's height: 44 px, or more than a quarter of a taller
/// display (the whole height of one under 44 px).
pub fn glance_stop_h(h: u32) -> f32 {
    (h as f32 * 0.27).floor().max(44.0).min(h as f32)
}

/// The smallest glance display, in pixels on each side: below it the
/// glance shows only the stop and the state above it.
pub const GLANCE_MIN: u32 = 120;

/// A glance's controls are at least this high, in pixels.
pub const GLANCE_TOUCH: f32 = 32.0;

/// What the glance shows, from the first to be kept to the first to be
/// left out where the room runs out (`ui/glance.slint`): the stop is
/// never left out, nor Recover and its question while halted.
pub const GLANCE_ORDER: [&str; 8] = [
    "the stop",
    "a red line (the stop not sent or not working), taking the whole room",
    "while halted, Recover and its question",
    "the warning row (not while a question or the presets page needs its place)",
    "Pause or Resume and Cancel while printing; Preheat and Home while idle",
    "the state line",
    "the job's progress (the state line then shows the percentage)",
    "the temperatures",
];

/// The problem of a display too small for the glance layout, if it is.
pub fn size_problem((w, h): (u32, u32)) -> Option<String> {
    (class(w, h) == Class::Glance && (w < GLANCE_MIN || h < GLANCE_MIN)).then(|| {
        format!(
            "display {w}x{h}: under the smallest glance display ({GLANCE_MIN}x{GLANCE_MIN}); \
             only the stop and one line of state are shown"
        )
    })
}

/// The strip's stop: its width and top (under the name card).
pub const STRIP_STOP_W: f32 = 240.0;
/// The strip's stop's top.
pub const STRIP_STOP_Y: f32 = 96.0;
/// The strip's column for the line under the top bar and the halt
/// banner (at the content's left while either is shown).
pub const STRIP_SIDE_W: f32 = 280.0;

/// The content area the screens get on a picture of `w` x `h` with no
/// line under the top bar and no halt banner.
pub fn area(w: u32, h: u32, rail: Rail) -> Rect {
    area_with(w, h, rail, false)
}

/// The content area at its smallest: with the line under the top bar
/// and the halt banner both shown (they take its top, or on the strip a
/// column at its left).
pub fn lined_area(w: u32, h: u32, rail: Rail) -> Rect {
    area_with(w, h, rail, true)
}

fn area_with(w: u32, h: u32, rail: Rail, lined: bool) -> Rect {
    let (wf, hf) = (w as f32, h as f32);
    let c = class(w, h);
    let rail = rail.effective(c, w, h);
    match c {
        Class::Glance => (0.0, 0.0, wf, hf - glance_stop_h(h)),
        Class::Strip => {
            let side = if lined { STRIP_SIDE_W + 8.0 } else { 0.0 };
            let left = if rail == Rail::Left { 76.0 } else { 0.0 } + side;
            let bottom = if rail == Rail::Bottom { 64.0 } else { 0.0 };
            let right = wf - 8.0 - STRIP_STOP_W - 8.0;
            (left, 0.0, (right - left).max(0.0), (hf - bottom).max(0.0))
        }
        Class::Small | Class::Medium | Class::Large => {
            let small = c == Class::Small;
            let (bar, notice, banner, rail_w, rail_h) = if small {
                (46.0, 30.0, 48.0, 48.0, 48.0)
            } else {
                (64.0, 36.0, 72.0, 76.0, 64.0)
            };
            let left = if rail == Rail::Left { rail_w } else { 0.0 };
            let bottom = if rail == Rail::Bottom { rail_h } else { 0.0 };
            let top = bar + if lined { notice + banner } else { 0.0 };
            (
                left,
                top,
                (wf - left).max(0.0),
                (hf - top - bottom).max(0.0),
            )
        }
    }
}

/// The grid's padding and the space between cells, in pixels.
pub const GRID_PAD: f32 = 8.0;

/// A cell's rectangle in an area.
pub fn cell_rect(area: Rect, columns: u32, rows: u32, c: &Cell) -> Rect {
    let (ax, ay, aw, ah) = area;
    let cols = columns.max(1) as f32;
    let rws = rows.max(1) as f32;
    let cw = (aw - 2.0 * GRID_PAD - GRID_PAD * (cols - 1.0)) / cols;
    let ch = (ah - 2.0 * GRID_PAD - GRID_PAD * (rws - 1.0)) / rws;
    let x = ax + GRID_PAD + c.col as f32 * (cw + GRID_PAD);
    let y = ay + GRID_PAD + c.row as f32 * (ch + GRID_PAD);
    let h = ch * c.rows as f32 + GRID_PAD * (c.rows as f32 - 1.0);
    (x, y, cw, h)
}

/// Fill a grid of `columns` with `panels` (panel, tall) row by row; a
/// tall panel also takes the cell under it, which later panels skip.
pub fn fill(columns: u32, panels: &[(Panel, bool)]) -> Grid {
    let columns = columns.clamp(1, MAX_COLUMNS);
    let mut taken: Vec<(u32, u32)> = Vec::new();
    let mut cells = Vec::new();
    let mut slot = 0u32;
    for &(panel, tall) in panels {
        let (mut col, mut row);
        loop {
            col = slot % columns;
            row = slot / columns;
            slot += 1;
            if !taken.contains(&(col, row)) {
                break;
            }
        }
        let rows = if tall { 2 } else { 1 };
        taken.push((col, row));
        if tall {
            taken.push((col, row + 1));
        }
        cells.push(Cell {
            panel,
            col,
            row,
            rows,
        });
    }
    let rows = cells.iter().map(|c| c.row + c.rows).max().unwrap_or(1);
    Grid {
        columns,
        rows,
        cells,
    }
}

#[cfg(test)]
fn inside(outer: Rect, inner: Rect) -> bool {
    inner.0 >= outer.0 - 0.01
        && inner.1 >= outer.1 - 0.01
        && inner.0 + inner.2 <= outer.0 + outer.2 + 0.01
        && inner.1 + inner.3 <= outer.1 + outer.3 + 0.01
}

fn meets(a: Rect, b: Rect) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// The panels of `g` that fit their cells in `area` (`macros`: the Home
/// macro buttons), and a problem for each that does not (`named`: where
/// the file names each, `None` for a built-in grid).
fn fitting(
    g: Grid,
    area: Rect,
    macros: usize,
    named: Option<&GridBlock>,
    size: (u32, u32),
    problems: &mut Vec<Diagnostic>,
) -> Grid {
    let mut cells = Vec::new();
    for c in &g.cells {
        let (_, _, cw, ch) = cell_rect(area, g.columns, g.rows, c);
        let (mw, mh) = min_size(c.panel, macros);
        if cw + 0.01 >= mw && ch + 0.01 >= mh {
            cells.push(*c);
        } else if let Some(b) = named {
            let place = b
                .panels
                .iter()
                .find(|n| n.panel == c.panel)
                .map_or(&b.place, |n| &n.place);
            problems.push(place.problem(
                format!(
                    "layout: panel \"{}\" does not fit its cell at {}x{} ({:.0} x {:.0} px; it \
                     needs {mw:.0} x {mh:.0}, {}); left out",
                    c.panel.word(),
                    size.0,
                    size.1,
                    cw.max(0.0),
                    ch.max(0.0),
                    short_by(mw - cw, mh - ch),
                ),
                Some("fewer columns, fewer panels, or no tall=".into()),
            ));
        }
    }
    Grid { cells, ..g }
}

/// How much a panel is short of its cell: "N px too narrow", "N px too
/// low", or both.
fn short_by(w: f32, h: f32) -> String {
    match (w > 0.01, h > 0.01) {
        (true, true) => format!(
            "{:.0} px too narrow and {:.0} px too low",
            w.ceil(),
            h.ceil()
        ),
        (true, false) => format!("{:.0} px too narrow", w.ceil()),
        _ => format!("{:.0} px too low", h.ceil()),
    }
}

/// Whether every panel of `g` fits its cell in `area`.
fn fits(g: &Grid, area: Rect, macros: usize) -> bool {
    g.cells.iter().all(|c| {
        let (_, _, cw, ch) = cell_rect(area, g.columns, g.rows, c);
        let (mw, mh) = min_size(c.panel, macros);
        cw + 0.01 >= mw && ch + 0.01 >= mh
    })
}

/// `g` with its last panels left out, refilled in its columns, until
/// every one left fits in `area` (`None`: not even the first).
fn yielding(g: &Grid, area: Rect, macros: usize) -> Option<Grid> {
    let panels: Vec<(Panel, bool)> = g.cells.iter().map(|c| (c.panel, c.rows > 1)).collect();
    (1..=panels.len())
        .rev()
        .map(|n| fill(g.columns, &panels[..n]))
        .find(|f| fits(f, area, macros))
}

/// The strip's width under which its Home is two panels (the job and the
/// heaters), the third (the live tune or the machine) left out.
pub const STRIP_THREE: u32 = 1600;

/// The built-in grids of a class (only Home on the strip; the large
/// display's Home is a screen of its own, the job wider than the other
/// two columns; the other screens keep their own screens).
fn built_in(c: Class, area: Rect, macros: usize, size: (u32, u32)) -> Option<Grid> {
    let wanted: &[Panel] = match c {
        Class::Strip if size.0 >= STRIP_THREE => {
            &[Panel::Job, Panel::Heaters, Panel::TuneOrMachine]
        }
        Class::Strip => &[Panel::Job, Panel::Heaters],
        _ => return None,
    };
    // As many of the panels, in order, as fit side by side; the job and
    // the heaters at least (the temperatures are always on the strip's
    // Home: where they do not fit side by side, one over the other),
    // else the class's own screen.
    for n in (2..=wanted.len()).rev() {
        let panels: Vec<(Panel, bool)> = wanted[..n].iter().map(|p| (*p, false)).collect();
        let g = fill(n as u32, &panels);
        if fits(&g, area, macros) {
            return Some(g);
        }
    }
    let g = fill(1, &[(Panel::Job, false), (Panel::Heaters, false)]);
    fits(&g, area, macros).then_some(g)
}

/// The arrangement for a picture of `size` (after rotation) from the
/// file's `blocks`, with its problems. `macros`: how many macro buttons
/// the settings put on Home. Never fails: whatever the blocks say, the
/// built-in arrangement is what is left.
pub fn resolve(
    blocks: &[Block],
    size: (u32, u32),
    macros: usize,
) -> (Arrangement, Vec<Diagnostic>) {
    let (w, h) = size;
    let c = class(w, h);
    let mut problems = Vec::new();
    for b in blocks {
        if let Name::Size(bw, bh) = b.name
            && (bw, bh) != size
        {
            problems.push(b.place.problem(
                format!(
                    "layout \"{bw}x{bh}\" is for another display: this one is {w}x{h}{}; not used",
                    if (bh, bw) == size {
                        " (the rotation turns it)"
                    } else {
                        ""
                    }
                ),
                Some(format!("name it \"{w}x{h}\" or \"{}\"", c.word())),
            ));
        }
    }
    let chosen = blocks
        .iter()
        .find(|b| b.name == Name::Size(w, h))
        .or_else(|| blocks.iter().find(|b| b.name == Name::Class(c)));
    let built = |problems: Vec<Diagnostic>| {
        let rail = Rail::Default.effective(c, w, h);
        (
            Arrangement {
                class: c,
                rail,
                home: built_in(c, area(w, h, rail), macros, size),
                home_lined: built_in(c, lined_area(w, h, rail), macros, size),
                heat: None,
                heat_lined: false,
                from: None,
            },
            problems,
        )
    };
    let Some(b) = chosen else {
        return built(problems);
    };
    if c == Class::Glance {
        problems.push(b.place.problem(
            format!(
                "layout \"{}\": a display under 220 px is a status display with no rail or \
                 panels to arrange; not used",
                b.name.text()
            ),
            None,
        ));
        return built(problems);
    }
    let rail = b.rail.effective(c, w, h);
    let a = area(w, h, rail);
    let la = lined_area(w, h, rail);
    if a.2 <= 0.0 || a.3 <= 0.0 || meets(a, stop_rect(w, h)) {
        problems.push(b.place.problem(
            format!(
                "layout \"{}\" leaves no room for the screens; not used",
                b.name.text()
            ),
            None,
        ));
        return built(problems);
    }
    // Home and Heat for the whole content area (it keeps clear of the
    // stop and in the picture by construction: tests/layout.rs holds every
    // cell to it).
    let grid = |gb: &Option<GridBlock>, area: Rect, problems: &mut Vec<Diagnostic>| {
        let gb = gb.as_ref()?;
        let panels: Vec<(Panel, bool)> = gb.panels.iter().map(|n| (n.panel, n.tall)).collect();
        if panels.is_empty() {
            return None;
        }
        let g = fill(gb.columns, &panels);
        let g = fitting(g, area, macros, Some(gb), size, problems);
        if g.cells.is_empty() {
            return None;
        }
        Some(g)
    };
    let home = grid(&b.home, a, &mut problems);
    let heat = grid(&b.heat, a, &mut problems);
    let heat_lined = heat.as_ref().is_some_and(|g| fits(g, la, macros));
    // A screen the block does not name keeps its built-in arrangement
    // (on the area of the block's rail).
    let (home, home_lined) = if b.home.is_some() {
        let lined = home.as_ref().and_then(|g| yielding(g, la, macros));
        (home, lined)
    } else {
        (built_in(c, a, macros, size), built_in(c, la, macros, size))
    };
    (
        Arrangement {
            class: c,
            rail,
            home,
            home_lined,
            heat,
            heat_lined,
            from: Some(b.name.text()),
        },
        problems,
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn place() -> Place {
        Place {
            file: "gui.kdl".into(),
            at: (1, 1),
        }
    }

    fn grid(columns: u32, panels: &[(Panel, bool)]) -> GridBlock {
        GridBlock {
            columns,
            panels: panels
                .iter()
                .map(|(p, t)| Named {
                    panel: *p,
                    tall: *t,
                    place: place(),
                })
                .collect(),
            place: place(),
        }
    }

    fn block(name: Name, home: Option<GridBlock>) -> Block {
        Block {
            name,
            rail: Rail::Default,
            home,
            heat: None,
            place: place(),
        }
    }

    #[test]
    fn classes() {
        assert_eq!(class(160, 160), Class::Glance);
        assert_eq!(class(219, 219), Class::Glance);
        assert_eq!(class(220, 160), Class::Small);
        assert_eq!(class(320, 240), Class::Small);
        assert_eq!(class(240, 320), Class::Small);
        assert_eq!(class(480, 272), Class::Small);
        assert_eq!(class(800, 480), Class::Medium);
        assert_eq!(class(640, 400), Class::Medium);
        assert_eq!(class(1024, 600), Class::Large);
        assert_eq!(class(1280, 800), Class::Large);
        assert_eq!(class(1920, 360), Class::Strip);
        assert_eq!(class(1280, 400), Class::Strip);
        // Three to one but too low for the strip's panels.
        assert_eq!(class(900, 240), Class::Small);
    }

    #[test]
    fn filling_is_row_by_row_and_tall_takes_the_cell_below() {
        let g = fill(
            2,
            &[
                (Panel::Job, false),
                (Panel::Heaters, true),
                (Panel::LiveTune, false),
            ],
        );
        assert_eq!(g.rows, 2);
        assert_eq!(
            g.cells
                .iter()
                .map(|c| (c.col, c.row, c.rows))
                .collect::<Vec<_>>(),
            vec![(0, 0, 1), (1, 0, 2), (0, 1, 1)]
        );
        // Zero or too many columns are clamped (the parser refuses them).
        assert_eq!(fill(0, &[(Panel::Job, false)]).columns, 1);
        assert_eq!(fill(9, &[(Panel::Job, false)]).columns, MAX_COLUMNS);
    }

    #[test]
    fn the_built_in_arrangements() {
        let (a, p) = resolve(&[], (1024, 600), 0);
        assert!(p.is_empty());
        assert_eq!(a.class, Class::Large);
        // Large Home is its own screen (the job wider than the others).
        assert_eq!(a.home, None);
        let (a, _) = resolve(&[], (800, 480), 0);
        assert_eq!((a.home, a.heat, a.rail), (None, None, Rail::Left));
        let (a, _) = resolve(&[], (1920, 360), 0);
        assert_eq!(a.home.as_ref().unwrap().columns, 3);
        let (a, _) = resolve(&[], (240, 320), 0);
        assert_eq!(a.rail, Rail::Bottom);
    }

    #[test]
    fn the_exact_size_wins_and_another_size_is_a_problem() {
        let blocks = [
            block(
                Name::Class(Class::Medium),
                Some(grid(1, &[(Panel::Job, false)])),
            ),
            block(
                Name::Size(800, 480),
                Some(grid(
                    2,
                    &[(Panel::LiveTune, false), (Panel::Heaters, false)],
                )),
            ),
            block(Name::Size(480, 800), None),
        ];
        let (a, p) = resolve(&blocks, (800, 480), 0);
        assert_eq!(a.from.as_deref(), Some("800x480"));
        assert_eq!(a.home.unwrap().cells.len(), 2);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].message.contains("another display"), "{}", p[0].message);
        assert!(p[0].message.contains("rotation"), "{}", p[0].message);
    }

    #[test]
    fn a_panel_too_big_for_its_cell_is_left_out_with_a_problem() {
        let b = block(
            Name::Size(480, 272),
            Some(grid(
                4,
                &[
                    (Panel::Job, false),
                    (Panel::Heaters, false),
                    (Panel::LiveTune, false),
                ],
            )),
        );
        let (a, p) = resolve(&[b], (480, 272), 0);
        assert_eq!(a.home, None, "{p:?}");
        assert!(
            p.iter().any(|d| d.message.contains("\"job\" does not fit")
                && d.message.contains("89 px too narrow")),
            "{p:?}"
        );
    }

    /// The proposal's example (section 9.1) at 480 x 272, as written: the
    /// job, the heaters and the live tune in two columns with the rail
    /// at the left; while a line or the halt banner shows, the job and the
    /// heaters.
    #[test]
    fn the_example_of_the_proposal_fits_480x272() {
        let src = "layout \"480x272\" {\n    rail \"left\"\n    home columns=2 {\n        \
                   panel \"job\"\n        panel \"heaters\" tall=#false\n        \
                   panel \"live-tune\"\n    }\n    heat columns=1 {\n        \
                   panel \"heaters\"\n    }\n}\n";
        let (set, d) = crate::settings::parse(std::path::Path::new("gui.kdl"), src);
        assert!(d.is_empty(), "{d:?}");
        let (a, p) = resolve(&set.choices.layouts, (480, 272), 0);
        assert!(p.is_empty(), "{p:?}");
        let home = a.home.unwrap();
        let panels: Vec<Panel> = home.cells.iter().map(|c| c.panel).collect();
        assert_eq!(panels, [Panel::Job, Panel::Heaters, Panel::LiveTune]);
        let lined: Vec<Panel> = a
            .home_lined
            .unwrap()
            .cells
            .iter()
            .map(|c| c.panel)
            .collect();
        assert_eq!(lined, [Panel::Job, Panel::Heaters]);
        assert_eq!(a.heat.unwrap().cells[0].panel, Panel::HeatList);
        // While a line shows, Heat is its built-in screen.
        assert!(!a.heat_lined);
    }

    /// A two-column Home at 800 x 480 (the reference medium display):
    /// the job and the heaters beside each other, the machine under them;
    /// all three while a line shows too.
    #[test]
    fn two_columns_fit_800x480() {
        let b = block(
            Name::Class(Class::Medium),
            Some(grid(
                2,
                &[
                    (Panel::Job, false),
                    (Panel::Heaters, false),
                    (Panel::Machine, false),
                ],
            )),
        );
        let (a, p) = resolve(&[b], (800, 480), 0);
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(a.home.unwrap().cells.len(), 3);
        assert_eq!(a.home_lined.unwrap().cells.len(), 2);
    }

    /// Every strip shows the temperatures on Home; under 1600 px wide as
    /// two panels (the job and the heaters), also while a line shows.
    #[test]
    fn the_strip_always_shows_the_heaters() {
        for (w, h) in [
            (900, 300),
            (1280, 320),
            (1280, 400),
            (1599, 400),
            (1600, 400),
            (1920, 360),
            (1920, 480),
        ] {
            let (a, _) = resolve(&[], (w, h), 0);
            assert_eq!(a.class, Class::Strip, "{w}x{h}");
            for g in [&a.home, &a.home_lined] {
                assert!(g.is_some(), "{w}x{h}: no grid");
                let Some(g) = g.as_ref() else { continue };
                let panels: Vec<Panel> = g.cells.iter().map(|c| c.panel).collect();
                assert!(panels.contains(&Panel::Heaters), "{w}x{h}: {panels:?}");
                assert!(panels.contains(&Panel::Job), "{w}x{h}: {panels:?}");
            }
            let three = a.home.as_ref().unwrap().cells.len() == 3;
            assert_eq!(three, w >= STRIP_THREE, "{w}x{h}");
        }
    }

    #[test]
    fn the_glance_takes_no_block() {
        let b = block(
            Name::Class(Class::Glance),
            Some(grid(1, &[(Panel::Job, false)])),
        );
        let (a, p) = resolve(&[b], (160, 160), 0);
        assert_eq!((a.home, a.rail), (None, Rail::None));
        assert_eq!(p.len(), 1);
    }

    /// Every cell of every resolved grid lies in the content area, inside
    /// the picture and off the stop, for many sizes and blocks.
    #[test]
    fn cells_never_meet_the_stop() {
        let all = [
            Panel::Job,
            Panel::Heaters,
            Panel::LiveTune,
            Panel::Machine,
            Panel::TuneOrMachine,
        ];
        for (w, h) in [
            (160, 160),
            (320, 240),
            (240, 320),
            (480, 272),
            (800, 480),
            (1024, 600),
            (1920, 360),
            (1280, 400),
            (4096, 4096),
            (220, 220),
        ] {
            for cols in 1..=4 {
                for rail in [Rail::Default, Rail::Left, Rail::Bottom, Rail::None] {
                    let mut b = block(
                        Name::Size(w, h),
                        Some(grid(
                            cols,
                            &all.iter().map(|p| (*p, false)).collect::<Vec<_>>(),
                        )),
                    );
                    b.rail = rail;
                    let (a, _) = resolve(&[b], (w, h), 2);
                    let ar = area(w, h, a.rail);
                    let la = lined_area(w, h, a.rail);
                    let grids = [(&a.home, ar), (&a.home_lined, la), (&a.heat, ar)];
                    for (g, ar) in grids
                        .iter()
                        .filter_map(|(g, ar)| Some(((*g).as_ref()?, *ar)))
                    {
                        for c in &g.cells {
                            let r = cell_rect(ar, g.columns, g.rows, c);
                            assert!(!meets(r, stop_rect(w, h)), "{w}x{h} {cols} {rail:?} {c:?}");
                            assert!(inside((0.0, 0.0, w as f32, h as f32), r));
                            let (mw, mh) = min_size(c.panel, 2);
                            assert!(r.2 >= mw - 0.01 && r.3 >= mh - 0.01);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_area_keeps_off_the_stop() {
        for w in (160..2000).step_by(37) {
            for h in (160..1200).step_by(29) {
                for rail in [Rail::Default, Rail::Left, Rail::Bottom, Rail::None] {
                    let a = area(w, h, rail);
                    if a.2 > 0.0 && a.3 > 0.0 {
                        assert!(!meets(a, stop_rect(w, h)), "{w}x{h} {rail:?} {a:?}");
                    }
                }
            }
        }
    }
}
