# Web UI redesign: tabs of movable panels on a user-chosen grid

Status: **design accepted (user, 2026-12-15), nothing built.** Section 12
lists what the user decided; every other choice here is **PROPOSED**.
Lific: K-842 (feature), plan K-PLAN-26, stages K-843 to K-848 (section
11).

Mockups (a private design canvas, five screens):
<https://claude.ai/artifact/AcmBfbcc7szGvwC1uCSvE9>

1. the dashboard while printing (dark, tabs on the left),
2. editing a layout (grid settings, drag, resize, the panel library),
3. three panels in their basic and advanced form,
4. a user-made tab on a 2-column grid of 460 px rows (light, tabs on top),
5. the phone view.

Clean-room: the request names Fluidd and Mainsail as inspiration. The
first version of this document and the mockups were made without opening
either. The user then allowed their screenshots and user documentation to
be looked at for this design, never their code (user, 2026-12-15); their
documentation sites were read for a feature checklist (section 6a). The
look, the layout model and all code are Kiseki's own.

## 1. What is wrong today

`web/` has three fixed pages (`src/routes.ts`): Monitor, Control and
Calibration. Each is a fixed 12-column arrangement of `Panel`s written
into its route file (`Control.svelte` 719 lines, `Monitor.svelte` 1063).
It works, and its data layer is sound, but as a printer front end:

- Nothing can be moved, resized, hidden or added. The control page's order
  (machine, job, jog, files, macros, console, events) is the order it was
  built in, not the order of use.
- What matters during a print is scattered: the Z offset buttons sit in
  the Job panel, the fan sliders in Machine, the speed and flow factors
  in a third place (`control/FactorControls.svelte`).
- The state of the machine is one line of text on one page. On the
  Monitor and Calibration pages there is no emergency stop and no state.
- Every control is a default-styled button; there are no icons, no
  grouping by importance, no difference between "always needed" and
  "rarely needed".
- The theme is two fixed colour schemes cycled by one button.

What is good and stays: the typed API client, the object store with
merged wants (`src/lib/api/objects.ts`), the enable rules per daemon
summary (`src/lib/control/controls.ts`), one request per click and never
a re-send (`view.svelte.ts`), the monitor store and uPlot charts, the
schema checks against the Rust types, and the component tests.

## 2. Principles

1. **The stop and the state are always on screen.** The top bar holds the
   printer's name, the daemon summary, the heaters at a glance and the
   emergency stop, on every tab, in every layout, on the phone. It is not
   a panel and cannot be removed.
2. **Everything else is a panel.** A panel is a self-contained component
   that says which objects it wants and which requests it sends. A tab is
   a grid of panels. The shipped tabs are layouts like any other.
3. **Basic first, advanced in place.** Each panel opens in a basic form
   that holds what is needed mid-print; the same panel grows into its
   advanced form. No setting lives only on another page.
4. **The daemon decides what is allowed.** A control that the daemon
   would refuse in the current summary is shown disabled with the reason
   (as `controls.ts` does today), never hidden: the layout does not jump
   when a print starts.
5. **Use libraries for the generic parts**, own code for what is
   Kiseki's: the grid engine, menus, dialogs, sliders and icons come from
   libraries; the panels, the stores and the charts are ours.
6. **Works offline.** The printer's network may have no internet:
   fonts, icons and every library are bundled into `web/dist`; nothing is
   fetched from a CDN.

## 3. The shell

```
+--------------------------------------------------------------------+
| Kiseki | printer | [state pill] nozzle bed chamber | devices | STOP |
+------+-------------------------------------------------------------+
| tabs |  banner (fault, refusal, lost connection) when there is one |
|      |  the active tab's grid of panels                            |
+------+-------------------------------------------------------------+
```

- **State pill**: the daemon summary in words and colour (`idle`,
  `printing 42% · 1h 38m left`, `paused`, `faulted: <reason>`,
  `connecting`, `no device`, `config error`, `shutdown`). Clicking it
  opens the Machine panel's content as a popover (devices, motors, homed
  axes, recover, reconnect).
- **Heater chips**: every heater with current and target, and the
  sensors the user pins. A click opens the Temperatures panel as a
  popover, so a target can be changed from any tab.
- **Emergency stop**: one click, no confirmation, as today. It takes the
  first click whatever is open: no overlay (menu, tooltip, popover,
  dialog, sheet) blocks pointer events on the page or covers the top bar
  (section 14, "The emergency stop and overlays").
- **Banner**: the daemon's refusals and faults, with the action that
  resolves them (Recover, Reconnect, Reload config). Replaces the control
  page's banner and applies to every tab.
- **Tabs**: on the left (icons with labels, collapsible to icons) or
  along the top; a per-browser setting. Below 900 px the tabs become a
  bottom bar and every grid becomes one column in the panels' reading
  order (mockup 5).
- The login form, the URL hash routing (`#/tab-id`) and one WebSocket per
  app (today each page opens its own) stay or follow from the above.

## 4. The layout model

One document describes everything a user can arrange:

```json
{
  "v": 1,
  "tabs_at": "left",
  "theme": { "scheme": "system", "accent": "blue", "density": "normal" },
  "tabs": [
    {
      "id": "dashboard", "name": "Dashboard", "icon": "layout-grid",
      "grid": { "columns": 12, "rows": { "mode": "fixed", "px": 88 }, "gap": 12 },
      "panels": [
        { "id": "p1", "type": "job", "x": 0, "y": 0, "w": 4, "h": 4,
          "view": "basic", "options": {} }
      ]
    }
  ]
}
```

- **Columns**: 1 to 24 per tab.
- **Rows**, two modes, per tab:
  - `fixed`: every row is `px` high (40 to 800) and the tab scrolls.
    "5 columns, 100 px rows" and "2 columns, 500 px rows" are this.
  - `fit`: `{ "mode": "fit", "count": 5 }`: the window's height under
    the top bar is divided into `count` rows, recomputed on resize; the
    tab does not scroll. "5 columns and 5 rows that scale with the
    window" is this. A minimum row height (40 px) keeps a short window
    usable by falling back to scrolling.
- **Panels** have a position and a size in cells, a `view` (`basic` or
  `advanced`) and `options` owned by the panel type (which heaters a
  temperature panel shows, a chart's time span, a camera's address). The
  same type may appear several times.
- Each panel type declares a minimum size and a default size per view;
  the grid refuses a smaller resize. Switching a panel to advanced grows
  it to that view's default size if it is smaller, pushing the panels
  below it down; switching back restores the size it had.
- **Edit mode** (mockup 2) is explicit: "Edit layout" turns on dragging
  by the panel header, resize handles, the remove button, the grid
  settings bar and the panel library; Save or Cancel leaves it. Outside
  edit mode nothing moves, so a slider drag on a touch screen can never
  move a panel.
- **Tabs**: add, rename, pick an icon, reorder, duplicate, delete, reset
  a shipped tab to its default. Shipped defaults: Dashboard, Tune, Files,
  Calibrate, Monitor, Console. An unknown panel type or a newer `v` in a
  stored layout is kept and shown as a placeholder, never dropped.
- **Maximise**: any panel can fill the tab temporarily (a header button,
  Esc returns); it does not change the layout.
- Import and export of the document as a JSON file.

## 5. The panel contract

A registry maps a type id to its definition:

```ts
interface PanelDef<Options> {
  type: string;                    // 'temperatures'
  title: string;
  group: 'printing' | 'machine' | 'diagnostics' | 'calibration';
  component: Component<PanelProps<Options>>;
  sizes: { basic: Size; advanced: Size; min: Size };
  hasAdvanced: boolean;
  defaults: Options;
  /** Shown in the library; false hides a panel the printer cannot use
   *  (no probe: no mesh panel). */
  available(objs: Objects): boolean;
}
interface PanelProps<Options> {
  app: App;            // the one connection: store, requests, enable rules
  view: 'basic' | 'advanced';
  options: Options;
  setOptions(o: Options): void;
  size: { w: number; h: number; px: { w: number; h: number } };
}
```

- A panel registers its wants with the object store when mounted and
  drops them when unmounted (the store already merges wants per owner),
  so a tab subscribes to exactly what is on it.
- Requests go through one app-level sender that keeps today's rules: one
  request per click, busy state per method, the daemon's refusal to the
  banner.
- The panel frame (header, the basic/advanced switch, maximise, the
  menu, the error boundary) is one shared component; a panel that throws
  shows its error in its own frame and the rest of the tab keeps working.
- Panels adapt to their pixel size with container queries, not the
  window's width: a Temperatures panel 3 cells wide drops the power
  column; 2 rows high it drops the chart.
- This registry is also the seam for panels from extensions later
  (`docs/proposals/plugin-interface-proposal.md`); nothing here builds
  that.

## 6. The panels

"Have" means the API on `main` already serves it.

| panel | basic | advanced | needs from the daemon |
|---|---|---|---|
| Job | file, percent, bar, elapsed, remaining, finish time, layer, height, speed; pause, resume, cancel (confirmed) | line and byte counters, the heater holds, the job's output, the last job's report | have (`job`, `job_report`, `motion`) |
| Temperatures | a row per heater: now, power, target field, off; sensors; preheat presets; all off | the chart with its span, control kind and limit per heater, time to target, calibrate a heater, edit presets | have, except: history before the page opened (section 9), presets storage |
| Live tune | Z offset with step buttons, speed, flow, part fan | pressure advance and smooth time, speed and accel limits, the shaper in use, back to the config's values | have (`gcode_offset.*`, `factors.set`, `fan.set`, `SET_VELOCITY_LIMIT`, `SET_PRESSURE_ADVANCE`); missing: the pressure advance in force as an object field |
| Toolhead | position, homed marks, jog pad with step, home, extrude and retract | axis limits, per-axis home, release and enable motors, jog speed, move to a position, extruder length and speed, endstops, motor position and mesh correction | have (`machine.jog`, `machine.home`, `machine.endstops`, `toolhead`, `machine`) |
| Objects | the plate with the job's objects, the current one marked, click to exclude (confirmed) | the list with names | have (`job.objects`, `job.exclude_object`) |
| Console | the shared console with history, input with recall, filters (commands, events) | macro and command completion from `macros.list` | have (the `console` topic replays 200 entries) |
| Files | list, print, upload with progress, delete, download | sort, search | have; missing: modified time, print time, filament, thumbnail (section 9) |
| Macros | the visible macros as buttons by group, a form for parameters | hidden macros, the call line | have (`macros.list`) |
| Machine | devices with link state, motors, homed axes, recover, reconnect | reload config, abort, clear queue, skip dwell, config errors, daemon version | have |
| Fans and outputs | every fan: a slider when free, its rule when bound; LEDs shown | per-fan heater link | have; missing: `led.set` |
| Bed mesh | the height map, range, when measured; measure, Z tilt | a 3D view, the points | have (`mesh.get`, `mesh`) |
| Input shaper | the shaper in use per axis, the last measurement's plot | link to the calibration tab | have (`shaper`, `resonance.last`) |
| Temperature chart | chart only, any span, chosen series | | as Temperatures |
| Camera | an image or stream from an address the user gives | | none: not core (decisions, 2026-11-30); the address is a panel option |
| Monitor panels | queue health, toolhead trace, segment queues, motors, motion, thermal, links and clocks, events, host cost: each of today's Monitor `Panel`s as a panel type | | have (the monitor feed; "telemetry off" shown in the panel) |

### 6a. Checked against the Fluidd and Mainsail user documentation

Both arrange cards in a fixed number of columns per screen class and let
the user reorder, move between columns, hide and collapse them. Neither
offers a free grid with a chosen column count and row height, resizable
panels or user-made tabs: that is where this design goes further. What
their documentation shows users expect, and this design did not yet say:

- **Confirmations are settings**: per action (cancel a job, all heaters
  off), on by default for cancel; the emergency stop never asks.
- **A slider lock for touch screens**: a slider must be unlocked (a tap)
  before it moves, with an automatic relock; a setting, on by default on
  touch devices.
- **Keyboard shortcuts**, opt-in, with a reference on `?`: jump to a tab,
  pause, cancel, home; the emergency stop on a chord that also works
  while a text field has the focus.
- **Chart legend rows toggle their series**; presets may set a fan as
  well as heaters; a target of 0 is off.
- **Print progress in the browser tab** (title and icon).
- **Macros**: groups with a colour, and visibility by printer state
  (hidden while printing); the daemon's `visible` and `group` cover the
  first half.
- **Layouts per screen class**: they keep one arrangement each for
  phone, tablet, desktop and wide. Here a tab has one grid, and below
  900 px it becomes one column in reading order; a separate arrangement
  per class is left out until someone misses it.
- Beyond Kiseki's core today, so not in this plan: a G-code viewer,
  thumbnails and slicer details in the file list, a job queue, print
  history and statistics, timelapse, spool management, several printers
  in one page, a config file editor.

Calibration (eddy probe, resonance) stays a full-width guided page
inside the Calibrate tab: a step-by-step procedure with its own state
does not gain from being cut into movable pieces. It is one panel type
that asks for the whole tab.

## 7. Themes

"Basic theme support" is:

- **Scheme**: system, light ("Paper") or dark ("Graphite"), as today's
  `theme.svelte.ts` but chosen from a menu.
- **Accent**: one of about six validated accent colours.
- **Density**: normal or compact (spacing and row heights of controls).
- All of it is CSS custom properties on `<html>`
  (`src/styles/theme.css` grows a second layer: semantic tokens such as
  `--heater-extruder`, `--state-printing`, `--panel-radius` over the
  palette). Canvas code keeps reading colours through `cssVar` and
  redrawing on `theme.version`.
- A user theme file (a JSON map of token overrides, imported in
  Settings) is a later, small step once the tokens are stable; no theme
  editor is proposed.
- Fixed meanings stay fixed in every theme: fault red, warning amber,
  the emergency stop. Series that must be told apart differ in lightness
  as well as hue.

## 8. Libraries

| need | proposal | why | alternative |
|---|---|---|---|
| grid: drag, resize, columns, row height, one column on a phone, touch | **gridstack.js** behind a thin Svelte wrapper (`Grid.svelte`, about 150 lines) | framework-independent and mature; a column count and a cell height in px are its native options; "fit" mode is a recomputed cell height; serialises to the x/y/w/h the layout document stores | a Svelte-only grid library (smaller, Svelte 5 support to be verified); writing one (not worth it) |
| menus, dialogs, popovers, tooltips, sliders, selects, toggle groups | **Bits UI** (headless, Svelte 5), styled with our tokens | accessibility and keyboard handling done; no second styling system next to the scoped CSS the project has | shadcn-svelte (Bits UI plus Tailwind: quicker to a finished look, adds Tailwind and its build step) |
| icons | **Lucide** (`@lucide/svelte`), imported per icon | one consistent set, tree-shaken | hand-drawn SVG (does not scale) |
| charts | **uPlot**, as today | fast, already integrated and tested | |
| fonts | Inter and JetBrains Mono through `@fontsource`, bundled | offline; tabular numbers for readouts | system fonts only |
| later: config editor | CodeMirror 6 | when the configuration front end starts | |
| later: 3D mesh, G-code preview | three.js through Threlte, loaded on demand | heavy; only when a panel needs it | a 2D canvas (enough for the mesh map) |

Versions are to be checked at build time; each addition is a line in
`web/package.json` and nothing Cargo sees. Svelte 5, TypeScript and Vite
stay (decision 2026-11-28).

## 9. What the daemon would have to add

None of these blocks stages 0 to 2; each is an issue of its own.

1. **A UI document store** (section 12, decision 3): named, bounded JSON
   documents in the daemon's data directory (`ui.get`, `ui.set`,
   `ui.list`), for layouts and presets shared between browsers. Until
   then: the browser's `localStorage`.
2. **Temperature history for a freshly opened page.** The dashboard chart
   can read `/monitor/history` while telemetry is on; with telemetry off
   it can only draw from the moment the page opened. Enough for stage 2;
   a small heater history in the object model would remove the
   dependency.
3. **Pressure advance in force** as an object field (the limits and the
   factors are already there).
4. **File details**: modified time first; print time, filament and
   thumbnails are parsed today only in `ks-moonraker`. Moving that parser
   where the daemon can serve it is a design of its own.
5. **`led.set`** (named "later perhaps" in the explicit actions
   proposal) for a light control that is not a macro.

The rule that `ks` can do everything the web pages can (2026-12-12) is
not touched by layouts and themes: they are presentation, not
capability. A new capability a panel needs (items 3 to 5) gets its CLI
word with it.

## 10. What happens to the existing code

- `src/lib/api`, `socket.ts`, `auth`, `telemetry`, `monitor/store.ts`,
  `feed.ts`, `decimate.ts`, the calibration stores: unchanged.
- `control/view.svelte.ts` splits: the connection, the store and the
  request sender become the app-level `App`; what is specific to a panel
  moves into that panel. `controls.ts` stays as the one table of enable
  rules.
- `routes/Control.svelte` and `routes/Monitor.svelte` dissolve into
  panel components; `monitor/Panel.svelte` is replaced by the panel
  frame. `routes/Calibration.svelte` becomes the calibration panel.
- Tests: the existing component tests move with their panels; new unit
  tests for the layout document (validation, migration, unknown types),
  the grid maths of "fit" mode and the registry; `npm run shots` gains
  the default tabs in both schemes. `scripts/check-web.sh` is unchanged.

## 11. Stages

Each stage is one branch, lands on its own and leaves the app usable.

| stage | content | result |
|---|---|---|
| 0 | tokens and themes, fonts, icons, Bits UI; the shell: top bar with state pill, heater chips and stop, banner, tabs left or top; the shell's own connection (one connection per app is stage 1, section 14). The three existing pages shown as three fixed tabs inside it | the new frame around today's content |
| 1 | the layout document and its store (`localStorage`), `Grid.svelte` on gridstack, the panel frame and registry, edit mode with the grid settings and the panel library; today's control panels ported as they are onto a default Dashboard | movable, resizable panels; parity with today's control page |
| 2 | the printing panels redesigned with basic and advanced forms: Job, Temperatures (with chart), Live tune, Toolhead, Console, Files, Objects, Macros, Machine, Fans | mockups 1 and 3 |
| 3 | the Monitor's panels as panel types and a default Monitor tab; Bed mesh and Input shaper panels; the Calibrate tab | the old routes are gone |
| 4 | user tabs (add, rename, icon, duplicate, delete, reset), import and export, accent and density, maximise, keyboard shortcuts | mockup 4 |
| 5 | phone pass (bottom tabs, one column, touch sizes), Camera panel | mockup 5 |
| later | the daemon items of section 9, each with the panel that uses it | |

Stages 0 and 1 are the risk (the grid wrapper, the split of the control
view); stage 2 is the visible gain. Nothing here is hardware-dependent,
so no hwtest issues; "viewed in a browser against a `--sim` daemon and a
real printer" is the acceptance of each stage.

## 12. Decisions

1. **Grid library**: **decided (user, 2026-12-15): gridstack.js.**
2. **Components and styling**: **decided (user, 2026-12-15): Bits UI,
   Tailwind 4, and the shadcn-svelte components as the starting point**
   for the generic controls (button, input, dialog, menu, select,
   slider, tabs, tooltip). They are Bits UI plus Tailwind classes,
   copied into `web/src/lib/ui/` and owned by us. The user's condition:
   the result looks like the mockups, colourful and its own, not the
   library's default grey. So stage 0 replaces the library's neutral
   theme with our tokens before any panel is built (surfaces, accent,
   one colour per heater, state colours, radii, type), and the panels,
   which are most of what is seen, are our own design, not library
   parts. Tailwind 4 keeps the tokens as CSS custom properties, so
   runtime themes and the canvas code's `cssVar` work unchanged.
3. **Where layouts live**: **decided (user, 2026-12-15): the browser
   first** (`localStorage`, with import and export); a daemon store
   later (section 9).
4. **Monitor and Calibration**: **decided (user, 2026-12-15):** Monitor
   becomes panels, Calibration stays one guided page inside a tab.
5. **Default grid** of the shipped tabs: **decided (user, 2026-12-15):**
   12 columns, 88 px fixed rows.
6. **Default scheme**: **decided (user, 2026-12-15):** follow the
   system.
7. **File details and thumbnails, camera**: **decided (user,
   2026-12-15):** later and outside the core, as on 2026-11-30; the
   Camera panel of stage 5 only shows an address the user gives.

## 13. Not proposed

A G-code viewer, a job queue, print history, a configuration editor,
several printers in one page, user accounts, a theme editor, panels from
extensions. The layout model and the registry leave room for each.

## 14. As built: stage 0 (K-843)

Not landed; on its own branch for review. `web/README.md` describes the
structure.

- **Libraries** (in `web/package.json`, nothing Cargo sees): Tailwind
  4.3.5 through `@tailwindcss/vite`, Bits UI 2.24.1, the shadcn-svelte
  registry 1.8.2 (button, tooltip, dropdown menu, popover, copied into
  `web/src/lib/ui/` with their MIT licence; their `tailwind-variants`
  3.3.1, `tailwind-merge` 3.7.3, `clsx` 2.1.1, `tw-animate-css` 1.5.0),
  `@lucide/svelte` 1.92.0 imported per icon, `@fontsource-variable/inter`
  5.3.2 and `@fontsource-variable/jetbrains-mono` 5.3.1 bundled. The main
  chunk grew from about 270 kB to 465 kB (155 kB gzipped); the warning
  limit is 500 kB.
- **Tailwind without its reset.** Only Tailwind's theme and utilities are
  imported, not preflight, so the three existing pages render as before
  inside the shell. The base rules moved into the `base` layer so a
  utility class wins over them.
- **Tokens.** `theme.css` keeps the existing names (`--surface`,
  `--text-2`, `--dev-N`, `--ser-N`, `--ramp-N`, spacing, type) as the
  palette and adds `--accent-fg`, `--accent-soft`, `--accent-text`,
  `--hot`, `--cool`, `--chamber`, `--estop`, then semantic tokens over
  them: `--heater-extruder|bed|chamber`, `--state-idle|printing|paused|
  busy|warn|fault|off`, `--tint`, `--panel-radius`, `--radius-control`,
  `--control-h`, `--gap`, `--bar-h`, `--rail-w`. The colours are the
  mockups': Graphite `#0d1014` ground, `#6aa5ff` accent, orange nozzle,
  blue bed, green chamber; Paper `#f3f4f6` ground, `#1d5fd6` accent.
  shadcn's names map onto them in `app.css` (`primary` is the accent,
  `accent` its soft tint). Accent and density (stage 4) would override
  `--accent*` and `--control-h`/`--gap`/`--bar-h`.
- **Heater colours by name**: a heater whose name contains `bed` or
  `plate` takes the bed colour, `chamber` or `enclosure` the chamber
  colour, `hotend`, `extruder`, `nozzle`, `tool` or `e<N>` the extruder
  colour; any other a series colour by its position.
- **State pill words**: Idle, Printing, Paused, Bringing up
  (`connecting`), No device, Config error, Faulted, Shut down. Only a
  live view shows the printer's state: the link open and this
  connection's snapshot applied. Otherwise the pill says why there is
  none: "Connecting", "Disconnected · reconnecting", "Updating" (open, the
  snapshot not here yet: after every reconnect, also to a restarted
  daemon), "State unknown" with the reason (the subscribe refused; the
  store retries five times, then a reconnect tries again), "Not logged
  in" (the login form shows) or "Not connected" (the page closed the
  link). The heater chips, the devices and the fault banner follow the
  same rule: never the last connection's values. Printing and paused add
  `42% · 1h 38m left` (the parts the `job` object has), faulted the
  machine's reason, idle "running G28" while a command runs. Idle has a
  neutral pill with a green dot; every other state is tinted in its
  colour. The pill is not yet a popover (Machine panel, stage 2).
- **Heater chips** show every heater, `now / target°` with the target
  only when above 0. Sensors pinned by the user are stage 2.
- **Devices**: "N devices up" (or "N of M devices up" in amber) with the
  failed links in a tooltip; the text is hidden between 900 and 1279 px.
- **Printer name**: after the brand above 900 px; below 900 px it leads
  the second row (before the heater chips), truncated.
- **Emergency stop**: red, "EMERGENCY STOP", "STOP" below 560 px; one
  `estop` per click, also while one is in flight; enabled whenever the
  link is open, live or not (it can send then), disabled otherwise (not
  while the page refuses the daemon's API version, as before). Its
  title says why when disabled ("Log in to use the emergency stop",
  "Not connected"). The shell's connection opens unless a login is
  known to be needed, without waiting for `/api/auth` (which may fail
  while the socket works), as the pages' own do.
- **The emergency stop and overlays.** The stop takes the first click
  (or Enter, Space) whatever is open. Two independent guards: no overlay
  blocks pointer events on the page (the dropdown menu and popover
  wrappers in `web/src/lib/ui/` default Bits UI's `preventScroll`, which
  sets `pointer-events: none` on `<body>`, to off; the tooltip never
  set it), and the stop has `pointer-events: auto`, so it takes the click
  even under a `<body>` set to none. No overlay may cover the top bar (a
  later dialog's or sheet's backdrop starts below it). Before the fix, a
  click on the stop with the settings menu open only closed the menu.
  `web/scripts/estop-check.mjs` checks it in Chromium at 1440 and 390 px
  (menu open: one click one `estop`; a tooltip open; from the keyboard
  with the menu open, Tab reaches the stop, Enter and Space each send
  one; after log out the stop is disabled and no state shows). It runs
  by hand against a `--sim` daemon, not in `npm test` (it needs a
  Chromium).
- **Log out.** The login form replaces the page and the shell's link is
  `closed` (a new `Link` value of the socket: stopped by the page): the
  pill says "Not logged in", no heaters, devices, fault banner or
  reconnect banner, and the stop is disabled. After a token is removed
  while the page is open, the same once `/api/auth` says so.
- **Banner** (stage 0): an API version mismatch, the lost connection,
  the fault with its reason and the motors' release (while live), a
  failed stop (dismissible): "Refused" for the daemon's error answer,
  "No answer" when the connection was lost after it was sent (it may or
  may not have reached the daemon; never re-sent), "Not sent" without a
  connection. No action buttons yet (Recover stays on the
  control tab); config errors and the daemon's `last_error` stay on the
  control page.
- **Settings menu** (a dropdown in the top bar): colour scheme (follow
  the system, Paper, Graphite; `localStorage` `kiseki.theme` as before)
  and tabs left or top (`kiseki.tabs`, default left). Log out is its own
  icon button next to it, shown only with a token in use.
- **Tabs**: a 76 px rail of icon and label (not collapsible yet), or a
  strip under the top bar; below 900 px a bottom bar whatever the
  setting. Icons: Activity (Monitor), Sliders (Control), Crosshair
  (Calibration).
- **One connection for the shell**: `App` (`src/lib/shell/app.svelte.ts`)
  with its own `ApiClient` and `ObjectStore`. The control and calibration
  pages still open theirs: two WebSockets on those tabs. Sharing one
  needs a fan-out of the client's handlers and one store for all wants;
  that is the stage 1 split of `control/view.svelte.ts`.
- **The control page** lost its printer heading, state chip, emergency
  stop, API-version and reconnect banners and fault banner (the shell's
  now). It keeps the machine's state, its own connection's state, "values
  not live", the config errors, `last_error` and its own refusals. The
  calibration page and the monitor are unchanged (each keeps its own
  heading; the eddy and resonance sections keep their own stop button).
- **A fix on the way**: "values not live" on the control page and the
  eddy section stayed on after the subscription went live (their `live`
  read plain fields of the store); both views now mirror them as state.
