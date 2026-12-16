# TUI redesign: `ks-tui`, a standalone terminal front end

Status: **design; direction accepted by the user (2026-12-16), nothing
built.** Section 2 lists what the user decided; everything else marked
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
| U8 | The plan's design otherwise: shell on every screen; seven tabs on keys 1 to 7 (Dashboard, Tune, Files, Calibrate, Monitor, Console, Machine); `z` zooms a panel to its advanced form; `:` opens the console line with completion as a popup; disabled controls shown with the reason; 24-bit colour from the web palette with 256/16-colour and `NO_COLOR` fallbacks; braille charts and a half-block heat map as the cell renderings. |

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
  [--token-file F] [--socket SOCK]`. Without `ks-tui`: the same error,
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
       [--monitor-url [ws://]HOST:PORT[/PATH]] [--token-file FILE]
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
| first Ctrl-\ | arms. The top bar shows **"press Ctrl-\ again to stop"** in the stop's colour, left of the STOP chip, for the window. Nothing is sent. |
| second Ctrl-\ within **1.5 s** of the first | sends one `estop` at once on the stop line; the top bar shows "STOP sent HH:MM:SS" until the answer. |
| each further Ctrl-\ within 1.5 s of the previous one | another `estop`: every press after the first in a chain is its own request, as each press of the web's stop is (`App.estop`). |
| any other key, a paste or a mouse click between two presses | disarms (the key itself then does what it does). Mouse motion, the wheel and a resize do not disarm. |
| the window passes | disarms; the hint goes. |
| stop line down (not connected, or no hello yet) | the second press sends nothing, never later. The banner shows in red **"STOP NOT SENT: no connection to the daemon"** for 10 s and the Console log keeps the line. The STOP chip shows "STOP (no link)" while the line is down. |
| the write fails | as "down": NOT sent. |
| answer `halted: true` / `pending: true` | "STOP sent: halted" / "STOP sent: halts when bring-up ends"; the halted banner follows from the state. |
| answered with an error | the error, in red, in the banner. |
| no answer in 2 s | "STOP sent, no answer in 2 s" in red; nothing is resent. |
| typed `estop` on the console line | unchanged: an immediate word on the session connection. |
| a stop is sent | every open question is withdrawn (section 6.3). Text in an open field stays. |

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
  and the STOP chip with the mouse (stage 5).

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
directly. A mouse click on the STOP chip (stage 5) is decided in the
same thread against the chip's cells, which the main thread publishes
after each draw (`Arc<Mutex<Option<Rect>>>`).

## 5. The shell

### 5.1 Rows

| row | content |
|---|---|
| 0, top bar | ` KISEKI ` (accent fill) · printer name · state pill (`idle`, `printing 42% · 1h 03m left`, `paused`, `HALTED`, `connecting`, `no device`, `config error`, `shutdown`, `no connection`) · a chip per heater `hotend 215/215` in its heater colour · `devices 3/3` · stop hint or note (section 4) · **STOP chip** right-aligned (` STOP ^\^\ `, white bold on the stop colour). When the width runs out, dropped in this order: devices, heater chips beyond the first two, the printer name (cut to 12), the target part of the chips. The pill and the STOP chip are never dropped. |
| 1, tabs | `1 Dashboard  2 Tune  3 Files  4 Calibrate  5 Monitor  6 Console  7 Machine`, the active tab in the accent; short names below 100 columns (`Dash Tune Files Calib Mon Cons Mach`). Only built tabs are shown; numbers never change. |
| banner (0 to 2 rows) | red while halted: `HALTED <machine.reason or summary> · r recover…`; amber while the session is down; red for 10 s after a stop was NOT sent. Shown on every tab. |
| content | the tab's panels (5.2). |
| `:` line (when open) | the console line, its completion popup above it (section 6.5). |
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
| `:` | open the console line (any tab) |
| `?` | the key reference |
| `q` | leave (changes nothing on the printer, as `quit`) |
| PgUp, PgDn, Home, End | scroll the focused panel's list or log |
| Ctrl-C | while a console line runs: abort it (`machine.abort`), as today; otherwise clears the line |
| Ctrl-L | redraw |

Panel keys are single letters shown in the footer; no panel may use a
global key (a test checks every panel's table). On the Console tab the
console line has the focus and takes every printable key; Esc leaves it
(then 1 to 7 work), `:` or Enter returns to it.

## 6. Tabs and panels

### 6.1 Tabs (PROPOSED arrangement; three-column order left to right)

| tab | panels |
|---|---|
| 1 Dashboard | Job, Temperatures, Toolhead / Live tune, Objects (only while the job has objects) / Console (short), Machine (summary). The settings file chooses the set (section 9). |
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

### 6.5 The `:` line and completion

`:` opens the console line on any tab (the editor of `editor.rs` with
its history file). Enter runs the line exactly as the console does (the
same runner; immediate words go at once while a line runs); Esc closes
it with the text kept. Tab shows the candidates (`Action::Candidates`)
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
| panic | the terminal restored (`term::restore_on_panic`), mouse capture off |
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
--sim` with the representative configs is each stage's acceptance.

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
| 4 | K-913 | Monitor tab: `monitor_tui.rs` views as panels, the feed reader shared, `--monitor-url`/`--token-file`; `ks monitor` on a terminal launches `ks-tui --tab monitor`; `monitor_tui.rs` leaves `kiseki-cli`; `docs/monitor.md` | kiseki-tui, kiseki-cli | ~1,200 |
| 5 | K-914 | 80x24 single-panel and compact layouts; 256, 16 and no colour; light theme, accents; mouse (focus, tabs, wheel, the STOP chip click); `tui.kdl`; user guide chapter for the TUI | kiseki-tui | ~2,500 |
| 6 | K-915 | graphics: `ratatui-image` without chafa, detection rules of 8.3, mesh, PSD and zoomed chart images, `--graphics` | kiseki-tui | ~1,000 |

Stage 0's part (a) is a cross-cutting change to a crate other branches
touch: it lands first, alone (`AGENTS.md`, "Branches and landing").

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
read-only use (9); graphics off inside tmux unless asked, no libchafa
(8); the screens example for reviewers (11); a graphics stage of its
own (6).

### 16.2 OPEN

- The Monitor tab's feed is TCP while the session is the Unix socket.
  On a daemon started with `--no-listen` the tab says the feed needs the
  TCP port; on a non-loopback `--listen` it gets `401` and says
  "the daemon needs an API token: start ks-tui with --token-file FILE"
  (the text `monitor_cmd::why` has). The rest of the TUI works in both.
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
   and `--token-file` with the 401 said in the tab, K-691 stays in the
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
