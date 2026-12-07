# Kiseki web front end

Svelte 5 + TypeScript + Vite; charts with uPlot. Three sections
(`src/routes.ts`): the live monitor (`#/monitor`, fed by
`kiseki-monitor --web`; `docs/monitor.md`, "Web UI"), the control page
(`#/control`, fed by `kiseki-printer`; `docs/user/06-running-kiseki.md`) and the
calibration page (`#/calibration`, fed by `kiseki-printer`: one section per
procedure in `src/lib/calibration/procedures.ts`: the eddy probe
(`docs/eddy-calibration-daemon-proposal.md` section 15) and the resonance
measurement (`docs/resonance-measurement-proposal.md` section 16)). Each page
talks to the server that served it. The monitor's feed (`/monitor/ws`,
`/monitor/history`) is answered by `kiseki-monitor --web` and forwarded by
`kiseki-printer` to it, so every page works on the daemon's port; the
monitor's own port serves the Monitor page alone. After a lost feed the
page asks `/monitor/history` for an empty range and shows why
(`src/lib/monitor/feed.ts` `probeFeed`: the daemon's `502` message when no
monitor runs). A configuration front end is
meant to grow here as a further route.

The control page and the calibration page read the daemon's object model
(`docs/api-object-model-proposal.md`) through one store per connection,
`src/lib/api/objects.ts`: each part of a page says which objects it wants
(`store.want(owner, {daemon: null, 'heaters.*': null, ...})`; `null` is
every field, `collection.*` every member); the store lists the objects
(`objects.list`, which also gives the daemon's order), merges the wants
into the one `objects.subscribe` the connection has, applies the full
values and then the deltas of topic `objects`, and subscribes again when
the wants change, on a new `generation` and after a reconnect. A page
keeps the store's immutable `Objects` look in `$state.raw` and reads
`objs.get<HeaterObj>('heaters.bed')` or `objs.members<FanObj>('fans')`.
The daemon has no `state` topic any more; `state.get` remains.

The control page's buttons send one request per click and never re-send
one (`src/lib/control/view.svelte.ts`); which are enabled follows the
daemon's `summary` (`src/lib/control/controls.ts`, the table of
`docs/daemon-front-door-proposal.md` section 5) and the daemon's refusal
is shown in the banner. Jog (`machine.jog`, one at a time: disabled
while one runs), per-axis home, heater targets and all off
(`heater.set_target`, `heater.off_all`; all off enabled only while the
printer is idle, `allOffBlocked`, with the reason as its tooltip), a slider per fan whose `rule` is null (`fan.set`; put back
on the fan's duty after a refusal), the macros of `macros.list` that are
visible (`src/lib/control/Macros.svelte`: a form for the parameters, run
as a `gcode.run` line built by `macroLine`) and a download link per file
(`GET /api/files/NAME`; the login cookie goes with it).

## Build (what `kiseki-monitor --web` and `kiseki-printer` serve)

```sh
cd web
npm ci
npm run build          # -> web/dist
```

`kiseki-monitor --web` serves `web/dist` found next to its binary or in
the source tree it was built from; `--static DIR` names another directory.
Without a build it serves a page that says how to build. Cargo never needs
Node.

## Develop

```sh
# A data source: a replay (or a live print, see docs/monitor.md)
cargo run -p kiseki-monitor -- --replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --web --plain
# The dev server with hot reload; /monitor/ws and /monitor/history are proxied to the
# monitor (KISEKI_MONITOR=http://host:port to point elsewhere)
cd web && npm run dev

# The control page: a daemon on the simulator. `/api/ws` and the rest of
# `/api/` (uploads, the token's login paths) are proxied to it
# (KISEKI_DAEMON=http://host:port to point elsewhere); the daemon checks
# the WebSocket's Origin, so the dev server's must be allowed. With
# `--require-token` the page shows its login form (src/lib/Login.svelte).
cargo run -p kiseki-printer -- --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim --allow-origin http://localhost:5173
```

## Checks

```sh
npm run check    # svelte-check + TypeScript, incl. the stream schema check
npm run lint     # eslint
npm test         # vitest: parsing, store, decimation, against the sample stream
npm run build
```

The typed stream model (`src/lib/telemetry/types.ts`) is checked against
the Rust types: `cargo test -p kiseki-monitor --test schema` compares
`src/lib/telemetry/fixture.json` with a record of every kind built from
the Rust structs (all fields set), and `npm run check` fails when the
fixture's shape and the TypeScript types differ
(`src/lib/telemetry/schema-check.ts`). After a Rust change:
`KISEKI_UPDATE_FIXTURE=1 cargo test -p kiseki-monitor --test schema`, then
fix `types.ts` until the check passes.

The typed API model (`src/lib/api/types.ts`) is checked the same way
against `kiseki-api`: `cargo test -p kiseki-api --test fixture` compares
`src/lib/api/fixture.json` with the hello, a request and a result per
method, the response envelope and a notification per topic, and
`src/lib/api/schema-check.ts` fails `npm run check` when the shapes or the
set of methods differ. After a Rust change:
`KISEKI_UPDATE_FIXTURE=1 cargo test -p kiseki-api --test fixture`.
`npm test` also runs the API client, the object store
(`src/lib/api/objects.test.ts`: snapshot then deltas, null fields, the full
active-toolhead delta, added and removed ids, a new generation, merged
wants, reconnect; pages' tests answer through `objects-testkit.ts`), the
control page's state, its typed requests and its enable rules
(`src/lib/control/controls.test.ts`: per summary, the macro call line), the
eddy calibration's steps and request rules (`src/lib/calibration/eddy.test.ts`:
one request per click, the step from `calibration.eddy`, nothing re-sent after a
reconnect) against a fake socket, and `EddyProbe.test.ts` mounts the
page (jsdom, a dev dependency) to pin which buttons exist and are
disabled on each step.
The resonance section's tests (`resonance-view.test.ts`,
`Resonance.test.ts`) replay exchanges recorded from `--sim` daemons
(`src/lib/calibration/resonance-recorded.json`); after a change to the
`resonance.*` answers, record them again with
`scripts/record-resonance.mjs` (its header gives the daemons to start;
`KISEKI_TOKEN` for daemons that require an API token).

`npm run shots -- URL OUTDIR` takes screenshots at desktop, laptop and
phone sizes in both schemes and reports console errors (needs a Chromium;
`CHROMIUM=/path` or `/snap/bin/chromium`).
