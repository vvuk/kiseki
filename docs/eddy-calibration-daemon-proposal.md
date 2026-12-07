# Eddy-probe calibration through the daemon (PROPOSAL, ksk-ih46)

Status: user decisions of 2026-12-02 taken (section 13); slice 1 built on
the simulator (section 14, ksk-ffhm), NOT run on hardware; slice 2 (web
page `#/calibration`, ksk-z7rn) built against the simulator (section 15),
NOT run on hardware. Rows in `docs/decisions.md` ("Eddy calibration through the
daemon").

**PARTLY SUPERSEDED 2026-12-02 (user decision, ksk-nbu7; section 16):**
the jog is replaced by the general `machine.force_move` (no budget, no
per-move limit, no direction check); `eddy.jog`, `eddy.reset-jog`, the
jog budget (`max-descent`), the session's jog count, the stale-jog rule
(section 4) and the error code `stale` are gone; the web page (sections
9 and 15) is replaced by a three-step page. Text below that describes
them is history; section 16 says what is built now. Builds on [daemon-proposal.md](daemon-proposal.md) (sections
2 to 4, 12, 14, 16) and [eddy-probe.md](eddy-probe.md) ("Calibration",
"Z homing", "User procedure").

## 1. What it is and is not

**Is:** the existing machine-layer calibration (`Machine::eddy_probe_status`,
`eddy_probe_calibrate_start|accept|abort`, `eddy_probe_jog`,
`eddy_probe_jog_reset`; `crates/kiseki-machine/src/eddy_probe.rs`) made
reachable through `kiseki-daemon` as typed API methods, a `kiseki-cli
--daemon eddy ...` client and a web page, so the long-lived daemon owns
the session and a client ending no longer releases the motors.

**Is not:** a change to the jog bounds (5 mm per jog, `max-descent`,
2 mm/s), the sweep, the fit or the file format; G-code for calibration
(section 3.4); a general answer to Z dropping on release (ksk-p09v,
section 8); temperature compensation; rapid scanning; a wire change (none
is needed: every call is host-side over existing endpoints).

## 2. Findings in the current code that shape the design

| # | finding | where | consequence |
|---|---|---|---|
| F1 | The loaded calibration is part of `PrinterConfig` (`EddyProbeConfig::calibration`, read by `load_calibration` at config load). After `accept` writes the file, the daemon's held config still has the old (or no) map, so the next `config.reload` (or SIGHUP) sees a **changed** config and ends the session as a reconnect: motors released, Z drops, homing lost | `kiseki-config/src/eddy_probe.rs` 1357; `kiseki-daemon/src/core.rs` `same_config` | after a successful accept the daemon must put the new map into its held config (section 6) |
| F2 | `accept` already puts the new map in force in the running `Machine` (`pr.map = Some(map)`): `home z` works at once, no reload needed | `eddy_probe.rs` `eddy_probe_sweep` | nothing to add for "use the new calibration" |
| F3 | A fault (`fault_lost`: estop, abort, link loss) closes the session; `disable()` and `shutdown()` do not (the session survives a disable; jogs are then refused by `require_ready`, and allowed again after `enable` with Z unhomed) | `machine.rs` 3828, 1635, 2630 | the daemon reads the machine's session flag; it never keeps its own copy as truth |
| F4 | The jog budget lives in the `Machine` value: it survives faults and `abort`, but a new `Machine` (`session.reconnect`, changed `config.reload`, daemon restart) starts at zero | `EddyProbeRt::jog` | in the daemon the budget is "since Z was homed **in this session**"; OPEN row, left to ksk-p09v (section 8) |
| F5 | The machine does not refuse X/Y moves while a session is open. `accept` sweeps Z at the **current** X/Y: an X/Y move between `start` and `accept` calibrates at the wrong point, possibly with no metal under the coil | `eddy_probe.rs` `eddy_probe_cal_begin`, sweep | refuse it (decision 4) |
| F6 | Doc comment on `Machine::eddy_probe_jog` says "at most 1 mm per call"; the code's `MAX_JOG_MM` is 5 mm (user decision 2026-12-01). Messages name `eddy-probe-calibrate` (doubled prefix) | `machine.rs` 2525, `eddy_probe.rs` | fix in slice 1 (comment and text only) |
| F7 | `kiseki-daemon --sim` already redirects the calibration file to `$TMPDIR/kiseki-sim-<file>` and uses the simulator's model calibration, as the CLI does | `kiseki-daemon/src/main.rs` 174-205 | nothing new for the simulator path |
| F8 | `accept` holds the machine lock for the whole sweep (about 52 moves plus 51 x 150 ms of settle and sampling: estimated 12 to 15 s on the Ender 3 defaults, unmeasured). `estop` sets the abort flag before locking; the sweep checks it at every move and `abort_point` | `eddy_probe_sweep` | estop ends the sweep within one point (section 5) |

## 3. API (slice 1)

### 3.1 Methods

Namespace `eddy` (one probe per config, so no name parameter). All are
**queued** (they run on the command thread): `status` reads the device
(100 ms sample, `eddy_probe_stats`), and `abort`/`reset-jog` take the
machine lock, which a sweep holds for seconds, so none is bounded enough
to be immediate.

| method | params | result | machine call |
|---|---|---|---|
| `eddy.status` | none | `EddyStatus`: name, chip ids or why not, calibration summary (range mm, Hz, points, RMS, largest residual) or why none, session, budget, reading, poll stats | `eddy_probe_status` |
| `eddy.start` | none | `{session, jogs: 0, reading}` | `eddy_probe_calibrate_start` (after X/Y homed) |
| `eddy.jog` | `{mm, session, jogs}` | `{jogs, reading, budget}` | `eddy_probe_jog(mm)` |
| `eddy.accept` | `{session, jogs}` | `{report}`: points, range, RMS, largest residual, warnings, file | `eddy_probe_calibrate_accept_with(progress)` (new, see 3.3) |
| `eddy.abort` | none | `{was_open}` | `eddy_probe_calibrate_abort` |
| `eddy.reset-jog` | `{confirm: "nozzle-clear"}` | `{down, up}` it had used | `eddy_probe_jog_reset` |

`session` is a random `u64` the daemon makes at `start`; `jogs` counts
successful **and failed** jogs of that session (a jog that faults half way
still counted in the machine's budget). Both are in the state document.

`eddy.accept` carries the same pair so an accept sent from a page that has
not seen the last jog's reading is refused: Z = 0 must be the position the
user looked at.

### 3.2 Error codes

Existing closed set, plus **one new code `stale`** (additive; `API_VERSION`
stays 0, unknown codes are already allowed for in clients):

| machine refusal / situation | code |
|---|---|
| no eddy probe in the config; probe not ready (chip ids); X/Y not homed; directory not writable; jog out of bounds (size, budget down/net-up/total-up, above homed top); no session; `require_ready` | `refused` (message from the machine, unchanged) |
| `session`/`jogs` do not match the current session (duplicate, retry, a second page behind) | `stale` |
| jog or accept arrives with anything running or waiting in the queue | `busy` |
| a move/measure faults (bus error, abort, estop, link loss) | `fault` |
| sweep or fit fails (amplitude-high, errors, RMS, monotonic, range, write) | `fault` when the machine faulted, else `refused` with the fit message; the file is not written (unchanged machine behaviour) |
| not allowed in this daemon state (printing, faulted, latched, no session) | `state` |
| `reset-jog` without the confirm string | `bad-request` |

### 3.3 Machine-layer additions (no behaviour change to bounds)

1. `eddy_probe_calibrate_accept_with(&mut dyn FnMut(&SweepEvent))`, the
   existing accept with a callback per point (as `bed_mesh_calibrate`
   does): `SweepEvent { index, total, z, freq }`. `accept()` calls it with
   a no-op.
2. `eddy_probe_session(&self) -> Option<EddyProbeSessionInfo>`: session
   open, `z_known`, budget, max-descent. In-memory, no device read, takes
   the inner lock briefly; the publisher reads it with `try_lock` as it does
   the rest of `machine` (`machine_age_s` grows during a sweep).
3. Refuse X/Y motion while a session is open (decision 4, F5).
4. F6 text fixes.

### 3.4 No G-code

Not exposed as G-code (DECIDED 2026-12-02, decision 1). A console line cannot carry the
`session`/`jogs` pair, so the stale-jog rule (section 4) would not hold;
a G-code file or macro could jog blind with nobody watching; and the job
runner would refuse it anyway. The CLI's interactive `machine` commands
stay as they are (direct, no daemon).

## 4. Stale and duplicated jogs

Rule (DECIDED 2026-12-02, decision 2): **a jog runs at most once, and only if it is the next
action the user saw.**

| check | where | catches |
|---|---|---|
| `session` equals the open session and `jogs` equals the session's jog count | intake (early answer) **and** again on the command thread just before `eddy_probe_jog` | double click (second carries the same `jogs`), retry after a WebSocket reconnect (the first ran: count moved; it did not: runs once), a second tab or client acting on an old view, a jog after `abort`/fault/new session |
| nothing running and nothing queued at intake | intake | a jog that would sit behind a homing or a status call and run seconds later |
| at most 1 s between intake and the call on the command thread, else `stale` | command thread | the remaining case: the queue was empty but the thread was slow to take it |
| `eddy.reset-jog` carries the same view (`session`/`jogs`, both absent with no session open) and the budget `down`/`up` it resets, under all of the above; the budget is compared with the machine's on the command thread (and at intake when the machine lock is free); a reset counts in the jog count (DECIDED 2026-12-02, review of slice 1) | intake and command thread | a reset queued behind a jog its sender never saw, a duplicated or delayed reset after further descent |
| clients never retry `eddy.jog`, `eddy.accept` or `eddy.reset-jog` automatically; after a lost connection the page re-subscribes to the objects and the user presses again | `kiseki-cli`, web | |

Why it is sufficient: the command thread is the only caller of the
machine and runs one command at a time, so the count check and the jog are
atomic with respect to every other jog; any request built from a view
older than the last jog (in any client) carries a smaller count and is
refused; and the empty-queue plus 1 s rule bounds the delay between the
user's press and the motion to the command thread's pickup. What it does
not catch: a user pressing twice **on purpose** after seeing the first
reading (that is two intended jogs; the budget bounds it, as in the CLI).

## 5. Session state, clients, the sweep

### 5.1 State document

New optional `eddy` object in `StateDoc` (only when the config has an eddy
probe):

| field | meaning |
|---|---|
| `calibrated` | a map in force, its range, RMS, largest residual (or why not) |
| `session` | `null`, or `{id, jogs, started_by, step}`; `step` one of `open`, `sweeping` |
| `budget` | down, up, max-descent (also with no session: it counts since Z was homed) |
| `last_reading` | from the last `start`/`jog`/`status`: freq, std, samples, errors, far, height or `uncalibrated`/`below`/`above`, age |
| `sweep` | while sweeping: `{index, total, z}` |
| `last_result` | the last accept's report or refusal reason, until the next `start` |

Published at the state topic's rate and at once on every session change.
(the `state` topic is retired; the `calibration.eddy` and `probes.*`
objects carry these at the object model's rate, api-object-model-proposal.md section 9)
Progress during the sweep comes from the callback (3.3), copied into the
publisher's state, not from a machine read (the lock is held).

### 5.2 Several clients

Any client may act on the session (DECIDED 2026-12-02, decision 3): the stale rule
makes concurrent views safe, and on a local tool a second page is usually
the same user. `started_by` (connection label) is shown so a page knows the
session is not its own. Every eddy result is also echoed on the `event`
topic.

### 5.3 The client goes away

The session stays open; nothing moves without a request, the motors keep
holding (the daemon still owns the devices, so no host-loss release). A
page that comes back reads the state document and continues. No timeout
(DECIDED, decision 5): closing the session by timer gains nothing (Z stays
unhomed and held either way) and would surprise a user who walked away.

### 5.4 What is allowed while a session is open or a sweep runs

The daemon gains a summary sub-state `calibrating` (shown inside `idle`,
like `ready`; DECIDED 2026-12-02). Extension of section 3's table:

| method | session open | sweep running |
|---|---|---|
| `eddy.*` | yes (rules above) | `status`/`start`/`jog`/`accept`/`abort` `busy` (queue rule) |
| `estop` | yes: halt, session closed (F3), latched | yes: the sweep ends at its next move or abort point (one point, under 0.5 s estimated), no file written, Z unhomed, motors held until `faulted-release-timeout` |
| `machine.abort` | ends a running start/jog (fault) | yes: the sweep faults (as estop without the latch) |
| `queue.clear` | yes | yes (drops waiters; the sweep goes on) |
| `job.start` | `state` (DECIDED 2026-12-02, review of slice 1: a job would switch heaters on and then fail at its first move) | queued; refused `state` on the command thread if a session is open by then |
| `gcode.run` | queued; X/Y motion and `G28` refused by the machine, Z moves refused (unhomed); `M84` ends the session | queued behind the sweep (normal) |
| `machine.home` | `refused` by the machine (`home z`: session open; X/Y: decision 4) | queued |
| `machine.enable` | yes (no motion) | queued |
| `machine.disable`, `M84`/`M18` | runs: the motors release and the session closes (machine layer; `closed` says why) | queued behind the sweep (busy command thread), then the same on a session already ended by the accept |
| `config.reload`, SIGHUP | runs (any outcome): the session is closed first, as by `eddy.abort` | queued behind the sweep; then as idle (the session is already over) |
| `session.reconnect` | runs: the session is closed first, then the machine is replaced | queued behind the sweep; then as idle |
| `machine.recover` | n/a (a fault closes the session) | n/a |

After the sweep: success: session closed, map in force, file written, held
config updated (section 6), Z unhomed at about 0 mm (the paper height),
motors holding. Failure: session closed, Z unhomed, map unchanged, nothing
written; faulted only if a move or reading faulted.

## 6. After the file is written

`accept` puts the map in force (F2): `machine.home` for Z works at once in
the same `Machine`. The daemon then re-reads the file through the config
loader's calibration parser into its **held** `PrinterConfig`, so the next
`config.reload` compares equal and does not end the session (F1). A read
failure there is an `event` (warning) and the held config is marked
"calibration changed on disk": the next reload would then reconnect, and
the warning says so. `config.reload` as the means of taking up the
calibration is rejected: it ends the session (motors released, Z drops,
homing lost).

## 7. Simulator and tests (virtual time)

`--sim` keeps F7: model calibration in force at start, file written to
`$TMPDIR/kiseki-sim-<printer>.eddy-probe.kdl`. Tests in
`crates/kiseki-daemon/tests/eddy.rs` through `LocalClient`, simulated
Ender 3 with an eddy probe, `--sim-start` above the bed:

| test | asserts |
|---|---|
| full procedure | home x y, start, jog up 1, jogs down to the paper height, accept (progress events in order, 51 points), result RMS within the machine test's numbers, file written, then `machine.home` Z succeeds without reload; a following unchanged `config.reload` answers `unchanged` (F1) |
| duplicate jog | the same request twice: one moves, the second `stale`; toolhead Z moved once |
| stale jog after reconnect | client drops after sending; new client sends the old count: `stale` if it ran, runs once if not |
| jog behind a queued command | `busy`, no motion; 1 s rule with a held command thread |
| abort mid-sweep | `machine.abort` at several points: fault, no file, Z unhomed, session closed, held config unchanged |
| estop mid-sweep | at several instants: answered at once, halted within one point (virtual time bound stated), latched, no file |
| client disappears | session stays open, no motion, a second client continues it |
| second client | sees `started_by`, can jog with the current count, stale with an old one |
| refusals | every row of 5.4's "session open" column; every machine refusal mapped to 3.2's code |
| reset-jog | without confirm `bad-request`; with it, budget zero and an event |

`kiseki-api`: round trip of every new method and the fixture (writes
`web/src/lib/api/fixture.json`; `web/` types updated in slice 1 so the
check stays green).

## 8. Z drop (ksk-p09v; not designed here)

Removed by the daemon: the release when the CLI process ends. Remaining
release paths with a calibration session open or after it:

| path | daemon behaviour |
|---|---|
| `machine.disable`, `M84`/`M18` | allowed; the session closes (decision 6: Z drop is no longer significant on this printer, no guard added) |
| `config.reload`, `session.reconnect` | allowed; the session closes first; F1 keeps a post-calibration reload unchanged |
| daemon SIGTERM/SIGINT | halt, motors kept, exit, then the devices' 5 s host-loss timeout releases: **drop**; an event and the page's banner say so; not refusable |
| daemon killed or crashed, host lost, link lost | host-loss release after 5 s: **drop** |
| fault (estop, abort, bus error) then `faulted-release-timeout` | release after the timeout (600 s default; the first-run config sets `off`) |
| device-side `Shutdown` faults | immediate release |

No banner or refusal is added for Z drop (decision 6). Left to ksk-p09v: anything that keeps Z from
falling (brake, park-before-release, a hold policy), and whether the jog
budget should outlive a `Machine` (F4).

## 9. Web page (slice 2)

A page of its own, `#/calibration` ("Calibration"; DECIDED: one calibration page, the eddy probe its first section; heater, input-shaper and pressure-advance calibration expected to join it later), not a panel on `#/control`: the
procedure is modal, step by step, and refuses most of what `#/control`
offers while it runs. It uses only the methods above, the state document
and `machine.home`.

| step | page | API |
|---|---|---|
| 1 check | chip ids, calibration in force, a reading; "Read again" | `eddy.status` |
| 2 start | needs X/Y homed (button "Home X Y"); banner on Z drop (section 8) | `machine.home {axes: xy}`, `eddy.start` |
| 3 direction | only "Up 1 mm" enabled; "Did Z go up?" yes / no (no: `eddy.abort`, since the fix round of section 15; the page asks again on a reload) | `eddy.jog {mm: 1}` |
| 4 lower | fixed buttons -5, -2, -1, -0.1, -0.02, +0.1 mm; each disabled until the previous answer and the new reading are shown; budget bar; reading (frequency, std, errors) after every jog; no press-and-hold, no typed distance | `eddy.jog` |
| 5 accept | "The paper just drags: accept"; progress bar from `eddy.sweep`; Stop (`machine.abort`) and the global estop | `eddy.accept` |
| 6 result | points, range, RMS, largest residual, warnings, file; "Home Z" | `machine.home {axes: z}` |
| any | Abort session; Reset jog budget behind a confirm dialog | `eddy.abort`, `eddy.reset-jog` |

Steps 3 and 4 are gated on the state document's `session.jogs`, so a page
opened while another drives the session shows the current step.

## 10. Costs

| | |
|---|---|
| flash, RAM (device), wire | none (host only, no new endpoint) |
| daemon RAM | one `eddy` object in the state document, a few hundred bytes |
| CPU | the sweep's work is unchanged; publishing adds a copy per point (51 per run) |
| API size | 6 methods, 1 error code, 1 optional state field |
| time | sweep estimated 12 to 15 s on the Ender 3 defaults (unmeasured through the daemon) |

## 11. Slices

| slice | crates | contents | rough size | hardware tests owed (listed, not written) |
|---|---|---|---|---|
| 1 | `kiseki-machine` (3.3: callback, session read, X/Y refusal, F6 text), `kiseki-api`, `kiseki-daemon`, `kiseki-cli` (`--daemon eddy status\|start\|jog MM\|accept\|abort\|reset-jog`; the CLI reads the state for `session`/`jogs`, never retries), `web/` types only | API, rules of sections 4 to 6, tests of section 7, user guide page 09 section, `docs/eddy-probe.md` "User procedure" variant through the daemon | about 1200 lines incl. tests | daemon calibration on the Ender 3 (jog up first, lower, accept, home Z without restart); a duplicate jog over a real WebSocket (two clients) does not move twice; estop and `machine.abort` mid-sweep on hardware (time to halt); the refusals of 5.4 on a live session; the SIGTERM drop warning (carriage supported) |
| 2 | `web/` | `#/calibration` page, view-model tests (vitest) against the fixture | about 600 lines | the page end to end on the Ender 3; page reload and a second browser during a session |

Each slice lands alone; slice 2 needs slice 1's API. Review: one round,
delta review on the jog rules (safety-critical: blind Z).

## 12. Where this differs from older text

- `docs/daemon-proposal.md` section 3's state table has no `calibrating`
  sub-state; section 5.4 here adds rows to it (pointer added there).
- `docs/eddy-probe.md` "User procedure" says every Z step must run in one
  interactive CLI session; with the daemon the session is the daemon's,
  and the CLI path stays for setups without one (pointer added there).
- `docs/eddy-probe.md` "Approach bounds" says the jog budget counts
  "across sessions"; in the daemon that holds only within one `Machine`
  (F4).

## 13. User decisions (2026-12-02)

1. G-code for calibration: none, typed API only. DECIDED.
2. Stale-jog rule: all four parts (session id and jog count checked at
   intake and again on the command thread; nothing running or queued at
   intake; at most 1 s to pickup; no client retry). DECIDED.
3. Any client may jog, guarded by the count. DECIDED.
4. X/Y motion refused during a session, in the machine layer. DECIDED.
   Blind X/Y moves on unhomed axes are a separate general feature, bean
   ksk-j09n (needs a short bounds design, by analogy with the guarded Z
   jog); not part of calibration.
5. Idle session timeout: none of its own. A machine-wide idle timeout,
   if one is defined later, still applies: it releases the motors as
   `machine.disable` does, and the machine layer closes the session on
   every release (`Machine::disable`, `shutdown`), so it ends the session
   the same way (decision 6, reason shown) with no change here. No such
   timeout exists today (bean ksk-8kvs, configurable machine idle
   timeout, default none). DECIDED.
6. CHANGED from the recommendation: `machine.disable`/M84,
   `config.reload` and `session.reconnect` are NOT refused; they run and
   cancel the session (as `abort`; the state's `eddy.closed` says why). Z
   drop is no longer significant on this printer (belts tightened): no
   refusals or guards are added to protect Z. DECIDED.
7. New error code `stale`; `API_VERSION` stays 0. DECIDED.
8. Own page, route `#/calibration` (one calibration page, eddy probe first;
   other calibrations later). DECIDED; slice 2.

## 14. Slice 1 as built (ksk-ffhm; simulator only)

| method | class | params | result | notes |
|---|---|---|---|---|
| `eddy.status` | queued | none | `EddyStatusResult` (`eddy` object, reading error, CLI text; since the binaries slice 6 gap round also `polls` and `polls_error`, the device's poll timing) | 100 ms reading |
| `eddy.start` | queued | none | `{session, jogs: 0, reading, output}` | `refused` while a session is open |
| `eddy.jog` | queued | `{mm, session, jogs}` | `{jogs, reading, budget}` | stale-jog rule |
| `eddy.accept` | queued | `{session, jogs}` | `{calibration, warnings, file, output}` | stale-jog rule; sweep progress in the state |
| `eddy.abort` | queued | none | `{was_open}` | budget kept |
| `eddy.reset-jog` | queued | `{confirm: "nozzle-clear", session?, jogs?, down, up}` (the view and budget it was built from) | `{down, up}` | `bad-request` without the confirmation; the stale-jog rule (view, budget, busy, 1 s); counts in `jogs` |

State document: `eddy` (null without an eddy probe or a machine): name,
problem, calibrated/uncalibrated, session `{id, jogs, started_by, step}`,
budget, last reading and its time, sweep `{index, total, z}`, last
result, `closed` (why the last session ended without an accept).
`kiseki-cli --daemon eddy status|start|jog MM|accept|abort|reset-jog
nozzle-clear` reads `session`/`jogs` from the state for jog, accept and
reset-jog (and the budget for reset-jog) and never retries.

Differences from the design (impl unless marked):

- The jog count counts every jog handed to the machine, refused ones too
  (any jog invalidates older views).
- Session ids are below 2^53 (exact in JavaScript).
- No daemon-side refusals during a session (5.4): the machine layer
  refuses X/Y motion (moves, X/Y homing, probing, mesh, Z tilt) and Z
  homing; `config.reload` of any outcome ends the session (DECIDED 2026-12-02).
- The held config takes the calibration through the config loader after a
  successful accept (under `--sim` the loader always gives the model
  calibration, so the comparison stays equal).
- Whether a session is open follows the machine: a session the machine
  closed (a fault while idle) is closed in the state document when the
  command thread is idle; after a command the command thread does it with
  the command as the reason; an estop closes it at once.
- `machine.abort` covers `eddy.status|start|jog|accept`.
- Fix round after review (DECIDED 2026-12-02: the reset guard and the `job.start` refusal): `eddy.reset-jog` is
  under the stale-jog rule (above); `job.start` is refused `state` during
  a session; the jog count never wraps (`stale` at its end); the idle
  reconcile judges a session only by a machine look that began after the
  session opened (the look's time is taken before the look, and a look
  that could not take the machine lock keeps the previous eddy data with
  that data's own time); after an accept whose file cannot be written,
  file, machine and held config all stay on the old calibration; when
  the file is written but the config no longer loads, the accept says so
  and the next reload that loads brings the new calibration up from the
  file. Under `--sim` the calibration file is
  `$TMPDIR/kiseki-sim-<name>` (the CLI's rule), never the real config's.
- A test hook `DaemonHandle::hold_take` holds the command thread's pickup
  (the 1 s bound test).

Tests: `crates/kiseki-daemon/tests/eddy.rs` (16, virtual time),
`crates/kiseki-daemon/tests/server.rs`
`a_duplicated_eddy_jog_on_the_socket_moves_once` (a real Unix socket),
`kiseki-daemon` bin `the_simulator_writes_its_eddy_calibration_to_the_temp_dir`,
`crates/kiseki-machine/tests/eddy_probe.rs`
`session_refuses_xy_motion_and_disable_closes_it`,
`crates/kiseki-cli/tests/eddy_session.rs` (the CLI `machine` path).
Measured in virtual time: `machine.abort` and `estop` mid-sweep answer the
accept within 500 ms. Hardware tests: hwtest 239 to
242.

## 15. Slice 2 as built (ksk-z7rn; simulator only)

The page `#/calibration` (nav entry "Calibration") holds a list of
procedures (`web/src/lib/calibration/procedures.ts`); the eddy probe is the
only entry. A further procedure is one more entry with its own component:
tabs appear once there are two. The eddy section is
`web/src/lib/calibration/EddyProbe.svelte` over the view model
`eddy.svelte.ts` (`EddyCalView`: its own `ApiClient`, subscribed to
`state`). No API change: every method and field it uses is slice 1's.

| step (`eddyStep`) | from the state | page |
|---|---|---|
| `none` | no `eddy` object | no probe / no machine |
| `check` | no session, no `last_result` (or dismissed) | probe facts, "Check the probe"/"Read again" (`eddy.status`: chip ids, reading error), "Enable motors", "Home X Y", "Start calibration"; the budget used and "Reset jog budget..."; `closed` shown as the reason when the last session ended without an accept |
| `direction` | session `open`, `jogs` 0 | only "Up 1 mm" |
| `confirm` | session `open`, `jogs` > 0, and this page holds no confirmation that Z went up for this session (whoever sent the jog) | "Did Z go up on the Up jog?": yes; "No, it went down"; "Send another Up 1 mm"; no Down button; Abort session |
| `wrong` | the user answered "No" on this page and the session is still open | the message (the Z direction is wrong: fix `invert-direction`, reload the config, start again); no jog button; Abort session (retry when the abort failed) |
| `lower` | session `open`, `jogs` > 0, and the confirmation is held | Up 0.1, 1, 5 mm; Down 1, 2, 5 mm (coarse group) apart from Down 0.1, 0.02 mm (fine group, nearest the accept button); the blind-jog warning; budget meter (down used and left, up so far and up left); the reading after the last jog; accept; Abort session; Reset jog budget... |
| `sweeping` | session `sweeping` | progress bar from `sweep` (point, total, Z); "Stop the sweep" (`machine.abort`); the emergency stop |
| `result` | no session, `last_result` set, until "Done" or the next session | points, range, RMS, largest residual; from this page's own accept also warnings, file and output; a failed accept's message; when it was produced (the objects carry no time for it: counted on the page from when it appeared, otherwise "produced earlier ... may be old"); "Home Z" |

Request rules (section 4, decisions of 2026-12-02): one request per click;
all session buttons disabled from the click until the answer is in (the
objects delta of the connection being answered precedes the answer, so the
state has changed by the time it arrives and nothing is read again);
`eddy.jog`/`eddy.accept` carry the `session`/`jogs` of the objects on
screen, `eddy.reset-jog` also the budget (and null/null without a session);
nothing is ever re-sent. `stale`: the objects are read again, the buttons
come back, a short note says the page was out of date. `busy`: a note that
something else runs. A lost connection: the pending request fails, a note
says it was not sent again; the new connection subscribes to the objects
again. Estop and "Stop the sweep" are outside that gate (sent even while
an accept is in flight).

As built (OM2, `docs/api-object-model-proposal.md` section 9): the page
reads `objects.subscribe`, not the `state` topic; it no longer reads
`state.get` after each request, and the reading age is counted on the page.
The rules above say "state" where the page now reads objects.

Differences from section 9 (impl unless marked):

- The step bar names five steps. The direction confirmation (fix round,
  DECIDED 2026-12-02, `docs/decisions.md`): Down jogs are locked on a page until it
  holds a confirmation that Z went up for the open session id. The
  confirmation is stored per daemon instance and session id in the tab's
  `sessionStorage` (a reload keeps it; a second tab, browser or machine
  asks again) and is never assumed from a lost reply, a reconnect or
  another page. "No" sends `eddy.abort` (the jog has finished; the
  emergency stop would latch the machine and switch heaters off for
  nothing), names `invert-direction`, and keeps the page out of the jog
  step until the state shows the session closed; if the abort fails Down
  stays locked and Abort stays on offer. "No", Abort and "Stop the
  sweep" are gated on the link only, not on the pending flag of the jog
  buttons. After a connect the buttons wait for the first state read.
  Jog buttons are never disabled from the probe reading (uncalibrated).
- "Reset jog budget..." also on the check step (the budget counts across
  sessions since Z was homed); behind a `confirm()` dialog.
- No Z-drop banner (decision 6: Z drop not significant on this printer).
- A refused start leaves the previous result showing; the jog and accept
  buttons also need the daemon summary `idle`.
- "Start calibration" needs X/Y homed (the page reads `machine.homed`) and
  the daemon idle; "Enable motors" shows while the machine is not ready.

Tests: `web/src/lib/calibration/eddy.test.ts` (view model) and
`EddyProbe.test.ts` (the mounted page, jsdom; helpers in `testkit.ts`;
`jsdom` is a dev dependency for this): the direction confirmation on a
fresh, reloaded and second page and after a lost reply, "No" sends
`eddy.abort` only, a failed abort, disabled groups between click and
reply, Abort on every session step, the confirm dialog of Reset, the
result's age. Earlier (vitest, fake socket, the fixture): the step for each `step` value and a closed session, a jog
carrying the state's session and count, buttons disabled between click
and reply (a second click sends nothing), `stale` re-reads and does not
re-send, `busy`, no re-send after a reconnect, the direction question and
its estop, the reset's view and budget, sweep progress and the result,
a fresh page on a session another client drives. Walked in headless
Chromium against `kiseki-daemon --sim` (report of ksk-z7rn). Hardware
tests: hwtest 243, 244.

## 16. Force-move replaces the jog (ksk-nbu7; simulator only)

User decisions 2026-12-02 after the first calibration on hardware
(ksk-5ocr: getting an unhomed Z to the bed took about 74 mm in fourteen
jogs of at most 5 mm and three budget resets). Rows in
`docs/decisions.md` ("Force-move replaces the eddy jog").

* **Force-move** is a general machine command: `Machine::force_move([x,
  y, z])`, relative, homed or not, no limit, budget or direction check;
  every axis given a nonzero distance becomes unhomed; 5 mm/s by default (optional `speed`, mm/s) capped by
  the config's toolhead and axis limits. Fronts: G-code `FORCE_MOVE X= Y=
  Z= SPEED=`, `kiseki-cli ... machine "force-move z=-5"`, the daemon's
  `machine.force_move {x?, y?, z?}` (class queued, answered with an
  `OutputResult`; refused like any queued command during a print, while
  faulted or with the estop latched; none given: `bad-request`), and
  `kiseki-cli --daemon force-move z=-5`. X/Y force-moves are refused
  during a calibration session (the machine layer's X/Y refusal, kept:
  the sweep runs at the calibration X/Y).
* **API changes** (`API_VERSION` stays 0): removed `eddy.jog`,
  `eddy.reset-jog`, `EddyJogParams`/`Result`, `EddyResetJog*`,
  `EddyBudget`, `EDDY_RESET_CONFIRM`, `EDDY_PICKUP_MAX_MS`,
  `EddySessionState.jogs`, `EddyState.budget`, `EddyStartResult.jogs` and
  `ErrorCode::Stale`; added `machine.force_move`; `eddy.accept` takes only
  `{session}` and refuses another session's id or none with `state`.
* **Machine layer:** `eddy_probe_jog`, `eddy_probe_jog_reset`,
  `JogBudget`, `MAX_JOG_MM` and the budget reset on Z homing removed;
  config `calibrate { max-descent }` removed (an unknown child now).
* **Web page** `#/calibration` (`web/src/lib/calibration/`): step 1 "Move
  the sensor over the bed, then start", button "Start eddy sensor
  calibration" (with "Home X Y" / "Enable motors" offered when start
  would be refused); step 2 the instruction, two rows of Z buttons
  (+0.05 +0.1 +0.25 +0.5 +1 +5 +10 +25 and the negatives), each click one
  `machine.force_move {z}`, Confirm (`eddy.accept`, waits until every
  move sent is answered) and Abort; step 3 the sweep's progress with
  Stop, then the result with Home Z. No direction question, no budget,
  no stale handling, no session storage.
* **Tests** (virtual time): machine `force_move_any_distance_unhomes_
  the_moved_axes` and the paper test through force-move; G-code parse
  and `force_move_moves_unhomed_and_unhomes`; daemon
  `force_moves_queue_in_order_and_all_run`,
  `accept_after_abort_fault_or_from_an_old_session_is_refused`,
  `force_move_without_a_distance_is_a_bad_request`, X/Y force-moves in
  `xy_motion_is_refused_during_a_session`, the socket test
  `force_moves_on_the_socket_all_run`; CLI argument parsing; web
  `eddy.test.ts` and `EddyProbe.test.ts`.
