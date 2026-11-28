# Kiseki web front end

Svelte 5 + TypeScript + Vite; charts with uPlot. The live monitor is the
first section (`#/monitor`); the control and configuration front ends are
meant to grow here as further routes (`src/routes.ts`). See
`docs/monitor.md` ("Web UI") for what each panel shows.

## Build (what `kiseki-monitor --web` serves)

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
# The dev server with hot reload; /ws and /history are proxied to the
# monitor (KISEKI_MONITOR=http://host:port to point elsewhere)
cd web && npm run dev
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

`npm run shots -- URL OUTDIR` takes screenshots at desktop, laptop and
phone sizes in both schemes and reports console errors (needs a Chromium;
`CHROMIUM=/path` or `/snap/bin/chromium`).
