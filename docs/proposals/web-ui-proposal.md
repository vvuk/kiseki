# Web UI redesign: tabs of movable panels on a user-chosen grid

Status: **built through stage 5, not landed** (a branch stack,
`web-ui-s0` ... `web-ui-s5`). Section 12 lists what the user decided;
"Known gaps" (section 20) lists what is not built or not verified.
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
  (section 14, "The emergency stop and overlays"). It is enabled unless
  the page positively knows it cannot reach a printer: a login is
  needed, or the monitor feed said this server plays a recording and no
  printer API has answered the page since it loaded (an answering API
  always outranks the feed). A closed, reconnecting or failing link
  never disables it: a click then sends nothing, never later, and an
  alert says the printer was NOT stopped (section 18, "Fix round of
  stage 3" and "Delta round").
  *The stop's press* (stage 5 fix round, `shell/stop-press.ts`): a
  browser may spend a tap on stopping a momentum scroll, so the button
  gets `pointerdown` and `pointerup` but no `click`. For a touch or pen
  pointer the stop therefore acts on a `pointerup` (delta round of
  stage 5 for the slop and the contacts):
  - each contact (pointer id) that goes down on the stop is kept, with
    the stop's rectangle at that `pointerdown`; its `pointerup` and
    `pointercancel` are seen on the window, wherever they are delivered
    (a pen is not captured by the stop as a finger is);
  - the up sends when it is within 16 px (about a browser's touch slop)
    of the stop's rectangle at that contact's `pointerdown` or at the
    `pointerup` (a finger rolls a few pixels as it lifts; a banner may
    move the stop under a held finger); farther away it sends nothing:
    that is how a press is taken back;
  - several contacts on the stop (two fingers, a finger and a palm) are
    one press: the first of them to lift within the slop sends exactly
    one `estop`, and every contact then down on the stop is spent (its
    lift sends nothing); all lifting far away sends nothing; a contact
    going down after the send is a new press;
  - never on `pointerdown` (a finger resting on it or sliding onto it
    sends nothing), never on `pointercancel`, never on an up with no
    down on the stop; a pointer going down anywhere ends its earlier
    contact (an up the page never saw leaves no press waiting);
  - the one `click` that may follow a press that sent (within 800 ms, a
    pointer's click, not the keyboard's) is swallowed; a mouse
    `pointerdown` ends that window (a browser whose click is no
    PointerEvent then keeps a mouse click). A mouse and the keyboard keep the `click`; a held Enter or
  Space does not repeat. Each press is its own request, also while an
  earlier one is in flight (`App.estop`): two taps send two. The stop
  has `touch-action: none` (a press on it is never taken for a pan).
  (The calibration page's own Emergency stop, since removed for the
  top bar's, had the same rule.) Only the stops: other controls keep the browser's `click`,
  so a first tap on them during a fling can be lost; that is safe
  (Pause, say, is tapped again), while a control that fired during a
  scroll would not be.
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
  `estop` per click, also while one is in flight. Since the stage 3 fix
  round it is enabled unless the page positively knows it cannot reach
  a printer: a recording said so itself (section 18), or a login is
  needed (the page closed its link); a closed or reconnecting link or a
  missing or failing API never disables it, and a click then sends
  nothing and says so ("Not sent: not connected"), never re-sent later
  (until then: enabled whenever the link was open, disabled otherwise).
  Its title says why when disabled ("Connect to use the emergency stop",
  "A recording: there is no printer to stop"). The shell's connection opens unless a login is
  known to be needed, without waiting for `/api/auth` (which may fail
  while the socket works), as the pages' own do.
- **The emergency stop and overlays.** The stop takes the first click
  (or Enter, Space) whatever is open. Two independent guards: no overlay
  blocks pointer events on the page (the dropdown menu and popover
  wrappers in `web/src/lib/ui/` default Bits UI's `preventScroll`, which
  sets `pointer-events: none` on `<body>`, to off; the tooltip never
  set it), and the stop has `pointer-events: auto`, so it takes the click
  even under a `<body>` set to none. No overlay may cover the top bar (a
  later dialog's or sheet's backdrop starts below it). From stage 1:
  nothing a panel does covers the top bar or the banners either (a
  maximised panel sits below both and follows them; a dragged or resized
  panel stays under them: the grid is its own stacking context, the
  banners stick under the bar at z-index 40, the top bar is at 10001;
  section 15, "Fix round"). Before the fix, a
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
  heading; the eddy and resonance sections kept their own stop button,
  since removed: the top bar's stop is on every tab).
- **A fix on the way**: "values not live" on the control page and the
  eddy section stayed on after the subscription went live (their `live`
  read plain fields of the store); both views now mirror them as state.

## 15. As built: stage 1 (K-844)

Not landed; on its own branch (`web-ui-s1`, stacked on stage 0) for
review. `web/README.md` describes the structure and how to add a panel
type.

- **Library**: gridstack.js 14.1.1 (MIT), loaded on demand in its own
  chunk (97 kB, 27 kB gzipped). The main chunk is 505 kB (168 kB
  gzipped) after the fix round, over Vite's 500 kB warning, which stays
  as the reminder: splitting the routes is K-852. Its CSS is bundled;
  nothing comes from a CDN.
- **One connection.** `App` (`src/lib/shell/app.svelte.ts`) holds the
  `ApiClient`, the one `ObjectStore`, the request sender (`run`: one
  request per click, never re-sent, `busy` per method, `failures` in the
  banner), and the event log and the shared console (the daemon replays
  them only to a new subscriber, so a panel mounted later reads them
  from `App`). Parts of the page `attach` with a want and a port
  (`hello`, `note`, `change`, `objects`, `event` for events not seen
  before) and detach on unmount; the store merges the wants. The panel
  frame attaches the panel type's want, the Files, Macros and Objects
  models and the eddy and resonance views attach their own. The
  monitor's feed (`/monitor/ws`) stays its own stream.
  `control/view.svelte.ts` is gone: its requests are `control/actions.ts`
  (`Actions` over `App.run`), its files, macros and exclude-object parts
  are `control/files.svelte.ts`, `macros.svelte.ts` and
  `exclude.svelte.ts`; `controls.ts` stays the table of enable rules.
- **Top bar values while a panel subscribes.** Adding a panel changes
  the subscription, so the store has no snapshot of the new selection
  for a round trip. The top bar's `live` now means "a snapshot of this
  connection was applied" (what section 14 says), so the pill does not
  flash "Updating" when a tab or panel mounts; a panel's own "values not
  live" (in its frame header) follows the store (`App.panelsLive`).
- **Layout document** (`src/lib/panels/layout.ts`, stored by
  `store.svelte.ts` in `localStorage` `kiseki.layout`): `v` (1), `tabs`
  with `id`, `name`, `icon`, `grid` (`columns` 1..24, `rows` `fixed`
  40..800 px or `fit` 1..48 rows, `gap` 0..48 px) and `panels` (`id`,
  `type`, `x`, `y`, `w`, `h`, `view`, `options`). Out-of-range values are
  clamped and a notice says what was repaired; a panel is fitted into
  the grid and to its type's minimum. Unknown fields stay on their
  object; a panel of an unknown type is kept with every field and shown
  as a placeholder frame; a newer `v` is kept as text, the default is
  shown with a notice, Export gives the stored text back and Save asks
  before replacing it; a text that is no layout is copied to
  `kiseki.layout.unreadable`, the default shown, and the stored text left
  until a Save. `MIGRATIONS` is the hook (empty at version 1). Not in the
  document yet: `tabs_at` and `theme` (still `kiseki.tabs` and
  `kiseki.theme`, stage 4).
- **Grid** (`Grid.svelte`): gridstack in `float` mode (panels stay where
  put; no gravity), static outside edit mode; in edit mode a panel drags
  by its header and resizes from its sides and corners (handles always
  shown), at least its type's minimum. Fit rows: the height from the
  grid's top edge to the window's bottom (less 16 px) divided by the
  count, at least 40 px (then the tab scrolls), recomputed on resize and
  twice a second while in fit mode (a banner or the edit bar moving the
  grid). Below 900 px gridstack is not used: one column in reading order
  (top to bottom, left to right), each panel as high as its content (a
  list or log 260 px to 60 % of the window), no drag or resize; crossing
  900 px keeps every panel mounted. Changing the column count scales
  each panel's edges by the ratio, fits it, then moves a panel that now
  overlaps one before it (reading order) down below it, in the document.
- **Panel frame** (`PanelFrame.svelte`): header (title, the panel's line
  via `Aside.svelte`, "values not live", the basic/advanced switch only
  where `hasAdvanced`, maximise, a menu with maximise), remove in edit
  mode, an error boundary (`<svelte:boundary>`: "This panel stopped: …"
  and Try again). Maximise makes the panel fill the content area under
  the top bar and the banners (fixed, never over either); Esc or the
  button returns; edit
  mode ends it. The body is a size container (`container: panel`); the
  Machine panel drops its power column under 380 px, Files its size
  column under 420 px.
- **Registry** (`registry.ts`): `job`, `objects`, `files`, `macros`,
  `console` (Printing), `machine`, `jog` (Machine), `events`
  (Diagnostics); none has an advanced form yet. Default sizes in a
  12-column grid: Machine 5×6, Job 7×6, Objects 12×5, Jog 5×4, Files 7×4,
  Macros 12×2, Console 7×5, Events 5×5. Each panel's look is the old
  page's (`panels/control/control.css` holds its rules under `.cp`).
- **Edit mode**: "Edit layout" in the top bar on a layout tab; the edit
  bar (columns, rows fixed or fit and their value, gap, Panels, Import,
  Export, Reset to default, Cancel, Save) over the grid; the library as a
  column beside the grid (sticky under the top bar; above the grid below
  900 px): grouped, default size, add by click (below every panel) or by
  dragging onto the grid. Nothing is stored before Save.
- **The emergency stop and edit mode.** The top bar now sits at
  `z-index: 10001`, above a panel gridstack lifts while dragging (10000).
  `estop-check.mjs` adds the Dashboard at 1440 and 390 px: a panel menu
  open, a panel maximised, edit mode with the library open, and (at
  1440) a panel held over the top bar mid-drag (the stop on top, Enter
  sends one); every case now also asserts the stop is under its centre
  and `<body>` is not `pointer-events: none`. `layout-check.mjs` drags
  and resizes with the mouse and checks the stored document and a
  reload.
- **Tabs**: Monitor, Dashboard, Calibration (in that order, the monitor
  still first and the default); `#/control` opens the Dashboard.
- **Carried over from stage 0's review**: a link that never opened since
  the page started says "Cannot connect · retrying" and "Cannot connect
  to the daemon" instead of "Disconnected" and "Lost the connection";
  `auth.lost()` adds no `/api/auth` request while its own paced retry is
  pending; a failure banner is cleared by a log out; the banner also
  shows the config's errors and the daemon's `last_error` (from the
  control page).
- **Changed from the old control page** (nothing removed):
  the page's own connection chip ("connected", "daemon away") is gone
  (the pill says it); "values not live" is per panel; the machine's
  state chip is in the Machine panel's header; refusals show in the
  shell's banner ("Refused: method: …", dismissible) instead of the
  page's own line; the Objects and Macros panels say "No labelled
  objects" and "No visible macros" instead of disappearing; "All heaters
  off" now also waits for an eddy calibration session (the old page read
  the object under a wrong id, `eddy_calibration`, so it never did);
  "Start one from the files below" reads "from the Files panel".
- **Fix round** (the review of stage 1, 2026-12-15):
  - *What a panel reads.* A panel gets `objs`, the objects of its own
    want (`Objects.narrow`), never the store's whole look: an object is
    there only once the snapshot in force covers every field the want
    asks for. While a newly mounted panel's subscribe is on its way the
    store still holds the old selection's objects, some field-limited by
    another panel's want (Jog's `toolhead: ['homed']`); the Machine
    panel read one as complete and crashed. Every panel renders with any
    object absent. The Files and Objects models and the eddy view read
    through their own wants the same way.
  - *Subscribes.* Want changes in one task make one subscribe (eight
    panels mounting: one, not eight), and a selection whose answer is on
    its way is not sent again (the key ignores the order of the wants).
  - *A part that throws.* A port callback that throws no longer stops
    the other ports or escapes the socket's handler: `App` catches it,
    logs it and hands it to the panel the part was attached from (the
    frame shows "This panel stopped" with Try again).
  - *Failures.* The banner keeps one failure per method (at most six),
    each until dismissed or until that method is sent again; another
    panel's request, the stop included, no longer wipes it. A refused
    `job.exclude_object` goes to the banner too (it was the model's own
    line, lost when the panel unmounted).
  - *Stacking.* The banners stick under the top bar (z-index 40) and
    the grid is its own stacking context (`isolation: isolate`), so a
    maximised (25), dragged (gridstack's 10000) or resizing panel never
    covers the bar or a banner; the library's drag helper is held at 30.
    A maximised panel's top is measured from the bar and the banners and
    measured again when a banner comes, goes or changes size and when
    the page scrolls.
  - *One source of positions.* gridstack reads a panel's place only from
    what the grid writes from the layout just before it reads (Svelte no
    longer writes `gs-*` attributes, which gridstack also writes back):
    after a column change the edit screen is the draft, Save stores it,
    a reload shows it, Cancel restores it without a reload. A stored or
    imported document with overlapping panels is settled the same way
    on reading, with a notice.
  - *Crossing 900 px* keeps the frames mounted (typed input, a form, a
    request in flight stay); gridstack is torn down and its places
    removed from the elements.
  - *Save.* A write the browser refuses (storage full or off) says "Not
    saved: …" and edit mode stays open. Save compares the stored text
    with what this page read or wrote: a layout saved meanwhile from
    another browser tab, like a newer version, is replaced only after a
    question; outside edit mode another tab's Save (a `storage` event)
    is shown at once. `setPanel` outside edit mode (stage 2's view and
    options) writes only when that replaces nothing unasked, else holds
    the change on the page with a notice.
  - *Licences.* The build writes `dist/THIRD-PARTY-NOTICES.txt`: every
    npm package whose code is in a chunk, with its version, licence and
    licence file (gridstack's MIT notice among them).
  - *Checks.* `estop-check.mjs` judges "covered" by hit testing a grid of
    points over the stop and over every banner in every case (a lifted
    panel is made hit-testable for the measurement), drags a panel until
    its box holds the stop's centre, and checks a maximised panel under
    the fault banner as the fault goes (Recover) and comes back. With
    the top bar's z-index set to `auto`, with the maximised box measured
    from the bar only, or with the grid's stacking context and the
    banners' z-index removed, it fails. `layout-check.mjs` adds a
    library drag with the mouse, remove and Cancel, and a column change
    compared cell by cell on screen, in the document and after a reload.
  - *Library drag under automation.* Playwright's Chromium mouse hung
    after pressing on a library item: gridstack's drag-in announces its
    own drag with a bubbling `CustomEvent` named `dragstart`, which
    Playwright takes for a native drag and waits for drag data that
    never comes. A person's mouse is not affected; the check stops that
    CustomEvent at the window before Playwright's listener.

## 16. As built: stage 2 part A (K-845)

Not landed; on its own branch (`web-ui-s2a`, stacked on stage 1) for
review. Part B (Console, Files, Objects, Macros, Machine's rest, Fans,
the settings page) is separate. `web/README.md` lists the panels.

- **Four panel types with two views each** in
  `src/lib/panels/printing/`: Job, Temperatures, Live tune, Toolhead.
  Sizes in cells of 12 columns (basic / advanced / smallest): Job 4×5 /
  4×8 / 3×4, Temperatures 5×5 / 5×9 / 3×3, Live tune 3×5 / 4×10 / 3×5
  (its basic view did not fit 3×4), Toolhead 4×4 / 5×8 / 3×4. Switching
  a panel to advanced grows it to the advanced size: wider only where
  the added columns, over every grown row, hold no other panel
  (otherwise only downwards); in a fit-rows tab at most the rows that
  fit. The panels below are pushed down. It records its own size and x
  and where each pushed panel was; back to basic restores them exactly,
  except a pushed panel the user moved since (it stays) and a size set
  in edit mode while advanced (not kept). Container queries tighten and drop columns (Temperatures' power
  column, Job's three figure columns to two, the jog pad's side column
  under the pad, the view switch into the menu in a frame under 300 px, so a 3-column frame shows its title and menu;
  the title shrinks before the frame's buttons, so the menu keeps its
  place); every basic view fits its smallest size without scrolling in
  normal use (a lock or refusal line can make it scroll; the advanced
  views scroll there).
- **Look** (`printing.css`): small uppercase labels, mono tabular
  figures, buttons of one height with the accent for the main action,
  the heater colours (extruder orange, bed blue, chamber green) on the
  swatches, power bars and chart lines, the state chips in the state
  colours, the paused bar in the warning colour.
- **Rules.** Every disabled control says why without hover: a lock line
  in the panel (`LockLine.svelte`) names the group's reason once, a
  field's refusal is a line under it, and the disabled controls point at
  the line (`aria-describedby`); the title says it too. Disabled
  controls are drawn in the third text tone on a dashed border (about
  4.8:1 in both schemes), not faded. The reasons come from `reasons()`
  in `control/controls.ts` (move, heat, factors, offset, console lines
  during a job, pause, resume, cancel) and `jogWhy` (homed axes, no
  toolhead). `stateWhy()` there makes every panel (the stage 1 ones
  too) act only on a live state: between a reconnect and its snapshot
  (the shell's Updating or State unknown) the controls that act on the
  state are disabled with "State not live"; the emergency stop is not
  gated. A jog and a homing wait for each other.
- **Number fields** go through one parser (`control/numbers.ts`): plain
  decimal only, a sign only where it means something, a decimal comma
  refused with a message, a range per field (listed in
  `web/README.md`); a field that does not parse or is out of range
  disables its action and says why, never a silent default. The page's
  own caps where the daemon has none: extruder length 100 mm (the daemon
  has no cap on an extrude-only move, K-856), filament speed 50 mm/s,
  jog speed 500 mm/s, X/Y offset ±100 mm, pressure advance 2 s, smooth
  time 0.5 s, a heater target 500 °C when its limit is not served.
- **Job.** Cancel asks inline first; `prefs.confirmCancel`
  (`kiseki.confirm.cancel`, default on) is there for the settings page
  to switch it off. While it asks, the focus is on "Keep printing"; Esc
  backs out; the question is withdrawn when the job or its state
  changes, the link drops, after 10 s and on a remount. The finish time
  is the clock time (with "tomorrow" past midnight, "in N days"
  beyond). The factors and the G-code offset moved to Live tune.
- **Temperatures.** The target field sends on Enter or its Set button
  (blur alone sends nothing), a value above the heater's limit is
  refused on the page. Presets (`kiseki.presets`, at most 8, names of at
  most 24 characters used once, compared trimmed and case-folded; the
  editor refuses a name or a target that breaks this, naming the preset
  and the heater) are applied as one `heater.set_target` per heater
  they name that the printer has; a target above a heater's limit
  refuses the whole preset with a message, nothing sent. A damaged
  stored list is shown repaired (entries without a name dropped, a name
  used twice numbered, bad targets dropped) with a notice; unreadable
  text shows the shipped ones with a notice. The list is drawn keyed by
  place, so no stored data can make the panel fail. The shipped ones (PLA
  210/60, PETG 240/80, ABS 250/100) name the extruder and the bed by
  role. All off is idle only. The basic view has a small chart without
  axes where the panel has room; the advanced view the full chart, its
  span (2 min, 10 min, 1 h, the job), legend rows that hide series,
  and the control kind and limit per heater. The heater rows left the
  Machine panel.
- **The chart's history** (`heat-history.svelte.ts`) samples the object
  store every second from page load (2 h kept) and once reads the
  monitor's backlog (`/monitor/ws?full_s=0&every_s=2&cap=7200` up to
  `backlog_end`) to fill in before it; telemetry `t_s` (monotonic) is
  put on the page's clock by the newest snapshot. The page's clock is
  the wall clock read once and advanced by `performance.now()`, so it
  never steps back; under `--sim-pace` other than 1 the backlog is drawn
  stretched or compressed. While the state is not live a sample is a
  gap. A backlog that does not end within 15 s is given up, said so.
  With telemetry off the panel says the chart starts when the page
  opened.
- **Live tune.** Speed, flow and the part fan are sent on release, the
  dragged value shown while held. The speed and flow sliders run 10..300
  % in steps of 5; a value in force outside that (set by a line) widens
  the slider to it, and one off the grid is stepped by 1 %, so a key
  press moves one step from the value in force. What this page set for
  pressure advance, and the Ask answer, are forgotten on a new
  connection (a reconnect or a restarted daemon), a config reload (a new
  objects generation) and a job's start or end; while shown, the text
  says a macro or another client may have changed it since. Pressure advance and the velocity
  limits are console lines (`SET_PRESSURE_ADVANCE`,
  `SET_VELOCITY_LIMIT`): idle only (the daemon's allow-list during a
  job), disabled with that reason. "Config's values" for the limits
  only (the config's kinematics are served; pressure advance's are
  not).
- **Toolhead.** One jog at a time across panels (the `machine.jog`
  busy flag); the pad is locked with the reason during a job. Jog speed
  is sent as `machine.jog`'s `speed`. Move-to-position is left out: no
  typed absolute move exists (a console `G1` would be one, but idle-only
  and outside the typed requests). The endstops are read on demand.
- **Defaults and migration.** The Dashboard is the first tab and the
  default route, Monitor second. Its default: Job, Temperatures, Live
  tune; Toolhead, Objects, Console; Files, Macros, Machine; all basic
  (Events stays in the library). Layout version 2: a stage 1 document's
  `jog` becomes `toolhead`; a tab with Machine and no Temperatures gets
  Temperatures, a tab with Job and no Live tune gets Live tune, below
  its panels; nothing is dropped.
- **Chunks.** Monitor and Calibration load on demand; uPlot comes only
  with the Temperatures chart (or those pages). Main chunk 400 kB (128
  kB gzipped), down from 505 kB; Monitor 48 kB, Calibration 55 kB,
  uPlot 51 kB, TempChart 2 kB, gridstack 97 kB. K-852 is the fuller
  split.
- **Maximised panel.** The box starts at the bar or banners exactly and
  is opaque; the panel sits 8 px inside it, so no strip of the grid
  shows above it.
- **Left out.** "Calibrate a heater" (minutes-long, with progress and a
  config result: the Calibration tab's kind of procedure); a time to
  target; the current speed (below).
- **What the daemon does not serve** (shown honestly, not invented):
  - the toolhead's current speed (`motion.last_move` is null outside
    macros): the Job panel shows the speed and flow factors instead;
  - the pressure advance and smooth time in force: the panel shows what
    it set (until the connection, config or job changes) and an Ask button that sends a bare
    `SET_PRESSURE_ADVANCE` and shows the answer;
  - the config's pressure advance, so no "back to the config's" for it;
  - the running job's heater holds and output: only `last_job` has
    them, after the job ends;
  - `min-extrude-temp`: not an object field; the extruder hint names
    the rule and the hotend's temperature;
  - the monitor feed's heater names without a hello on
    `/monitor/history`: the backlog over `/monitor/ws` is read instead.

## 17. As built: stage 2 part B (K-845)

Not landed; on its own branch (`web-ui-s2b`, stacked on part A) for
review. `web/README.md` lists the panels and the files.

- **Six panel types in part A's style** (`src/lib/panels/printing/`,
  `.pp`), replacing the old control page's parts; sizes in cells of 12
  columns (basic / advanced / smallest): Console 5×4 / 6×6 / 3×3, Files
  5×4 / 6×6 / 3×3, Objects 3×4 / 5×6 / 3×3, Macros 3×4 / 4×6 / 2×2,
  Machine 4×4 / 6×8 / 3×4, Fans and outputs 3×4 / (basic only) / 3×3.
  No type id changed, so a stored version 2 layout keeps working and
  nothing is migrated; Fans is library only; the default Dashboard is
  unchanged (it already is the mockup's arrangement). A frame's own line
  (the panel's count or state) now gives way before its title.
- **Console.** The shared console and the events in one log by time;
  filters (commands, events, info, warn, error) in the panel's options;
  history on up and down (50 lines, this browser); follows the newest
  line until scrolled up. Advanced: Tab completes macro names
  (`macros.list`), copy per line, Clear (the view only: the shared
  console is kept). During a job a note gives the allow-list; lines
  stay sendable (the daemon refuses the rest, and the refusal shows).
- **Files.** Print is idle only, with the reason; Delete asks; the
  running file can be neither deleted nor replaced by an upload. Upload
  shows its progress (an XMLHttpRequest, for `upload.onprogress`); a
  file over `MAX_UPLOAD` is refused before anything is sent; an upload
  over an existing name asks first; the daemon's refusal is shown. The
  list follows the `files` object; only without it a Refresh button
  (`files.list`).
- **Objects.** States in lightness and shape: the current object filled
  in the extruder colour with a thick outline and a dot, excluded ones
  dashed and crossed with no fill, the rest a light fill. The plate is
  zoomed to the objects at first when they cover under half the bed
  each way (a box overrides it), so a small print on a large bed is not
  a few pixels. Exclude asks, naming the object, unless switched off.
- **Macros.** Run during a job too (the daemon checks each line the
  macro yields against the allow-list). A number parameter is a plain
  decimal, signed, within the macro's own min and max (none: "any
  number"); a boolean is a three-way choice (default, true, false); text
  is quoted by `macroLine`; an empty field leaves the parameter out (the
  macro's default), a required one empty disables Run with the reason.
- **Machine.** Words for the summary and session, the devices with
  board and link, homed axes. Actions with a line each: Recover (the
  main button while faulted), Reconnect, Reload config, and under
  "More" Abort (not during a job, only with a command running), Clear
  queue (only with commands waiting), Skip dwell. A disabled action
  shows its reason in place of its explanation. Position, homing,
  motors and fans left this panel.
- **Fans and outputs** (new): a slider per fan set by hand, the rule,
  duty and linked heater for one its config drives, the forced state;
  LEDs read only. Offered in the library only when the printer has a
  fan or an LED (a type's `probe` want is attached while the library is
  open, so `available` sees those objects).
- **Confirmations and settings.** One confirmation pattern for every
  asking action, part A's Job Cancel and Objects' Exclude included
  (`control/ask.svelte.ts` and `control/AskLine.svelte`; fix round of
  the review): the arming button only arms; only the question's act
  button sends, to the target captured when armed (the file, the
  object, the job), and the question is withdrawn when that target
  changes or goes, or the action stops being possible; its buttons
  ignore clicks for 500 ms after it appears and are never under the
  arming point (`confirm-check.mjs` double clicks each at 1440 and
  390 px); a held key repeats nothing in it; focus on the safe button,
  Esc or 10 s withdraws it; a panel's copy and its popover's copy ask
  on their own. Settings
  (`kiseki.confirm.cancel|delete|exclude|alloff|machine`, `off` = do
  not ask, anything else asks; the emergency stop never asks): cancel a
  job, delete a file, exclude an object, all heaters off (now asks, it
  did not in part A), and one for Reconnect, Reload config, Abort and
  Clear queue together. The touch slider lock (`kiseki.sliderlock`:
  `auto` locks on a coarse pointer, `on`, `off`) is in the one shared
  slider, part A's included: a lock button opens it, it locks again 5 s
  after the end of its last use however it ended (a release anywhere,
  a cancelled touch, the focus leaving), never while held, at once when
  the tab is hidden. Objects' Exclude is gated by "state not live" as
  every control (`excludeReasons` in `controls.ts`); the popovers say
  "values not live"; a panel title has priority over its own line and
  the Basic/Advanced switch (`PanelFrame.svelte`). The settings dialog (from the
  settings menu's "All settings…") also holds the scheme, the tabs and
  the layout's Export and a link to edit mode (Import and Reset are
  there, so nothing is replaced outside edit mode's Save). The quick
  menu stays.
- **Popovers.** The state pill opens Machine's basic view (Recover and
  Reconnect; Reload and More are left to the panel), a heater chip
  Temperatures' basic rows (no chart) with that heater's target
  focused. Not modal: below the bar and the banners, Esc or a click
  elsewhere closes them; the settings stay until closed. They render
  the panel components themselves (`PanelHost.svelte`). The fault
  banner has a Recover button. `estop-check.mjs` checks the three open
  at 1440 and 390 px and the banner's Recover.
- **Carry-overs.** The shared slider fixes its target at the press, so
  the part fan slider no longer retargets a drag when the active
  toolhead changes meanwhile. A typed heater target across a fault and
  recovery was not changed (not cheap in this part: the field's draft
  is keyed by heater, and clearing it on a state change needs a rule
  for which changes; left as is).
- **What the daemon does not serve** (left out, not invented):
  - whether the motors are enabled: Machine shows the homed axes only
    (`DeviceObj.drivers_unreleased` is the fault-release confirmation,
    not this);
  - file modification time, thumbnails and print time estimates:
    Files shows name and size only, and says nothing about the rest;
  - setting an LED (no `led.set`): LEDs are read only;
  - the daemon's uptime under a virtual clock (`started_wall` is null):
    Machine's advanced view leaves it out then.

## 18. As built: stage 3 (K-846)

Not landed; on its own branch (`web-ui-s3`, stacked on stage 2 part B)
for review. `web/README.md` lists the types and files; `docs/monitor.md`
"Web UI" describes the monitor panels.

- **The Monitor page as panel types.** Eleven types in group
  Diagnostics (Monitor controls, Health strip, Queue health, Toolhead
  trace, Segment queues, Motors, Motion, Thermal, Links and clocks,
  Telemetry events, Host cost), each its own chunk loaded when first
  shown, with the old page's look (`monitor.css`, scoped; its window
  breakpoints became container queries). The shipped Monitor tab keeps
  the old page's order on 12 columns of 88 px rows. Old routes
  (`routes/Monitor.svelte`, `routes/Calibration.svelte`) are gone; every
  tab is a layout tab.
- **One feed per page, one time view per tab.** The first monitor
  panel opens the page's one `/monitor/ws`; it closes after the last
  one goes. The panels of a tab share its window, pause, zoom and
  hidden devices; a drag-zoom on one chart zooms the tab's others.
- **The toolbar is a panel type** ("Monitor controls"), not a strip of
  the shell: everything is a panel, it needs nothing from the shell, and
  the same panel shows the stream's state and job (what replay mode
  has). Without it the default window (2 min), the drag zoom and the
  keys still work. It puts the toolbar first, so a short panel cuts the
  status, not the controls.
- **The keys' focus rule.** 1-4, space or `p`, `-` and Esc act on the
  tab of the monitor panel that has the focus, or with nothing focused
  on the only tab with monitor panels; never in a field, menu or dialog,
  with a modifier, or space and Enter on a button (they press it).
- **Why no stream, in each panel**: telemetry off, busy or failed,
  not logged in, no answer, connecting, waiting for the host, an
  unknown format. The library shows the monitor types whatever the
  daemon serves (no "shown but explained" note in the library).
- **Calibration with a minimum size**, not a "whole tab" flag: the
  guided page is type `calibration` (minimum 6×5 cells, default 12×8);
  the shipped Calibrate tab has it alone with fit rows (8), so it fills
  the window. `#/calibration?section=resonance` opens a section.
- **Bed mesh and Input shaper**, library only (the mockup's Tune tab is
  not shipped). Bed mesh: a height map seen from above, front (min Y)
  at the bottom, a diverging scale symmetric about 0 (blue below,
  orange above, the surface colour at 0; darker away from 0 in the
  light scheme, brighter in the dark), numbers in cells large enough
  with a halo of the other ink; Measure and Level Z always ask and need
  X, Y and Z homed. Input shaper: the shaper in force, the last
  measurement with its plot and candidates, a link to Calibrate.
- **Replay** (`ks-printer replay`, no `/api/`): see "Fix round" below
  (as first built, one `404` from `/api/auth` stopped the API
  connection and disabled the stop for good). No Rust change.
- **Layout version 3**: a version 2 document gains the Monitor and
  Calibrate tabs it lacks (by id) after its own; Reset restores only the
  tab it is used on.
- **What the daemon does not serve** (left out, not invented):
  - when the mesh was measured (`MeshObj.age_s` is the age of the look);
  - whether the printer has a probe (switch probes are not objects) or
    an accelerometer, so Measure and Level Z and the shaper's
    measurement are offered and the daemon refuses where it cannot;
  - the config's mesh point count before the first mesh;
  - the daemon's current clock, so the resonance result's time is
    relative to the daemon's start;
  - whether the config has z-tilt (Level Z's question says "if the
    config has z-tilt");
  - in replay, an answer of the API itself that says "a recording": the
    page asks the monitor feed instead (below).

### Fix round of stage 3

From the review (`REVIEW.md` of stage 3, 21 findings). User-visible
choices are marked.

- **The emergency stop's condition** (finding 1): disabled exactly when
  `stopOff(feed.recording, auth.needed)` (`shell/status.ts`), that is
  `FeedStatus.recording || auth.needed`: the stop is enabled unless the
  monitor feed itself said this server plays a recording (its `monitor`
  record with `mode: "replay"`, and no printer API answered since) or a
  login is known to be needed. `/api/auth` answering anything but an
  auth status (`404`, `401`, `5xx`, a network error) decides nothing:
  the last known status stands, the problem shows, and it is asked again
  with the socket's backoff for as long as it fails; the API socket
  never stops for it. A `404` makes the page ask the feed (`probeFeed`:
  one socket without backlog, closed after its first record, an error
  or 10 s), so "Recording" does not need a monitor panel. The feed
  saying `live`, an auth status, or the API socket opening drop the
  recording at once (made stricter by the delta round, below).
  *User-visible*: the stop is also enabled while the link is down (a
  click says it could not send).
- **The time view in every monitor panel** (finding 2): a chip in each
  monitor panel but Monitor controls for paused, zoomed and hidden
  devices, each with its undo; space and `p` pause only a tab with
  Monitor controls (they always resume); no key acts in a dialog, menu,
  listbox or question.
- **Reset of a tab that is not shipped** (finding 3): it becomes an
  empty tab with its own id, name, icon and grid (chosen over offering
  no Reset: Reset stays one rule, "back to how the tab started", and
  never touches another tab; Cancel still undoes it). Reading a document
  validates tab ids (a slug, not an old path, unique), renames a second
  "Monitor" to "Monitor (id)", caps tabs (16, the three shipped ones
  never left out for it) and panels (64 a tab),
  restores missing shipped tabs, and Import refuses files over 512 kB.
  A path naming no tab says so.
- **Bed mesh** (findings 4, 9, 10, 11): with the motors released the
  panel said so and offered Motors on (the daemon refused homing then;
  superseded: homing now turns released motors on, the panel offers
  Home all);
  Measure, Level Z and Clear wait while the daemon runs a long command;
  Clear is refused during a job (tested; *it still does not ask*: a
  choice for the user). Figures and the caption wrap.
- **Header lines** (finding 5): the frame shows whole items of an aside
  or none (`fitAside`), the full text in its title; Queue health's
  figures are also below its chart. Panel bodies that scroll show a
  shade at the edge with more beyond it.
- **Charts** (finding 8): a threshold above the scale is named in the
  legend line; lines closer than a text line share one label.
- **Smaller**: Input shaper's basic view shows no squashed plot (a line
  instead; default 6×6); Segment queues spread their rows over the
  panel; the recording's banner scrolls with the page (the fault and
  link banners stay sticky); two Calibration panels have their own
  heading ids.

### Delta round of stage 3

From the delta review (`REVIEW-DELTA.md` of stage 3: 1 major, 6 minor,
4 notes).

- **The stop and a recording** (major 1): a `replay` record from the
  feed disabled the stop of a live printer whose API link was open (a
  proxy routing `/monitor/` to another server). Now
  `recording = replaySaid && !apiSeen` (`FeedStatus`): the feed's last
  record said `replay` and no printer API has answered this page since
  it loaded (`apiSeen`: the API socket opened, or `/api/auth` gave an
  auth status, at any time). So a live printer's stop is never disabled
  for a recording while its link is open or once it has been; the pill,
  the banner and the Machine popover follow the same condition. After
  an API answered, a `404` no longer probes the feed. *User-visible*: a
  server swapped for a recording under an open page keeps its stop
  enabled (a click says "NOT sent") until the page is reloaded.
- **`/api/auth`** (minor 2, 5): one request at a time, given up after
  10 s; while a login is needed it is asked again every 30 s, on
  showing the page, and when another tab of this browser logs in or out.
- **The stop's failure line** (minor 4): a fault-toned `role="alert"`
  line, "Emergency stop NOT sent: ... The printer was NOT stopped. Press
  the stop again once connected, or stop it at the machine."; refused
  and unanswered stops are alerts too. It stays until dismissed or a
  later stop is sent (also across a log out). *User-visible.*
- **Layouts** (minor 6, 7, note 11): the shipped tabs never fall to the
  tab cap (at most 16 tabs in all); a stored text that needs repairs is
  copied to `kiseki.layout.before-repair` when read, and the notice says
  so; "more than 64 panels" is said also after an invalid panel; a file
  over 512 kB is "larger than 512 kB".
- **Monitor keys** (note 9): no key acts while a menu, dialog, popover
  or question is open anywhere in the page.

## 19. As built: stage 4 (K-847)

Branch `web-ui-s4`, stacked on `web-ui-s3`; not landed. Viewed in
Chromium against `--sim` daemons and a replay; not on a real printer.

**Tabs.** The document gains no version: a tab may carry `hidden:
true` (older pages keep the field and show the tab). The pure
operations are `src/lib/panels/doc-ops.ts`; the tab strip
`lib/shell/TabStrip.svelte`; the New tab and Name and icon box
`lib/panels/TabDialog.svelte`.

- Add: a name, one of twelve Lucide icons, a starting grid: "12 columns
  × 88 px rows" (the Dashboard's), "5 columns × 100 px rows", "2
  columns × 500 px rows", "5 columns × 5 rows that fit the window", or
  custom (columns, fixed or fit rows, gap). It opens in edit mode with
  an empty state ("Add panels").
- Names: 1..32 characters after trimming, no control characters,
  unique after NFC and case folding (hidden tabs count). A document
  read with two equal names keeps a shipped tab's name and renames the
  other "Name (id)".
- Ids are made from the name once (a slug, unique, never a shipped or
  reserved id) and never change: `#/<id>` and `#/t/<id>` show the tab;
  `#/control`, `#/monitor`, `#/calibration` still lead to the shipped
  tabs; an unknown or hidden-and-gone address shows the first tab.
- Rename, icon, duplicate (new tab and panel ids, "Name copy"), move
  left or right (the Tab menu) or by drag in the strip in edit mode.
- Delete asks through `AskLine`, naming the tab and its panel count;
  the page then shows the neighbour on the right, else on the left. The
  shipped tabs are hidden instead (Show in the Tab menu, or Restore
  shipped layout); the last tab shown cannot go. At most 16 tabs,
  hidden ones counted.
- Many tabs: the rail and the top strip scroll (the current tab kept in
  view); under 900 px the bottom bar shows the first four and More.

**Grid and sizes.** Per tab: columns 1..24 (a stepper), fixed rows
(px) or fit rows (count), gap; applied at once, Cancel restores the
document exactly. A type's sizes and minimum are given in cells of the
reference grid (12 columns, 88 px rows, gap 12) and scaled to the
tab's grid: the width as the same share of the row, the height in
pixels (a fit tab is taken as 720 px high). Without this a 2-column tab
of 500 px rows gave Bed mesh the whole width and 2,000 px. A row
height change scales the panels' rows too. A grid where a panel gets
the whole row or needs more fit rows than the tab has says so under
the edit bar. A new panel goes in the first free place in reading
order. Temperatures shows its advanced chart when its body is at least
540 px high, whatever the rows.

**Edit mode.** One session over the whole document: tab switches keep
it, Save writes every tab, Cancel asks when something changed, leaving
the page asks the browser's question. Undo and redo (buttons, `Ctrl+Z`,
`Ctrl+Shift+Z`, `Ctrl+Y`), at most 100 steps; a step that changes
nothing is not one. The edit bar follows the mockup (`EditLayout`):
icon and name, columns, rows, gap, tabs left or top, undo, redo,
Panels, the Tab menu, Layout file, Cancel, Save. The library has a
search and lists what the tab already holds; a panel's copy menu
duplicates it or copies it to another tab (its size scaled from its
tab's grid to the target's, then placed like a panel from the library:
fitted first, then in the first free place for that size; at most 64
panels a tab).

**Layout files** (`lib/panels/LayoutFiles.svelte`, from the edit bar
and in the settings): export this tab or all, copy the text, import a
file or pasted text (512 kB and 64 levels of nesting at most) through
a preview (added, replaced, unchanged and left-out tabs by name, each
added or replaced tab's panel count and whether it is hidden, the
number of tabs shown before and after, and what reading it repaired).
An import merges: a tab of the file replaces the tab with its id or is
added; a name taken by another tab gets "(id)". A file that would leave
no tab shown is refused. It is applied after a question as one
undoable step of the session, so nothing is stored before Save; Apply
merges the file again into the layout as it is then (fix round). Restore this tab's or every shipped
tab's layout (asks); the text kept before a repair can be downloaded
or previewed as an import. The box and the settings say layouts are
kept in this browser only.

**Appearance** (`lib/theme.svelte.ts`, `styles/theme.css`, the
settings' Appearance section with a preview): accents blue (default),
violet, teal, magenta, slate, each tuned per scheme with its contrast
computed in `theme.test.ts` (accent text at least 4.5:1 on the surface,
the page, the second surface and its own soft tint; the text on an
accent fill 4.5:1; the accent as a mark 3:1). An accent sets only the
four accent tokens: heater, state and fault colours and the stop never
follow it (the busy state got its own blue). Density comfortable or
compact (control height 28 px, spacing, type; the top bar keeps its
height and insets, so the stop's box is the same in every density; 40
px controls and a 40 px stop on a coarse pointer whatever the
density). Motion: follow the system's
reduced motion, reduce, or full. All are attributes on `<html>`, kept
in this browser, followed by its other tabs; charts and the bed mesh
redraw on the change (`theme.version`).

**Keyboard** (`lib/shell/shortcuts.ts`, `KeysHelp.svelte`): `g` then
`1`..`9` a tab, `e` edit mode (leaving it only with nothing changed;
else the focus goes to Save), `,` settings, `/` the console line, `d`
the scheme, `?` the Keyboard box. No shortcut sends a request; there is
no shortcut to stop, pause, cancel, home or heat, and the box says so.
`/` only moves the focus into the console line; text typed there and
sent with Enter is a console command like any other (fix round).
Keys act only when not typing, with no modifier and no menu, dialog or
question open (`lib/keys.ts`, the monitor's rule). Clashes with the
monitor's keys (`1`..`4`, space, `p`, `-`, Esc): none share a key; a
digit right after `g` is a tab and the monitor does not see it, a digit
alone is the monitor's; Esc closes the open box. A setting turns them
off.

**Deviations from K-847.** The issue's emergency-stop chord that works
in text fields is not built: the brief for this stage forbids any
shortcut that sends a machine request. Maximise was already built in
stage 1. Server-side layout storage, the phone pass and the camera are
not in this stage.

**Tests.** `doc-ops.test.ts`: every operation, name and id rules, the
routes, the import plan, and a seeded property test (40 seeds × 60
random operations: the document re-reads without a repair, ids unique,
caps hold, names unique, a tab shown, untouched tabs deep-equal, only
delete removes a tab), the session (undo and redo through every state,
the 100-step cap, a session across tabs saved whole, import then undo).
`theme.test.ts`: the contrast of every accent in both schemes from
`theme.css`, accents touching nothing else, the density tokens and the
coarse-pointer rule, the stored choices. `shortcuts.test.ts`: the keys,
the guards, `g` against the monitor's digits, the imports; `Shell.test.ts`:
every printable key alone, after `g` and with Shift, idle, printing and
faulted, sends no request. The browser checks: `web/README.md`.

### Fix round of stage 4

From the review (`web-ui-shots/stage4/REVIEW.md`; per finding in
`FIXES.md` beside it).

- **Import Apply** (finding 1). The plan keeps the read file; Apply
  merges it again into the draft or the document as it is then
  (`LayoutStore.applyImport`). If that adds, replaces or leaves out
  other tabs than the preview said, or shows a different number of tabs
  more or fewer, nothing is applied and the new preview is shown, to be
  asked again. An edit made after the preview, or a layout another
  browser tab saved, is never overwritten by a stale result. The
  import question names the plan by a number: it held the plan object
  before, which Svelte's state made a proxy, so the question was
  withdrawn as soon as it was armed (found by the new test).
- **Changed in another tab** (findings 1 and 3). A `storage` event
  during an edit session puts a line under the edit bar. Save then asks
  through `AskLine` (no native `confirm()`: it blocked the page, the
  stop with it): Keep mine (replaces theirs), Take theirs (asks again,
  then drops the session and shows theirs), or Export mine first (a
  file; the question stays). Over a newer stored version: Keep mine or
  Export mine first. Cancel reloads the stored layout. eslint's
  `no-alert` fails the build on any `alert`, `confirm` or `prompt`.
- **Keys** (finding 2). Esc in the console line first drops a line
  recalled from the history (back to what was typed) or the completion
  candidates, then leaves the line (the focus back on the page, where
  keys are shortcuts again and none sends). The focused line has a
  2 px accent ring, and a line under it says "Typing to the printer:
  Enter sends the line; Esc leaves it", or for a recalled line "From
  the history: Enter sends this line to the printer; Esc drops it".
  Enter on a recalled line still sends. The property, as tested in
  jsdom (`Shell.test.ts`, real typing into whatever has the focus, a
  real Console panel) and in Chromium (`estop-check.mjs`): no shortcut
  sends a request; `/` only moves the focus; text typed into the
  console after `/` and Enter is a console command like any other.
  The help box and the settings say so.
- **Placement** (finding 4). Every panel added (library, Duplicate,
  Copy to tab) goes through `placeNew`: fitted to the grid first, then
  the first free place for that size. A grid move or resize is fitted
  and settled. No operation stores an overlap.
- **Limits** (findings 6 and 7). `parseLayout` refuses a text over
  512 kB or nested deeper than 64 levels before parsing it (a stored
  one is kept, as any unreadable text). A panel starts at most on row
  12,800 (64 panels of the tallest, 200 rows); a row or column change
  that would push panels further packs them upwards and the edit bar
  says so ("they were moved up to fill the gaps").
- **Appearance** (findings 8 to 10, note 14). The edit bar's and grid
  fields' labels use `--text-2` (AA on every accent's tint; the grid
  fields' error sits on its own surface); `theme.test.ts` reads every
  text colour the edit bar and the tab strip draw on the tint from the
  components and measures it in every accent and scheme. Compact no
  longer sets `--bar-h` and the top bar's insets are fixed, so the
  stop's box is the same in both densities and every accent; on a
  coarse pointer the stop is 40 px high. `public/theme-boot.js`, a
  classic script in `<head>` (a file: no inline script), puts the
  stored scheme, accent, density and motion on `<html>` before the
  first paint; a test checks it agrees with `Theme.apply()`.
- **Rail** (finding 11). A tab name takes at most two lines in the left
  rail, then an ellipsis; the whole name is the tab's title.
- **Edit mode while printing.** Entering edit mode, Save and Cancel
  remount no panel (a typed line, an armed question, an upload and a
  calibration's controls live on; a question armed before is never
  answered by them). A panel type may say it is busy
  (`PanelDef.busy`): the Calibration panel, while an eddy probe session
  is open or a resonance measurement runs, is not removed; the frame
  says why ("Not removed: …. End it first").
- **Left as built.** Fit rows still take a fit tab as 720 px high (note
  13: the panels of a shorter window are smaller than their designed
  minimum in pixels and scroll inside; the rows follow the window by
  design). Shortcuts stay on by default with the off switch (note 15:
  the user's decision).

Tests added: `session.test.ts` (the review's fuzz, 300 seeds × 80
steps of whole sessions with panel steps, on-grid, limits and overlap
checked after each), panel steps in the `doc-ops.test.ts` property test
(120 seeds), a test per finding in `doc-ops.test.ts`,
`frame.svelte.test.ts` (the save question, the import preview and its
re-ask, edit mode while printing, the busy Calibration panel),
`Shell.test.ts` (the key property), `ConsolePanel.test.ts` (Esc),
`theme.test.ts` (text on the tint, the compact values, the bar, the
boot script).

## 20. As built: stage 5 (K-848)

Branch `web-ui-s5`, stacked on `web-ui-s4`; not landed. Viewed in
headless Chromium with phone emulation (touch, DPR 3) against `--sim`
daemons; not on a real phone. Built: the phone pass of the shell, the
grid and every panel, bottom sheets, the touch rules, the Camera panel,
K-852 (the chunk split), K-859, K-880, K-881, an accessibility and a
consistency pass, the first-run hint.

**Shell under 900 px.** The top bar: the brand mark, the printer's name
over the state pill (the name truncates), edit, settings and the stop on
the first row (under 380 px without edit, which stays in the settings, so
the name and the state keep their room); the heater chips as small
cards on a second row that fades at the edge when more lie past it. The stop is 44 px high on a
coarse pointer (any width; a fine pointer keeps 38 px), its box the same
in every density and accent. `viewport-fit=cover` and safe-area insets
on the bar, the content and the bottom tab bar; `min-height: 100svh`
(the small viewport), so the URL bar showing or hiding moves nothing;
`interactive-widget=resizes-content`, so the on-screen keyboard shrinks
the page and a sheet's field stays above it.

**One column.** Reading order (y, then x). Each type may give a phone
height (`PanelDef.phone`, `PHONE` in `registry.ts`; K-859): `fill` for
what fills its box (Console 440, Objects 320, Bed mesh 420, Camera 260,
the monitor charts 240 to 720 by their number of charts), `cap` for
lists (Files, Macros 480; Events, Telemetry events 420; Segment queues
320) that scroll inside with the body's edge shade; every other panel is
as high as its content (the Health strip wraps its tiles). Fit-row tabs
are content height too (a phone has no fit rows). A tap on a panel's
title (a button with a chevron, `aria-expanded`) folds it to its header;
`localStorage` `kiseki.collapsed` keeps `tab/panel` keys (at most 200);
the body stays mounted (typed text, a question, an upload live on), and
a folded Camera stops fetching. Above 900 px nothing is folded. The
Basic/Advanced switch is in the panel menu on a phone.

**Edit mode on a phone.** Each panel has up and down arrows
(`movePanelInOrder` in `doc-ops.ts`: swaps places with its neighbour in
reading order, the earlier one placed right after the later one on a
shared row, then `settle`; refused with a line when the grid's shapes
keep the order); add from the library, remove, copy, the Tab menu, the
layout file, undo, Cancel and Save work as on a desktop. The grid's
columns, rows and gap are not shown under 900 px; a line says the place
and size on the grid are arranged on a wider screen. No drag or resize.

**Sheets and dialogs.** Below 900 px every `Popout` (the machine and
heater popovers, settings, keyboard help, new tab, name and icon, the
layout file box) is a bottom sheet: full width from the bottom edge, its
top never above the bar and the banners, 44 px close button, scrolling
inside with `overscroll-behavior: contain`. Not modal, as before.

**Touch.** On a coarse pointer `--control-h` is 44 px; the panels'
small buttons and segmented choices, the jog pad, Z and steps (the step
and extruder column go under the pad in a narrow panel), the slider
locks and the slider rows, the calibration buttons and section switch,
the Console filters, the Monitor toolbar and event rows, the plate's
object rows (a long name wraps there) and the panel header's buttons
(40 px) grow. `touch-action: manipulation` on every
control (no double-tap zoom; pinch zoom of the page stays); the slider
track `pan-y` (a vertical drag scrolls the page); no pull-to-refresh
(`overscroll-behavior-y: none` on the page): a slider or a jog near the
top never reloads it. No gesture acts on the machine.

**K-880, K-881.** The top tab strip fades at an edge with tabs beyond it.
The edit bar is one row at 1280 px and above: the tabs' side moved into
the Tab menu, the row modes read Fixed and Fit, "Editing tab" is read
out but not shown, the layout file is its icon under 1440 px, and Save
says Save; under 1280 px the actions wrap to a second row (no overflow
menu: the smaller option).

**Camera** (`lib/panels/camera/`, type `camera`, group Machine, its own
chunk, several allowed). Options in the panel (a gear button, or the
"not set" state): address, kind (automatic, stream, snapshot, video),
refresh 0.5 to 60 s (default 2), rotate 0/90/180/270, mirror, upside
down, fit (whole picture or fill), a label (40 characters), stalled
after 3 to 120 s (default 10); numbers through `numbers.ts`. Only
`http:` and `https:` (relative addresses are the page's host), at most
2048 characters. Automatic: `.mp4`/`.webm`/`.ogv`/`.mov` a video, an
image ending or `snapshot` in the address a snapshot, else an MJPEG
stream.

*The login and the camera* (`loadRule` in `camera.ts`; stage 5 fix
round). The facts: the daemon's login cookie is `kiseki_token_<port>`,
set by `POST /api/login` as `HttpOnly; SameSite=Strict; Path=/;
Max-Age` a year, without `Domain` and without `Secure`
(`crates/kiseki-printer/src/server.rs`, `login`). Without `Domain` it
is a host-only cookie: a browser sends it to the page's exact host name
on any port. `SameSite=Strict` lets it go with any request the page
itself starts there (an `<img>` included), and also when the request
gets there through a redirect: a plain `<img>` of a camera on another
host that answers with a redirect to the printer's host sends the
cookie on that hop (Chromium does; seen by the review and in
`camera-check.mjs` on the pre-fix build). A page cannot find out
beforehand whether a camera redirects: `fetch` with `redirect:
'manual'` refuses `mode: 'no-cors'` (a network error), and in `cors`
mode a camera without CORS fails the check before the redirect is
seen. `crossorigin="anonymous"` sends no cookie to another origin, and
none after a redirect either (the request stays without credentials
once it has been cross-origin, even back on the page's host). Hence no
default path loads a camera with cookies:
- any address not on the page's own origin (another host, or the
  printer's host on another port or scheme): `crossorigin="anonymous"`
  (no cookie, also after a redirect; the camera must send CORS). On a
  failure the panel asks why without cookies (`fetch` with `mode:
  'no-cors'`, `credentials: 'omit'`, no referrer; an opaque answer
  means the camera answers): "no CORS header", with the choice to load
  it the plain way (on another host: "if this camera redirects to the
  printer's own host, the login cookie goes there"; on the printer's
  host: "the printer's login cookie goes with it"), or "does not
  answer", without the choice;
- the page's own origin (a path through a proxy in front of the
  daemon): the cookie would go with any load, so nothing is loaded until
  that choice is made;
- a daemon that asks for no login (`/api/auth` `required: false`) has
  no cookie to keep: every camera loads as it is (before its first
  answer a login counts as asked). Residual: a cookie left from a time
  the daemon asked for a login would go to a camera that redirects to
  the printer's host; it works only if the daemon asks for logins again
  with that token.
The choice is the user's click in this browser only: kept outside the
layout document (`localStorage` `kiseki.camera-plain`, the exact
addresses, at most 64; `panels/camera/choice.svelte.ts`), so no layout
file, paste, restore, duplicate or copy carries it; a copy whose address
changes is asked again, and in the settings form the box shows the
choice of the address in the field (a tick never carries over to a
changed address). An `allow_cookie` in a document (an earlier
build's choice, or a hostile file's) is never read and is dropped on
save and export. Residual risk, after the choice only: a camera the user
allowed may start redirecting to the printer's host later (an MJPEG
stream cannot be watched for redirects once it runs); the choice says
so. An export also strips credentials from the stored text when that is
exported as it is (unreadable or newer). The page has
`<meta name="referrer" content="no-referrer">` and the image
`referrerpolicy="no-referrer"`. States: not set, loading,
live (the last frame's time on the picture), stalled (no new snapshot
or video frame for the stall time: "Stalled: last frame HH:MM:SS, N s
ago"; a snapshot that fails after it worked: "No new picture: N tries
failed; last picture HH:MM:SS, … ago; trying again"), stream ("Stream since …": the browser reports no MJPEG frames, so
a frozen stream cannot be told; Retry reloads it), failed (the address
without credentials, the reason when known, and Retry; also when no
first picture came within the stall time), not loaded (the page's own
origin, waiting for the choice), blocked (an http camera on an https
page), paused (the page hidden, the panel off screen or folded: the
`<img>` is removed, nothing fetched). Exporting a layout (a tab or all)
drops the user name and password from every camera address
(`stripCameraSecrets`); the stored layout keeps them, the settings say
so. Maximise works as for any panel.

**Tests.** `phone.test.ts` (moves both ways, at the ends, shapes of
different sizes, every shipped panel walked through the column without
an overlap, the stored fold read and repaired, the phone heights);
`frame.svelte.test.ts` (one column in reading order with the phone
heights and none above 900 px; fold kept in the browser with the body
mounted; up and down in edit mode change the document's order);
`camera.test.ts` (schemes, relative and broken addresses, kinds,
options, credentials stripped from an export and nothing else, mixed
content, cache-busting, transforms); `CameraPanel.svelte.test.ts` (not
set, the form's refusals and save, a stream without cookies or referrer
and no request to the printer, failed and Retry, snapshots refreshed,
stalled, paused off screen and when hidden, video, a stored `data:`
address refused, each load rule and the probe, the choice stored, a
first picture that never comes); `lazy.svelte.test.ts`; the first-run
hint in `Shell.test.ts`. `web/scripts/phone-check.mjs` (every tab at 320, 360,
390, 430 px and 740x360, touch: no sideways scroll, the stop on screen,
44 px, under its own centre; small buttons listed);
`web/scripts/camera-fixture.mjs` (a stream, snapshots, a stalling
snapshot, a stream without CORS). `estop-check.mjs` expects the 44 px
stop on a coarse pointer.

**Phone review.** Every tab at 320, 360, 390, 430 px and 740x360 with
touch, both schemes, idle, printing a file with labelled objects and
paused, checked for clipped text, content past the panel, controls
under 44 px and number fields without `inputmode` (all have one; the
Console line asks for a send key and capitals). Found and fixed: the
panel header's 40 px rule lost to the base rule (order); chart
captions, the monitor's job line and the Job stats were cut with an
ellipsis in the column (they wrap there); the Thermal panel's fan
values wrapped; the controls named under Touch were under 44 px.
Tables in panels (Machine's devices and steppers, Job's report,
presets, shaper candidates, mesh points) scroll inside a region with a
shade at the edge that has more (`.scroll-cue`), reachable with the
keyboard. A tap on a bed mesh point shows its height; chart values
follow a tap (uPlot's cursor), the plate's objects and disabled
reasons already showed without hover.

**Chunk split (K-852).** Loaded when first shown (`shell/chunk.ts`,
`shell/Lazy.svelte`): the settings, the keyboard help, the tab box,
the edit bar, the panel library, the layout file box, and the Fans and
Events types (on no shipped tab). A slow part says "Loading …" after
300 ms; a failed import says the printer did not send it, with Retry
(imports again) and Reload; a panel type's failed import offers Retry
in its frame. `cn` no longer runs tailwind-merge (30 kB of the first
load); the two menu defaults that clashed with the classes passed to
them were removed. The main chunk went from 562 to 488 kB (all JS 868
to 847 kB); the first Dashboard paint under 4x CPU throttling did not
change (median of 5: 403 ms before, 404 ms after). Making the
Dashboard's own Machine, Files and Macros lazy was measured (547 ms)
and dropped. gridstack stays one chunk loaded with the grid.

**Accessibility and consistency.** `web/scripts/a11y-check.mjs` runs
axe-core (WCAG 2.2 A/AA and best practices) over every tab idle and
printing, both schemes, 1440 and 390 px, and each box and edit mode:
56 audits, 8 rules and 198 nodes before, 1 rule after (`region`: the
menus' content, which the menu library places at the end of the body).
Fixed: one `main` landmark and a read-out `h1` (the tab's name); a
box's head no longer a second banner; scrolling lists and tables
focusable; the settings button's name begins with its text; white text
on the dark scheme's light red and light accent (the calibration
page's stop and primary button, danger buttons, the fault banner's
action: now the stop's red, and primary buttons the accent's ink);
warning tiles' ink in the light scheme. Tab order is the bar, the
tabs, then the panels; headings are the `h1` then each panel's `h2`; at
200 % zoom of a 1280 px window the phone layout applies with no
sideways scroll; in forced colours the stop keeps its red; reduced
motion was already honoured.

**Fix round (stage 5).** The stop's press rule (section 3). The camera
rule above (no default path with cookies; the choice in this browser
only). Snapshots: each fetch is its own `<img>`, shown only once it has
loaded (the same element then, no second fetch), so a failed fetch never
replaces the last good picture; after a failure the next try waits the
refresh time doubled per failure in a row, at most 30 s
(`RETRY_MAX_S`), only while the panel is seen; a fetch that hangs counts
as failed after the stall time; the camera back, it is live again by
itself. A snapshot that never worked fails as a stream does (Retry).
The camera cannot tell a snapshot that answers the same bytes, or a
200 with an error picture, from a live one. Colour: only an emergency
stop wears the stop's filled red; danger buttons (a procedure's Stop on
the calibration page, AskLine's danger answers, the printing panels'
danger buttons) and the fault banner's Recover are the fault tone
outlined on a tint (`--danger-text`, `--danger-bg`: text 5.8:1 light,
4.9:1 dark). The calibration page's "Emergency stop" is the same
request as the top bar's, so it keeps the filled red and the press
rule; its procedure stops ("Stop the measurement", the sweep's "Stop")
are danger buttons. On a coarse pointer every top bar and banner button
has a 44 px hit area (the state pill, heater chips and devices by a hit
area reaching into the name above or the bar's padding below, the bar
no taller). On a small screen (under 900 px wide or 500 px tall) the
fault banner is compact: its words cut to two lines, a tap on them
shows the rest (at most a quarter of the window, scrolled inside),
Recover 44 px beside them; measured faulted (bar ends at 105 px in
each): fault banner 184/144/123/103/63 px before and 58 px after at
320x640/360x740/390x844/430x932/740x360, content 279 to 406 px at
320x640 and 121 to 126 px at 740x360 (the two-row top bar, kept, and
the bottom tab bar take the rest there). The edit bar's chunk: until it
has loaded the grid stays locked (no move, remove, resize, library);
its failure box offers Retry and Leave edit mode (asked when there are
unsaved changes); the leave-page guard is in `routes/TabPage.svelte`,
the main chunk. No other lazy part holds anything safety- or
data-relevant: the stops, the banners, Recover, the alerts and the
leave guard are in the main chunk; a failed settings, library, layout
file box or panel chunk shows its failure with Retry and loses
nothing.

**Delta round (stage 5).** The stop's press (section 3): a lift within
16 px of the stop's rectangle at the down or at the up sends (a tap
during a fling that rolled 3 px off the edge sent nothing before), a
lift farther away still sends nothing; a contact's up and cancel are
seen on the window, so a pen that lifted away from the stop leaves no
press for a later stroke; several contacts on the stop are one press
that the first to lift near it sends. The window listeners were chosen
over pointer capture: capturing a pen would deliver its `click` to the
stop even after a lift far away, which the `click` path would then
send. The camera settings form's plain-load box belongs to the address
in the field: a changed address shows that address's own choice
(normally none), so Save allows exactly the address the user ticked it
for. The in-place failure box of a part loaded on demand (the edit
bar's) has the failure states' frame and tint (`--danger-bg`, a
fault-toned border), as the floating one.

**First-run hint.** A note at the top of the page, in its flow below
the bar and the banners, until "Got it" (`kiseki.hint` in this
browser): tabs hold panels arranged with Edit layout, where the stop
is, `?` for the keys (not on a touch screen).

**Browser checks.** `estop-check.mjs` on a phone (320 to 430 px and
740x360, touch): the first tap sends one `estop`, also with a bottom
sheet, with the New tab box and its field focused at the keyboard's
height, while the page scrolls and with a Camera panel maximised; a
real touch fling (CDP `Input.dispatchTouchEvent`) at the five sizes,
the stop tapped 0, 100, 250 and 500 ms after the swipe: every first tap
sends one (`fling-case.mjs`; 19 of 20 sent nothing on the pre-fix
build), and taps during the fling lifting 3, 6 and 10 px off an edge
send one (15 of 15 sent nothing on the fix round's build) while one
lifting 40 px off sends none; a held Enter or Space sends one (five on the pre-fix build).
`phone-check.mjs` also: every top bar and banner button's hit area
44 px, and faulted at each size and scheme the fault banner compact and
expanded at most a quarter of the window, Recover 44 px.
`layout-check.mjs`: a phone reorder by the arrows kept after Save and
a reload, a fold kept after a reload, no tab scrolling sideways at any
phone size. `camera-check.mjs` with `camera-fixture.mjs` (which logs
every request): each load rule and state, no request carrying a
`Cookie` or `Authorization` header in the default modes, also through
a redirect from another host to the printer's host on another port and
to the page's own origin (the browser's own request headers) and from
a layout that says `allow_cookie`, a snapshot that fails and comes
back, the cookie only after the choice (kept in this browser), nothing fetched while folded, hidden or off
screen. The page is opened as `localhost:<port>`; the fixture as
`127.0.0.1` is another host, as `localhost` the printer's host on
another port.

### Known gaps (the redesign as a whole)

Daemon additions not built (section 9): a UI document store (layouts
live in each browser), heater history for a freshly opened page,
pressure advance in force as an object field, file details (time,
thumbnails, print time), `led.set`, z-tilt detection (K-865), a cap on
an extrude-only move (K-856), a camera served by the daemon. Not
verified: a real printer, a real phone or tablet, a real camera,
Firefox, Safari, a screen reader.
