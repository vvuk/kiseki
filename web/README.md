# Kiseki web front end

Svelte 5 + TypeScript + Vite; charts with uPlot; Tailwind 4, Bits UI and
components from shadcn-svelte for the generic controls; Lucide icons;
Inter and JetBrains Mono bundled (`@fontsource-variable/*`: nothing is
fetched at run time, the printer may be offline).

**The shell** (`src/lib/shell/`, `docs/proposals/web-ui-proposal.md`
section 3) frames every tab:

- the top bar (`TopBar.svelte`): the printer's name (the hello; below
  900 px at the start of the heaters' row), the **state pill** (the
  daemon's `summary` in words and colour; while printing or paused the
  percent and time left from the `job` object; a fault's reason), a
  **chip per heater** (`heaters.*`: now / target), the devices whose link
  works (`devices.*`), the settings menu (`SettingsMenu.svelte`: colour
  scheme, tabs left or top), log out when a token is in use, and the
  **emergency stop** (`estop`: one click, no confirmation, one request
  per click, enabled whenever the link is open; "Stop" at phone width).
  The words come from `status.ts` (pure functions, `status.test.ts`).
- **Only live state is shown.** The pill, the heater chips, the devices
  and the fault banner show the printer only while the link is open and
  this connection's snapshot has arrived (`App.live`). Otherwise the
  pill says why: "Connecting", "Disconnected", "Updating" (open, before
  the snapshot: after every reconnect), "State unknown" and the reason
  (the subscribe refused), "Not logged in" (the login form shows: the
  shell's link is `closed` and the stop disabled) or "Not connected".
- the banners (`Banner.svelte`, sticky under the top bar): an API
  version mismatch, a lost connection, a fault with its reason and the
  motors' release, the config's errors, the daemon's last error, and a
  failed request of any tab or panel, one line per method, each kept
  until dismissed or until that method is sent again: "Refused" (the
  daemon's error answer), "No answer" (sent, then the connection was
  lost: it may or may not have reached the daemon; never re-sent) or
  "Not sent" (no connection).
- the tabs (`Shell.svelte`, the entries of `src/routes.ts` with a Lucide
  icon each): on the left or along the top (a per-browser setting,
  `localStorage` `kiseki.tabs`), a bottom bar below 900 px. Hash routing:
  `#/monitor`, `#/dashboard` (`#/control` leads there), `#/calibration`.
  On a layout tab the top bar has "Edit layout".
- **one connection for the whole app** (`app.svelte.ts`, `App`, given to
  the components by context: `useApp()`), opened unless a login is known
  to be needed (it does not wait for `/api/auth`): an `ApiClient`, one
  `ObjectStore`, the request sender (`run`: one request per click, never
  re-sent, `busy` per method, the refusal in `failures`, the banner), and
  the event log and shared console (the daemon replays them only to a
  new subscriber, so they are kept here). A part of the page `attach`es
  with the objects it wants and a port (`hello`, `note`, `change`,
  `objects`, `event`); detaching drops its wants. Want changes in one
  task make one `objects.subscribe`. A port callback that throws is
  caught: the other parts still hear the event, and the error goes to
  the panel the part was attached from (its frame shows it). The monitor's feed is a stream of
  its own (`/monitor/ws`).

### Panels and layouts

The Dashboard (`src/routes/Dashboard.svelte`) is a grid of panels
described by the layout document (`src/lib/panels/layout.ts`; stored in
this browser, `localStorage` `kiseki.layout`, by `store.svelte.ts`):
per tab the columns (1..24), the rows (`fixed` px, the tab scrolls, or
`fit` N: the window's height under the grid divided into N rows, at
least 40 px), the gap, and each panel's type, place and size in cells.
Unknown panel types and a newer version are kept, never dropped; an
unreadable text is kept too (`kiseki.layout.unreadable`).

- `Grid.svelte` puts the panels on gridstack.js (loaded on demand):
  static outside edit mode; in edit mode a panel drags by its header and
  resizes from its edges, never below its type's minimum; below 900 px
  one column in reading order, no gridstack (crossing 900 px keeps the
  panels mounted). Positions have one source, the layout: gridstack
  reads a panel's place only from what the grid writes from the layout
  just before it reads; a column change settles panels that would
  overlap in the document, so the screen, the stored document and a
  reload agree.
- `PanelFrame.svelte`: header (title, the panel's own line through
  `Aside.svelte`, "values not live", the basic/advanced switch where a
  type has both, maximise, menu), remove in edit mode, an error boundary.
  It registers the type's wants while mounted and hands the panel
  `objs`: only the objects of that want, each only once the store holds
  every field it asks for (`Objects.narrow`). The body is a container
  (`@container panel (...)` in a panel's style).
- Edit mode (`EditBar.svelte`, `Library.svelte`): grid settings, the
  panel library (click or drag onto the grid), Import and Export of the
  document as a JSON file, Reset to default, Cancel, Save. Nothing is
  stored before Save. Save asks before replacing a newer version or a
  layout another browser tab saved meanwhile (outside edit mode that
  tab's layout is shown at once); a write the browser refuses (storage
  full or off) says "Not saved" and edit mode stays open.

**Adding a panel type**: a component in `src/lib/panels/` taking
`PanelProps` (`app`, `objs`, `view`, `options`, `setOptions`, `size`;
read `objs`, never `app.objs`, and expect any object to be absent; send
with `app.run`, enable by `control/controls.ts`); an
entry in `PANELS` (`registry.ts`) with its title, group, sizes (basic,
advanced, min, in cells of a 12-column grid), `hasAdvanced`, defaults,
`want` (the objects it reads: the frame registers them) and a line for
the library; a component test. State that outlives one render (a list
read on every hello, a pick) goes in a small model attached to `App`
(`control/files.svelte.ts` is the pattern). The old control page's parts
are the eight types in `src/lib/panels/control/` (their look,
`control.css`, is the old page's until stage 2).

### The emergency stop and overlays

The stop must take the first click (and Enter or Space) whatever is
open. Rule for every overlay this app adds (menu, tooltip, popover,
dialog, sheet):

- it never blocks pointer events on the page: no modal menus or
  popovers. Bits UI's `preventScroll` (on by default for menus and
  popovers) puts `pointer-events: none` on `<body>` while open; the
  wrappers in `src/lib/ui/dropdown-menu/dropdown-menu-content.svelte` and
  `src/lib/ui/popover/popover-content.svelte` default it to `false`.
  Keep that default in any wrapper added later (a dialog's or sheet's
  focus trap and backdrop included);
- it never covers the top bar (a backdrop starts below it);
- nothing a panel does covers the top bar or the banners: a maximised
  panel sits below both (measured, again when a banner comes or goes
  and on scroll); the grid is its own stacking context, so a dragged or
  resizing panel stays under the banners (sticky under the bar,
  z-index 40), the menus and tooltips (50) and the top bar (10001); the
  library's drag helper is held at 30 (`Grid.svelte`, "Stacking");
- independently, `.estop` has `pointer-events: auto`, so it takes the
  click even under a `<body>` set to none.

jsdom cannot see any of this (no hit testing). `scripts/estop-check.mjs`
checks it in Chromium at 1440 and 390 px: menu open, one click on the
stop, exactly one `estop` frame; a tooltip open, the same; the menu
opened from the keyboard, Tab reaches the stop, Enter and Space send one
each; with `TOKEN` set, after log out the stop is disabled and the bar
shows no state. Run it by hand before a stage lands (it faults the
simulated machine and latches the fault in the daemon's data directory:
give it its own; not part of `npm test`, which has no Chromium):

```sh
npm run build
# its own Unix socket and data directory, so it does not collide with
# another daemon or leave a latched fault in the printer's own
CFG=../configs/printers/ender3-skr-mini-test-fixture.kdl
ks-printer token add --config $CFG --data /tmp/k-check check   # prints the token
ks-printer serve --config $CFG --sim --listen 127.0.0.1:8795 --socket /tmp/k-check.sock \
  --data /tmp/k-check --static dist --require-token
TOKEN=<the token> node scripts/estop-check.mjs http://127.0.0.1:8795/
node scripts/layout-check.mjs http://127.0.0.1:8795/ /tmp/layout-shots
```

(Without `--require-token` and `TOKEN` the log-out section is skipped.
`layout-check.mjs` does not log in: run it against a daemon without
`--require-token`.)

`estop-check.mjs` also covers the Dashboard: a panel's menu open, a
panel maximised under the fault banner (and following it as the fault
goes and comes back), edit mode with the library open, and a panel held
mid-drag with its box over the stop and the banners. Every case judges
"covered" by hit testing a grid of points over the stop and every
banner (a lifted panel is made hit-testable for that measurement:
gridstack makes it transparent to hits) and asserts `<body>` is never
`pointer-events: none`. `layout-check.mjs` drags and resizes panels
with the mouse, checks that nothing moves outside edit mode, that Save
stores the moves and a reload shows them, the fit rows and maximise, a
panel dragged in from the library, a panel removed and Cancel, and a
column change (the edit screen, the stored document and a reload agree
cell by cell; Cancel restores the screen); it takes screenshots. Its
library drag stops gridstack's `dragstart` CustomEvent at the window:
Playwright's mouse takes it for a native drag and would wait forever
for drag data (a person's mouse is not affected).

The build writes `dist/THIRD-PARTY-NOTICES.txt`: each npm package whose
code is in the bundle, with its version, licence and licence file
(`vite.config.ts`, `notices`).

Chromium: `CHROMIUM=/path/to/chrome`, else `/snap/bin/chromium`, else
Playwright's own download (`npx playwright-core install
chromium-headless-shell`; on a machine without its system libraries,
`libnss3`, `libnspr4` and `libasound2` extracted with `apt-get download`
and `dpkg -x` and put on `LD_LIBRARY_PATH` work).

Three tabs inside it (`src/routes.ts`): the live monitor (`#/monitor`, fed by
`ks-printer`'s telemetry; `docs/monitor.md`, "Web UI"), the Dashboard
(`#/dashboard`, the panels above; `docs/user/06-running-kiseki.md`) and the
calibration page (`#/calibration`, fed by `ks-printer`: one section per
procedure in `src/lib/calibration/procedures.ts`: the eddy probe
and the resonance
measurement). Each page
talks to the server that served it. The monitor's feed (`/monitor/ws`,
`/monitor/history`) is served by `ks-printer` itself, so every page
works on the daemon's port (`ks-printer replay FILE` answers the same
paths over a recording). After a lost feed the page asks `/monitor/history`
for an empty range and shows why (`src/lib/monitor/feed.ts` `probeFeed`:
`404` telemetry off, `503` busy or the feed failed, with the daemon's
message). `npm run dev` proxies `/api/` and `/monitor/` to the daemon. A configuration front end is
meant to grow here as a further route.

## Styling and themes

`src/styles/app.css` is the stylesheet: Tailwind's theme and utilities
(not its reset, preflight: the existing pages are styled without it),
`tw-animate-css`, and `theme.css`, Kiseki's tokens, mapped into
Tailwind's theme (`bg-surface`, `text-text-2`, `text-fault`, and the
names the shadcn-svelte components use: `bg-primary` is the accent,
`bg-accent` its soft tint, `bg-popover` the surface). `theme.css` has two
layers of CSS custom properties on `<html>`: the palette per scheme,
"Paper" (light) and "Graphite" (dark, `data-theme="dark"`), and semantic
tokens over it (`--heater-extruder`, `--heater-bed`, `--heater-chamber`,
`--state-*`, `--panel-radius`, `--control-h`, the type scale). The
existing pages' variables (`--surface`, `--border`, `--text-2`, `--dev-N`,
`--ser-N`, `--ramp-N`, `--s1`..`--s6`, `--f-*`) are part of the palette and
keep their meaning. The scheme follows the system unless the settings
menu chose one (`src/lib/theme.svelte.ts`, `localStorage`
`kiseki.theme`); canvas code reads colours with `cssVar`, `devColor` and
`serColor` and redraws when `theme.version` moves. The base rules sit in
Tailwind's `base` layer, so a utility class wins over them; a Svelte
component's scoped style (unlayered) wins over a utility on the same
element.

`src/lib/ui/` holds the shadcn-svelte components (version 1.8.2 of its
registry: button, tooltip, dropdown menu, popover), copied in and owned
here (MIT, `src/lib/ui/LICENSE.md`); they import `$lib/utils.js`
(`cn`, prop types). Tailwind scans every source file, so a class name
of the old pages that happens to be a utility (`grid`, `grow`,
`hidden`, `table`, `fixed`, `border`) also gets that utility's rule;
today the pages' scoped styles set the same or stronger rules. Prefer
names that are not utilities in old-page code. Add another with
`npx shadcn-svelte@1.8.2 add NAME` in a scratch project with a
`components.json` whose `ui` alias is `$lib/ui`, then copy it in (the
CLI would rewrite `app.css`). Icons: `import XIcon from
'@lucide/svelte/icons/x'`, one import per icon, so only those used are
bundled.

The panels and the calibration page read the daemon's object model
(`docs/proposals/api-object-model-proposal.md`) through the app's one store,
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

The control panels' buttons send one request per click and never re-send
one (`App.run`, `src/lib/control/actions.ts`); which are enabled follows the
daemon's `summary` (`src/lib/control/controls.ts`, the table of
enable rules) and the daemon's refusal
is shown in the shell's banner. Jog (`machine.jog`, one at a time: disabled
while one runs), per-axis home, heater targets and all off
(`heater.set_target`, `heater.off_all`; all off enabled only while the
printer is idle, `allOffBlocked`, with the reason as its tooltip), a slider per fan whose `rule` is null (`fan.set`; put back
on the fan's duty after a refusal), the macros of `macros.list` that are
visible (`src/lib/control/Macros.svelte`: a form for the parameters, run
as a `gcode.run` line built by `macroLine`) and a download link per file
(`GET /api/files/NAME`; the login cookie goes with it).

## Build (what `ks-printer` and its `replay` serve)

```sh
cd web
npm ci
npm run build          # -> web/dist
```

`ks-printer` (the daemon and `replay`) serves `web/dist` found next to
its binary or in the source tree it was built from; `--static DIR` names
another directory. Without a build it serves a page that says how to build. Cargo never needs
Node.

## Develop

```sh
# A daemon on the simulator: every page's data source. `/api/` and
# `/monitor/` (the Monitor page's feed) are proxied to it
# (KISEKI_DAEMON=http://host:port to point elsewhere); the daemon checks
# the WebSockets' Origin, so the dev server's must be allowed. With
# `--require-token` the page shows its login form (src/lib/Login.svelte).
cargo run -p kiseki-printer -- serve --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim --socket /tmp/k-dev.sock --allow-origin http://localhost:5173
# The dev server with hot reload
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
app's one connection (`src/lib/shell/app.test.ts`: wants attached and
dropped, one request per click with several parts attached), the
control panels' state and typed requests (`control/panels-state.test.ts`)
and their enable rules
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

`src/lib/panels/layout.test.ts` covers the layout document (validation,
the default, unknown types and newer versions kept, migration, an
unreadable store, import and export), the fit-mode rows, the registry
and edit mode's Save, Cancel and Reset; `frame.svelte.test.ts` the
frame (wants live and die with a panel, the error boundary, the
placeholder, maximise and Esc) and the Dashboard in jsdom (static
outside edit mode, remove, Cancel, Save, the library).

`src/lib/shell/Shell.test.ts` mounts the shell on a fake socket: the
state pill per summary, the heater chips from the objects and a heater
added later, the stop (disabled until the link opens and after it
closes, exactly one `estop` per click, the refusal in the banner), the
tabs setting and the scheme from the settings menu (opened with the
keyboard), log out only with a token. Under vitest the Tailwind plugin
is off (the tests need no styles).

`npm run shots -- URL OUTDIR` takes screenshots at desktop, laptop and
phone sizes in both schemes and reports console errors (needs a Chromium;
`CHROMIUM=/path` or `/snap/bin/chromium`).
