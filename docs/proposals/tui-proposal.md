# TUI redesign: `ks-tui`, a standalone terminal front end

Status: **design; direction accepted by the user (2026-12-16); stages 0
to 6 built (section 13, "As built: stage 0" to "As built: stage 6").** Section 2 lists what the user decided; everything else marked
PROPOSED is this document's choice, OPEN is unsettled, and section 16
ends with the decisions still needed.
Lific: epic K-908, plan K-PLAN-28, stages K-909 (0) to K-915 (6).

Mock-ups (outside the repo, reference for layout and content, not code):
`~/proj/kiseki-docs/tui-mockups/` (`logic.js` draws seven screens on a
character grid: dashboard, a zoomed panel with a question line,
calibrate, monitor, halted console with the completion popup, light
theme, 80x24).

Clean-room: designed from this repo's code and docs, the web redesign
(`docs/proposals/web-ui-proposal.md`), the terminal facts cited here and
the documentation of the crates evaluated (all MIT or Apache). No other
printer front end was looked at.

## 1. What it is and is not

**Is:** a full-screen terminal client of one running `ks-printer`, in its
own crate (`kiseki-tui`) and binary (`ks-tui`), with the web UI's shell
(top bar with the stop, state and heaters; a red banner while halted;
tabs of panels; a footer of the keys valid now), seven fixed tabs, panels
with a basic and a zoomed advanced form, the console line from anywhere,
an emergency stop on Ctrl-\ pressed twice, and the web palette.

**Is not:** a layout editor, a second daemon API (it uses the Unix socket
API `ks` uses, plus the monitor feed for the Monitor tab), a remote
client (that is K-691), or a change to the daemon (none is needed; what
the daemon does not serve is shown as absent, section 6.4).

`ks console` (line editor and pipes) is unchanged. `ks tui` becomes a
launcher for `ks-tui`. `ks monitor --plain` and `--record` stay in `ks`;
its full-screen view becomes the Monitor tab (stage 4).

## 2. Decided by the user (2026-12-16)

| # | decision |
|---|---|
| U1 | Standalone: new crate `kiseki-tui`, binary `ks-tui`; `ks tui` launches it. The client, console runner and line editor move where both binaries can use them. `ks monitor`'s full-screen view becomes the Monitor tab; `--plain` and `--record` stay in `ks`. |
| U2 | Emergency stop: **Ctrl-\ pressed twice in a row** sends `estop`, from every screen, text fields and open questions included (the details are section 4). |
| U3 | Keys that act on the machine act only in the focused panel and only when the footer shows them. Actions that ask (cancel, exclude, delete, all heaters off, recover) use one question line: only the question's own key answers, ignored for the first 500 ms, withdrawn after 10 s (the web's `ask.svelte.ts` / `AskLine.svelte` rule). |
| U4 | Mouse on by default (click to focus, click tabs, click the stop, wheel scrolls), with an off switch (flag and settings file). |
| U5 | No in-app layout editor. Fixed layouts by terminal size: three columns at >= 140 columns, two at >= 100, one focused panel at 80x24, today's compact view below that. A small settings file (theme, accent, mouse, graphics, Dashboard panels). |
| U6 | No giant digits: the Job panel shows the progress bar with a plain percentage. |
| U7 | Sixel-class graphics where they help and where support is detected, with an off switch; every graphic has a character-cell rendering, which is the tested default. |
| U8 | The plan's design otherwise: shell on every screen; seven tabs on keys 1 to 7 (Dashboard, Tune, Files, Calibrate, Monitor, Console, Machine); `z` zooms a panel to its advanced form; `/` opens the console line with completion as a popup (it was `:` until the user moved it to `/`, as in the web UI, 2026-12-19); disabled controls shown with the reason; 24-bit colour from the web palette with 256/16-colour and `NO_COLOR` fallbacks; braille charts and a half-block heat map as the cell renderings. |

## 3. Structure

### 3.1 Where the shared code goes (PROPOSED: a lib target in `kiseki-cli`)

The console runs every `ks` command word (`client::command` parses them
with the clap tree in `cli.rs` and runs them in `client.rs`), so the
console runner cannot be shared without `cli.rs` and nearly all of
`client.rs`. What `ks-tui` needs is therefore about 90 % of
`kiseki-cli` today: `cli`, `client` (with `Conn`, `Transport`,
`SocketTransport`, the command words), `console` (the `Front` trait and
runner), `editor`, `term`, and from stage 4 `monitor_cmd`'s feed reader.

PROPOSED: give `kiseki-cli` a `[lib]` (`kiseki_cli`, `src/lib.rs`)
holding those modules as `pub mod`, and keep `[[bin]] ks` as a thin
`main.rs` over it. `kiseki-tui` depends on `kiseki-cli`.

| option | for | against |
|---|---|---|
| **lib target in `kiseki-cli`** (PROPOSED) | the change is `mod` to `pub mod` and a new `lib.rs`; history and tests stay where they are; nothing is renamed | a crate named "cli" is a library too |
| new crate `kiseki-client` | a clearer name | moves about 8,000 lines for that name; `kiseki-cli` would be left with `main.rs` and the launcher |

`tui.rs` moves to `kiseki-tui` (it becomes the Console tab).
`monitor_tui.rs` stays in `kiseki-cli` until stage 4 moves its views
into panels. A `test-support` feature of `kiseki-cli` (PROPOSED) exposes
the in-process transport now private to `tests_client.rs` (`Local` over
`kiseki_printer::LocalClient`, with `kiseki-printer` an optional
dependency behind the feature), so `kiseki-tui`'s tests drive a
simulated daemon the same way.

### 3.2 ratatui 0.30 (PROPOSED: upgrade in stage 0)

The repo is on ratatui 0.29.0 with crossterm 0.28.1 (`Cargo.lock`). The
graphics crate of section 8 needs ratatui `^0.30.1`. ratatui 0.30.2
(released 2026-06-19, MIT) splits into `ratatui-core`,
`ratatui-widgets` and backend crates and moves to crossterm 0.29; its
MSRV (1.88) is below the workspace's 1.95. Of the 0.30 breaking changes
(ratatui's `BREAKING-CHANGES.md`), the code today uses none of the
renamed or removed items (`Flex::SpaceAround`, `block::Title`,
`Alignment`, braille constants, `WidgetRef`, a `Marker` match); the ones
that touch it are `TestBackend`'s error type becoming `Infallible` (the
tests `unwrap()`, unaffected) and the broader `unicode-width` range,
which may change a width in the monitor snapshots
(`crates/kiseki-cli/tests/monitor-snapshots/`). Expected size: a version
line and a few imports; unmeasured until done. Doing it first means no
new code is written twice.

### 3.3 Crates, binaries, threads

```
ks (kiseki-cli bin) ── `ks tui` ──exec──> ks-tui (kiseki-tui bin)
        │                                   │
        └── kiseki_cli (lib) <──────────────┘  cli, client, console, editor, term

ks-tui process
  input thread   crossterm events ──> StopKeys ──fire──> StopLine (own Unix connection) ──estop──> daemon
       │                      └─ every other event ──channel──┐
       │                                                        v
  main thread    console runner (Conn: Unix socket, objects.subscribe, events)
                 └─ App (the Front): model, tabs, panels, questions, draw
  feed thread    (stage 4, Monitor tab only) monitor_cmd::spawn_reader over TCP /monitor/ws
```

- **Main thread**: the console runner as today (`console::run_front`),
  with `App` as its `Front`. It owns the session connection: the object
  mirror, events, the typed lines, and every request a panel sends.
- **Input thread** (PROPOSED, new): reads the terminal, recognises the
  stop itself and sends it on its own connection (section 4). Every
  other event goes to the main thread over a channel that `App::poll`
  drains (it replaces today's `term::Crossterm` polling). The stop
  therefore never waits for the main thread: not while a command line
  blocks in `upload` (a blocking HTTP PUT that does not poll the front,
  `client.rs` `upload`), not while `Conn::open` waits up to 10 s for a
  hello, not while a frame is drawn.
- **Feed thread** (stage 4): today's `monitor_cmd::spawn_reader`.

Threads are started with `Clock::spawn_daemon` and timed with
`kiseki-time` (`AGENTS.md`), so the tests run them in virtual time; the
only real-time calls are crossterm's `event::poll`/`read` inside the
input thread's event source (a trait, faked in tests).

### 3.4 Changes to the console runner (`kiseki_cli::console`)

| change | stage | why |
|---|---|---|
| `pub fn run_session(c: Conn, front: Box<dyn Front>, interactive: bool) -> (Box<dyn Front>, Res<u8>)`; `run_front` becomes a wrapper | 0 | the TUI reconnects with the same front (its log and state survive a lost connection) |
| `Conn::send(&mut self, &Call) -> Res<u64>` public | 0 | the idle loop sends a front's request at once, as the watcher does while busy |
| `Front::objects(&mut self, m: &objects::Model, t_s: f64)` (default: nothing), called next to `Front::state` | 0 | panels read typed objects, not only the state document |
| `Input::Send { call: Call, tag: u64 }`; the answer goes to `Front::answer(tag, Result<Value, ApiError>)` | 1 | a panel's action or fetch: sent at once in both the idle loop and the watcher (the `side` map already routes answers by id), never queued behind a running line |

`Input::Line` keeps today's meaning (typed lines, `estop` and the other
immediate words included). Lines and `Input::Send` arriving while the
session is down are answered "not connected: not sent" and dropped
(section 10): nothing is sent later.

### 3.5 Launchers

- **`ks tui`** (stage 0): looks for `ks-tui` next to `ks`
  (`current_exe()` with the file name replaced), else on `PATH`, and
  `exec`s it (`std::os::unix::process::CommandExt::exec`, safe API)
  with `--socket SOCK` when `ks` was given one. Not found: exit 1,
  "`ks-tui` is not installed next to ks or on PATH". The lookup is a
  pure function (exe dir, `PATH`) with a unit test.
- **`ks monitor`** (stage 4): on a terminal without `--plain` or
  `--record` it `exec`s `ks-tui --tab monitor --monitor-url URL
  [--token T] [--socket SOCK]`. Without `ks-tui`: the same error,
  naming `--plain`.
- `scripts/deploy.sh` (`bins=`) and `scripts/build-release-package.sh`
  (the `for b in ...` list and the `bin/` comment) gain `ks-tui` in
  stage 0.

### 3.6 `ks-tui` options

```
ks-tui [--socket SOCK] [--tab dashboard|tune|files|calibrate|monitor|console|machine]
       [--theme dark|light] [--accent blue|violet|teal|magenta|slate]
       [--colour auto|truecolor|256|16|none] [--no-mouse] [--graphics auto|on|off]
       [--settings FILE] [--check-settings]
       [--monitor-url [ws://]HOST:PORT[/PATH]] [--token TOKEN|PASSWORD]
```

Defaults: `--socket` as `ks` (`$XDG_RUNTIME_DIR/kiseki.sock`), the first
tab that exists (Console in stage 0, Dashboard from stage 1),
`--monitor-url` `kiseki_api::DEFAULT_ADDR`. Precedence: flag, then
`NO_COLOR` (colour only), then the settings file, then the default.
Exit codes as `ks`: 0 left with `q` or `quit`, 64 usage or no terminal
(the message of today's `ks tui`), 130 a signal. A missing daemon is
not an exit (section 10). Options from stage 5 on (`--theme`,
`--accent`, `--colour`, `--no-mouse`, `--settings`) and stage 6
(`--graphics`) appear with their stage.

## 4. The emergency stop

### 4.1 The rule (U2, details PROPOSED)

| case | behaviour |
|---|---|
| first Ctrl-\ | arms. The top bar shows **"press Ctrl-\ again to stop"** in the stop's colour, left of the STOP chip, for the window, and the chip itself reads ` ^\ AGAIN? ` (`AGAIN?` when short), so the armed state shows at every size. Nothing is sent. |
| second Ctrl-\ within **1.5 s** of the first | sends one `estop` at once on the stop line; the top bar shows "STOP sent HH:MM:SS" until the answer. |
| each further Ctrl-\ within 1.5 s of the previous one | another `estop`: every press after the first in a chain is its own request, as each press of the web's stop is (`App.estop`). |
| any other key, a paste or a mouse click between two presses | disarms (the key itself then does what it does). Mouse motion, the wheel and a resize do not disarm. With `--no-mouse` a click is nothing and does not disarm. |
| the window passes | disarms; the hint goes. |
| stop line down (not connected, or no hello yet) | the second press sends nothing, never later. The banner shows in red **"STOP NOT SENT: no connection to the daemon"** for 10 s and the Console log keeps the line. The STOP chip shows "STOP (no link)" while the line is down. |
| the write fails | as "down": NOT sent. |
| answer `halted: true` / `pending: true` | "STOP sent: halted" / "STOP sent: halts when bring-up ends"; the halted banner follows from the state. |
| answered with an error | the error, in red, in the banner. |
| no answer in 2 s | "STOP sent, no answer in 2 s" in red; nothing is resent. |
| typed `estop` on the console line | unchanged: an immediate word on the session connection. |
| a stop is sent | every open question is withdrawn (section 6.3). Text in an open field stays, marked stale: its Enter is refused until the text is edited. |

**Why 1.5 s:** two deliberate presses take 0.2 to 0.5 s; 1.5 s leaves room
for a first press that did not register visibly, and is short enough
that a single Ctrl-\ typed as another program's command key and a
second one much later do not combine. **Why any other key disarms:** a
single Ctrl-\ followed by that program's next key is the habit U2
protects against.

### 4.2 Terminal facts

- In raw mode (`ISIG` off) Ctrl-\ is not SIGQUIT but byte `0x1C`.
  crossterm 0.28 and 0.29 report it as `KeyCode::Char('4')` with
  `CONTROL` (`event/sys/unix/parse.rs`, the `0x1C..=0x1F` arm), so
  today's `term::convert` would make it `Key::Ctrl('4')`. The input
  thread treats `Ctrl('4')` and `Ctrl('\\')` (what a terminal with the
  kitty keyboard protocol would report) as the stop key. Consequence:
  Ctrl-4 twice, which most terminals also send as `0x1C`, stops too.
- Key repeat cannot be told from presses without the kitty keyboard
  protocol (crossterm's `PushKeyboardEnhancementFlags`). PROPOSED: do
  not enable it, and count a repeat as a press (`term::convert` already
  does). **A held Ctrl-\ stops** (first repeat after the repeat delay,
  about 0.25 to 0.6 s), and while it is held each repeat (about 25 to
  40 a second) sends another `estop`. A repeated `estop` on a halted
  machine halts again and changes nothing else (`EstopResult`: "also
  when it was faulted already"); each one logs an event. Accepted: a held
  stop key is a deliberate stop. Enabling the protocol where available
  would make a held key behave differently on different terminals.
- A terminal multiplexer whose prefix is Ctrl-\ (tmux, screen) eats it;
  the user then presses the prefix's "send prefix" sequence twice.
  Keyboard layouts that need AltGr for `\` may not produce `0x1C` at
  all. For both, the user guide names the alternatives: typed `estop`,
  and the STOP chip clicked twice with the mouse (stage 5).
- crossterm's own reader keeps an unfinished escape sequence and
  appends every later byte to it, a Ctrl-\ included, until one ends it;
  so `ks-tui` reads and decodes the bytes itself, with bounds (section
  13, "As built: stage 5", Input).
- Ctrl-\ also arrives as an escape sequence: CSI-u `ESC [ 92 ; 5 u` (or
  `52;5u`, with any modifiers that hold Ctrl, a repeat) from a terminal
  in the kitty keyboard protocol, and `ESC [ 27 ; 5 ; 92 ~` from xterm
  with `modifyOtherKeys` (a resource, or left on by another program).
  Both are the stop key. Such a form cut by a pause of more than 100 ms
  is lost; the single byte 0x1C never is. xterm's default Meta setting
  (`eightBitInput`) turns Alt-Ctrl-\ into U+009C, which is not a stop.

### 4.3 The stop line (PROPOSED)

The input thread owns a second Unix-socket connection, used for nothing
but `estop`. It subscribes to nothing, so the daemon sends it nothing
but the hello and the answers. The daemon allows 64 connections
(`server.rs` `MAX_CONNECTIONS`) and honours an `estop` even on a
connection over that limit, and has no idle timeout on Unix
connections.

```rust
/// The double-press rule; pure, timed by the caller.
pub struct StopKeys { window: Duration, last: Option<Instant> }
pub enum StopStep { Armed, Fire }
impl StopKeys {
    pub const WINDOW: Duration = Duration::from_millis(1500);
    pub fn press(&mut self, now: Instant) -> StopStep; // Fire iff last is Some and now - last <= window; then last = now
    pub fn other(&mut self);                           // last = None
    pub fn armed(&self, now: Instant) -> bool;
}
/// The connection the stop goes on.
pub struct StopLine { /* sock path, Option<Box<dyn Transport>>, hello seen, next retry, sent ids with their instants */ }
impl StopLine {
    pub fn tick(&mut self, now: Instant) -> Vec<StopNote>;  // reconnect every 1 s while down, read answers, 2 s no-answer notes
    pub fn send(&mut self, now: Instant) -> StopNote;       // Sent { at } or NotSent { why }
}
pub enum StopNote { Armed { until: Instant }, Disarmed, Sent { at: Instant }, Answered(EstopResult),
                    Refused(String), NoAnswer, NotSent { why: String }, LineUp, LineDown(String) }
```

The input thread loop: wait up to 25 ms for a terminal event; apply it
(stop key: `press`, then `send` on `Fire`; a disarming event: `other`,
then forward it; anything else: forward); `tick` the stop line; send
every `StopNote` to the main thread, which draws them. The loop is a
`step(event: Option<TermEvent>, now)` function so tests call it
directly. A mouse click on the STOP chip (stage 5; two clicks stop) is
decided in the same thread against the chip's cells, which the main
thread publishes after each draw (one atomic word, `ChipSpot`).

## 5. The shell

### 5.1 Rows

| row | content |
|---|---|
| 0, top bar | ` KISEKI ` (accent fill) · printer name · state pill (`idle`, `printing 42% · 1h 03m left`, `paused`, `HALTED`, `connecting`, `no device`, `config error`, `shutdown`, `no connection`) · a chip per heater `hotend 215/215` in its heater colour · `devices 3/3` · stop hint or note (section 4) · **STOP chip** right-aligned (` STOP ^\^\ `, white bold on the stop colour). When the width runs out, dropped in this order: devices, heater chips beyond the first two, the printer name (cut to 12), the target part of the chips. The pill and the STOP chip are never dropped. |
| 1, tabs | `1 Dashboard  2 Tune  3 Files  4 Calibrate  5 Monitor  6 Console  7 Machine`, the active tab in the accent; short names below 100 columns (`Dash Tune Files Calib Mon Cons Mach`). Only built tabs are shown; numbers never change. |
| banner (0 to 2 rows) | red while halted: `HALTED <machine.reason or summary> · r recover…`; amber while the session is down; red for 10 s after a stop was NOT sent. Shown on every tab. |
| content | the tab's panels (5.2). |
| `/` line (when open) | the console line, its completion popup above it (section 6.5); on the Dashboard, the Console panel's prompt row. |
| last, footer | the keys valid now: the focused panel's, then the global ones; right-aligned `unix socket · daemon 0.9.2 · 15:45`. A disabled key is dimmed and its reason shown (`jog — locked: printing`). |

### 5.2 Layouts by size (U5)

| terminal | layout |
|---|---|
| >= 140 x 32 | three columns of panels (the tab's arrangement, section 6.1) |
| >= 100 x 28 | two columns |
| >= 80 x 24 | one focused panel at a time; a strip under the tabs names the tab's panels (`Job · Temps · Toolhead ...`), Tab moves |
| smaller | today's compact view: one status line, the log, the input line, the footer; the STOP chip stays at the right of the status line |

Stages 1 to 4 build the first two rows of the table; stage 5 the last
two (stage 0 keeps today's view, which already has a compact form).

### 5.3 Focus and keys

One panel per tab has the focus (accent border). Global keys, when no
field, question or popup owns the keyboard:

| key | does |
|---|---|
| 1 to 7, Alt-1 to Alt-7 | tab (Alt also from a field or the console line) |
| Tab, Shift-Tab | next, previous panel |
| `z`, Esc | zoom the focused panel to its advanced form; Esc back |
| `/` | open the console line (any tab) |
| `?` | the key reference |
| `q` | leave (changes nothing on the printer, as `quit`) |
| PgUp, PgDn, Home, End | scroll the focused panel's list or log |
| Ctrl-C | while a console line runs: abort it (`machine.abort`), as today; otherwise clears the line |
| Ctrl-L | redraw |

Panel keys are single letters shown in the footer; no panel may use a
global key (a test checks every panel's table). On the Console tab the
console line has the focus and takes every printable key; Esc leaves it
(then 1 to 7 work), `/` or Enter returns to it.

## 6. Tabs and panels

### 6.1 Tabs (PROPOSED arrangement; three-column order left to right)

| tab | panels |
|---|---|
| 1 Dashboard | Job, Toolhead, Temperatures / Console (short), Objects (only while the job has objects) / Live tune, Machine (summary). The settings file chooses the set (section 9). |
| 2 Tune | Live tune (advanced), Fans and outputs, Temperatures, Objects |
| 3 Files | Files, Macros, Job |
| 4 Calibrate | Bed mesh, Input shaper, Probe (eddy), Heater models; Z tilt as an action of Bed mesh |
| 5 Monitor | the monitor views as panels: Queue health, Segment queues, Toolhead speed, Links and clocks, Host, Events |
| 6 Console | the whole content: today's `ks tui` (status panel, log, input line) |
| 7 Machine | Machine (advanced: devices, steppers, config, daemon, actions), Fans and outputs |

### 6.2 The panel contract

```rust
pub enum View { Basic, Zoomed }
pub struct KeyHint { pub key: KeyId, pub label: Cow<'static, str>, pub enabled: Result<(), String>, pub asks: bool }
pub enum Effect { None, Send(Call, Tag), Ask(Question), Field(FieldSpec), Note(String) }

pub trait Panel {
    fn title(&self, cx: &Cx) -> (Line<'static>, Option<Line<'static>>); // title, right-hand note
    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View);
    /// The footer and the only dispatch table: `act` is called only with a key
    /// listed here whose `enabled` is `Ok`.
    fn keys(&self, cx: &Cx, view: View) -> Vec<KeyHint>;
    fn act(&mut self, key: KeyId, cx: &Cx) -> Effect;
    fn answer(&mut self, _tag: Tag, _r: Result<Value, ApiError>) {}
    fn fetches(&self, cx: &Cx) -> Vec<(Call, Tag)> { vec![] } // calls that are not objects (macros.list, job.objects, resonance.last, ...)
    fn min_size(&self, view: View) -> (u16, u16);
}
```

`Cx` holds the typed object model (`Front::objects`), the summary, the
enable rules, the theme and the clock. The shell resolves a key: a
field, question or popup first; then the focused panel's `keys()` (a
listed key with `Err(reason)` shows the reason and sends nothing); then
the global keys; anything else is ignored. A machine action is an
`Effect::Send`, which becomes `Input::Send` (3.4). The enable rules are
a port of `web/src/lib/control/controls.ts` (`enabled`,
`allOffBlocked`, ...) with the same reasons; the daemon stays the
authority and its refusal is shown in the panel's title note and the
Console log.

Mouse (stage 5) focuses panels, switches tabs, scrolls and clicks the
STOP chip; it never presses a panel's machine key or answers a question
(U3, U4). A click outside an open question withdraws it.

### 6.3 Question lines (U3; details PROPOSED, as the web's `Ask`)

- An asking key (footer label ends in `…`) arms a question about the
  target captured then (the job id, the object name, the file name and
  size, the heaters). It is drawn on the panel's last rows, text first
  and keys under it: `Cancel the job bracket-v3.gcode? It cannot be
  resumed.` / `[y] cancel the job  [n] keep  withdrawn in 8 s`.
- While it is open it owns the keyboard (Ctrl-\ excepted, which the
  input thread handles):
  - `y` acts: withdrawn, then one `Effect::Send` to the captured target.
    `y` is ignored for the first **500 ms** (the question stays).
  - `n` or Esc withdraws, at any time.
  - the arming key again: nothing (no re-arm, no reset of the guard).
  - any other key: withdraws and is otherwise ignored, so a key meant
    for something else never acts while a question is up.
- Withdrawn after **10 s**, when its target changes or goes (the job
  ended, the object is gone, the file is gone or changed size, the
  summary no longer allows it), when the session drops, and when a stop
  is sent.
- One question at a time in the app. Times on the `kiseki-time` clock.
- Which actions ask: the five of U3 (cancel, exclude, delete, all heaters
  off, recover) and those that ask on the web page: reconnect, reload,
  abort, clear queue (Machine), mesh measure and Level Z (Bed mesh).
  Pause, resume, a target, a fan, jog, home, factors and the offset do
  not ask.

### 6.4 Panels against the API on `main`

"Have" means `kiseki-api` on `main` serves it (objects in
`objects.rs`, calls in `Call`); "absent" is shown as absent (`—`, or a
dimmed "not served") and names its issue.

| panel | basic | zoomed (advanced) | API |
|---|---|---|---|
| top bar, banner | pill, heater chips, devices, halted reason, recover | | have (`daemon.summary`, `estop_latched`, `machine.state`/`reason`, `heaters.*`, `devices.*.link_failed`, `machine.recover`) |
| Job | file, bar with plain percentage, elapsed, remaining, ends at (client clock), layer, Z, line of total, speed and flow factors; `p` pause, `r` resume, `c` cancel… | bytes, read line, waiting reason, the last job's report (holds, output) | have (`job`, `factors`, `job_report`, `job.pause/resume/cancel`); absent: current speed, the running job's holds and output (K-900) |
| Temperatures | per heater now, target, power bar; sensors; `t` set target (field), `o` all off…, `1`-`4` presets | braille chart with span `[` `]`, control kind, limit, fan link, `c` calibrate (heater) | have (`heaters.*` temp/target/duty/control/max_target, `sensors.*`, `fans.*.heater`/`rule`, `heater.set_target`, `heater.off_all`, `heater.calibrate`); absent: history before the TUI started (K-892; the chart starts when the TUI does, or from the monitor feed once stage 4 has it open); presets live in the settings file until K-891 |
| Toolhead | position, homed marks, step 0.1/1/10, arrows X/Y, PgUp/PgDn Z, `h` home; "locked: printing" | per-axis home, endstops, motor position, mesh correction, extrude/retract | have (`toolhead`, `machine.jog`, `machine.home`, `machine.endstops`, `machine.motor_position`/`mesh_correction`); absent: motors enabled (K-896) |
| Live tune | Z offset with step, speed, flow, part fan; arrows pick and adjust | pressure advance and smooth time via a G-code field | have (`gcode_offset` + `gcode_offset.adjust/set`, `factors.set`, `toolhead.part_fan` + `fan.set`); absent: pressure advance in force (K-893) |
| Objects | list with the current one marked, excluded struck; `x` exclude… | the plate drawn in cells from the objects' outlines | have (`job.objects`, `job.current_object`/`excluded_objects`, `job.exclude_object`) |
| Console | the last lines and the line | the Console tab | have |
| Files | name, size; `Enter` print, `d` delete… | sort, search | have (`files` object, `job.start`, `files.delete`); absent: modified time, print time, filament, thumbnail (K-894). Upload stays the console's `upload` word (no file picker) |
| Macros | visible macros by group; `Enter` run (a field for parameters) | hidden macros | have (`macros.list`) |
| Machine | devices with link state, homed, recover, reconnect… | steppers, config file and errors, daemon version and instance, reload…, abort…, clear queue…, skip dwell, enable, disable | have (`devices.*`, `steppers`, `config`, `daemon`, the machine calls); absent: motors enabled (K-896); uptime under a virtual clock (K-900) |
| Fans and outputs | each fan: duty, `+`/`-` when free, its rule when bound; LEDs shown | | have (`fans.*`, `fan.set`, `leds.*`); absent: `led.set` (K-895) |
| Bed mesh | half-block heat map, range, mean, tilt; cursor reads a point; `m` measure…, `l` Level Z… | the points table | have (`mesh` object, `mesh.get`, G-code `BED_MESH_CALIBRATE`, `Z_TILT_ADJUST`); absent: measured time and the configured grid before the first mesh (K-897), probe presence (K-898), z-tilt presence (K-865) |
| Input shaper | shaper per axis; braille PSD of the last measurement | candidates table, `a` apply, `r` measure | have (`shaper`, `resonance.last/check/measure/apply`); absent: accelerometer presence (K-898), the result's wall time (K-900) |
| Probe | eddy calibration state, session, last reading; `e` start, accept, abort | | have (`eddy_calibration`, `eddy.*`) |
| Heater models | control kind per heater; `h` calibrate | | have (`heaters.*.control`, `heater.calibrate`); not served and not filed: when a model was made (omitted) |
| Monitor panels | as `ks monitor` today, each a panel | zoom: one chart full size | have (`/monitor/ws`; "telemetry off" said in the panel) |

The mock-ups show a few figures the API does not serve (runaway window,
a model's date, the probe's drive current); the panels omit them.

### 6.5 The `/` line and completion

`/` opens the console line on any tab (the editor of `editor.rs` with
its history file). Enter runs the line exactly as the console does (the
same runner; immediate words go at once while a line runs) and the line
stays open for the next one; Esc closes it with the text kept. Tab shows the candidates (`Action::Candidates`)
as a popup above the line instead of a log line: Up/Down choose, Tab or
Enter inserts, Esc closes. Each candidate shows its one-line help
(clap's `about` of the command) and, where an enable rule maps to the
word, its reason (`heater calibrate — refused while halted`). Output
goes to the Console log; the line's last answer shows in the footer
until the next key.

## 7. Look

- **Tokens** (stage 0): `theme.rs` holds the web palette as Rust
  constants (Graphite for dark; Paper for light in stage 5) and the
  semantic layer: heater colour by name (`extruder` hot, `bed` cool,
  `chamber` chamber, else `ser-N`, as `heaterColor` in
  `web/src/lib/shell/status.ts`), state colours, `estop`. A test reads
  `web/src/styles/theme.css` and fails when a value differs, so the two
  cannot drift. Accents (stage 5) are the CSS's: blue (default), violet,
  teal, magenta, slate; never applied to state, heater, fault or stop
  colours.
- **Colour depth** (stage 5; stage 0 uses 24-bit or the terminal's
  named colours as today): `auto` takes 24-bit when `COLORTERM` is
  `truecolor` or `24bit`, 256 when `TERM` ends in `256color`, else 16.
  24-bit and 256 paint the palette's backgrounds (256: nearest xterm
  index); 16 uses named colours with a fixed table per token (fault
  red, warn yellow, ok green, accent blue, text default, text-3 dark
  grey) on the terminal's own background; `none` (or `NO_COLOR` set and
  not empty) uses no colour, only bold, dim and reverse: the STOP chip
  and the HALTED banner are reverse video.
- **Cell renderings** (the tested default, U7): charts with ratatui's
  `Chart` and `Marker::Braille` (2x4 dots per cell, as `monitor_tui.rs`
  does); the heat map with `▀` per cell, foreground the upper sample
  and background the lower (two samples per text row), colours from the
  five `ramp` tokens interpolated; in 16 colours the ramp is blue, cyan,
  green, yellow, red; without colour the heat map is shade characters
  (` ░▒▓█`, one sample per cell) next to the numbers. The Job bar is
  `█` / `░` with eighths at its edge and a plain percentage (U6).
- Every string from the daemon is drawn through today's
  `scrub_controls` (audit finding 18).

## 8. Graphics (stage 6)

### 8.1 Where pixels help

| panel | graphic | cell rendering |
|---|---|---|
| Bed mesh | the heat map at full resolution with smooth colour | half-block heat map |
| Input shaper | the PSD and the shaped response as lines | braille chart |
| Temperatures, zoomed | the chart with anti-aliased lines | braille chart |
| Files, later | the G-code thumbnail once K-894 serves it | none (name only) |

Labels, axes and numbers stay in cells around the image, so no font is
drawn into pixels and the graphic adds no information the cell form
lacks. Images are drawn by our own small rasteriser (filled rectangles
for the mesh, polylines for the plots) into an `image::RgbImage`; no
plotting crate.

### 8.2 Crate (PROPOSED: `ratatui-image` 12)

`ratatui-image` 12.0.0 (2026-12-04, MIT): Sixel, Kitty and iTerm2
protocols and a half-block fallback; `Picker::from_query_stdio()`
guesses from the environment, then queries the terminal (graphics
query, device attributes, cell size, iTerm2, ended by a status report),
then falls back to half-blocks. It needs ratatui `^0.30.1` (section
3.2). Its default features link **libchafa** (`chafa-dyn`; libchafa is
LGPL and a system library): PROPOSED
`ratatui-image = { version = "12", default-features = false, features = ["crossterm"] }`,
so no C library and no LGPL code is linked. Its dependencies are MIT,
Apache-2.0 or dual (`icy_sixel` MIT/Apache, `image` MIT/Apache,
`self_cell` Apache-2.0 or GPL-2.0, taken as Apache-2.0), all usable
under the repo's MPL-2.0. Writing the protocols ourselves is not
proposed (three protocols, detection, tmux handling).

### 8.3 Detection, tmux, ssh

- The query runs once at start, in raw mode, **before** the input
  thread starts (both read stdin), with a timeout (PROPOSED 500 ms;
  the crate's default is not documented). No answer: cells.
- `graphics auto` (default) queries only outside tmux. Inside tmux
  (`TERM` starting with `tmux` or `TERM_PROGRAM=tmux`, the crate's own
  test) it uses cells, because the crate turns on tmux's
  `allow-passthrough` for the pane itself (it runs `tmux set -p
  allow-passthrough on`), a change to the user's tmux the TUI should not
  make unasked. `graphics on` queries everywhere (and accepts that);
  `graphics off` never queries.
- Over ssh the queries and images go through the connection like any
  output; a slow link shows as the timeout (cells).
- Re-encoding: an image is encoded again only when its data or its area
  changes, at most once a second (the zoomed temperature chart); never
  on the input thread. Sizes and encode times are unmeasured; `icy_sixel`
  cites about 42 ms for its test image, so a 1 Hz chart is affordable.
- Every graphic panel has its cell form as the default in every test;
  graphics get render tests of the chosen protocol's escape output in
  `TestBackend` only where the crate allows it, and a manual check per
  terminal (xterm or foot for Sixel, kitty or ghostty for Kitty, WezTerm
  for iTerm2) listed in the stage's issue.

## 9. Settings file (stage 5)

PROPOSED: `$XDG_CONFIG_HOME/kiseki/tui.kdl` (default
`~/.config/kiseki/tui.kdl`, beside the `printer.kdl` that `install.sh`
writes), KDL v2 read through `kiseki-kdl` with its closed vocabulary
and did-you-mean. The TUI only reads it; there is no settings screen
(U5), and the file is never written by the program.

```kdl
theme "dark"            // dark | light
accent "blue"           // blue | violet | teal | magenta | slate
colour "auto"           // auto | truecolor | 256 | 16 | none
mouse #true
graphics "auto"         // auto | on | off
dashboard "job" "temperatures" "toolhead" "live-tune" "console" "machine"
preset "PLA" extruder=215 bed=60
preset "PETG" extruder=240 bed=80
```

A file with errors does not stop the TUI (the stop must be reachable):
the entries in error take their defaults, the diagnostics go to the
Console log and a one-line notice; `ks-tui --check-settings` prints them
and exits 1. No file: defaults.

## 10. Fault, stop, host loss, restart

| event | behaviour |
|---|---|
| machine faulted or stopped | red banner with the reason on every tab; panels disable what the summary forbids, with the reason; `r recover…` asks |
| session connection lost (daemon exit, socket gone) | PROPOSED: the TUI stays, the pill says `no connection`, an amber banner says it reconnects every second; lines and panel actions in that time are answered "not connected: not sent" and dropped; questions withdrawn; the last state stays drawn, dimmed. Today's TUI exits with code 3 instead. |
| stop line down | the STOP chip says `STOP (no link)`; a double press says NOT sent (section 4) |
| daemon restarted (new `hello.instance`) | "the daemon restarted" in the log; the mirror is subscribed afresh (as at start) |
| no daemon at start | the shell comes up with `connecting`; same loop |
| terminal resize | relayout; questions and fields stay |
| SIGTERM, SIGHUP | leave at once, exit 130 (today's `signal_flag`); nothing sent |
| panic | the terminal restored (`term::restore_on_panic`), mouse capture off. As built: only for the main thread's panic; another thread's leaves raw mode on, and the input thread's makes the main thread leave (stage 0 "As built") |
| leaving | changes nothing on the printer, as today |

Reconnect loop (stage 0, `kiseki-tui` `main.rs`): open the socket; on
success hand the connection and the front to `run_session`; when it
returns with `EXIT_NO_DAEMON`, tell the front, then poll the front
(draw, keys, `q`) every `client::TICK` and retry every second. The
stop line reconnects on its own in the input thread.

## 11. Testing

All on the simulator in virtual time unless stated; no hardware
dependency, so no hwtest issues.

| what | how |
|---|---|
| the stop rule | `StopKeys` unit tests: arm; fire at 1.5 s exactly; arm again at 1.5 s + 1 ms; press, other key, press arms; press, motion, press fires; press, click, press arms; a third press fires again; repeats fire |
| the stop end to end | the input thread's `step` with a fake event source, the virtual clock and `StopLine` over the in-process daemon (`test-support` transport): double press sends exactly one `estop` and the machine halts; triple sends two; line down sends none, and none after the line comes back; the stop goes while the main thread's connection is busy with `G4 S600` (the dwell ends cancelled); no answer in 2 s gives `NoAnswer` |
| Ctrl-\ never reaches a field | the main thread receives no key event for either press |
| question line | guard (`y` at 499 ms ignored, at 500 ms acts), 10 s withdrawal, any other key withdraws without acting, arming key again does nothing, a target change withdraws, a stop withdraws, the act sends exactly one request with the captured target |
| footer is the dispatch | for every panel, view and fixture state, every key of a fixed key set: a request is sent only if `keys()` lists the key as enabled; no panel uses a global key |
| screens | `TestBackend` snapshots (text, as `monitor_tui_render_test.rs`; `KISEKI_UPDATE_SNAPSHOTS=1`) of each tab at 80x24, 100x30, 140x42 and 200x60 from fixture models; style assertions for the STOP chip, the HALTED banner and a disabled key; the `tiny_terminals_do_not_panic` sweep extended to the shell |
| fixtures | object snapshots (`objects.get` of every object) captured once from `--sim` daemons (idle, printing, paused, halted) and committed as JSON; a test re-parses them, so a schema change fails there first |
| palette | the `theme.css` comparison (section 7) |
| launcher | the lookup function; `ks tui` without a terminal still refuses with exit 64 |

**For reviewers** (PROPOSED): an example, `cargo run -p kiseki-tui
--example screens -- DIR`, renders every tab and state at the four sizes
in each theme and colour depth into `DIR` as `.ans` (ANSI, for `cat` in
a terminal) and `.html` (one page, inline colours, an index), from the
same fixtures. Reviewers write to `~/proj/kiseki-docs/tui-screens/<change
id>/`, never into the repo. A manual run against `ks-printer serve
--sim` with the representative configs is each stage's acceptance; give
it its own `--data DIR` (and `--socket`), or an emergency-stop latch
file left by an earlier run in the default data directory starts it
HALTED.

## 12. Costs

| cost | figure |
|---|---|
| binary | `ks-tui` about the size of `ks` (2.4 MB aarch64 release today), estimated; `ratatui-image` with `image` and `icy_sixel` adds an unmeasured amount in stage 6. `ks` itself shrinks a little (the old `tui.rs` leaves). Measured per stage. |
| RAM | the log (5,000 entries, as today), the object mirror (as today), temperature history (30 min at 1 Hz per heater, a few kB), the monitor history while the Monitor tab has been opened (as `ks monitor`, bounded by `kiseki-monitor`'s budget) |
| wire | as today's TUI (every object subscribed, events) plus one idle Unix connection for the stop; the monitor feed (20 snapshots a second) only after the Monitor tab is first opened |
| CPU | a redraw per `TICK` (50 ms) only when something changed (today: every poll); graphics re-encoded at most 1 Hz per image; unmeasured |
| daemon | none (no API change) |

## 13. Stages

Each stage is one branch, lands on its own and leaves `ks tui` working.
Sizes are rough estimates of new lines including tests.

| stage | issue | content | crates | size |
|---|---|---|---|---|
| 0 | K-909 | **(a)** lib target in `kiseki-cli`, `ks` a thin main; ratatui 0.30 and crossterm 0.29; `test-support` transport. **(b)** `kiseki-tui` with `ks-tui`: options of 3.6 (stage 0 subset), dark tokens and the palette test, the shell (top bar, tab strip with the Console tab, banner, footer), today's `tui.rs` as the Console tab inside it, the input thread, `StopKeys` and `StopLine`, the reconnect loop, `run_session`, `Conn::send`, `Front::objects`; `ks tui` launcher; deploy and release-package lines; user guide "The TUI" (the stop keys, `ks-tui`), `docs/monitor.md` unchanged until stage 4; AGENTS.md repo map row for `kiseki-tui` | kiseki-cli, kiseki-tui (new), scripts, docs | (a) ~200, (b) ~2,000 |
| 1 | K-910 | panel trait and frame, focus, zoom, footer dispatch, enable rules, question lines, `Input::Send`/`Front::answer`; Dashboard panels Job, Temperatures, Toolhead, Live tune, Console (short), Machine (summary); three- and two-column layouts; `:` line with the popup; `?` reference | kiseki-tui, kiseki-cli (console) | ~3,000 |
| 2 | K-911 | Files, Macros, Objects, Machine (advanced), Fans and outputs; Tune, Files and Machine tabs | kiseki-tui | ~2,000 |
| 3 | K-912 | Calibrate: Bed mesh (heat map, Level Z), Input shaper (braille PSD, apply, measure), Probe (eddy), Heater models | kiseki-tui | ~2,000 |
| 4 | K-913 | Monitor tab: `monitor_tui.rs` views as panels, the feed reader shared, `--monitor-url`/`--token`; `ks monitor` on a terminal launches `ks-tui --tab monitor`; `monitor_tui.rs` leaves `kiseki-cli`; `docs/monitor.md` | kiseki-tui, kiseki-cli | ~1,200 |
| 5 | K-914 | 80x24 single-panel and compact layouts; 256, 16 and no colour; light theme, accents; mouse (focus, tabs, wheel, the STOP chip click); `tui.kdl`; user guide chapter for the TUI | kiseki-tui | ~2,500 |
| 6 | K-915 | graphics: `ratatui-image` without chafa, detection rules of 8.3, mesh, PSD and zoomed chart images, `--graphics` | kiseki-tui | ~1,000 |

Stage 0's part (a) is a cross-cutting change to a crate other branches
touch: it lands first, alone (`AGENTS.md`, "Branches and landing").

### As built: stage 0

Stage 0 (K-909) is built on one branch as two commits, (a) and (b),
rather than (a) landing alone first; the review and the landing decide
whether (a) goes ahead of (b).

* **(a)** `kiseki-cli` has a library target, `kiseki_cli`
  (`crates/kiseki-cli/src/lib.rs`), with `ks` a thin `main.rs`;
  ratatui 0.30 (crossterm 0.29 through it); the `test-support` feature
  holds the in-process `Local` transport. Two `ks monitor` text
  snapshots were redrawn: ratatui 0.30 draws braille slightly
  differently. It also puts a heater's line and its target dots in the
  same row where the heater sits at its target, and the dots hid the
  line (the bed at 60/60 in the 160x50 snapshot); the thermal chart now
  draws every target first and the measured lines over them, so the
  line shows again.
* **(b)** the `kiseki-tui` crate and `ks-tui` (`--socket`, `--tab`):
  * `theme.rs`: the dark tokens of `web/src/styles/theme.css` as
    24-bit colours, checked against that file by a test; `NO_COLOR`
    gives no colour at all, with reverse video for the STOP chip, the
    HALTED label and the armed hint. The 256 and 16 colour fallbacks
    wait for stage 5.
  * `stop.rs`: `StopKeys` (1.5 s window, clock injected) and
    `StopLine` (its own Unix connection, its own hello and API check,
    reconnect every second, the 2 s "no answer" note, at most four
    stops unanswered per connection, answers matched on the connection
    as well as the id); `input.rs`: the
    input thread that owns the terminal's events, classifies the stop
    key (Ctrl-\, which crossterm reads as Ctrl-4) before anything else
    and sends the stop itself. The main loop only draws what the input
    thread reports.
  * `shell.rs`: the top bar (printer, state pill, heaters, devices,
    STOP chip, dropping in the order of section 5.1), the tab strip of
    all seven tabs (unbuilt tabs dimmed, with a panel naming the stage
    that brings them), the banners (halted, stop not sent, no
    connection), and the footer of valid keys, which always keeps the
    stop key. Below 80x24 a compact view: one status line, the log and
    the line.
  * `console_tab.rs`: today's `tui.rs` (status panel, log, line) as the
    Console tab, themed.
  * `session.rs` and `console::run_session`: the session stays up when
    the daemon goes away, reconnects every second, and answers a line
    typed while down "not connected: not sent" (a line is sent only if
    its Enter came while the session was up).
  * `dump.rs` and `examples/screens.rs`: the screens of section 11 as
    `.ans` and `.html` from fixtures captured on the simulator.
* `ks tui` starts `ks-tui` (beside `ks`, then on `PATH`) with `exec`;
  `scripts/deploy.sh`, `scripts/build-release-package.sh` and the
  release workflow ship it.

Differences from the text above, all small:

* All seven tabs are in the strip from stage 0, the unbuilt ones
  dimmed and saying which stage brings them (the brief for stage 0
  asked for this; section 4 shows only built tabs).
* The footer shows no wall clock and the log stamps are the daemon's
  time, as today's TUI: the host code reads no wall clock outside
  `kiseki-time`.
* A stop that was not sent ("STOP NOT SENT: ...") and a refused stop
  are shown in the banner, red, for 10 s; "STOP sent", the daemon's
  answer and "no answer" are shown in the top bar beside the chip.
* `Front::objects` is added and called, but no front uses it yet
  (stage 1 does).
* Mouse capture is not turned on (stage 5); resize and focus events go
  through the input thread like keys.
* `estop` typed on the console line is still the console's immediate
  word over the session connection, not the stop line.

After the review (fix round, `~/proj/kiseki-docs/tui-shots/stage0/FIXES.md`):

* **Nothing on the stop's path blocks.** The stop line connects on a
  helper thread (`bg.rs`, polled from the input thread), its socket is
  non-blocking (a read with nothing there and a write with no room both
  return at once; such a write is NOT sent, takes the line down and
  closes that connection), and at most four `estop`s may be unanswered
  on one connection: a press beyond them says "STOP NOT SENT: the daemon
  has not answered the 4 stops already sent". Four because a held key on
  a daemon that answers within about 100 ms never reaches it, and four
  stops waiting in a stopped daemon's socket do nothing more than one.
  An `estop` written and reported "no answer" is in the daemon's socket
  and acts if the daemon reads it later. A write either goes whole or not
  at all: on Linux a non-blocking Unix stream socket writes a short
  request line whole or fails with `EAGAIN` (measured in the delta
  review); other systems (BSD, macOS) may write part of it when room is
  short. The cap keeps at most four requests (about 160 bytes) in the
  socket, far from its buffer, so that is not reached on them either; a
  cut request would be a parse error on the daemon, not another call.
  (Stated as built after the delta review: the claim relies on Linux
  Unix-socket behaviour plus the cap.)
* **The main thread never blocks on the daemon either.** The session's
  connect also runs on a helper thread, and the hello is waited for a
  tick at a time with the app's turn in between (`session.rs`), so `q`,
  keys and the stop's notes work while a daemon does not accept or does
  not say hello; after 10 s without the connect finishing the banner
  says "the daemon does not accept the connection". `upload` waits on
  its HTTP request a tick at a time with the console's watcher in
  between; only its name lookup and TCP connect can hold the screen:
  the lookup without a bound, the connect up to 5 s for each address it
  gives (`localhost`: two).
  Limit: while a line runs on a daemon that stopped answering (SIGSTOP),
  `q` and Ctrl-D leave only after the line ends, as in `ks console`;
  Ctrl-C sends `abort` and the stop works, but the TUI cannot be left
  from its keys until the daemon answers (or the terminal is closed).
* **Stale state.** While the session is not up, and after a reconnect
  until the new session's first state, the status panel is dimmed and
  titled "last known, <why>", the top bar's heaters and devices are
  dimmed, and the pill and the HALTED banner do not use it (section 10).
  The same holds when the daemon's objects stop parsing mid-session
  (`Front::state_failed`): "last known, the state does not parse (see the
  log)", the pill says "state unreadable", the error is logged once, and
  the next state that parses makes it live again.

After the delta review (`~/proj/kiseki-docs/tui-shots/stage0/FIXES.md`,
"Final round"):

* A stop whose connection the daemon's side closed or reset before an
  answer is reported "STOP sent, no answer, connection gone" (it will
  not act later); one whose connection is still up, or was closed by
  this side after a failed write, keeps "acts if the daemon reads it
  later".
* The stop line says why it is down once per reason (not at every
  retry) when the reason is not simply "no daemon there": an API version
  that does not match, no hello, a connect helper that panicked. A press
  then gives "STOP NOT SENT: no connection to the daemon: <why>".
* Repeats of one "STOP NOT SENT" reason count on one log line ("(x N)").
  Panic reports of other threads kept for the exit stop at four, then
  one line counts the rest.
* **One stop outcome at a time**, the newest: a note (sent, answered,
  no answer) replaces an alarm (NOT sent, refused) and the other way
  round. In the compact view the note is cut (with `…`) to the room
  the pill leaves, or left out below 6 columns; the pill is never
  written over.
* **Pastes.** Bracketed paste is on (off again on leaving and on a
  panic). A paste never presses the stop key and disarms like a key. A
  one-line paste goes into the console line without its control
  characters (a pasted 0x1C is neither a stop nor text) and is not run;
  a paste of several lines inserts nothing and logs "paste of N lines
  refused ... `batch FILE`". A paste the terminal does not bracket (tmux
  `paste-buffer` without `-p`) cannot be told from typing.
* **The input thread's end.** Its panic reaches the main thread (and a
  closed channel counts the same), which leaves; `ks-tui` then restores
  the terminal and exits 1 with "the input thread ended (...)". Only the
  main thread's panic restores the terminal from the panic hook, so raw
  mode stays on (Ctrl-\ never becomes SIGQUIT) while the main thread
  runs; `ratatui::try_init` is not used because its hook restores on
  any thread's panic.
* **The stop key** is every form crossterm reports as Ctrl-\ or Ctrl-4:
  byte 0x1C (Ctrl-\, and Ctrl-4 on most terminals), ESC 0x1C
  (Alt-Ctrl-\, ALT is ignored), and the CSI-u forms `ESC[92;5u` and
  `ESC[52;5u` (crossterm parses them even with the kitty protocol off);
  a CSI-u release does not disarm, a focus event does not either. Not
  narrowed: every one of them is a deliberate Ctrl-\.
* A lost line's sent list is kept per connection (ids start at 1 on
  each), so an answer on a new connection is never matched to an old
  stop. Lines queued when a session ends with any error are said as
  "not sent". Bidi and zero-width format characters are scrubbed from
  cells like control characters. `ks tui` runs `ks-tui --version` and
  refuses a `ks-tui` of another version (or one that does not say it)
  with "install ks and ks-tui from one package". The fixtures hold
  repo-relative paths.

### As built: stage 1

Stage 1 (K-910) is two commits: `cli:` (the console runner's
`Input::Send` and `Front::answer`, Shift-Tab as `TermEvent::BackTab`)
and `tui:` (the Dashboard). Code: `crates/kiseki-tui/src/` `panel.rs`
(the contract: `Panel` with `title`, `reads`, `note`, `draw` basic and
zoomed, `keys` as `KeyHint`s with labels and `Result<(), reason>`,
`act`, `field`), `panels.rs` (the six panels), `dashboard.rs` (focus,
zoom, the dispatch `press`, the layouts, the question and field rows),
`rules.rs` (enable rules, a port of `web/src/lib/control/controls.ts`
with its reason strings), `ask.rs` (question lines), `numbers.rs` (the
port of `numbers.ts`), `field.rs` (number fields), `history.rs` (the
temperatures seen).

* **Dispatch.** The footer is built from the focused panel's table, so
  "shown in the footer" and "acts" are one list: `dashboard::press`
  looks the key up in the table; not listed is not seen by the panel,
  listed and disabled flashes its reason in the footer and does
  nothing. The global keys (1-7, `z`, `/`, `?`, `q`, Tab, Shift-Tab,
  Esc) are never in a panel's table (a test checks every table). The
  test `a_key_not_shown_enabled_in_the_footer_sends_nothing` presses
  every printable key, the arrows, PgUp/PgDn, Enter, Tab, Esc, every
  Ctrl- and Alt-letter in every panel, basic and zoomed, in each
  fixture state, and follows every question and field it opens.
* **Disabled keys** are drawn crossed out and dimmed in the footer and
  in the panel; the panel shows the reasons above its keys, at most two
  rows in a basic panel (six zoomed), cut with "…"; `?` shows each in
  full.
* **Question lines** (`ask.rs`): cancel, all heaters off, recover and
  reconnect. `y` acts after 500 ms; the opening key again is ignored
  (the question stays); any other key withdraws it, nothing sent; it is
  withdrawn after 10 s, on a sent stop (`StopNote::Sent`), on losing or
  reconnecting the session, on a paste, and when its target changes
  (another job, a cancel no longer allowed, other heaters, recover or
  reconnect no longer allowed). The withdrawal is said in the footer.
  Its life and its target are checked before a key is given to it,
  against the key's own time and the state now, and at the start of
  every poll (the objects and state the runner applied since the last
  poll count before the poll's keys); `Question::key` itself refuses
  any key after the 10 s, and a late `y` keeps the withdrawal's reason
  in view. What remains: `job.cancel` names no job, so a job that ends
  and another that starts between the TUI's last state and the daemon
  reading the `y` is cancelled; the web page has the same window
  (K-927). A question open when the terminal shrinks below 100 columns
  is no longer drawn, but the footer still offers `y` and "any other
  key".
* **Number fields**: target, jog step, speed, flow and fan duty. One
  parser, `numbers::parse_num`, with the web page's rules and caps
  (target 0 to the heater's limit, 500 °C when unknown; factors 1 to
  1000 %; fan 0 to 100 %); the jog step is capped at 100 mm (PROPOSED;
  the web page has no typed step). A refused number keeps the field
  open with "refused, nothing sent: …". A field takes 16 characters; a
  17th is refused with a word, and Enter is refused until the text is
  edited.
* **One gate for every request** (`App::send`, after the review's
  findings 1, 4 and 5): a panel key, a question's `y` and a field's
  Enter all go through it, and at the moment of sending it checks (1)
  the session was up when the key came (never sent later), (2) the
  action's key (the one that opened the question or field) is still
  listed enabled in the panel's table against the state now, so a field
  or question cannot send what the footer would now show off, (3) no
  request of the same method is unanswered (the web's `isBusy`: one
  `machine.jog` in flight, likewise every method). A refusal says why
  in the panel's title, the footer and the log ("not sent: waiting for
  the last jog"); a refused field stays open with the reason, stale:
  its Enter is refused until the text is edited, as for a field open
  across a halt, a stop, a lost session or a reconnect (the delta
  review's finding 2). Sent
  requests go as `Input::Send` with a tag; the log says "→ what", then
  "what: done" or "what: reason"; a daemon's refusal also shows in the
  panel's title for 10 s, cut after the title (never over it). A
  request whose write fails is answered at once ("not sent: …").
* **Held keys** (`held.rs`; the review's findings 1 and 2, the delta
  review's finding 1): the terminal cannot tell key repeat from presses,
  so every key that moves or adjusts (jog, Z offset, speed, flow, part
  fan; `Panel::held`) is taken by runs. The first event of a run acts;
  every further event of the same key closer than 1.0 s to the previous
  event of that key (acted or dropped) belongs to the run and is
  dropped; a run ends after 1.0 s without the key. A held key acts once
  at any repeat interval up to 1 s and when its events arrive in bursts
  (an earlier 300 ms rule let a 400 ms repeat, Windows' slowest, walk
  the Z offset 3.25 mm in a 5 s hold); deliberate presses need a 1 s
  pause, and a repeat delay of 1 s or more counts its first repeat as a
  second press. Time is the key's arrival on the input thread. The
  footer note on a dropped event says "one step per press; wait a
  second between presses, or ..." and names the panel's field for the
  same value (`s` jog step, `e` speed, flow and fan, `[ ]` the Z step;
  `Panel::held_alt`). Telling repeats from presses with the kitty
  keyboard protocol, where the terminal has it, is a user decision
  (K-930). With the busy rule a held jog key leaves no further move
  queued after release, but the jog under way runs to its end (under
  tmux against the simulator, step 10 mm, Left held 0.5 s: 102.5 mm
  moved after release before, 7.09 mm after, the rest of the jog in
  flight; the delta review measured 2.06 s of movement after release at
  a 50 mm step). The Z offset steps are 0.01,
  0.05, 0.10 and 0.25 mm (the user's ruling of 2026-12-16, the same on
  the web page), 0.01 at start; there is no cap on the total offset,
  as on the web page.
* **Temperatures**: the history is what ks-tui saw since it started,
  one sample a second, 30 minutes kept; the basic chart spans what was
  seen (whole minutes up to 10), zoomed `[` `]` choose 5, 10 or 30
  minutes. The daemon keeps none (K-892). More heaters than rows: the
  rows scroll with the picked heater and the last says "+N more"; the
  name column widens to the longest name when the panel is wide, and a
  cut name keeps its end (`extrude…-name-7`). A temperature that is
  not finite is left out of the chart and anything above 1000 °C is
  drawn at 1000 (the chart's bounds stay finite: ±1e308 hung the draw);
  a number of a million or more is shown as `1.0e308`.
* **`/` line** on every tab but the Console (whose own line takes `/`):
  in the Console panel's prompt row when the tab shows that panel,
  else over the content's last row; it stays open after Enter (Esc
  leaves it) and the footer shows the newest log line until the next
  key. The Files panel's search is `f`. Tab with several
  candidates opens the popup (also on the Console tab's line): each
  command word with its `about` from the `cli::Line` grammar, or why
  the enable rules would refuse it now.
* **Layouts**: at 140 x 32 or more a 3 x 3 grid (Job, Toolhead,
  Temperatures along the top; Console the 2 x 2 below them, Objects
  under it while shown; Live tune and Machine down the right), two
  columns at 100 x 28 (Temperatures, Console, Objects, Machine on the
  right). Below 100 x 28 the Dashboard says it
  needs that size, and the shell's compact view stays (stage 5).
  `--tab` defaults to `dashboard`.

Deviations from the stage table and sections 5 and 6:

* `Front::answer` takes `Result<Value, String>`, not `ApiError`: the TUI
  only shows the error.
* Temperature presets on 1-4 are left out: those are the tab keys, and
  presets belong in the settings file (stage 5; K-891 on the daemon).
* Live tune has no pressure advance (the daemon does not serve the
  value in force, K-893); the Job panel has no "ends at" clock time
  (no wall clock under virtual time, and K-900 for the daemon's clock)
  and shows the factors instead of the current speed (K-900).
* The Machine panel shows the devices, machine state and the queue
  object; the queue chart needs the monitor feed, which is on the TCP
  port, not the Unix socket: stage 4 (K-913).
* `z` on the Console panel goes to the Console tab rather than zooming.
* Per-axis home, extrude and retract, and heater calibration are not in
  stage 1's panels (stages 2 and 3).
* No mouse (stage 5).

### As built: stage 2

Stage 2 (K-911) is two commits: `tui:` (the tabs and panels) and its
end-to-end tests. Code: `crates/kiseki-tui/src/` `panels2.rs` (Files,
Macros, Objects, Fans and outputs), `panels.rs` (the Machine panel's
full form and each tab's panel list), `macros.rs` (the port of the web
page's `macroLine` and the parameter specs), `field.rs` (text fields,
the search, the macro form), `upload.rs` (the upload thread),
`dashboard.rs` (one `Dash` per tab of panels: the Dashboard, Tune,
Files, Machine), `kiseki-cli`'s `client::upload_progress`.

* **Tabs.** Tune: Live tune (drawn in its advanced form, the same as
  its zoom on the Dashboard), Fans and outputs, Temperatures, Objects.
  Files: Files, Macros, Job. Machine: Machine (drawn in its advanced
  form, as section 6.1 places it), Fans and outputs. Each tab keeps its
  own focus and zoom. Objects on the Dashboard is shown only while the
  job's file labels objects (focus skips it otherwise); on Tune it is
  always there. Layouts as on the Dashboard: three columns at 140 x 32,
  two at 100 x 28, below that the tab says what it needs.
* **One gate still.** Every request of a panel, question or field goes
  through `App::send` with the three checks of stage 1. A request is a
  `Req`: a call, or an upload. The reads that are not objects
  (`macros.list` once per session and after `g`, `job.objects` once per
  job and object count, `files.list` once per session and after an
  upload) are sent by the app itself through `App::fetch`, which keeps
  the gate's session and busy rules (there is no key) and sends only
  the methods of its allow-list `FETCHED`, and only while the API lists
  them as `Read`. Their answers are kept in `Screen.extra`
  and drawn; their success is not logged.
* **Questions** (`ask.rs`): delete (target: the file by name and
  size), exclude (target: the job and the object; withdrawn when either
  goes or the object is excluded), recover, reconnect, reload config,
  abort (names the command; target: the daemon's `queue_running` line
  when asked, withdrawn when it ends or another runs; two runs of the
  same line back to back with no state between are not told apart),
  clear queue, release the motors, replace a file by an upload.
  Every question is also withdrawn when its opening key is no longer
  enabled in its panel's table (the panel's own rule, so each action's
  rule withdraws its question). Print does not ask (the web page does
  not; it is enabled only with no job); skip dwell and motors on do not
  ask (the web page does not). Release the motors asks, which the web
  page does not.
* **Fields**: the search (live: each edit filters, Enter keeps, Esc
  clears; never stale, it sends nothing), the upload path (up to 1024
  characters) and the macro form (a row per parameter, 255 characters
  each, ↑↓ or Tab between rows; Enter builds the line with the web
  page's `macroLine` rules and refuses what it refuses). The stale rule
  of stage 1 holds: a parameter typed before a stop or reconnect, or a
  form or number open when the machine halts, is not sent by a later
  Enter until edited. The halt marks only fields that act on the
  machine, and only at the step into halted (a field opened while
  halted was typed for that state; the gate refuses what is off); the
  upload path and the search are never marked by a halt (an upload is
  taken while halted, as on the web page). A paste goes into an open
  field as one line (control characters dropped).
* **Held keys** (fix round, review findings 1 and 2). Two rules in one
  place, `App::key`, before any field, form, search, line or question
  takes a key: (1) every Enter event continues Enter's run (`held.rs`'s
  rule, closer than `RUN` = 1 s), and one that continues a run does not
  act, except on the console line and its popup; (2) when a mode
  (field, form, search, line, question) opens, further events of the
  key that opened it are dropped while they continue its run. A run
  ends only after 1 s without an event of its key, or by a real edit: a
  key (or paste) that inserted or deleted a character of the open
  field, form row or line (`App::edit_text`, `edit_key`). Cursor moves,
  list picks, Tab, Esc, a tab switch and every other key leave the runs
  as they are (delta review finding 1, the coordinator's ruling): Enter
  alternated with Left at any rate acts once; Enter on a file, Down,
  Enter within a second prints once ("held key" note); Enter opens a
  form, a typed value, Enter submits at once. A consequence of rule 2:
  the opening key typed as a field's first character within a second
  of opening it is dropped (`u` opens the upload field, `u` at once
  types nothing). ←→ in Fans keep the panel's own run rule. List
  navigation (↑↓, PgUp/PgDn) repeats freely.
* **Picks by name** (fix round, finding 3). Files, Macros, Objects and
  Fans keep the picked item by name (`panel::Pick`), pinned to the first
  row by name at the first sync (`Panel::sync`, run before keys each
  poll). When it goes, nothing is picked, the panel says "NAME is not
  listed any more" and its actions are off (their reason names it)
  until ↑↓ picks again. A search edit picks its first match when the
  picked file is not among the matches. The Machine panel's devices
  have no pick (no per-device action); Temperatures keeps its row index
  (its `t` field carries the heater's name).
* **Upload.** `kiseki-cli`'s `upload` gained `upload_progress` (a tick
  with bytes sent and total) and `open_upload_source` (fix round,
  finding 5: only a regular file, by its metadata before the open, opened
  `O_NONBLOCK`, checked again once open, same device and inode); the
  panel checks the path the same way on Enter and refuses in the field
  (also over `MAX_UPLOAD`, and the running job's file). The TUI runs the
  upload on a helper thread (`clock.spawn_daemon`) and polls its
  progress and end each poll. The bar counts bytes handed to the socket
  and says "connecting to ADDR" at 0 % until the first tick
  (`upload_progress` ticks `(0, len)` once connected, before the
  request is written, so a stop seen then sends nothing; `x` before it
  says "stopped before anything was sent"), then "sending", then "sent,
  awaiting the daemon" once the last byte is handed over. `x` stops it at
  its next chunk and frees the panel at once: the upload is moved aside
  (`App::abandoned`), its request leaves the busy rule, and its end is
  logged under its own name; a stop seen before the last byte says the
  daemon keeps nothing, after it that the daemon may keep the file, and
  the list is read again (finding 4). It goes to `--http ADDR:PORT`
  (default the daemon's default address) with `--token-file FILE` (its
  first line, `client::token_file`), `KISEKI_TOKEN` or `--token` (shown
  in the process list; the help and the guide say so); a 401 says to
  start ks-tui with `--token-file` (K-889; remote use of the TUI is
  K-691; an upload over the session socket, which needs neither, is
  K-932). `ks tui` passes `--http`, `--token`, `--token-file` on. The
  token is never drawn or logged (`Port`'s `Debug` hides it). The name
  sent is the path's last component, as it is.
* **Odd names.** Every daemon string is drawn through `panel::clean`
  (control and bidi characters become U+FFFD) and cut to its column by
  display width; what is sent (a file to print or delete, an object to
  exclude, a macro name) is the daemon's string as it came. The
  fixtures carry wide characters, a bidi control, a 255-byte name, a
  leading dash and doubled spaces; `odd_names_keep_the_layout` checks
  every stage 2 screen at both sizes.
* **Objects.** The plate is drawn in cells: each object's outline box,
  in the part of the bed around the objects (a quarter of their extent
  as margin, at least 10 mm), rows half the columns for the cells'
  aspect. Picked `▓`, current `█` in the accent colour, excluded `░`
  dimmed; the list marks current `●`, excluded `✕` and crossed out.
* **Machine.** Per-device board, link, image id, clock and drivers;
  the steppers; the config file and its errors (one row per line);
  version, instance, last error, the latch. Enable and release are
  `machine.enable` and `machine.disable`.

Deviations from the stage table and sections 6:

* Section 6.4 says upload stays the console's word; the brief asked for
  an upload field in the Files panel, which is built (the console's
  `upload` word works too).
* Live tune on the Tune tab is the same panel as on the Dashboard,
  drawn advanced; no further rows were added (pressure advance is not
  served, K-893).
* LEDs are read-only (`led.set` is not served, K-895); whether the
  motors are on is not shown (K-896); files have name and size only
  (K-894).
* The bed's own outline (its mesh or shape) is not drawn on the plate.

### As built: stage 3

Stage 3 (K-912) is two commits: `tui:` (the Calibrate tab) and its
end-to-end tests with the fixes they found. Code:
`crates/kiseki-tui/src/` `calib.rs` (the four panels and their helpers),
`oper.rs` (the long operation: which requests are long, its progress
lines, how it ended), `app.rs` (the gate's one-at-a-time rule, the
operation's start, progress, end and abort), `shell.rs` (the
operation's line on other tabs, Ctrl-C in the footer), `dashboard.rs`
(the tab's layout), `dump.rs` (fixtures and screens).

* **Layout.** Two columns at both sizes: Bed mesh over Heater models on
  the left, Input shaper over Probe on the right (140 x 42 and
  100 x 30; smaller terminals as on the other tabs).
* **Bed mesh.** The mesh held (`mesh` object) as a heat map seen from
  above, max Y at the top: in colour two samples per text row (`▀`, the
  upper sample in its foreground, the lower in its background), the
  five `ramp` tokens from lowest to highest interpolated; without
  colour a shade per cell (`░▒▓█`, the lowest value `░`, never blank;
the ramp beside it in the same shades). Beside it the ramp with its ends,
  range, highest, lowest, mean, points and whether it is in force; under
  it the cursor's point and value and the corners. The cursor (`◆`,
  ←→↑↓) is kept by the point's coordinates: a new mesh with that point
  keeps it, else the panel says the point is gone and the arrows start
  again from where it was. Values that are not numbers, are infinite,
  or beyond 1000 mm are invalid: drawn in the fault colour (`×` without
  colour), counted, kept out of the range and mean. A mesh over 100
  points a side is drawn cropped to its first 100 points a side, at
  their own coordinates (the title says so); a ragged mesh's missing
  points are invalid. The cursor stays inside the map when the map has
  fewer cells than the mesh has points (it marks the cell its point is
  drawn in). Zoomed: the figures (with RMS from plane, fade, zero point)
  and the points table (a window around the cursor, the cursor's cell
  marked), with the map beside it when the panel is wide enough. Keys:
  `m` measure (asks; `BED_MESH_CALIBRATE`), `l` level Z (asks;
  `Z_TILT_ADJUST`), `c` clear (`BED_MESH_CLEAR`, no question), `h` home
  all when an axis is not homed (homing turns released motors on
  first). Measure and level need X, Y and Z homed
  and an idle machine. Their questions say that `x` or Ctrl-C stops
  them and halts the machine.
* **Input shaper.** The shapers in force per axis (`shaper` object);
  the last result of the picked axis (`resonance.last`, read once per
  session and again after a measure ends) as a braille plot: the
  measured gain, the gain with the picked candidate applied, the first
  mode's peak as a dotted line, the frequency band on the axis. The
  candidates table: frequency, vibration left, worst, length, corner
  cut; `▸` picked, `★` suggested, `●` in force; flagged and unresolved
  results say so. Not-a-number and absurd plot values are dropped from
  the plot; a result with no candidates draws and turns apply off. Keys:
  ←→ axis, ↑↓ candidate (by shaper name), `k` check (`resonance.check`,
  moves nothing; its lines shown under the state), `r` measure (asks:
  the toolhead shakes about a minute), `a` apply the picked candidate
  (asks; bound to the axis, the shaper and the result's time).
* **Probe.** The eddy probe's calibration state
  (`calibration.eddy`): probe, problem, calibration, session (id and
  step), sweep progress, last reading, last result, why the last session
  closed. `e` starts a session (asks; X and Y homed), `s` sets the
  nozzle's height as Z = 0 and starts the sweep (asks; bound to the
  session's id), `d` ends an open session (`eddy.abort`, no question);
  `x` is the long operation's abort, as in the other panels. The nozzle
  is lowered with the console's `force-move`, which the hint names.
  Without an eddy probe the panel says so. No `probe-at`.
* **Heater models.** Each heater's control kind (bang-bang, model,
  calibrating), now and target (while calibrating, the calibration's
  target), max. `t` calibrates the picked heater:
  a target field (above 0, at most the heater's max or 500 °C), then a
  question bound to the heater, then `heater.calibrate` (no fan).
* **The long operation** (`oper.rs`). A request that runs long (mesh
  measure, level Z, resonance measure, heater calibrate, eddy accept)
  becomes the operation once sent: what, phase, elapsed, the daemon's
  progress lines (events with `progress` of its name, the name's prefix
  cut). Ours ends by its own request's answer only: done (the answer's
  output) on success; on an error, the daemon's text unchanged, read
  "aborted" only when the error code is `cancelled`, "failed: the
  machine faulted" when it is `fault`, else "failed". When the
  connection is lost before its answer, the answer cannot come: it
  reads "connection lost during WHAT: it may still be running on the
  printer", never ended. After the reconnect, a state running its
  method or a progress line of its name shows "running (started here
  before the connection dropped; result not known here)"; a state newer
  than the drop that runs no command ends it ("ended (started here
  before the connection dropped; result not known here)"). Its abort
  asks, since what runs may now be another client's: "Abort whatever
  calibration is running? It may be another client's …". A halt in the
  live state is shown beside it ("halted, waiting for its answer" while
  it runs; "· machine halted" and the halt's reason after its answer),
  never instead of the answer's reason. The daemon sends a client's
  progress lines and its answer in order on one connection, so a line
  after our answer is another client's. Progress events carry no run id
  (K-944): while ours runs, lines of its name are taken as ours.
  Another client's operation (a progress line while none of ours runs,
  or a line of another name) is followed as "NAME" with "running
  (started by another client)" while the state runs a command; when the
  state, newer than its first line, runs none, it reads "ended (started
  by another client; result not known here)", never done. It is drawn
  at the bottom of its panel and stays there after it ends until the
  next one. On every other tab the shell shows it in one line under the
  tabs (an ended one for 10 s). One at a time: while one runs, every key
  that would start another is off with "WHAT is running: one long
  operation at a time", and the gate refuses it too (a question opened
  before is withdrawn, its key being off now); the daemon's own queue
  rule (`queue_running`) also turns them off.
* **Abort.** `x` in the operation's panel (listed only while it runs)
  and Ctrl-C send `machine.abort`, without a question, through the gate.
  Ctrl-C works from every tab and every mode (help, a number field, a
  question, zoom, a search), closing that mode; a running console line
  keeps Ctrl-C for itself. One abort per operation: once the daemon has
  answered an abort of ours, no further `machine.abort` goes out for it
  (the key and the footer's Ctrl-C are off with "abort sent and
  answered: waiting for WHAT to end"), since a later one could end
  another client's command queued behind ours. Only an abort still
  unanswered after 1 s is sent again (the first may be lost). After ours
  ends, the key run that aborted it (Ctrl-C or `x`, events closer than
  1 s, as for held keys) acts on nothing else: it neither opens nor
  answers the question about another client's operation; a fresh press
  does. Where the abort halts the machine (mesh measure, level Z) the
  footer and the panel say so before the key is pressed: "abort …
  (halts the machine: recover and home after)", for another client's
  operation too; no question is added for ours. For another client's
  operation the footer offers "abort… WHAT (another client's)" and `x`
  or Ctrl-C asks first, naming it as another client's; ours waiting
  behind another client's command asks the same way. While the abort is
  off, Ctrl-C shows off in the footer and refuses with the same reason.
  An abort answered "nothing running" says so. `q` while ours runs asks,
  saying what goes on and how to end it ("Quit? The heater calibration
  keeps running on the printer and the heater stays on; abort it first
  with Ctrl-C."; for a mesh measure, Z levelling or the eddy sweep "the
  toolhead keeps moving", for a resonance measure "keeps shaking");
  quitting does not mark it failed.

Deviations and choices:

* Apply asks, which the web page does not: the brief binds it to the
  candidate, and it changes motion until a restart.
* The heat map uses the five sequential ramp tokens (the mock-up), not
  the web page's diverging scale around zero.
* Not served by the daemon, offered anyway, the daemon's refusal shown
  with its reason: whether a probe (K-898), z-tilt (K-865) or an
  accelerometer (K-898) exists. When a mesh was measured is not served
  (K-897): the title says "measured —". A resonance result's time is the
  daemon's clock, not wall time (K-900).
* No Z nudge in the Probe panel (the hint names `force-move`): K-942. Hardware tests: hwtest 421
  (K-940, Sovol Zero, resonance) and hwtest 422 (K-941, Ender 3, eddy
  calibration, mesh, heater calibration).

### As built: stage 4

Stage 4 (K-913) is two commits, `tui:` the Monitor tab and `docs:` its
documentation. Code:
`crates/kiseki-tui/src/` `feed.rs` (the feed's thread and connection),
`monitor.rs` (what the tab keeps, `Mon`, and its six panels), `app.rs`
(the feed started when the tab is first shown, at most 400 records taken
per poll), `main.rs` (`--monitor-url`), `dump.rs` (screens);
`crates/kiseki-cli/src/` `tui.rs` (`ks tui` and `ks monitor` start
`ks-tui`), `monitor_cmd.rs` (`--plain` and `--record` only). The feed,
its limits and the panels are described in `docs/monitor.md` "Terminal
view".

* **Panels.** Queue health, Toolhead speed, Segment queues, Heaters,
  Links and clocks (host timing in it), Events: three columns at
  140 x 42 and 100 x 30, the Monitor tab needing 100 x 28 like the
  others. The set differs from 6.1: Heaters is added (the stream has
  them, and a heater's trace is the usual reason to look), and Host is
  folded into Links and clocks. Each panel's zoom is the larger chart or
  table of `ks monitor`'s views.
* **The feed.** Its own TCP connection and thread, never the session's
  socket; the address is `--monitor-url` (default the `--http` address,
  `none` turns it off), the credential the one uploads use
  (`--token-file`, `--token`, `KISEKI_TOKEN`), else the default
  password, as `ks monitor`, sent to that host in clear (said in the
  tab strip for another computer). Everything it holds is bounded by
  40 MiB, counted in bytes of what is held (parsed records included) plus
  the allocator's measured share; a message is at most 64 KiB and 2,048
  JSON containers, a snapshot at most its hello's devices, heaters and
  fans; an event's text is cut. A full channel stops the thread reading
  (back-pressure) rather than drop the backlog; live records over 200 a
  second are dropped and counted. No complete message for 10 s ends the
  connection at any byte rate. A refusal waits 30 s; a redirect is said,
  not followed.
* **What the display says.** Live (a record that adds data within 2 s,
  after the backlog), stale (dimmed, "STALE: no data for …" with the
  connection's state), connected with no snapshot yet, connecting with
  the last failure, refused with what to pass, no monitor configured
  with what to pass. The telemetry hello names no instance, so a
  reconnect continues the history only when its backlog holds a
  snapshot held at full rate with the same `seq` and line; otherwise the
  backlog replaces the history, a pause is released and Events says
  "feed reconnected: …, so the history held was cleared (it may have
  been another run)". A different hello or a `seq` that goes back is a
  new stream, said as such. A feed that is not the session's daemon
  (another address than `--http`, or another printer in its hello) is
  said on every panel with the printer the stop acts on; a recording is
  said as one and never reads live. Invalid values are counted and
  said, never drawn.
* **Launchers.** `ks monitor` on a terminal without `--plain` or
  `--record` starts `ks-tui --tab monitor --monitor-url URL` (with
  `--socket` when given); its own full-screen view (`monitor_tui.rs`)
  is gone. Without `ks-tui` of the same version, or without a session
  socket, it shows the plain summary with one line saying why. `ks tui` and `ks monitor` hand a `--token` to `ks-tui` as
  `KISEKI_TOKEN` in its environment, never on its command line;
  `ks tui` passes `--monitor-url` on.
* **Tests.** Fake monitor servers in virtual time over an in-memory
  pipe (well-behaved, slow and endless handshakes, silent and trickling
  feeds, a flood, garbage, a close mid-message, a wrong token, a
  redirect, 404 and 503; from the review: a trickle faster than the
  read poll, a flood of the largest messages let through against the
  byte budget, a backlog taken whole, the backlog cap with a drained
  channel, every failure's text without the credential, a silent server
  backed off, a restarted daemon with the same hello), the app on the
  tab (live, stale, reconnect without a reset, refused without the token
  on screen, not configured, another printer or a recording said), the
  tab in the footer and dispatch properties and the
  one-letter rule, every key on the tab sending nothing, the stop
  halting with the feed stalled (end to end), and the TCP connector
  against `ks-printer replay` (real time, bounded).
* Not in the stream: each device's load (K-984), an instance id in the
  telemetry hello (K-997). The stream has no snapshots while G28
  homes (K-677).

### As built: stage 5

Stage 5 (K-914) is two commits, `tui:` and `docs:`. Code:
`crates/kiseki-tui/src/` `theme.rs` (schemes, accents, depths, the
frame's last pass), `mouse.rs` (the hit map, the chip's click),
`settings.rs` (`tui.kdl`), `shell.rs`, `dashboard.rs`, `app.rs`,
`input.rs`, `main.rs`. The user's account is
`docs/user/08-terminal-interface.md`.

* **Sizes.** 5.2 as proposed: three columns from 140 x 32, two from
  100 x 28, one panel under a strip from 80 x 24 (the strip starts at
  the first name that lets the focused one show whole, `<` when names
  are left out), the compact view below it, which says what a tab of
  panels needs and that `6` and the stop work. Under 20 columns nothing
  is drawn (and the chip has no click target); under 40 the chip is
  ` STOP `. The pill is cut before the chip is.
* **Colour.** Every widget draws the 24-bit palette of the scheme
  (Graphite or Paper, the CSS's `:root` values, tested against
  `theme.css`) and accent through `Theme::c`; one pass at the end of the
  frame (`theme::finish`) makes text that reads under 4.5:1 where it is
  drawn readable (moved towards black or white just enough), then brings
  the frame to the depth: 256 (nearest xterm index 16 to 255, text the
  nearest index that keeps its contrast), 16 (a named colour per token,
  black or white text on a coloured background) or none, then swaps
  ASCII in when asked. Depth: `--colour`, else `NO_COLOR`, else the
  file, else detection (7). The HALTED label and pill, and a question's
  answer key, are white on `--estop` (text on `--fault` reads at under
  3:1); the stop note left of the chip is `--fault`.
* **Mouse.** Each frame records its targets (`Hits`): the chip, tabs,
  panels, strip names, footer keys, the log, an overlay. A press is
  resolved against the last drawn frame and against the frame as it
  would be drawn now; a different target drops it with a note. Clicks
  change only the view: a tab (as Alt-N), a panel's focus, a double
  click (0.4 s) zooms, footer keys that change only the view (Tab, `z`,
  Esc, `/`, `?`, `6` in the compact view, Enter on the Console tab with
  its line not focused, Esc of a field, popup, line or help), a dimmed
  key says it is off, the wheel scrolls the Console log
  three lines. A press with a question open withdraws it. The chip's
  click is taken on the input thread (`ChipSpot`, updated after each
  draw): a press and release on the chip is one click on it, two within
  1.5 s send the stop on the stop's line (the chip's own `StopKeys`
  chain, apart from the keys'; its notes come as `ToMain::Chip`, so the
  log names the cause of each stop: "STOP sent (the STOP chip clicked
  twice)"); a drag off the chip takes a click back. A press (not the
  wheel or motion) disarms a first Ctrl-\ as any key does; a key, a
  paste, another click or a moved chip disarms a first chip click. With
  the mouse off the input thread drops every mouse report. Capture is
  turned off by the terminal restore that runs on exit, panic and a
  dead input thread (`app::restore_to`, its bytes tested).
* **Input.** `tty.rs` reads the terminal (stdin) on a thread of its own,
  stamps each read with its arrival time, and decodes the bytes into
  crossterm's `Event`s as crossterm's reader does or better (keys with
  their modifiers in every form, `ESC O` with parameters as Konsole and
  old xterms send them, the CSI-u and modifyOtherKeys forms, SGR and
  rxvt mouse, focus, bracketed paste). The decoder keeps three
  invariants, written in its module text and each tested as a property
  over random byte streams: I1, a 0x1C byte outside a marked paste
  within its bound is a stop-key press in every state (`ESC 0x1C` is
  one press); I2, a paste ends at its end marker; one not ended 1 s
  after its start marker arrived, or longer than 1 MiB, is ignored
  whole (one log line) and its rest discarded up to its end marker or
  a 100 ms gap, a 0x1C in that rest still a stop press; I3, a sequence not recognised, of 64 bytes, or not
  ended 100 ms after its first byte is dropped whole, and its rest is
  discarded while it keeps coming without a 100 ms gap from the drop
  (control bytes in it are still keys), as are a `[` or `O` within
  0.2 s after an Esc key and what continues them. `ESC ESC` is the Esc
  key, and the second ESC starts afresh. The X10 mouse report (`ESC [ M`
  and three raw bytes) is dropped whole; a control byte ends it. A key
  with modifiers the TUI does not bind (Ctrl-Up, Super-h) does nothing
  (`input::classify`), never the bare key's action. A resize is seen by
  asking the terminal's size at each wait (at most every 25 ms). The
  armed stop shows on the STOP chip itself, in its cells, at every size
  (` ^\ AGAIN? ` after a Ctrl-\, `  AGAIN?   ` after a click, `AGAIN?`
  in the short chip), the hint beside it where there is room.
* **Settings.** `tui.kdl` keys: theme, accent, colour, ascii, mouse,
  graphics (read, not used yet), tab, monitor-window. Problems
  (unknown key with did-you-mean, bad value, a repeated key, a type
  annotation) name file, line and key in a banner and the Console log,
  the first 20, then a count; the rest is used. Only a regular file of
  at most 64 KiB is read, opened without blocking (`O_NONBLOCK`): a
  FIFO, a device or a directory is refused with what it is, so the
  read never holds up the start (and the stop, whose thread starts
  after it). `--settings FILE`; `--check-settings` prints each setting,
  its value and source, and exits 1 on problems. `ks tui` passes every
  `ks-tui` flag on (a test compares the two flag lists).
* **16 colours.** Two lines of one chart with the same named colour
  are drawn with different marks (braille, then bars, blocks, half
  blocks); the HALTED banner's row is the terminal's background, so its
  white-on-red label stands out.
* Not built: the `dashboard` and `preset` entries of 9 (K-1011); the
  wheel on panel lists and a row picked by click (K-1010).
* **Tests.** Every fixture screen on every tab and mode on a grid from
  1 x 1 to 200 x 60 and at each threshold, in nine looks (both schemes,
  four depths, ASCII): no panic, targets inside, pill and chip on the
  top row, colours of the depth only, no drawing character in ASCII;
  text contrast on drawn frames in both schemes, 24-bit and 256; a click
  on every target of every tab and mode equals its key or control and
  never sends; a click after the screen changed dropped; a click never
  answers; a resize keeps a question, a field and an operation; every
  tab usable at 80 x 24; the chip's two clicks, one click alone, a drag
  off it, `--no-mouse` and the keys beside the mouse end to end on the
  simulator daemon; the keys' and the chip's rules against models under
  random traffic; the byte decoder (every Ctrl-\ form, the marked paste,
  unfinished sequences, X10, random bytes, a pipe through the input
  thread); the terminal restore's bytes; settings parsing, precedence
  and the bounded read.

### As built: stage 6

- **Where**: the bed mesh's heat map (basic and zoomed, the picked
  point outlined in pixels), the zoomed Temperatures chart and the
  zoomed resonance plot (Input shaper) as images over the cells their
  cell forms are drawn in; labels and axes stay cells. A chart's plot
  area is found in the drawn buffer (the axes' corner, or the X axis
  when there is no Y axis). Not built: the G-code thumbnail (K-894
  serves none yet), the Monitor tab's charts (not in 8.1).
- **Not `ratatui-image`** (differs from 8.2): its picker reads stdin
  itself and every `Picker` constructor runs `tmux set -p
  allow-passthrough on` inside tmux; detection had to be ours anyway
  (answers through `tty.rs`). The encoders are ours (`gfx.rs`, about
  300 lines): Sixel with our own palette (no quantiser: the pictures are
  palette pictures; the ramp shortened to the terminal's colour
  registers), kitty RGB zlib-compressed in 4096-byte chunks with
  direct placement (`C=1`, `q=2`, the old image deleted first), iTerm2
  PNG; zlib and CRC from `flate2` (already in the tree, MIT or
  Apache-2.0). No new crate. Lines are 1 to 4 pixels wide, not
  anti-aliased.
- **Detection** (8.3, as decided; `--graphics auto|on|off` plus
  `sixel|kitty|iterm2` forcing a protocol, which asks only the cell
  size): the queries (kitty `a=q`, XTSMGRAPHICS colour registers,
  `CSI 16 t`, XTVERSION, DA1 last) are written once after raw mode is
  on; nothing waits: cells until DA1's answer or 500 ms. Choice: kitty
  if it answered OK; Sixel if DA1 has 4, a cell size is known (`CSI 6`
  or the window size over the cell count) and there are 16 or more
  registers; iTerm2 if XTVERSION names iTerm2 or WezTerm; else cells.
  tmux: `TMUX`, `TERM` starting `tmux` or `TERM_PROGRAM=tmux`; screen:
  `STY`.
- **Decoder** (`tty.rs`): control strings (APC, DCS, OSC, SOS, PM)
  end at ST or BEL, are bounded at 512 bytes and 200 ms from the
  opener (not moved by later bytes; I3), and a control byte inside one
  is its key (0x1C a stop press, I1), the rest discarded for at most
  200 ms after the drop. A dropped CSI's or SS3's rest is bounded by its
  bytes instead, not by time: its final byte, any ESC, a byte from 0x80
  or 64 bytes end it (so a paste start marker or a mouse report that
  trickles in is still one). An ESC inside a string or a discarded rest
  ends it and starts afresh (I4): `ESC \` is the terminator, anything
  else is what it begins (a paste, a CSI-u Ctrl-\, a mouse report, an
  Alt key). An ignored paste's rest ends at its end marker or 100 ms
  after its last paste byte; whole SGR mouse reports in it are dropped
  and are no paste bytes. The CSI answers (`?...c`, `?...S`, `6;h;w t`,
  `4;h;w t`) and the kitty and XTVERSION strings are reported beside
  the events (`Side::Reply`), never seen by the stop. While answers are
  expected (500 ms), an ESC alone at a read's end waits for its rest.
  An `ESC 0x1C` (one stop press) discards what follows it as a rest.
  `ESC P`, `ESC ]`, `ESC _` alone are dropped (were Alt keys).
- **Drawing**: images are placed after the frame, only inside the
  content area and clear of overlays (help, popup, console line), never
  on a stale panel; their cells are `CellDiffOption::Skip`; each is
  written with the cursor saved and restored. A change in the set of
  (image, area) or the size clears the screen (kitty: `a=d,d=A`) and
  draws it whole; leaving writes `CSI 2 J` (and the kitty delete when
  kitty was used) before the main screen comes back, on quit, panic of
  the main thread and SIGTERM alike. Encoding on the UI thread, at most
  1.5 Mpixel (Sixel; kitty and iTerm2 halve the resolution until under
  0.75 Mpixel and let the terminal scale) and 1 MiB out, once a second
  per image at most. Pictures go through a second, non-blocking open of
  the terminal (`/proc/self/fd/1`, else `/dev/tty`) in 16 KiB chunks;
  a frame's pictures not taken within 500 ms in all turn graphics off
  for the run (one log line), and a cut picture is ended with ST before
  the next bytes. Text frames are written blocking as before: a
  terminal that takes nothing stalls the UI thread (not the input
  thread, which writes nothing, nor the stop). SIGTERM and SIGHUP end
  the process within 1 s even then: a watchdog thread writes the
  restore without blocking and exits (code 130). Every way out writes
  ST before the restore.
- **Fix round** (review of stage 6): the cell size prefers the kernel's
  `TIOCGWINSZ` pixels (read on every frame, so a font change is
  followed), then the answer, then 10 x 20 for a forced protocol,
  clamped to 4 to 64 px a side; pictures stay inside their area (Sixel:
  whole bands, the last row left in cells). Sixel uses at most the
  reported registers (16 when unknown), other colours mapped to the
  nearest kept. kitty's delete is wrapped for tmux. On `auto`, a `TERM`
  of `linux`, `dumb`, a VT100, VT220 or VT52 type, or none, is not
  asked. The heat map is shaded bilinearly between sample centres
  (never across an invalid sample, which keeps the fault colour), each
  sample marked; the zoomed Temperatures picture carries ticks at the
  Y labels' rows and the X axis's ends. `ks-tui`'s backend never asks
  the terminal for the cursor position: ratatui's `Terminal::clear`
  (on a change of pictures and on Ctrl-L) asked, and crossterm read the
  answer from stdin on the main thread for up to 2 s, taking bytes (a
  Ctrl-\ among them) from the input thread; found in the fix round's
  live run, present on `main` for Ctrl-L.

## 14. Where older text disagrees

- `docs/user/06-running-kiseki.md` "The TUI": "There is no single-key
  emergency stop: type `estop`". True until stage 0 lands; stage 0
  rewrites that section.
- `docs/monitor.md` (terminal client row): the full-screen view lives in
  `kiseki-cli`; stage 4 moves it (a pointer to this proposal is added
  there now).
- The web page's Machine panel does not ask before Recover
  (`MachinePanel.svelte`, `RECOVER.asks: null`); U3 has the TUI ask.
  The web is not changed by this proposal.
- The mock-ups ask "Turn all heaters off? The print is running" and
  offer it while printing; the daemon takes "all heaters off" only while
  idle (`controls.ts` `allOffBlocked`, user decision 2026-12-07), so the
  TUI disables it with that reason while printing.
- The mock-ups' accents (amber, rose) and a few border values differ
  from `theme.css`; the TUI follows `theme.css`.

## 15. Not proposed

A layout editor, user-made tabs, per-user layouts on the daemon (K-891);
mouse actions on the machine other than the stop; key rebinding (the
stop key is not configurable); the kitty keyboard protocol; a settings
screen or a program that writes `tui.kdl`; file upload from a picker; a
G-code viewer; a camera panel; thumbnails before K-894; remote use over
TCP (K-691); any daemon change.

## 16. Decisions

### 16.1 PROPOSED by this document (the user's word changes any of them)

Shared code as a lib target in `kiseki-cli` (3.1); ratatui 0.30 in stage
0 (3.2); the stop on its own thread and connection (4.3); the 1.5 s
window, what disarms, a repeat counts as a press, no kitty keyboard
protocol, the NOT-sent and no-answer notes (4.1, 4.2); stay up and
reconnect when the session drops (10); one question at a time owning the
keyboard, `y`/`n` as the answer keys, any other key withdraws (6.3);
the tab arrangement (6.1); the settings file's place, format and
read-only use (9); graphics off inside tmux unless asked (built: section 13, stage 6, without `ratatui-image`), no libchafa
(8); the screens example for reviewers (11); a graphics stage of its
own (6).

Stage 6's fix round (as built, section 13 "As built: stage 6"):

- An ESC always starts afresh (I4), outside a marked paste and an
  ignored paste's rest, where ESC is text and only the end marker or
  100 ms without paste bytes ends it.
- Alt-], Alt-_, Alt-^, Alt-Shift-P and Alt-Shift-X are no keys (they
  open a control string); what follows them for up to 400 ms is read
  as that string and its rest, unless it starts with ESC.
- A slow terminal: pictures are written without blocking and give up
  after 500 ms (graphics off for the run); text frames still block.
  SIGTERM and SIGHUP end the process within 1 s regardless.
- A dropped string's rest is discarded for at most 200 ms after the
  drop, however steadily it keeps coming; what comes later is read as
  typed. A dropped CSI's or SS3's rest is bounded by its bytes (final
  byte, ESC, 64 bytes) and a 100 ms gap, not by time: bounding it by
  time too turned a paste start marker trickling in at 60 ms a byte
  into typed keys. Before, every rest was discarded for as long as its
  bytes came less than 100 ms apart.

Stage 2's fix rounds (as built, section 13 "As built: stage 2"):

- Enter's run and the opening key's run end only after 1 s of quiet for
  that key or by a real edit (an inserted or deleted character), never
  by another key (coordinator's ruling on the delta review's finding 1;
  the fix round had any other key end them). Alternative: any key ends
  a run (fluent, but Enter alternated with a harmless key acts each
  time). Exact presses need the kitty protocol's release events (K-930).
- A search edit picks its first match when the picked file is not among
  the matches (the match is drawn highlighted as typed; Enter closes
  the search without printing). Alternative: nothing picked until ↑↓.
- An upload is "connecting" at 0 % until its first byte is handed to
  the socket; `x` before then says nothing was sent.
- Temperatures picks by row, not by name: its `t` field carries the
  heater's name, so a typed target goes to the heater named.
- Long names are cut at their end, not in the middle.
- Open (K-939): the console line's held Enter after Ctrl-R, an
  abandoned upload landing after a new one of the same name, a file
  growing while sent, the upload path opened on the UI thread,
  `--token-file` with loose permissions.

Stage 3 (as built, section 13 "As built: stage 3"):

- One long operation at a time in the TUI, aborted with `x` in its
  panel or Ctrl-C from any tab and any mode, without a question
  (stopping); another client's asks first. A console line running
  keeps Ctrl-C. An abort that halts the machine says so on its label.
- Asked: mesh measure, level Z, resonance measure, apply a shaper,
  eddy start and accept, heater calibrate. Not asked: clear the mesh,
  resonance check, home, the eddy session's abort.
- An ended operation stays in its panel until the next; on other tabs
  its line shows for 10 s.
- Fix round (review findings 1-8, coordinator's rulings): three
  heuristics were removed. (1) "A progress line after an operation's
  answer is still its own for 3 s" is replaced by the connection's order:
  a line after our answer is another client's. (2) "A failed answer just
  before a halt is counted as the halt" is replaced by the answer's own
  code and text, the halt shown beside it from the state. (3) "aborted"
  read from the text containing "abort" is replaced by the error code
  (`cancelled`) only; the daemon answers `refused` to a heater
  calibration or resonance aborted mid-run (K-945), which therefore
  reads "failed" with the daemon's text "… aborted …". Another client's
  operation ends "ended (result not known here)", never done; the API
  lacks a run id (K-944).
- Final round (delta review): one abort per operation, and the key run
  that aborted ours acts on nothing after it; the 1 s resend only for an
  abort still unanswered. A connection lost while ours runs leaves it
  "connection lost during WHAT: it may still be running on the printer"
  (not ended); after the reconnect its abort asks at once ("abort
  whatever calibration is running? it may be another client's"), and the
  state or a progress line showing it running reads "running (started
  here before the connection dropped; result not known here)". The quit
  question names what keeps running (the heater stays on; the toolhead
  keeps moving or shaking).
- Keys: Heater models calibrate is `t` (Bed mesh keeps `h` home all);
  Probe set-Z is `s` and the session's end `d` (Input shaper keeps `a`
  apply, every panel `x` abort). Within a tab no letter means two
  machine actions (a test over every tab's panels; the stage 1 and 2
  exceptions, Dashboard `r`/`c` and Machine `e`, are K-946).
- A mesh over 100 points a side is cropped, not sampled.

Stage 4 (as built, section 13 "As built: stage 4"):

- The Monitor feed's address defaults to the `--http` address (one
  daemon address for uploads and the feed); `--monitor-url none` turns
  the feed off. Alternative: `kiseki_api::DEFAULT_ADDR` always (3.6).
- With no token given, the feed sends the default password, as
  `ks monitor` does (the daemon listens on every address and wants one).
- The window starts at 60 s (steps 10 s, 30 s, 60 s, 2 min, 5 min,
  30 min); the request asks for 60 s of backlog at full rate, then one
  snapshot a second.
- Data is live only while a record that adds data came within 2 s after
  the backlog (the feed sends 20 a second); the connection is made again
  after 10 s without a complete message, whatever the byte rate.
- Everything the feed holds: 40 MiB (history 20 MiB, a reconnect's
  backlog 6 MiB, events 4 MiB, channel 2 MiB, the message in flight
  2 MiB, the allocator's share 6 MiB); a message 64 KiB. A full channel
  stops the reading (back-pressure); live records over 200 a second are
  dropped.
- A reconnect continues the history only on a snapshot in common (same
  `seq`, same line); otherwise the backlog replaces it, said in Events.
  Alternative: keep the old history behind a break.
- A feed that is not the session's daemon, or a recording, is said on
  every Monitor panel with what the stop acts on; the session and its
  stop stay (no monitor-only mode).
- `ks monitor` on a terminal without `ks-tui` of its version or a
  session socket shows the plain summary and says why.
- The panel set: Heaters added, Host folded into Links and clocks (6.1
  listed Queue health, Segment queues, Toolhead speed, Links and clocks,
  Host, Events).
- `ks monitor` on a terminal starts `ks-tui` (3.5); a token is handed
  over in the environment, not on `ks-tui`'s command line.

Stage 5 (as built, section 13 "As built: stage 5"):

- **The STOP chip takes two clicks** (coordinator's ruling in the
  review of stage 5, for the user to keep or reverse; it replaced "one
  click sends at once"): a press and release on the chip arms it (the
  chip reads `AGAIN?`), a second one within 1.5 s
  sends the stop at once on the stop line, and each further click
  within 1.5 s of the one before sends again, as the keys do. Anything
  else between (a key, a paste, a click elsewhere, a resize that moves
  the chip) disarms, and the window passing does. The chip and the keys
  arm apart: one Ctrl-\ and one click never stop. Why: a click that
  only brings the terminal window to the front can land on the chip,
  and one click would then end a print. Unmarked pasted text holding
  two click reports at the chip stops the machine as two clicks would
  (bracketed paste prevents it in terminals that mark pastes).
- A mouse press disarms a first Ctrl-\ (4.1); the wheel and motion do
  not. With `--no-mouse` no mouse report does anything, so a click no
  longer disarms a first Ctrl-\ there.
- The input bytes are read and decoded by `ks-tui` (`tty.rs`), not by
  crossterm's reader, so that an escape sequence that never ends cannot
  hold back a Ctrl-\ (coordinator's rulings in the last review of stage
  5): 0x1C is a stop press in every state outside a marked paste; a
  paste ends at its end marker, and one past 1 s or 1 MiB is ignored
  with its rest (only its 0x1C bytes after the bound act, as stop
  presses); a sequence not recognised, of
  64 bytes or not ended in 100 ms is dropped with its rest, never typed
  in pieces. A sequence form of Ctrl-\ cut by a pause over 100 ms is
  lost.
- A key with modifiers no binding uses does nothing (Shift-Up never
  becomes Up). The armed stop is shown on the chip's own text.
- Clicks change only the view: footer keys that act on the printer are
  not clickable, a click never answers a question and withdraws an open
  one; the wheel scrolls only the Console log (K-1010).
- Sizes: nothing drawn under 20 columns; the chip shortened under 40;
  one panel at a time from 80 x 24.
- Text under 4.5:1 where drawn is darkened or lightened just enough;
  HALTED (label and pill) and a question's `y` are white on `--estop`.
- Settings precedence: flag, then `NO_COLOR` (colour only), then the
  file, then detection or the default. A setting in error is left out,
  the rest used. No setting touches the stop.

### 16.2 OPEN

- The Monitor tab's feed is TCP while the session is the Unix socket.
  On a daemon started with `--no-listen` the tab says the connection
  failed and that the feed is on the TCP port; on a non-loopback `--listen` (the default since K-938; `ks
  monitor` then sends the default password when given no token) it gets
  `401` and says
  "401: the daemon refused the token or password: start ks-tui with
  --token-file FILE (or KISEKI_TOKEN)" (as built). The rest of the TUI works in both.
  Serving the feed over the Unix socket would remove both cases; not
  designed here (decision 6).

### 16.3 Decisions needed from the user

1. **Where the shared client code goes.** Options: a lib target in
   `kiseki-cli` / a new crate `kiseki-client`. Recommend: lib target;
   the console needs nearly the whole crate, so a new crate moves 8,000
   lines for a name.
2. **When to move to ratatui 0.30.** Options: stage 0 / stage 6 (only
   when graphics need it). Recommend: stage 0; nothing touched breaks,
   and no TUI code is written against 0.29 first.
3. **The stop on its own thread and Unix connection.** Options: own
   thread and connection / the session connection through the console
   runner. Recommend: own; the runner blocks in `upload` and in the
   hello wait, and the stop must not.
4. **A lost connection.** Options: stay up and reconnect every second,
   nothing typed meanwhile sent later / exit with code 3 as today's TUI.
   Recommend: stay; a stop pressed then must be able to say NOT sent,
   and a daemon restart should not end the session.
5. **A mouse click on the STOP chip.** Options: one click (press and
   release on the chip) sends at once / the same double rule as the
   key. Recommend: one click, as the web; a click on a small labelled
   target is deliberate, and dragging off before release takes it back.
6. **The Monitor tab and tokens (K-691).** Options: `--monitor-url`
   and `--token` with the 401 said in the tab, K-691 stays in the
   backlog / pull K-691 into this plan / design the feed over the Unix
   socket. Recommend: the flags; K-691 is the remote-use feature and the
   TUI gains from it later without change.
7. **Graphics default.** Options: `auto` everywhere / `auto` but cells
   inside tmux unless `graphics on` / off unless asked. Recommend: the
   second; the crate changes tmux's pane option when it detects inside
   tmux.
8. **Settings file.** Options: `~/.config/kiseki/tui.kdl` read-only,
   errors fall back to defaults / the same, refusing to start on an
   error / JSON or TOML. Recommend: KDL read-only with fallback; KDL is
   the repo's config language, and a typo must not keep the stop off
   screen.
