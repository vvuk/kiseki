# Kiseki web front end

Svelte 5 + TypeScript + Vite; charts with uPlot; Tailwind 4, Bits UI and
components from shadcn-svelte for the generic controls; Lucide icons;
Inter and JetBrains Mono bundled (`@fontsource-variable/*`: nothing is
fetched at run time, the printer may be offline).

**The shell** (`src/lib/shell/`) frames every tab:

- the top bar (`TopBar.svelte`): the printer's name (the hello; below
  900 px at the start of the heaters' row), the **state pill** (the
  daemon's `summary` in words and colour; while printing or paused the
  percent and time left from the `job` object; a fault's reason), a
  **chip per heater** (`heaters.*`: now / target), the devices whose link
  works (`devices.*`), the settings menu (`SettingsMenu.svelte`: colour
  scheme, tabs left or top), log out when a token is in use, and the
  **emergency stop** (`estop`: one click, no confirmation, one request
  per click; "Stop" at phone width). It is enabled unless the page
  positively knows it cannot reach a printer: `stopOff(feed.recording,
  auth.needed)` in `status.ts`, a recording that said so itself or a
  login needed. A closed or reconnecting link, a missing or failing API
  never disable it: a click then sends nothing and says so (a
  fault-toned `role="alert"` line: "Couldn't send emergency
  stop: printer NOT stopped. Reason: not connected to the daemon. ..."), and is
  never sent later.
  The words come from `status.ts` (pure functions, `status.test.ts`).
- **Only live state is shown.** The pill, the heater chips, the devices
  and the fault banner show the printer only while the link is open and
  this connection's snapshot has arrived (`App.live`). Otherwise the
  pill says why: "Connecting", "Disconnected", "Updating" (open, before
  the snapshot: after every reconnect), "State unknown" and the reason
  (the subscribe refused), "Not logged in" (the login form shows: the
  shell's link is `closed` and the stop disabled) or "Not connected".
  `/api/auth` answering anything but an auth status (a `404` from a
  proxy whose daemon restarts, a `5xx`, a network error) decides
  nothing: the last known status stands, the problem is shown, and it
  is asked again with the socket's backoff for as long as it fails; the
  API socket keeps running (`shell/follow.svelte.ts`). Before a socket
  reconnects (never before its first connection) the page asks for
  `/favicon.svg`, and opens no socket while that fails on the network:
  Firefox delays every further WebSocket by a time that grows with each
  failed one, also after a reload. Any HTTP answer (an error or a
  redirect too), or none within 5 s, still opens the socket: the
  emergency stop goes over it. A connection attempt
  is given up after 10 s (`lib/socket.ts`). One `/api/auth`
  request at a time, given up after 10 s (`AUTH_TIMEOUT_MS`: a hung one
  must not hold the browser's few connections to the host); while a
  login is needed it is asked again every 30 s, when the page comes back
  into view, and at once when another tab of this browser logs in or out
  (the `localStorage` key `kiseki.auth-changed`).
- the banners (`Banner.svelte`, sticky under the top bar, but for a
  recording's line, which scrolls with the page): an API
  version mismatch, a lost connection, a fault with its reason and the
  motors' release, the config's errors, the daemon's last error, and a
  failed request of any tab or panel, one line per method, each kept
  until dismissed, until that method is sent again or until the machine
  is up again after a fault, reload, reconnect or daemon restart: "Refused" (the
  daemon's error answer), "No answer" (sent, then the connection was
  lost: it may or may not have reached the daemon; never re-sent) or
  "Not sent" (no connection). The emergency stop's line is a fault-toned
  alert (`role="alert"`) that says the printer was not stopped; it is
  kept across a log out and a recover, and never pushed out by other failures.
- the tabs (`Shell.svelte`, the entries of `src/routes.ts` with a Lucide
  icon each): on the left or along the top (a per-browser setting,
  `localStorage` `kiseki.tabs`), a bottom bar below 900 px. Every tab
  is a tab of the layout document (`src/routes.ts` builds the routes
  from it, `routes/TabPage.svelte` renders one): hash routing
  `#/dashboard` (the first tab and the default; `#/control` leads
  there), `#/monitor`, `#/calibrate` (`#/calibration` leads there). The
  top bar has "Edit layout".
- **A recording** (`ks-printer replay`, no `/api/`): known only from the
  recording's own word, the monitor feed's `monitor` record with `mode:
  "replay"` (`FeedStatus.recording` in `monitor/feed-status.svelte.ts`,
  written by the hub and by `probeFeed`; its own module so the shell
  does not pull the monitor's code into the main chunk). A `404` from
  `/api/auth` only makes the page ask the feed (`probeFeed`: one socket
  to `/monitor/ws` without backlog, closed after its first record, an
  error or 10 s), so a page without monitor panels learns it too. Then
  a page opened without a tab in its address goes to `#/monitor`, the
  pill says "Recording" with a banner (`banner-noprinter`), the stop is
  disabled with that reason and the pill opens no popover. The rule is
  `recording = replaySaid && !apiSeen`: the feed's last record said
  `replay`, and no printer API has answered this page since it loaded
  (`apiSeen`: the API socket has opened, or `/api/auth` gave an auth
  status, at any time). An answering API always outranks the feed (a
  proxy may route `/monitor/` elsewhere than `/api/`): while the link is
  open, or after it has been, nothing says Recording and the stop stays
  enabled; a `live` record drops it too. Until the feed has said so the
  stop stays enabled (a click says it could not send). After an API has
  answered, a `404` no longer asks the feed.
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
  its own (`/monitor/ws`), one per page (below).

### Panels and layouts

Each tab (`src/routes/TabPage.svelte`; the tab's id is given to its
panels by context, `panels/tab-context.ts`) is a grid of panels
described by the layout document (`src/lib/panels/layout.ts`; stored in
this browser, `localStorage` `kiseki.layout`, by `store.svelte.ts`):
per tab the columns (1..24), the rows (`fixed` px, the tab scrolls, or
`fit` N: the window's height under the grid divided into N rows, at
least 40 px), the gap, and each panel's type, place and size in cells.
Unknown panel types and a newer version are kept, never dropped; an
unreadable text is kept too (`kiseki.layout.unreadable`), and so is a
text that needed repairs on reading (`kiseki.layout.before-repair`,
written when it is read, before anything can save the repaired one;
the notice says so).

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
  `Aside.svelte`, shown with whole items only: `fitAside` drops the
  items that do not fit (`.pair`, `.stat`, `[data-aside-item]`; an
  aside without them is one item) from the end, the full text in its
  title; never a cut word; "values not live", the panel's own icon
  buttons through `HeadActions.svelte` (not in edit mode or folded), the basic/advanced switch where a
  type has both, maximise, menu), remove in edit mode, an error boundary.
  It registers the type's wants while mounted and hands the panel
  `objs`: only the objects of that want, each only once the store holds
  every field it asks for (`Objects.narrow`). The body is a container
  (`@container panel (...)` in a panel's style) and scrolls when its
  content is taller, with a shade at the edge that has more beyond it.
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
the library; a component test. A type given as `load` (a dynamic
import) instead of `component` is its own chunk, loaded when first
shown (the frame says "Loading" meanwhile, under its error boundary);
`ownFeed` hides "values not live" for a type that does not read the
objects (the monitor's). State that outlives one render (a list
read on every hello, a pick) goes in a small model attached to `App`
(`control/files.svelte.ts` is the pattern). A type with both views
gets its advanced size in `known` too: switching a panel to advanced
grows it to that size where it is smaller (wider only where the added
columns, over the grown rows, hold no panel; in a fit-rows tab at most
the rows that fit), pushing the panels below down; switching back
restores its size and x and puts each pushed panel back where it was
unless the user moved it since (`withView` in `layout.ts`, through
`setPanel`; a size set while advanced is not kept).

**The printing panels** (`src/lib/panels/printing/`), each with a basic
and an advanced view, styled by `printing.css` (`.pp`: labelled readouts
in mono tabular numbers, small uppercase labels, buttons of one height,
the accent for the main action, the heater colours):

- `JobPanel.svelte`: file, state, a big percent and bar, elapsed,
  remaining, the clock time it finishes, layer, height, the speed and
  flow factors, the current object and the excluded count; Pause or
  Resume and Cancel (asks first unless `prefs.confirmCancel` is off,
  `localStorage` `kiseki.confirm.cancel`; withdrawn when the job or its
  state changes, the link drops, after 10 s or on a remount). The
  finish time says "tomorrow" past midnight. Without a job: the last
  job, and Upload & Print (`control/print-upload.svelte.ts`, one per
  app, so it goes on over a tab switch and every Job panel shows it).
  The job starts when the upload ends, unless during it the printer left
  idle, the link dropped or this page sent an emergency stop.
  Advanced: line and byte counters, the last job's heater holds and
  output.
- `TemperaturesPanel.svelte`: a row per heater (colour, now, power bar,
  a target field sent on Enter or its Set button, Esc puts it back;
  Off), sensors read-only, preheat presets (`presets.svelte.ts`,
  `localStorage` `kiseki.presets`; shipped PLA, PETG, ABS for the
  extruder and bed by name until edited; at most 8, names of at most 24
  characters, used once (compared trimmed and case-folded); a damaged
  stored list is shown repaired with a notice, never thrown on; a
  preset sets only the heaters the printer has and is refused whole,
  with a message, when a target is above its heater's `max_target`),
  All off (idle only, its reason in the tooltip). Advanced: the chart (`TempChart.svelte`, uPlot,
  loaded on demand), its span (2 min, 10 min, 1 h, the job) and legend
  rows that hide and show series (both in the panel's options), every
  fan (`FanRow.svelte`, shared with `FansPanel`), each
  heater's control kind and limit, the presets' editor. The chart draws
  the fans' duties muted behind the temperatures on a 0..100 % scale;
  hovering it shows every value, a heater's as "now / target". The chart's
  history (`heat-history.svelte.ts`) is sampled every second from the
  object store from the moment the page opened (`App.svelte` starts it)
  and, once, the monitor's backlog in front of it (the feed's
  WebSocket, closed at `backlog_end`); with telemetry off the panel says
  it draws from when the page opened.
- `LiveTunePanel.svelte`: the Z offset with four steps, speed and flow
  (sent on release; the dragged value shown while held; the slider runs
  10..300 % in steps of 5, widened to a value in force outside that and
  stepped by 1 from a value off the grid), the active
  toolhead's part fan (its rule when it has one). Advanced: Z to 0, X/Y
  offset, pressure advance and smooth time (`SET_PRESSURE_ADVANCE`; not
  an object field, so "set from this page" and an Ask button that shows
  the daemon's answer, both forgotten on a new connection, a config
  reload or a job's start or end: `tune.svelte.ts`), max speed, accel and corner velocity
  (`SET_VELOCITY_LIMIT`, read back from `motion`; "Config's values"),
  the shapers in use. The console lines are idle only (the daemon's
  allow-list during a job): disabled with that reason.
- `ToolheadPanel.svelte`: X/Y/Z with homed marks, the jog pad (step 0.1,
  1, 10, 50; home all in its centre; one jog at a time across panels),
  extrude and retract; locked with the reason during a job; a jog and a
  homing wait for each other. Advanced:
  axis limits, home per axis (disabled, with the reason, for an axis
  whose `config.axes.<axis>.homing` is null), enable and release the motors, jog speed,
  extruder length and speed, the endstops on demand, the motors'
  position and the mesh correction.

Every disabled control says why, visibly: a lock line in the panel
(`LockLine.svelte`) names the reason once and the disabled controls
point at it (`aria-describedby`); a field's refusal is a line under it.
A running job is the exception: its reason (`JOB_WHY`) is only in the
controls' tooltips, for screen readers and, in a panel whose every
action it locks (Toolhead, Bed mesh), on the lock in the title bar
(`LockMark.svelte`). So is All off in Temperatures: its reason is only
in its tooltip and for screen readers. A command that is running or being
sent (`passingWhy`), what the config rules out in Bed mesh, and the
reasons of Machine's actions are only in the tooltips too: a line that
comes and goes with every short command would move the panel.
Disabled controls are drawn in the third text tone on a dashed border
(legible, about 4.8:1), not faded. `reasons()` in `control/controls.ts`
is the one table; `stateWhy()` there gates every panel on a live state:
while the shell says Updating or State unknown, controls that act on the
state are disabled with "State not live" (the emergency stop is not
gated).

Every number field of these panels goes through `control/numbers.ts`
(`parseNum`): plain decimal only (digits, one `.`, a `-` only where a
sign means something; no hex, exponent, `Infinity`, `+` or trailing
letters; a decimal comma is refused with a message), each field with its
range; a field that does not parse disables its action and says why,
nothing falls back to a default. The ranges:

| panel | field | accepted | empty |
|---|---|---|---|
| Temperatures | heater target | 0 to the heater's `max_target` (500 °C when none is served) | 0, off |
| Temperatures | preset editor target | 0 to the heater's `max_target` (500 °C when none) | heater left out |
| Live tune | X / Y offset | −100 to 100 mm | left as it is |
| Live tune | pressure advance | 0 to 2 s | left out |
| Live tune | smooth time | 0 to 0.5 s | left out |
| Live tune | speed limit | above 0 up to the config's max velocity (10 000 mm/s when not known) | left out |
| Live tune | accel limit | above 0 up to the config's max accel (1 000 000 mm/s² when not known) | left out |
| Live tune | corner velocity | 0 to the config's square corner velocity (1000 mm/s when not known) | left out |
| Toolhead | jog speed | above 0 up to 500 mm/s | the daemon's |
| Toolhead | extruder length | above 0 up to 100 mm (the daemon has no cap on an extrude-only move, K-856) | refused |
| Toolhead | filament speed | above 0 up to 50 mm/s | the daemon's |

The sliders (Live tune's speed, flow and part fan, the Fans panel's)
are not typed; Macros' number parameters are (`macroSpec`: signed, the
macro's own min/max, "any number" without).

The other panels there have the same style:

- `ConsolePanel.svelte`: the shared console (every client's lines) and
  the events, merged by time in one monospace log (sent lines, output,
  refusals and event levels in their own colours); follows the newest
  line until the user scrolls up ("N new" brings it back); filters for
  commands, events and each level (in the panel's options; a menu in the
  frame's header, beside Clear: `HeadActions.svelte`); the input
  with Send and the typed history on up and down (`console-history.ts`,
  `localStorage` `kiseki.console.history`, 50 lines, shared by every
  Console panel, cleared in the settings; a line that never ran takes
  the newest time seen, so it sorts among the events; the log is not a
  live region, only this browser's refused lines are announced);
  Tab completes a built-in command (`builtin-commands.ts`) or a macro of
  `macros.list`, and leaves the field only when the line is empty; Clear empties this
  panel only. It has one view. The Events type stays in the library (`panels/control/EventsPanel.svelte`).
- `FilesPanel.svelte`: name and size, the running file marked (not
  deletable, not replaceable), Print (idle only, the reason in its
  tooltip during a job),
  Download, Delete (asks first). Upload by the button or a file dropped
  on the panel (`UploadBox.svelte`, shared with Job), with a progress
  bar (`files.svelte.ts`, XMLHttpRequest for its upload progress); over
  `MAX_UPLOAD` nothing is sent and it says so; a name in use asks before
  replacing; the daemon's refusal is shown. The list follows the `files`
  object (no Refresh); without it, `files.list` and a Refresh button.
  Advanced: sort by name or size,
  search.
- `ObjectsPanel.svelte` (the plate is `control/Objects.svelte`): the
  objects from `job.objects`, the current one in the extruder colour
  with a thick outline and a centre dot, excluded ones dashed, crossed
  and unfilled, the rest plain (lightness and shape, not hue alone);
  zoomed to the objects at first when they cover less than half the bed
  each way (a box toggles it); hover or focus names an object; click,
  or Tab and Enter, selects it and the exclusion asks first, naming it.
  The list sits beside the plate, under it when narrow; in basic view
  at 520 px or less the list is left out. Advanced: every object with
  its state.
- `MacrosPanel.svelte`: buttons by the macro's `group` (ungrouped last
  as "Other"); a macro with parameters opens a form in place of the
  list, under the macro's highlighted button; that button, Close and
  Escape go back to the list where it was, and for `ASK_GUARD_MS` after
  either change a click runs nothing. The form has a field per number
  or text, a yes/no/default choice per boolean, the default as the
  placeholder, required ones marked; the line is built by `macroLine`,
  refused with the reason while a field does not parse. Runs during a
  job too (the daemon checks each line against the allow-list; the
  buttons' tooltips say so). Advanced: hidden macros, descriptions, the
  line before it is sent.
- `MachinePanel.svelte`: the summary and session in words, the fault
  reason, the devices (board, link), the homed axes; the actions, each
  with a tooltip saying what it does (or, when disabled, why): Recover (the
  main action while faulted), Reconnect, Reload config, and under
  "More" Abort, Clear queue, Skip dwell. Reconnect, Reload, Abort and
  Clear queue ask first. Advanced: the config file and its messages,
  the daemon's version, instance, uptime, queue and latch, per device
  its image, clock and link counters, the steppers. Position, homing,
  motors and fans are left to Toolhead, Live tune and Fans.
- `FansPanel.svelte` (new type "Fans and outputs", library only, offered
  only when the printer has a fan or an LED: the library attaches each
  type's `probe` want to judge `available`): a slider per fan set by
  hand (`fan.set` on release), the rule, the duty and the linked heater
  for one its config drives, the forced state; LEDs read only.

**Confirmations** are one pattern for every asking action (Machine's
Reconnect, Reload config, Abort, Clear queue, in the panel and in the
popover; Files' Delete and Replace; Temperatures' All off; Objects'
Exclude; Job's Cancel; the calibrations; the edit bar and the layout
file box): `control/ask.svelte.ts` (`Ask`: the armed action, its target
captured when armed, withdrawn when `valid` says the target changed or
went) and `control/AskButton.svelte` (the button). Nothing opens: the
first press turns the button itself into a highlighted "Confirm" with an
X beside it, and the second press sends, to the captured target. The two
take the width the button had, or their own when that is more (a small
button in a tight row reserves the room, as All off does), and the X
goes on the side that keeps Confirm under the pointer. What will happen
is Confirm's tooltip and is read out by a screen reader; what the user
must know beforehand stands in the panel, never only there. Presses are
ignored for ASK_GUARD_MS (500 ms) after arming, so a double click never
confirms; for as long after it ends, a click where the two buttons were
does nothing (`swallowClicks`; the emergency stop always gets its click), and a held Enter or Space cannot arm and confirm; Esc, the X
and ASK_MS (10 s) withdraw it. Two places have no button of their own to
turn: the edit bar's Tab menu, whose Delete item confirms in the open
menu, and the plate of Objects, where a second press of the shape
confirms and the line under the plate says so. Each copy of a panel (a
tab's, a popover's) is armed on its own. Each has a setting
(`prefs.svelte.ts`, `localStorage` `kiseki.confirm.cancel`, `.delete`,
`.exclude`, `.alloff`, `.machine`, `off` meaning do not ask; anything
else asks; another open tab follows a change through the `storage`
event).
Actions that do not ask (Skip dwell) ignore a repeat within 500 ms.

The touch slider lock (`kiseki.sliderlock`: `auto`, the default, locks
on a coarse pointer, followed when that changes; `on`; `off`) is in
`control/ReleaseSlider.svelte`, so every slider has it: a lock button
opens it; it locks again 5 s after the end of its last use, whatever
ended it (a release on the slider or elsewhere, a touch that became a
scroll, lost capture, the focus leaving, a key press), never while
held, and at once when the tab is hidden. Locked, the input is
disabled: no key, no touch on the thumb, no drag from the lock button
moves it.

The panel header gives the title priority: the panel's own line
shrinks first; if the title is still cut, the line and the
Basic/Advanced switch leave the header (the menu has the same choice)
until it is wide enough again (`PanelFrame.svelte`). Light-scheme
state and level colours used as small text are mixed with `--text`
(`--tone-ink`, `theme.css`) to keep 4.5:1 on their tints.

The slider fixes its `send` at the press (a part fan changed while it
is held does not retarget that drag).

**Settings and popovers** (`src/lib/shell/`): `Settings.svelte` (from
the settings menu's "All settings…") holds the questions, the slider
lock, the scheme, the tabs and the layout's Export and a link to edit
mode for Import and Reset. Clicking the state pill opens Machine's
basic view, a heater chip Temperatures' basic rows with that heater's
target focused (`PanelHost.svelte` renders a panel type outside the
grid; `Popout.svelte` is the non-modal box: below the bar and the
banners (`clear-top.ts`), Esc or a click elsewhere closes it, the
settings stay until closed). The fault banner has a Recover button.

A stored stage 1 layout is migrated (version 2): `jog` becomes
`toolhead`, and a tab with Machine or Job gets Temperatures or Live tune
below its panels (the heaters, the factors and the offset moved there).
A version 2 layout (stage 2) is migrated to version 3 (`stage3` in
`layout.ts`): the shipped Monitor and Calibrate tabs it lacks (by id)
are added after its tabs; its own tabs are untouched. Reset to default
puts back the shipped layout of the tab it is used on only
(`shippedTab`); a tab that is not shipped (from an imported file)
becomes empty, keeping its id, name, icon and grid, and never another
tab. Reading a document (stored or imported) keeps a tab only with a
tab id (`TAB_ID`: lower-case letters, digits, `-` and `_`, at most 32;
not `control` or `calibration`, the old paths), drops a second tab with
the same id, renames a tab that takes a shipped tab's (or an earlier
tab's) name to "Name (id)", keeps at most 16 tabs (the three shipped
ones are never left out for the cap: at most 13 others) and 64 panels a
tab, and adds a shipped tab the document lacks (the Dashboard first,
the others last). Import refuses a file over 512 kB. A path that names no
tab shows the first tab with a line saying so (`missingTab` in
`routes.ts`).

**The monitor panels** (`src/lib/monitor/panels/`): eleven types in group
Diagnostics, each loaded on demand: Monitor controls (the feed, the job,
the time toolbar), Health strip, Queue health, Toolhead trace, Segment
queues, Motors, Motion, Thermal, Links and clocks, Telemetry events, Host
cost. Shared look in
`monitor.css` (scoped under `.mon`, header lines under `.mon-aside`;
imported by `bits.svelte.ts`, which every one of them uses; the old
page's window breakpoints are container queries on the panel body).
`MonitorHub` (`monitor/hub.svelte.ts`, one per `App`: `hubFor(app)`)
opens the page's one feed (`MonitorSource`: socket, store, why it is
away) with the first monitor panel and closes it after the last; each
tab has one `MonitorView` shared by its panels (window, pause, zoom,
hidden devices; kept on the page after the tab's last panel goes). The
keys (1-4, space or `p`, `-`, Esc) go to the view of the focused
monitor panel's tab, or with nothing focused to the only tab that has
monitor panels; never in a field, never while a menu, dialog, popover
or armed button (AskButton, `data-question`) is open anywhere in the page
(also when the focus has left it for the body), with a modifier, or
space and Enter on a button.
Space and `p` pause only a tab with a Monitor controls panel (they
always resume). Every other monitor panel shows a view that is not
live in a chip with its undo (`ViewChip.svelte`: "Paused · resume",
"Zoomed … · reset", "n devices hidden · show"), so removing the
controls panel leaves no trap. `Gate.svelte` says in each panel why
there is no stream. A chart's threshold above its scale is named in
its legend line; lines closer than a text line share one label. `TimeChart` and `XYTrace` fill their panel (a
ResizeObserver on both axes) and redraw on a scheme change. The shipped
Monitor tab (`defaultMonitor`, 12 columns, 88 px rows) keeps the old
page's order.

**Bed mesh and Input shaper** (`src/lib/panels/calibration/`, library
only): `BedMeshPanel.svelte` draws `mesh` as a height map seen from
above, front (min Y) at the bottom, on a diverging OKLab scale symmetric
about 0 (`mesh-scale.ts`: `--cool` below, `--surface-2` at 0, `--hot`
above; the ink of each cell's number chosen for contrast, with a halo of
the other ink), with a hover and keyboard readout; Measure
(`BED_MESH_CALIBRATE`) and Level Z (`Z_TILT_ADJUST`, or `QUAD_GANTRY_LEVEL`
where the config has that: `levelZ`) ask first (`Ask`)
and need X, Y and Z homed (Home all offered; the daemon turns
released motors on when it homes); they and Clear wait while the daemon runs a long
command (`queue_running`: another client's mesh, tilt or homing);
each is disabled, with the daemon's reason as its tooltip, when the config
rules it out (`capabilities.bed_mesh`, `z_tilt`, `quad_gantry_level`: `control/capabilities.ts`);
advanced: the points table, Clear mesh (`BED_MESH_CLEAR`,
does not ask; refused during a job like the daemon), the correction now.
Figures wrap rather than end in "…".
`ShaperPanel.svelte`: the shaper in force per axis (`shaper`) and
`resonance.last` (read on mount, a new hello or generation, and after a
resonance command ends) with its plot and candidates (in basic only
when the panel has room for the plot with its axis, else a line saying
so; default 6×6); "Open
calibration" goes to `#/calibration?section=resonance`; an axis the
config cannot measure (`capabilities.resonance_x`, `resonance_y`) says
why instead of "no measurement".

**The Calibrate page** (`src/lib/calibration/`) is the `calibration` type
(`CalibrationPanel.svelte`, minimum 6×5 cells; the shipped Calibrate tab
is it alone with fit rows, 8). It shows one tool at a time:

- `tools.ts` has the tools and their order, which ones the printer has
  (`toolsOf`), what runs and in which tool (`runningTool`), and the
  panel's `want` and `busy`. The daemon names a running console line only
  as `gcode.run`. Which line it is comes from `App.lines` (sent by this
  page, not answered yet), else from the `bed-mesh`, `z-tilt` and
  `quad-gantry-level` progress events. Another client's load cell command,
  or a mesh before its first progress, has no tool and is
  not shown. `Running.halts` says whether its stop halts the
  machine; `stopText` is the one text of every such stop button.
- The tool that opens: the address's (`?section=heaters`, `eddy-probe`,
  `load-cell`, `bed-mesh`, `input-shaper`; `resonance` is the input
  shaper), else the running one, else the last one used in this browser
  tab (`last-tool.ts`), else the first. After that only the user or a
  later `hashchange` switches.
- The page owns the tools' views (`HeaterCalView`, `EddyCalView`,
  `ResonanceView`), so an answer that arrives while another tool is shown
  is kept. The connection's warnings are the page's too.
- `Steps.svelte` is the one "Step n of m", `calib.css` the one look, on
  top of the panels' `.pp`. The step comes from the daemon's state: the
  objects, `heater.last`, `resonance.last`, and for the load cell the
  console's replayed rows. Only what precedes a request (the heater's
  form, "Measure again") is the page's own.
- The bed mesh tool is `BedMeshPanel` with its `guided` prop: the same
  map, rules and questions, arranged as steps.
- `Steps.svelte` ignores clicks in its card for the questions' guard time
  (`askGuard`) after the card changed: the next step's button is often
  where the last one was. It also moves the focus to the new title and
  announces the step. Its `done` says what each earlier step came to
  (`Done`): a failed one is not ticked.
- "The nozzle may be resting on the bed" is `App.onBed`
  (`shell/on-bed.svelte.ts`): set by any answer, console entry or event
  the daemon marks with `nozzle_on_bed`, cleared by the page's lift and by
  Z's `homed` event, the newest by the daemon's clock winning, and kept in
  `sessionStorage`. `control/BedRest.svelte` shows it with the lift;
  `control/homing.ts` has the words of the confirmations. A new control that
  homes or probes Z uses both. The daemon has no check that refuses for
  this now.
- A calibration's config text shows only when it could not be saved
  (`ConfigText.svelte`).

### Tabs, edit mode and layout files

Tabs are the user's: the pure operations on the document are in
`src/lib/panels/doc-ops.ts` (each returns `{ ok, doc }` or `{ ok:
false, why }` and never changes its input): add (a name, an icon from
`TAB_ICONS`, a grid from `GRID_PRESETS` or custom), rename, icon,
grid, duplicate, delete, move, show, restore the shipped tab or all of
them, duplicate a panel, copy a panel to another tab, and the import
plan. Names: 1..32 characters, no control characters, unique after
trim, NFC and case folding (`tabNameWhy`). Ids come from the name once
(`newTabId`: a slug, unique, never a shipped or reserved id) and never
change, so `#/<id>` and `#/t/<id>` keep working; the stage 1
addresses (`#/control`, `#/monitor`, `#/calibration`) still lead to
their tabs. A shipped tab (Dashboard, Monitor, Calibrate) is hidden
(`hidden: true`), never deleted: every document keeps it, its address
still shows it, and the Tab menu shows it again. At most 16 tabs,
hidden ones counted; the last tab shown cannot go.

A panel type's sizes are given in cells of the reference grid (12
columns of 88 px rows, gap 12) and scaled to the tab's grid
(`cellsFor`): the width as a share of the columns, the height in
pixels. A row height change scales the panels' rows the same way
(`refit`); one that would push a panel below row 12,800 (`Y_MAX`: 64
panels of the tallest, 200 rows) packs them upwards and says so. Every
new panel (library, Duplicate, Copy to tab, the last with its size
scaled from its tab's grid by `scaleSize`) goes through `placeNew`:
fitted first, then the first free place for that size in reading order
(`placeFree`), else below the others; a grid move is fitted and
settled. No operation stores an overlap (`session.test.ts` fuzzes whole
sessions).

Edit mode is one session over the whole document
(`store.svelte.ts`: `draftDoc`, the undo and redo stacks, at most
100 steps): it stays open across tab switches, `Save` writes every tab
of it, `Cancel` with changes asks first, and leaving the page with
changes asks the browser's question (`beforeunload`). Undo and redo:
the buttons, `Ctrl+Z`, `Ctrl+Shift+Z` and `Ctrl+Y` (not in a field, not
with a menu or a question open). `EditBar.svelte` follows the mockup:
the tab's icon and name, `GridFields.svelte` (columns stepper, fixed or
fit rows, gap; applied on change; Cancel restores the document exactly,
warnings name a panel the grid makes smaller than its type wants), tabs
left or top, then undo, redo, Panels, the Tab menu (name and icon,
duplicate, move, restore or empty, hide or delete, the hidden tabs),
Layout file, Cancel and Save. Deleting asks in the menu item
itself; the page then shows the tab's neighbour.
`TabDialog.svelte` is the New tab and Name and icon box;
`TabStrip.svelte` the rail, the top strip (both scroll; tabs drag to
reorder in edit mode) and, under 900 px, the bottom bar with the first
four tabs and More. The library (`Library.svelte`) has a search; an
empty tab offers "Add panels"; a panel's copy menu in edit mode
duplicates it or copies it to another tab.

`LayoutFiles.svelte` (the edit bar's Layout file, and the settings'
Layout section): export this tab or every tab as a file, copy the text,
import a file or pasted text (at most 512 kB and 64 levels of nesting,
checked before parsing) through a preview listing the tabs it adds and
replaces by name, each with its panel count and whether it is hidden,
and the tabs shown before and after (a file that leaves no tab shown is
refused). It is applied, after a question, as one undoable step of the
edit session (nothing is stored before Save), merged again into the
layout as it is then: if that now does something else than the preview
said, nothing is applied and the new preview is asked again. A layout
another browser tab saves during the session is said under the edit
bar; Save then asks on its own button (it replaces theirs), with a line
offering to take theirs or export mine first (never the browser's
`confirm`, which eslint's `no-alert` refuses anywhere), and Cancel shows
theirs. Also:
restore this tab's or every shipped tab, and the text kept before a
repair (download, or preview it as an import). An import merges: a tab
of the file replaces the tab with its id or is added; tabs not in the
file stay. It says that layouts are kept in this browser only.

### Keyboard shortcuts

`src/lib/shell/shortcuts.ts`, installed by `Shell.svelte` on `window`
in the capture phase: `g` then `1`..`9` goes to that tab, `e` enters
edit mode (and leaves it when nothing changed), `,` opens the settings,
`/` puts the focus in the tab's console line, `d` switches the scheme,
`?` opens the Keyboard box (`KeysHelp.svelte`: the shortcut lists only).
No shortcut sends a request: there is no shortcut to stop, pause,
cancel, home or heat; `/` only moves the focus, and text typed into the
console line and sent with Enter is a console command like any other. In
the line, Esc first
drops a line recalled from the history (or the completion candidates),
then leaves the line; the focused line has a 2 px ring and a line
under it saying Enter sends. `Shell.test.ts` types every key into
whatever has the focus after each shortcut; `estop-check.mjs` does the
same in Chromium. The
module imports only `src/lib/keys.ts` (the rule of when a key may act,
shared with the monitor: no Ctrl, Alt or Cmd, not in a field, no menu,
dialog or question open). The monitor's keys (`1`..`4`, space, `p`,
`-`, Esc) keep working: a digit is a tab only right after `g` (within
1.5 s), and is then taken before the monitor sees it. The setting
`kiseki.shortcuts` (`off`) turns them off.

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
- the top bar's popovers and the settings (`Popout.svelte`) are fixed
  boxes at z-index 60 whose top is kept below the bar and the banners
  (`clear-top.ts`, again when a banner comes or goes); they are not
  modal and set nothing on `<body>`;
- independently, `.estop` has `pointer-events: auto`, so it takes the
  click even under a `<body>` set to none.
- a touch or pen press on the stop acts on a `pointerup` and swallows
  the one `click` that may follow it, because a browser spends a tap
  that stops a momentum scroll and sends that tap no `click`
  (`shell/stop-press.ts`, the `stopPress` action). Each contact that
  went down on the stop is kept by pointer id with the stop's rectangle
  at that down; its up (seen on the window, wherever it is delivered)
  sends when it is within 16 px
  (`SLOP_PX`) of that rectangle or of the stop's rectangle at the up;
  farther away, on `pointercancel`, or an up without a down on the stop
  sends nothing. Several contacts on the stop are one press: the first
  to lift near it sends, the others then send nothing. Mouse and
  keyboard keep the `click` (a mouse `pointerdown` ends the swallow
  window); a held Enter or Space does not repeat. Only the stops have
  this rule: any other control's first tap during a fling may be lost,
  which is safe.

jsdom cannot see any of this (no hit testing). `scripts/estop-check.mjs`
checks it in Chromium at 1440 and 390 px: menu open, one click on the
stop, exactly one `estop` frame; a tooltip open, the same; the menu
opened from the keyboard, Tab reaches the stop, Enter and Space send one
each; on the Dashboard, a panel menu, a maximised panel, edit mode and
a drag; the machine and heater popovers and the settings open (each
below the bar and the banners, one click one frame), the fault banner's
Recover; with `TOKEN` set, after log out the stop is disabled and the bar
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
node scripts/confirm-check.mjs http://127.0.0.1:8795/ /tmp/confirm-shots
```

`confirm-check.mjs` (a daemon without `--require-token`, its own data
directory: it uploads `data/test-data/orca-exclude-object.gcode`,
starts and cancels jobs, queues dwells) double clicks every asking
button at 1440 and 390 px, in its panel and in the Machine popover: it
must turn into Confirm in place, whole, in sight and under the pointer,
with no other button moved up or down and no request frame of the action
sent; the X and Esc back out, and Enter held on it sends nothing. With touch (390 px) it checks
the slider lock: locked, a tap, a drag and a drag from the lock button
send nothing; a tap on the thumb that changes nothing, then 6 s:
locked again. It checks that no panel title is cut on the default
Dashboard while printing (1440 and 1280 px, both schemes) and for
every panel type alone at its minimum size; screenshots. Stage 5
added: with touch at 390 px, the asking buttons inside bottom sheets (the
Machine sheet's Reconnect, the heater sheet's All off, the layout file
box's two Restore buttons) get a double tap and a held Enter; "Leave edit mode" with unsaved changes (the edit bar's
Cancel at 1440 and 390 px, and the edit-bar-failed box's button with the
chunk blocked) is not taken by a double press; the camera's plain-load
choice (a checkbox, one step: on the page's own origin while the daemon
asks for logins, which the check answers for the page, and after a
failed anonymous load from another host) double clicked and double
tapped is chosen once, and the second press acts on nothing.

(Without `--require-token` and `TOKEN` the log-out section is skipped.
`layout-check.mjs` does not log in: run it against a daemon without
`--require-token`.)

Stage 3 added: `estop-check.mjs` on the Monitor tab in edit mode with
the library open, with a monitor chart held mid drag-zoom (Enter on the
stop, then a click), and on the Calibrate tab (the top bar's stop); with `REPLAY_URL=http://HOST:PORT/` (a
`ks-printer replay FILE --listen HOST:PORT --static dist`) it checks the
recording: the Monitor tab opens, the pill says Recording, the banner
says so, the stop is disabled and a click sends nothing. The fix round
added a proxy case (always run): the script puts its own proxy in front
of URL (presenting the upstream's Origin) that answers `404`, `502`,
`401`, `403`, then drops every connection, each for 4 s, on the
Dashboard (and a `404` on the Monitor tab). During each outage the stop
must stay enabled with no login form, and one click on it sends nothing
and shows the "NOT stopped" alert (`role="alert"`, fault tone); nothing is
sent in the 5 s after the link is back; the page must be live again
without a reload, and one click on the stop sends one `estop` and the
machine faults (Recover between). With `REPLAY_URL` the proxy also
routes `/monitor/` to the recording while `/api/` reaches the daemon:
over 6 s on the Monitor tab nothing says Recording and the stop stays
enabled, one click sends one `estop`, and a `404` outage of the API
does not disable it either. The delta review's mutations (a recording
never dropped, a proxy's `401`/`403` taken for "log in", a click queued
while closed) and the old rule each fail it. `confirm-check.mjs` also checks the header
lines of the shipped Dashboard and Monitor tabs while printing at 1440,
1280 and 390 px: nothing cut.
`layout-check.mjs` on the Monitor tab: a panel moved, one resized, one
removed and Bed mesh added from the library, Save, reload; the
Dashboard changed, then Reset on the Monitor tab restores that tab only;
a version 2 document migrated (its Dashboard as stored, the Monitor and
Calibrate tabs added). `confirm-check.mjs` asks Bed mesh's Measure (homed, idle) and Level Z
(where the config has z-tilt or quad-gantry-level; on the test fixture,
which has neither, it
checks that the button is disabled with its reason as tooltip), and its minimum-size title pass reads every type
from the registry, the monitor types, Bed mesh, Input shaper and
Calibration included.

Stage 4 added: `estop-check.mjs` with the New tab box, a tab's name
and icon box, the Keyboard box, the layout file box showing an import
preview and a tab's delete question open, and a tab held mid drag in
the strip (Enter on the stop, then a click: one frame each). Its fix
round: with the focus on the page every single key, and `/` Esc text
Enter, send no request frame (`/` focuses the console line with a 2 px
ring, Esc leaves it); another tab of the browser saves during an edit,
Save asks in the page (no browser dialog) and the stop takes one click
with that question open; the stop's box is identical in both densities
and every accent at 1440 and 390 px, 40 px high on a coarse pointer.
`layout-check.mjs` in the fix round: a panel copied from a 2-column tab
of 500 px rows into a hole of the Dashboard is stored as shown, without
an overlap, and a reload repairs nothing; a 32-character tab name takes
at most two lines in the left rail.
`layout-check.mjs`: a tab made in the page (New tab, its empty state,
three panels from the library, Save, a reload drawn as stored), renamed
and moved left, deleted through its question (the page shows its
right-hand neighbour), Undo, Save and a reload; `#/t/<id>` and the old
`#/control`. `confirm-check.mjs`: a tab's Delete double clicked
and Enter held on it: the tab stays and
no frame is sent. Edit mode's Cancel asks when something changed: the
scripts answer it (`cancelEdit`).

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

Three shipped tabs (`src/lib/panels/layout.ts`): the Dashboard
(`#/dashboard`, the panels above; `docs/user/06-running-kiseki.md`), the
Monitor (`#/monitor`, fed by `ks-printer`'s telemetry; `docs/monitor.md`,
"Web UI") and Calibrate (`#/calibrate`, the calibration page as a panel,
one tool at a time). The page talks to the
server that served it. The monitor's feed (`/monitor/ws`,
`/monitor/history`) is served by `ks-printer` itself, so every page
works on the daemon's port (`ks-printer replay FILE` answers the same
paths over a recording). After a lost feed the page asks `/monitor/history`
for an empty range and shows why (`src/lib/monitor/feed.ts` `probeFeed`:
`404` telemetry off, `503` busy or the feed failed, with the daemon's
message). `npm run dev` proxies `/api/` and `/monitor/` to the daemon.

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
`serColor` and redraws when `theme.version` moves. Stage 4 adds, each
an attribute on `<html>` kept in `localStorage`: an accent
(`data-accent`, `kiseki.accent`: blue, the default, violet, teal,
magenta, slate; the four `--accent*` tokens per scheme, nothing else:
no heater, state or fault colour and not the stop; the busy state has
its own `--busy`), a density (`data-density="compact"`,
`kiseki.density`: control height, spacing and type, never the top
bar's height or insets, so the stop does not move; on a coarse pointer
controls and the stop are 40 px) and motion (`data-motion`, `kiseki.motion`:
follow the system's reduced motion, or reduce, or full). Their
contrast is computed in `src/lib/theme.test.ts` from `theme.css`
itself (WCAG 2: accent text 4.5:1 on every surface, the accent's own
text 4.5:1, the accent as a mark 3:1), and every text colour the edit
bar and the tab strip draw on the accent's tint, read from those
components. `public/theme-boot.js` (a classic script in `<head>`, a
file: no inline script) sets the same attributes from `localStorage`
before the first paint. The settings' Appearance
section sets them, with a preview. The base rules sit in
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
(`docs/dev/09-host.md`, "The object model") through the app's one store,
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

## Setup (`/setup/`)

A second page, its own entry (`setup/index.html`, `src/setup/main.ts`,
built to `dist/setup/`), edits the config files
(`docs/config.md` "Editing the config over the API"; user guide
chapter 7, "Setup").
It shares the login (`src/lib/auth.svelte.ts`), the theme and the API
client with the printer page, and keeps everything else under
`src/setup/`. The printer page links to it from the top bar and from the
config-error banner.

- **The API** (`api.ts`, types in `types.ts`): the `setup.*` methods
  over one `ApiClient`, behind the `SetupApi`
  interface. `SetupError` carries the code and the error's `data` (a
  conflict's `{text, hash}`, a refused write's `{diagnostics}`);
  `ApiFailure` carries `data` for this. A daemon that answers
  `unknown-method` is reported as one that does not offer Setup.
- **The draft** (`draft.svelte.ts`): one per open file. The text is the
  truth; the outline (`setup.outline`, 150 ms after a change) gives the
  tree and the form, and `setup.validate` (400 ms, newest answer wins)
  the diagnostics. Tree and form changes are `setup.edit` calls that
  return new text. The draft is kept in `sessionStorage` with the hash
  it was read at. Spans are UTF-8 byte offsets and columns count
  characters; `text.ts` converts them to the editor's UTF-16.
- **Tree and form** (`tree.ts`, `form.ts`, pure): rows, folding and
  diagnostic placement; a node's fields from its schema entry, typed
  inputs, and the edits a field sends. A value of several numbers, a
  `many` argument and entries the schema lacks are edited as raw KDL.
- **Saving** (`save.ts`): the questions (errors, applying over a
  session, a conflict) and their order, apart from the UI.
- **UI** (`App.svelte`, `ui/`): Home, the board list, new printer and
  new board, and `Editor.svelte` with `Tree`, `NodeForm`, `AddMenu`,
  `RawEditor` (CodeMirror 6, `kdl-lang.ts` highlighting) and the
  dialogs (native `<dialog>`). Routes are hash routes (`nav.svelte.ts`):
  `#/`, `#/boards`, `#/firmware`, `#/file/<id>`, `#/board/<id>`. Leaving
  a changed draft asks first (`ask.svelte.ts`).
- **The printer builder** (the printer config's Components view, its
  default): `builder.ts` (pure) merges the config with the files it
  includes as the loader does (a node of the same type and name merges,
  `remove` takes one out), groups the top-level nodes into components
  with their summary and diagnostic marks, lists the catalogue (key
  components first, then the schema's other top-level nodes) and writes
  a new component's text on free sockets of the config's boards;
  `builder.svelte.ts` reads the includes (`setup.read` +
  `setup.outline`) and the boards' resources (`setup.board_resources`,
  cached in the session); `checklist.ts` (pure) computes "Before it can
  print" from the merged config and the diagnostics per top-level node,
  each open item with the `setup.edit` operations that add what it
  needs or the component to open; `pickers.ts` (pure) the options of a
  socket, pin, reference or board field and a socket's board facts. UI:
  `Components.svelte` (cards, checklist, catalogue),
  `ComponentPage.svelte` (the node's form and its parts' forms, the
  component's KDL, the facts), `Picker.svelte` (the tiles, in both the
  component page and the tree's form), `DocDialog.svelte` with
  `docs.ts` (the repository's `docs/*.md`, bundled as lazy chunks; a
  schema `doc` reference opens its section).
- **The board editor**: `boardpins.ts` (pure) collects the draft's pin
  uses from its outline with the board check's names (the daemon's
  summary of `setup.validate` replaces them when it is of the current
  text; until then the picker says the list is partial, and a
  `based-on` file adds its base's users from the last summary that
  loaded), builds the pin picker (the chip's pins from `setup.chip_pins`
  and the board's, each with its users, functions and header aliases;
  the pins with a field's needed timer channel first, unless the
  firmware does not drive that channel for the field's use, never
  refusing a pin), the chip picker (`setup.chips`), the `mcu` facts and
  a blank board's text from the schema's required nodes (what the user
  must state, such as the bootloader, left out). UI: the summary line
  and `ChipFacts.svelte` in `Editor.svelte`, the chip list in
  `NewBoard.svelte`.
- **The mock daemon** (`mock/`, dev builds only, never in `dist`):
  `npm run dev`, then `http://localhost:5173/setup/?mock=ok`. The
  scenarios are `?mock=missing`, `empty`, `errors` (the Ender 3 config
  with a wrong motor socket and an axis taken out) and `ok`;
  `&summary=printing` refuses applying as a running session would;
  `&fast` answers without delay. It holds the files in memory, seeded
  from `configs/` (`virtual:setup-mock-files` in `vite.config.ts`), and
  answers `setup.*` in TypeScript: its own KDL reader and editor
  (`mock/kdl.ts`), a checker with a few of the daemon's rules
  (`mock/validate.ts`: vocabulary, required fields, sockets, links,
  kinematics roles, axes, homing, the extruder's stepper), and the
  daemon's schema and the SKR Mini's resources saved as JSON
  (`mock/fixtures/`); other boards' resources are read from their
  files. It is a stand-in for
  working on the page, not a reference for the daemon's behaviour.
  `globalThis.kisekiSetupMock.touch(id)` changes a file behind the page
  (a conflict).
- **Tests**: `npm test` runs `src/setup/**/*.test.ts` (the client, the
  draft, the save flow, tree and form, the builder's components,
  checklist, pickers and doc sections, a new printer from its board
  through every checklist action to a config the mock loads, the mock).
  With the dev server running,
  `node scripts/setup-check.mjs http://localhost:5173/setup/` drives the
  page in Chromium against the mock (new printer, add and edit, errors,
  a draft that does not parse, the leave guard, save and apply, a
  conflict, backups, a new board, the keyboard, and the builder: a new
  printer from its board to a config that loads and is applied through
  the Components view, the catalogue, the pickers, a doc section), and
  `node scripts/setup-shots.mjs URL DIR` takes screenshots of the main
  screens in both schemes at three widths.
- **Against the daemon**: with `web/dist` built and
  `ks-printer serve --sim --listen 127.0.0.1 --config DIR/printer.kdl`
  on an empty `printer.kdl` (with `--board-dir configs/boards
  --include-dir configs` from a checkout),
  `CONFIG_DIR=DIR node scripts/setup-daemon-check.mjs
  http://127.0.0.1:8780/setup/` drives the built page against the real
  daemon: a printer built from its board through the Components view
  and its checklist (the link simulated), saved (the pill says it is not
  applied) and applied until the simulated printer is idle; a board file
  that does not load refused in New printer; a printer from a template,
  its components without errors, a stepper edited in its guided form
  with the comment on the line kept, a form edit and a raw edit, a
  diagnostic, save, save and apply until idle, a shipped board read
  only, a user board copied and saved. It writes
  into DIR; start each run from an empty one.
- **Firmware tab** (`src/setup/firmware/`): its own types, client (the
  `setup.firmware.status` method and the two firmware HTTP paths) and
  mock. With the daemon serving a copy of
  `configs/printers/ender3-skr-mini-eddy.kdl` as `DIR/printer.kdl`, started
  with `--sim --fw-tool target/debug/ks-fw --sim-firmware-mismatch eddy`
  (and the search directories above), `node
  scripts/setup-firmware-check.mjs http://127.0.0.1:8780/setup/` checks
  the device table and its tags, Flash refused under `--sim`, the
  hand-flashing commands, the request download and two uploads `ks-fw
  import` refuses.
- **Flashing from the page** (`src/setup/firmware/flash.ts`,
  `FlashDialog.svelte`): one window for the plan, the job's log and its
  outcome, over `setup.flash.plan`, `.start`, `.job` and
  `.cancel`. With the same config started with `--sim --sim-flash --data
  DATA --fw-tool crates/kiseki-printer/tests/fw-standin.sh
  --sim-firmware-mismatch eddy` (a stand-in for `ks-fw flash` that
  touches no board), `DATA=DATA node scripts/setup-flash-check.mjs
  http://127.0.0.1:8780/setup/` checks the window (the plan at
  once, one button to confirm, nothing moving), a flash followed by two clients until the device matches,
  a flash that fails in the middle of the write and the way back it is
  given, a failed dry run and a plan that changed before the start.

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
# (KISEKI_DAEMON=http://host:port to point elsewhere). On loopback
# (`--listen 127.0.0.1`) the daemon needs no token and checks the
# WebSockets' Origin, so the dev server's must be allowed. Without
# `--listen` (every address, the default) or with `--require-token` the
# page shows its login form (src/lib/Login.svelte; the password, "kiseki"
# unless the config sets one, or a token; a password is hashed in the page
# by src/lib/credential.ts, its own chunk) and every origin is allowed.
cargo run -p kiseki-printer -- serve --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim --socket /tmp/k-dev.sock --listen 127.0.0.1 --allow-origin http://localhost:5173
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
disabled on each step (Move to centre, in step 2, asks: one `machine.jog` in X
and Y to the middle of the config's limits, only with X and Y homed, the
daemon idle and the values live).
`CalibrationPanel.svelte.test.ts` mounts the whole page: the tools listed
and the one that opens, the addresses, a run in another tool with its
stop, the tab keys, `busy`, and the steps of the heaters, the load cell
and the bed mesh, each also as after a reload; what each kind of run says
of its stop; and the nozzle on the bed: the lift, the questions, a reload
and a replayed log.
The input shaper tool's tests (`resonance-view.test.ts`,
`Resonance.test.ts`) replay exchanges recorded from `--sim` daemons
(`src/lib/calibration/resonance-recorded.json`); after a change to the
`resonance.*` answers, record them again with
`scripts/record-resonance.mjs` (its header gives the daemons to start;
`KISEKI_TOKEN`, a token or the password, for daemons that require a
login).

`src/lib/panels/layout.test.ts` covers the layout document (validation,
the default, unknown types and newer versions kept, migration, an
unreadable store, import and export), the fit-mode rows, the registry
and edit mode's Save, Cancel and Reset; `frame.svelte.test.ts` the
frame (wants live and die with a panel, the error boundary, the
placeholder, maximise and Esc) and the Dashboard in jsdom (static
outside edit mode, remove, Cancel, Save, the library).

`src/lib/panels/printing/*.test.ts` mount each printing panel on a fake
socket (`testkit.svelte.ts`): both views from the objects and with each
absent, every button's one typed request and its params (both Z jog
directions on a homed Z), the enable rules per summary with the reason
shown as a line, every number field's refusals, the sliders sent on
release only and stepped from a value outside their range, the cancel
confirmation (focus, Esc, withdrawn on a job change, a dropped link and
a timeout), the presets applied (absent heaters skipped, a target over
the limit refusing the whole preset), stored, edited (names refused) and
read back damaged, the pressure advance memory forgotten,
the legend and the span, the chart's history (samples, the monitor's
backlog, telemetry off, a gap while not live, a backlog that never
ends); `layout.test.ts` the stage 1 migration and the advanced view's
growth and exact return.

`src/lib/monitor/hub.test.ts` covers the one feed per page (opened by
the first panel, closed after the last, a view per tab kept after its
panels go, the keys' focus rule, the last `monitor` record kept);
`monitor/panels/panels.test.ts` mounts each monitor panel on a fake hub
(the "why no stream" lines per answer, the toolbar acting on the tab's
view). `panels/calibration/*.test.ts`: the mesh scale (direction,
symmetry about 0, lightness monotonic away from 0 in both schemes, the
legible ink), the grid's orientation and readout, the figures, Measure
and Level Z asking and sending one exact line, disabled while printing
or unhomed or ruled out by the config's capabilities, Clear; Input shaper's shaper in force with units, the last
result, its candidates and states.

`src/lib/shell/Shell.test.ts` mounts the shell on a fake socket: the
state pill per summary, the heater chips from the objects and a heater
added later, the stop (enabled before the link opens and after it
closes, a click then sending nothing, never later, and showing the
"NOT stopped" alert, kept until dismissed or a later stop is sent; exactly
one `estop` per click; the refusal in the banner), the tabs setting and
the scheme from the settings menu (opened with the keyboard), log out
only with a token, a `404` from `/api/auth` (the stop enabled; Recording
only by the feed's word, dropped when the API socket opens), a replay
record over an open API link (no Recording, one click one `estop`).
`shell/follow.svelte.test.ts` the rule itself; `auth.test.ts` and
`auth-tabs.test.ts` one `/api/auth` at a time, its time limit, and the
re-ask from another tab, on showing and by the poll. Under vitest the Tailwind plugin
is off (the tests need no styles).

### Phone and camera

Below 900 px (`Grid.svelte` one column, `PanelFrame.svelte` with
`phone`): reading order, a type's phone height (`PanelDef.phone`,
`PHONE` in `registry.ts`: `fill` px or `cap` px), a tap on the title
folds a panel (`panels/collapse.svelte.ts`, `localStorage`
`kiseki.collapsed`), edit mode moves panels with up and down
(`movePanelInOrder`). `Popout.svelte` is a bottom sheet there. On a
coarse pointer `--control-h` is 44 px and the panels' buttons, the jog
pad and the stop are 44 px; a table that scrolls inside a panel sits in
a `.scroll-cue` region (`styles/app.css`: an edge shade where more lies
beyond). The Camera panel is `panels/camera/CameraPanel.svelte` with
its rules in `camera.ts` (addresses, kinds, options, `loadRule`: when
the printer's login cookie could reach the camera and how it is kept
from it, `stripCameraSecrets` for exports). Every camera off the page's
origin loads with `crossorigin="anonymous"` (no cookie, also after a
redirect); a plain load only by the user's choice, kept in this browser
(`panels/camera/choice.svelte.ts`, `kiseki.camera-plain`), never in
the layout; the settings form's box belongs to the address in the field
(a changed address shows its own choice, so a tick never carries over). A
danger button is `--danger-text` on `--danger-bg` with a `--fault` border
(`styles/theme.css`); only an emergency stop wears `--estop` filled.

Code the first paint does not need is loaded on demand: a panel type
with `load` in `registry.ts`, and the shell's parts in
`shell/chunk.ts` shown through `shell/Lazy.svelte` ("Loading …" when
slow, Retry and Reload on a failed import). Nothing safety- or
data-relevant lives in such a part: while the edit bar's chunk is
missing the grid stays locked and its box says Leave edit mode (asked
with unsaved changes); the leave-page guard is in
`routes/TabPage.svelte`. Keep the main chunk under
500 kB (`npm run build` prints it). `cn` (`lib/utils.ts`) joins classes
without merging them: a `ui/` component's own classes and the ones
passed to it must not set the same property. The first-run hint is
`shell/FirstRun.svelte` (`kiseki.hint`).

`node scripts/phone-check.mjs URL OUTDIR [dark|light]` (a daemon without
`--require-token`; `SIZES=320,390` to narrow): every shown tab at 320,
360, 390, 430 px and 740x360 with touch emulation: no sideways scroll,
the stop on screen, at least 44 px and under its own centre; panel
buttons under 44 px are listed; every top bar and banner button's hit
area at least 44 px (fails); then faulted (one stop press) at each size:
the fault banner compact and expanded at most a quarter of the window,
Recover 44 px, the content height printed; screenshots.
`node scripts/fling-case.mjs URL` (also run by `estop-check.mjs`): the
stop tapped during a real touch fling at five sizes and four instants
at its centre (one each), and lifting 3, 6 and 10 px off an edge (one
each) and 40 px off it (none).
`node scripts/camera-fixture.mjs [PORT]` serves a stream
(`/stream`), snapshots (`/snapshot.png`), one that stalls
(`/stall/snapshot.png`), one that answers 500 while `/_flaky?down=1`
(`/flaky/snapshot.png`), a 302 to `?to=` (`/redir`, `/nocors/redir`)
and both without CORS (`/nocors/...`) on
127.0.0.1 and ::1, and logs every request (`/_log`, `/_log?clear`).
`TOKEN=... node scripts/camera-check.mjs http://localhost:PORT/
http://127.0.0.1:CAMPORT OUTDIR` (a daemon with `--require-token
--allow-origin http://localhost:PORT`, the fixture running) checks the
Camera's states and load rules: the page as `localhost`, the camera as
`127.0.0.1` is another host and as `localhost:CAMPORT` the printer's
own host on another port; no request to the camera carries a `Cookie`
or `Authorization` header unless the user's choice allows the cookie,
also through redirects to the printer's host and to the page's origin
(the browser's own request headers); a failing snapshot recovers;
nothing is fetched while folded, hidden or off screen.
`node scripts/a11y-check.mjs URL` (a daemon without `--require-token`,
its own data directory: it starts and cancels a job) runs axe-core over
every tab idle and printing, both schemes, 1440 and 390 px, and each
box and edit mode, and prints the violations by rule; not part of
`check-web.sh`. `estop-check.mjs` and `layout-check.mjs` have phone
cases (see their headers).

`npm run shots -- URL OUTDIR` takes screenshots at desktop, laptop and
phone sizes in both schemes and reports console errors (needs a Chromium;
`CHROMIUM=/path` or `/snap/bin/chromium`).
