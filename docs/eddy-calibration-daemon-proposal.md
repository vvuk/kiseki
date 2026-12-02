# Eddy-probe calibration through the daemon (PROPOSAL, ksk-ih46)

Status: design only, nothing built. Every choice here is PROPOSED or OPEN
in `docs/decisions.md` ("Eddy calibration through the daemon") until the
user decides. Builds on [daemon-proposal.md](daemon-proposal.md) (sections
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

Not exposed as G-code (PROPOSED). A console line cannot carry the
`session`/`jogs` pair, so the stale-jog rule (section 4) would not hold;
a G-code file or macro could jog blind with nobody watching; and the job
runner would refuse it anyway. The CLI's interactive `machine` commands
stay as they are (direct, no daemon).

## 4. Stale and duplicated jogs

Rule (PROPOSED): **a jog runs at most once, and only if it is the next
action the user saw.**

| check | where | catches |
|---|---|---|
| `session` equals the open session and `jogs` equals the session's jog count | intake (early answer) **and** again on the command thread just before `eddy_probe_jog` | double click (second carries the same `jogs`), retry after a WebSocket reconnect (the first ran: count moved; it did not: runs once), a second tab or client acting on an old view, a jog after `abort`/fault/new session |
| nothing running and nothing queued at intake | intake | a jog that would sit behind a homing or a status call and run seconds later |
| at most 1 s between intake and the call on the command thread, else `stale` | command thread | the remaining case: the queue was empty but the thread was slow to take it |
| clients never retry `eddy.jog` or `eddy.accept` automatically; after a lost connection the page re-reads the state document and the user presses again | `kiseki-cli`, web | |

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
Progress during the sweep comes from the callback (3.3), copied into the
publisher's state, not from a machine read (the lock is held).

### 5.2 Several clients

Any client may act on the session (PROPOSED, decision 3): the stale rule
makes concurrent views safe, and on a local tool a second page is usually
the same user. `started_by` (connection label) is shown so a page knows the
session is not its own. Every eddy result is also echoed on the `event`
topic.

### 5.3 The client goes away

The session stays open; nothing moves without a request, the motors keep
holding (the daemon still owns the devices, so no host-loss release). A
page that comes back reads the state document and continues. No timeout
(OPEN, decision 5): closing the session by timer gains nothing (Z stays
unhomed and held either way) and would surprise a user who walked away.

### 5.4 What is allowed while a session is open or a sweep runs

The daemon gains a summary sub-state `calibrating` (shown inside `idle`,
like `ready`; PROPOSED). Extension of section 3's table:

| method | session open | sweep running |
|---|---|---|
| `eddy.*` | yes (rules above) | `status`/`start`/`jog`/`accept`/`abort` `busy` (queue rule) |
| `estop` | yes: halt, session closed (F3), latched | yes: the sweep ends at its next move or abort point (one point, under 0.5 s estimated), no file written, Z unhomed, motors held until `faulted-release-timeout` |
| `machine.abort` | ends a running start/jog (fault) | yes: the sweep faults (as estop without the latch) |
| `queue.clear` | yes | yes (drops waiters; the sweep goes on) |
| `job.start` | `state` | `state` (already: command thread busy) |
| `gcode.run` | only the slice-3b allow-list (`M104`, `M140`, `M106`, `M107`, `M105`, `M114`, `SET_LED`, comments); the rest `state` | queued behind the sweep (normal) |
| `machine.home` | `state` (`home z` refused by the machine; `home x y` would move the coil: F5) | queued |
| `machine.enable` | yes (no motion) | queued |
| `machine.disable`, `M84`/`M18` | `state`: "abort the calibration session first; the motors release and Z may drop" | queued, then the same |
| `config.reload`, SIGHUP | `state` (as during a print; SIGHUP logs an event) | `state` |
| `session.reconnect` | `state` | `state` |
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
| `machine.disable`, `M84`/`M18` | refused while a session is open (5.4); allowed after abort, with the existing behaviour |
| `config.reload` (changed), `session.reconnect` | refused while a session is open; F1 keeps a post-calibration reload from becoming one |
| daemon SIGTERM/SIGINT | halt, motors kept, exit, then the devices' 5 s host-loss timeout releases: **drop**; an event and the page's banner say so; not refusable |
| daemon killed or crashed, host lost, link lost | host-loss release after 5 s: **drop** |
| fault (estop, abort, bus error) then `faulted-release-timeout` | release after the timeout (600 s default; the first-run config sets `off`) |
| device-side `Shutdown` faults | immediate release |

The page shows a fixed banner while a session is open: "Z is held only
while the daemon runs and the machine is not faulted; support the carriage
before stopping the daemon". Left to ksk-p09v: anything that keeps Z from
falling (brake, park-before-release, a hold policy), and whether the jog
budget should outlive a `Machine` (F4).

## 9. Web page (slice 2)

A page of its own, `#/calibration` ("Probe"), not a panel on `#/control`: the
procedure is modal, step by step, and refuses most of what `#/control`
offers while it runs. It uses only the methods above, the state document
and `machine.home`.

| step | page | API |
|---|---|---|
| 1 check | chip ids, calibration in force, a reading; "Read again" | `eddy.status` |
| 2 start | needs X/Y homed (button "Home X Y"); banner on Z drop (section 8) | `machine.home {axes: xy}`, `eddy.start` |
| 3 direction | only "Up 1 mm" enabled; "Did it go up?" yes / no (no: estop and end) | `eddy.jog {mm: 1}` |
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

## 13. Decisions needed from the user

1. **G-code for calibration.** (a) none, typed API only; (b) also
   `EDDY_PROBE_CALIBRATE`/`ZJOG` lines. Recommend (a): a console line cannot
   carry the stale-jog guard and a file could jog blind.
2. **Stale-jog rule.** (a) session id + jog count echoed, empty queue at
   intake, 1 s pickup bound, no client retry; (b) empty queue only; (c)
   count only. Recommend (a): each part closes a different path (duplicate,
   queued, slow pickup).
3. **Who may jog.** (a) any client, guarded by the count; (b) only the
   connection that started the session. Recommend (a): a reloaded page is a
   new connection and must be able to continue.
4. **X/Y motion during a session.** (a) refused in the machine layer (CLI
   too); (b) refused by the daemon only; (c) allowed as today. Recommend
   (a): accept calibrates at the current X/Y, so a moved coil gives a wrong
   map on every client.
5. **Idle session timeout.** (a) none; (b) close the session after N
   minutes without a request. Recommend (a): closing changes nothing
   physical and would surprise a user returning to the page.
6. **Release paths during a session.** (a) refuse `machine.disable`/M84,
   `config.reload`, `session.reconnect` while a session is open; (b) allow
   with a warning. Recommend (a): those are the drops the daemon can
   prevent without designing ksk-p09v.
7. **New error code `stale`.** (a) add it; (b) reuse `refused` with a
   message. Recommend (a): the page must branch (re-read and re-enable)
   rather than show an error.
8. **Page placement.** (a) own page `#/calibration`; (b) a panel on `#/control`.
   Recommend (a): the procedure is modal and refuses most of `#/control`.
