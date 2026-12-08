# Handoff: resonance web section on the object model (ksk-ehyq)

The section no longer subscribes to the `state` topic or calls `state.get`.
No Rust, daemon or API change. Simulator only; nothing on hardware.
Workspace `../kiseki-ws-resonance-om`, bookmark `resonance-om`, based on
`main` `ca58269a7798`.

## Mapping

It follows `{daemon, machine, toolhead}` (every field) through
`ObjectStore`, as the eddy section does. `event` and `console` topics are
kept. The daemon builds the state document as a view of these objects
(`Model::state_doc`, `kiseki-api/src/objects.rs`), so each value is the same.

| old state field | object and field | used for |
|---|---|---|
| `session` | `daemon.session` | discard check, forget cap/range/apply answers, re-read results |
| `summary` | `daemon.summary` | print blocking, header chip, "No machine" text, re-read |
| `machine` null or not | `machine.state` null or not | "No machine", discard check |
| `machine.state` | `machine.state` | ready gate, header chip, discard check, re-read |
| `machine.homed` | `toolhead.homed.{x,y,z}` | "not homed" line, discard check |
| `machine.position` | `toolhead.live_position.{x,y,z}` | discard check |
| `queue.running` | `daemon.queue_running` | running card, blocking, discard check, re-read |
| first document of a connection | the subscription's snapshot (`store.live`) | Check, Measure, Apply wait for it; lost-connection note cleared |

Nothing lacked an equivalent. All the fields are class `live`. Sent at once:
`daemon.summary`, `machine.state`, `job.state`, added or removed objects, and
the calling connection's delta, which is forced out before its answer (the
delta of this page's own command arrives before the answer). Other changes
reach other subscribers coalesced to `STATE_INTERVAL` (250 ms), so a change
that is undone within the interval (a short command) can leave no delta. The
page's discard of a check is therefore best-effort across other clients'
short commands; the daemon's own pre-flight of `resonance.measure` is what
binds.

## Points of the port

* `resonance.last` is still read after the first state of a connection (and
  also if the subscription is refused). Read at the same time, a run ending
  between the two answers would be missed.
* While the store subscribes again (a new generation) or is refused, the
  page is not current: Check, Measure and Apply wait, with the existing
  sentence "Waiting for the daemon's state." The `state` topic had no such
  window.
* Timing differs as for the other pages: a `machine.state` change and the
  delta of this page's own command are sent at once, other changes at most
  every 250 ms (above).

## Tests

`resonance-kit.ts`: `state()` builds the three objects from `testkit.ts`
`doc()`; its arguments are `summary`, `session`, `running`, `machine`. State
is fed with `serve()` (snapshot) and `delta()` instead of `state.get`
answers and `state` notifications. The two job tests no longer pass a job
document (the section never read it).

One assertion changed, and had to: "a page loaded during a measurement"
lists the requests sent, now `objects.list`, `objects.subscribe`,
`resonance.last`, `subscribe` (was `state.get`, `resonance.last`,
`subscribe`). No other existing assertion changed.

Three new tests: nothing is subscribed or read on the `state` topic on any
connection; the results are read after the objects; nothing starts while a
new generation is subscribed again.

The recordings are unchanged: they hold no `state` notifications.
`record-resonance.mjs` subscribes only `event`; it still calls `state.get`
once (the unused `queue_while_measuring` field), and `state.get` stays.

## Browser

Headless Chromium, `--sim --pace 2` on a copy of `corexy-accel-ebb36.kdl`
(`max-accel 3000`, raised by reload). Scripts and logs:
`~/proj/kiseki-docs/bench-results/ksk-ehyq/` (`drive-1.log` is the full run
up to the connection cut, where the script's time limit ended it;
`drive-2.log` repeats that last part).

* Check X passed and enabled Measure. A reload discarded the check ("the
  daemon had no machine"), as did `machine.home` and a `G0`.
* A 20 to 70 Hz measurement showed progress and a result (48.0 Hz). A second
  page during it read "A measurement is running.", starts disabled.
* Apply gave the daemon's answer. A failed later run showed beside the
  earlier result. A reload showed the result as cleared.
* Stop from a second page ended a Y run; both pages showed the message.
* Connection cut and restored mid-run: starts disabled, no note left.
* The pages sent no `state.get` and subscribed only `event`, `console` and
  the three objects (request log of `drive-2.log`).
* The only console error was the failed reconnect during the deliberate cut.

Not seen in the browser: a job (component and view tests only), the 60 s
expiry (view test only).

## Checks

`(cd web && npm ci && npm run check && npm run lint && npm test && npm run
build)`: svelte-check 0 errors, 0 warnings; eslint clean; vitest 12 files,
**196 passed** (193 before); build OK (250 kB JS). No Rust file changed, so
no cargo checks (the daemon was built for the browser run).

## Choices for the user

None beyond the brief wait during a new generation, above.

## Commits

The port: `web (ksk-ehyq): resonance section on the object model`; then the
docs and beans commit. Ids on the bookmark `resonance-om`.
