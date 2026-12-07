# Handoff: resonance slice 6 (ksk-qgcu): the web section

Status: **built and tested against the simulator.** The "Resonance" tab on
`#/calibration` is a front end to `resonance.check`, `.measure`, `.last`
and `.apply`. No daemon, API, machine or firmware change. Nothing has run
on hardware. Workspace `../kiseki-ws-resonance-web`, bookmark
`resonance-web`, based on `main` `d986acb02210` (not rebased; `main` has
since moved, OM2 included: web pages on the object model, see "For the
integrator").

## What is built and where

| file | what |
|---|---|
| `web/src/lib/calibration/resonance.svelte.ts` | `ResonanceView`: connection, state, `resonance.last`, the sweep form, check/measure/apply/abort/estop, one request per click, nothing re-sent |
| `web/src/lib/calibration/Resonance.svelte` | the section: header with Emergency stop, intro, running card, "Check, then measure" card (form and an X and a Y column), one result card per axis |
| `web/src/lib/calibration/ResonancePlot.svelte`, `resonance-plot.ts` | uPlot chart and its column layout from the result's `plot` arrays |
| `web/src/lib/calibration/procedures.ts` | the second procedure, "Resonance" |
| `web/scripts/record-resonance.mjs`, `web/src/lib/calibration/resonance-recorded.json` | recorder and the recorded exchanges (two `--sim` daemons: `corexy-accel-ebb36.kdl`, `corexy-4z-ebb36.kdl`) |
| `web/src/lib/calibration/resonance-kit.ts`, `resonance-view.test.ts`, `Resonance.test.ts` | test helpers and tests |

Rules: **Measure X/Y** is enabled only after a passing check of the same
axis and values. The page then states "Measuring X shakes the printer for
about N s at up to A mm/s², within the travel above; the toolhead ends
where it began" from that check. All start buttons are disabled while any
request is in flight. Nothing starts on load, reconnect or a changed field.
A running measurement is `state.queue.running == "resonance.measure"`,
whoever started it. Progress lines are the `event` topic's
`progress == "resonance"` events. `resonance.last` is read on every hello
and whenever a running measurement ends (seen in the state).

## How each state is handled

| state | what the page does |
|---|---|
| daemon disconnected | chip "daemon away (attempt n)"; banner: the measurement belongs to the daemon and a lost connection does not stop it; nothing is sent again. A request in flight when the link drops gives `LOST_NOTE`, not a measure error. All buttons disabled. On reconnect: `state.get` and `resonance.last`, nothing else |
| no machine | "No machine: the daemon is …"; nothing offered |
| machine not ready, faulted, halted | "The machine is <state>: a check or measurement needs it ready (motors enabled) with the measured axis homed." Check and measure disabled. Apply stays enabled: the daemon decides it |
| job running or paused | "A print is running/paused: the daemon refuses a measurement and apply until it has ended." Check, measure and apply disabled |
| measurement from the CLI or another browser | running card "Started by another client (the command line or another browser), or before this page was loaded"; progress from the next line on; Stop enabled; all starts disabled |
| no accelerometer | the check's refusal in full, plus one sentence: the config must declare an accelerometer on a board whose firmware reads it and name it in `resonance-test`, pointing to the user guide's "Measuring resonances" |
| CAN rates | the refusals are shown as they come (no special handling) |
| latest run gave no result | "The latest run of X gave no result: <error>" and "An older result is not shown and is not applied: measure again." The older result `resonance.last` still holds is not rendered |
| cleared | "The measurement of X was cleared by a config reload or reconnect: a result belongs to the machine it was measured on. Measure again." |
| unresolved | the daemon's sentence; remaining, worst and target read "not known"; no apply buttons, with the reason |
| flagged | "No shaper reaches the 10 % target: the one with the least worst case is suggested. It is the best available, not a good one." Apply offered; its answer, above-target line included, shown in full |

## Verbatim from the daemon, and the page's own words

Verbatim: every refusal of check, measure and apply, prefixed only with
"Refused: ", "Measure X: " or "Apply refused: "; the stop message; the
progress lines (the "resonance: " prefix removed); apply's `output` lines;
the `config_text`; the numbers. Remaining and worst use the CLI's format
(`<1 %` below 1 %, else whole percent).

From the user guide: the intro (home the axis, middle, raise Z), the column
meanings, the step-granularity floor sentence (without "hardware test 310
measures it"), the "Stop" effects.

The page's own words: "Can start now: yes (nothing moved)"; the measure
note; "Measure is offered after a check of X with these values has
passed."; the form hint and "The config's acceleration cap is …"; the
blocked sentences; "Started by another client …"; "Closing or reloading
this page does not stop it."; the flagged suffix "It is the best
available, not a good one."; "not known"; the copy and paste sentences
("Kiseki never writes the config: nothing is saved until you paste it
there."); the apply explanation; the plot legend and "N of M points were
not used in the fit (coherence too low)".

## What the API lacked

* **The fitted model curve.** The brief asked for it on the plot. The
  result's `plot` carries `frequency`, `gain`, `coherence`, `used` and
  `shaped` (one array per candidate, as proposal 3.6 lists). The page marks
  the fitted modes' frequencies and does not compute a model curve
  (it would be the page redoing analysis). Bean **ksk-s1bm** (todo).
* Progress after a reload: the page shows progress from the next line on
  (one per 10 Hz, about every 5 s). `log.get` pages from the oldest event,
  so the page does not read back. Not a gap that blocks honesty.
* Flagged and unresolved results: the simulated plant gives neither (tried
  seven bands on both axes). Their tests use the recorded X result with
  the flags set (`resonance-kit.ts` `flagged()`, `unresolved()`), and apply's
  above-target answer is built with the daemon's format string
  (`core.rs` `resonance_apply`), marked as such in the kit.

## Choices for the user

1. Measure is offered only after a passing check of the same axis and
   values. The brief did not require a check first; the page uses it to
   state the run's duration and acceleration before the button.
2. A machine that is not ready disables check and measure, with a sentence.
   The daemon would refuse them; apply stays enabled.
3. No Enable motors or Home buttons in the section, unlike the eddy page:
   the intro says to home the axis, and the control page does it.
4. Apply is a button per candidate row ("Apply now", aria-label "Apply zv to
   X now"), not only the suggested one. There is no "apply both".
5. Unresolved results show "not known" in place of remaining, worst and
   target. The daemon still sends those numbers; the page claims none.
6. An older result next to a later failed run is not shown at all (not
   even collapsed).
7. Layout: one tab "Resonance"; a "Check, then measure" card with the form
   and an X and a Y column; a running card on top while a measurement
   runs; one result card per axis, always shown.
8. Pass and fail read "✓ meets" and "✗ above". The suggested row is
   shaded, bold and has "← suggested" in text.
9. Plot: the measured gain is solid; the suggested shaper's curve is solid;
   the others are dashed; the coherence is dotted on a right axis from 0 to
   1; the modes are dashed vertical lines with "48.0 Hz" labels; the legend
   is text under the chart.
10. The copy button falls back to selecting the text (`execCommand`) when
    the browser has no clipboard API. That is the case on plain http over
    the LAN.
11. The wording listed under "the page's own words" above.

## Tests

`resonance-view.test.ts` (20): the form (only narrowed values sent;
non-numbers, a reversed band, above the known cap refused); check passing
(figures, cap, band; measure stands for that check only), refused in full
(widen, raise, no accelerometer, not ready), busy; measure (only after a
passing check, one per click, progress lines, normal result read from
`resonance.last`), stopped (message in full, failed), refused after the
sweep hides the older result, cleared and never measured, started
elsewhere (running, then the result read), page loaded during a
measurement (sends only state.get, resonance.last, subscribe), lost
connection (`LOST_NOTE`, no re-send, reads again); apply accepted, above
the target, refused (three recorded refusals); job running and paused (no
request), machine not ready, disconnected; percent format; plot columns
equal the result's arrays, lengths, labels, marks, unused count.

`Resonance.test.ts` (15, jsdom, uPlot mocked to capture its data): nothing
measured; passing check (figures, cap, input max, measure note, double
click sends one, everything disabled after); typed values sent as numbers
(regression: `bind:value` on a number input gives numbers; this broke the
first browser run); refused check with the accelerometer sentence;
running here (progress, stop texts, Stop sends `machine.abort`); running
elsewhere; normal result (each table cell equals the result's value
formatted, the plot's data columns are the result's arrays, config text
verbatim, the floor sentence); flagged with apply above the target;
unresolved (no figures, no apply); failed latest run (no table, no config,
no plot); stopped run of this page; cleared; apply refused; job running
(every start and apply disabled); disconnected.

No end-to-end test of the built page against a `--sim` daemon: the repo
has no such path in its test suite (`scripts/shots.mjs` takes screenshots
only). None was added.

## What I saw

`kiseki-printer --config configs/sim/corexy-accel-ebb36.kdl --sim --pace
2` serving the built `web/dist`, driven by a headless Chromium script
(scratch, not committed; motors enabled, homed and moved to the middle
through the API first). Screenshots are in
`~/proj/kiseki-docs/bench-results/resonance-web-slice6/` (1 to 9).

1. Fresh tab: X and Y with Check enabled and Measure disabled; the form
   showed "config" placeholders; both result cards said "No measurement …
   since the daemon started."
2. Check X with empty fields learnt the cap (6000) and the range (5 to
   130). Check X at 20 to 70: "accelerometer toolhead on tool at 1600 Hz
   (answered, chip id 0xe5)", "20 to 70 Hz in 25.1 s", "-0.62 to +0.00 mm
   from 150.00", "13.6 mm/s", and "about 25 s at up to 6000 mm/s²". Measure
   X became enabled.
3. Measure X: the running card showed "X: 50 Hz" large over the earlier
   lines, and every start button was disabled.
4. The result: 48.0 Hz, damping 0.081, peak gain 6.3. The plot showed the
   peak at 48 Hz, the three shaped curves near zero there and the mode
   line. The table read zv 47.9/0.08/<1 %/7 %/✓ meets/10.5 ms/0.052 mm,
   suggested. Then the config text.
5. Apply now on zv: "X: input-shaper "zv" frequency=47.9 damping=0.08 in
   force now, until restart or config reload; it is not in the config:
   paste … into axis "x" to keep it".
6. Check Y and Measure Y, then a second page opened during the run. It
   showed "Measuring", "Started by another client …" and progress from its
   next line ("Y: 50 Hz"). Stop on the second page ended the run. The first
   page showed "Measure Y: resonance measurement: aborted; the excitation
   stopped at 59 Hz and is at rest -0.307 mm from where it started
   (position kept, no result)", and the Y card showed the latest run with
   no result.
7. Dark scheme and phone (390 px) render. On the phone the table scrolls
   sideways; I raised the config text box to 3 rows after seeing it
   clipped.

The first run found the number-input bug above (page error "e.trim is not
a function" on typing). It was fixed and a regression test added; the
second run had no console errors or page errors.

## Check results (final state)

`(cd web && npm ci && npm run check && npm run lint && npm test && npm run
build)`: npm ci added 200 packages; svelte-check 0 errors, 0 warnings;
eslint clean; vitest 11 files, **138 passed**; build OK (235 kB JS). Nothing
outside `web/` and docs was touched, so no cargo checks were run. The
daemon serves `web/dist` from disk, so no Rust test covers the page.

## Untested

* Everything on hardware (no hwtest bean: the page claims nothing beyond
  what the daemon's hwtests 308 to 311 cover).
* A real flagged or unresolved result: the simulator gives neither.
* Copying on a plain-http page in a real browser. The fallback path was
  not exercised; the headless run did not press Copy.
* The no-accelerometer and job states in a browser (component tests only).

## For the integrator

* `main` now carries OM2 (web pages and `kiseki-cli` on the object model).
  This section reads the `state` topic (`queue.running`, `summary`,
  `machine`) like the eddy section. The `state` topic is not retired yet.
  If OM2 changed `testkit.ts`, `doc()` or the state types,
  `resonance-kit.ts` may need the matching change.
* `AGENTS.md`'s resonance row was rewritten from main's latest text with
  slice 6 added; take this branch's row.

## Tidy-up done (coordinator's request)

Slice 5's EBB36 eddy-plus-accelerometer figure is now 114 600 of 116 736
bytes, 2 136 left, measured on `main` when slice 5 landed. It is corrected
in ksk-wwyf, in the hwtest beans that quoted "about 2.3 KiB left"
(ksk-fs4k, ksk-oaxx, ksk-m3eg, ksk-x4np, ksk-sm22, ksk-s2b5) and in
`docs/handoff/ksk-2xzs-slice5.md`. The pre-rebase build columns in
`fw/README.md` and in proposal 14.4 are now marked "at `9393620a`, before
the rebase". Nothing was re-measured.

Seen, not touched: `main` has two beans titled "hwtest 301": ksk-fs4k
(this feature) and ksk-noih (USB traffic).

## Beans

ksk-qgcu completed. ksk-2xzs has slice 6 ticked and stays in progress: its
hwtests and slice 7 ("only if decided later") remain. New: ksk-s1bm (the
fitted model curve, todo).

## Commits

* `ccc109c8f581` web (ksk-qgcu): the section, view, plot, recorder,
  fixture and tests.
* the docs and beans commit on top (see the bookmark `resonance-web`).

## Fix round 1

Review: `~/proj/kiseki-docs/reviews/ksk-qgcu-review.md`. `web/` and docs
only; no daemon, API or Rust change. Not rebased: base `main`
`d986acb02210`; no commit conflicted. Where this section and the text above
disagree (states, tests, choice 6), this section is current.

### Per finding

1. **Fixed.** A passed check is discarded on: age (60 s), a new
   connection, a reload or session-end event, no machine or a machine not
   ready, a print, any queued command but `resonance.check` and
   `eddy.status`, a changed position or homing, any `console` entry (the
   section now subscribes `console`), results newly `cleared`; a check
   answered across one of these does not stand. Measure sends
   `{axis, f_min, f_max, max_accel}` from the check. The daemon's pre-flight
   progress line and its reply are compared with the check; a difference
   (acceleration, range, duration, travel or start) is a red alert in the
   running card and the result card.
2. **Fixed.** `resonance.last` is also read when a command ends, when
   session, machine state or summary change, on reload and session-end
   events and after a refused apply (one read in flight; more reasons give
   one more). A new connection drops what was shown. A cleared result has
   no table, config text or apply; the "applied" answer goes with it.
3. **Fixed.** A measurement this page cannot vouch for reads "A measurement
   is running." with no origin. The lost-connection note goes with the
   first state of the new connection.
4. **Fixed.** Text inputs (`inputmode="decimal"`), see below.
5. **Done as ruled**: the failure first, then the earlier result.
6. **Fixed.** The message shows once.
7. **Fixed.** `flagged()` and `unresolved()` build `config_text` and
   `output` with the daemon's format strings (`resonance-kit.ts`
   `daemonText`), and a test holds it to the recorded result. `--sim` has
   no option for the mechanical plant, so none was recorded.
8. **Fixed.** Tests for each stale trigger, cleared results, no machine,
   apply on `mzv` (recorded request and answer).
9. **Fixed.** The plot's note names the unused frequency ranges. A null
   (a non-finite float on the wire) shows as "–", is left out of the plot,
   and a line says values are missing; "remaining" no longer reads `<1 %`
   for one. A check whose range or acceleration is not a number does not
   pass.
10. **Fixed.** Check, measure and apply wait for the new connection's first
    state. Stop and Emergency stop are not held back.
11. **Noted**, no code: "For the integrator" below; bean ksk-ehyq.

Also: "Copied." is shown only for the text it was said about.

### Seen in headless Chromium

`--sim --pace 2` on a copy of `corexy-accel-ebb36.kdl` with `max-accel
3000`, page served on a non-loopback plain-http address. Script, log and
screenshots:
`~/proj/kiseki-docs/bench-results/resonance-web-slice6/fix-round-1/`.
Before the fix the reviewer's script reproduced both should-fix findings.

* Sequence 1: checked X at 20 to 70 Hz ("up to 3000 mm/s²"), cap raised to
  6000, reload, enable, home. Measure X was disabled, the figures and the
  note were gone, "The check of X was discarded: the daemon had no machine.
  Check again." No measure request was sent. A homing and a `G0` after a
  check discarded it too. A fresh check said 6000 and the request carried
  `max_accel: 6000`.
* Sequence 2: result of X shown, config changed and reloaded: the card read
  "The measurement of X was cleared by a config reload or reconnect …", no
  Apply, no config text.
* Failed run after a good one (44 to 52 Hz): the failure, then "X: measured
  at 154 s" with table, plot and config text; no Apply.
* Second page during a run: "A measurement is running.", every start
  disabled. Connection cut and restored mid-run: same wording, no note left
  afterwards.

**Comma decision:** rejected. A field takes digits with an optional dot;
`20,5`, `1,5e3`, `1,234`, `1e9`, `abc`, `-5` stay as typed, show an error
and disable Check. Nothing was sent for any of them.

**Clipboard:** works on plain http in headless Chromium (`isSecureContext`
false, no `navigator.clipboard`): after Copy, Ctrl+V in the same and in
another tab gave exactly the config text (a sentinel was there before). The
button says "Copied." only when `execCommand` reports success; otherwise
"Not copied: the text is selected, press Ctrl+C to copy." Other browsers:
not tried.

### Limits

State updates come at most every 250 ms, so a change that is made and
undone between two of them, without a command in the queue being seen, an
event or a console entry, would not discard a check. The range and
acceleration are still the announced ones; a different start or travel is
reported by the alert, not prevented.

### Choices for the user

1. A passed check lasts 60 s.
2. Any `console` entry discards it, also a query such as `M114`.
3. Under a failed run the earlier result is shown without Apply, labelled
   with the CLI's "X: measured at N s".
4. A decimal comma and exponents are refused, not interpreted.
5. After a check is used for a measurement, the next measurement of that
   axis needs a new check.

### For the integrator

The section reads the `state` topic and `state.get` (type `StateDoc`):

| field | used for |
|---|---|
| `session` | discard check, forget cap/range/apply answers, re-read results |
| `summary` | print blocking, header chip, "No machine" text, re-read |
| `machine` (null or not) | "No machine", discard check |
| `machine.state` | ready gate, header chip, discard check, re-read |
| `machine.homed` | "not homed" line, discard check |
| `machine.position` | discard check |
| `queue.running` | running card, blocking, discard check, re-read |

Test helpers: `resonance-kit.ts` imports `FakeSocket`, `doc`, `fixture`,
`tick` from `testkit.ts` (`state()` is `doc(null, {...})`), and uses
`fixture.hello` and `fixture.notifications.state/job/console`. Its own
`rig`, `checked`, `configured` and `reconnect` answer `state.get` and push
`state` notifications. Bean ksk-ehyq is the port; ksk-ibis (on `main`) must
list this section as a user of the `state` topic until then.

### Checks (final state)

`(cd web && npm ci && npm run check && npm run lint && npm test && npm run
build)`: svelte-check 0 errors, 0 warnings; eslint clean; vitest 11 files,
**178 passed**; build OK (243 kB JS). No Rust file changed, so no cargo
checks. Not run: anything on hardware.
