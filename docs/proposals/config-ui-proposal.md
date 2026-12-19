# Setup: a configuration and flashing web interface

Status: stages S1a to S3 built on the `config-ui-join` branch, not
landed ("As built" below); the rest PROPOSED. Every choice below is
PROPOSED unless marked OPEN; nothing here is DECIDED until the user
decides it ("Decisions needed from the user" at the end).

Setup is a second page of the web front end, beside the printer page,
for writing the printer config and board files and for flashing the
devices. It works against a `ks-printer serve` whose printer config is
missing or empty, so a new printer can be defined from the browser
alone.

| it is | it is not |
|---|---|
| an editor for printer configs and board files, with a tree, forms and the raw KDL of the same document | a second config format, or a store of settings outside the KDL files |
| guidance from one schema that tests hold against the parsers | a validator of its own: the daemon's parsers judge every draft |
| a printer builder for the common components, the tree for the rest | complete forms for every node from the first slice |
| a front for `ks-fw` (status, request/import zips, flash, build where the host can) | a flasher of its own; it never writes a board's flash itself |
| a page of the same web bundle, same daemon, same login | a separate server or program |

The printer page keeps its rule that nothing on it writes your config;
Setup is the one place that does, and it says so in its header.

## 1. What exists today

Facts the design builds on (code at the time of writing):

| area | today |
|---|---|
| config load | `serve` with a config that fails to load does not exit: it prints the diagnostics and runs in the `ConfigError` summary state. An empty file is the error "no printer is configured yet" (`docs/config.md`, "Format 1"). With no config found at all (`--config`, `$KISEKI_CONFIG`, `$XDG_CONFIG_HOME/kiseki/printer.kdl`), `serve` exits with a usage error. |
| reload | API method `config.reload` and `SIGHUP`. Outcomes invalid (old session untouched), unchanged, reloaded (`end_session`, then `bring_up`). Refused while printing or paused; allowed in idle, faulted, no-device, shutdown, config-error, connecting and under an emergency stop. |
| config errors over the API | flat strings: `ConfigState { ok, file, errors: Vec<String> }`. `kiseki_kdl::Diagnostic` has file, line, column, message, help. |
| API | WebSocket `/api/ws`, JSON requests `{id, method, params}`, 1 MiB per request; errors `ApiError { code, message, summary }` with kebab-case codes. Uploads and downloads are plain HTTP. |
| auth | all or nothing: a named token (`<data>/tokens`) or the password (`machine { password }`, default `kiseki`), required on a non-loopback bind. No levels. |
| firmware | `GET /api/firmware/request` (runs `ks-fw build-request`, returns the zip), `PUT /api/firmware/images` (runs `ks-fw import`). Only where `ks-fw` sits beside `ks-printer` (release package). The daemon never flashes and does not link `kiseki-fwbuild` or `kiseki-flash`. |
| firmware match | checked at bring-up (`BoardMismatch` against `expected_build(idx).hash`); reported only as `last_error` text. |
| board search | `--board-dir`s, the config's directory, `boards/` beside it, `../boards/`, the package's `configs/boards/`. No user board directory of its own. |
| includes | `include "<file>"` (relative; then `--include-dir`, then the package's `configs/`); `remove` at any depth; boards have `based-on`. |
| vocabulary | hand-written parsers. `kiseki_kdl::shape(ctx, node, max_args, props, children)` and `unknown_child(ctx, parent, child, allowed)` carry the allowed properties and children of each node; `MergeRules` carries which children repeat. |
| web | one Vite entry (`index.html`), hash router, `ApiClient` over the WebSocket, `auth` singleton with an HttpOnly cookie, shadcn-svelte primitives (button, dropdown, popover, tooltip), tokens in `theme.css`. Served from `web/dist` by `static_file`, which maps a directory to its `index.html`. |

## 2. Separation: a second Vite entry at `/setup/`

PROPOSED: `web/setup/index.html` as a second entry of the same Vite
build (`build.rollupOptions.input = { main: 'index.html', setup:
'setup/index.html' }`). It is served at `/setup/` by the existing
`static_file` (a directory maps to `index.html`); no daemon change is
needed to serve it.

- Its own root component (`web/src/setup/App.svelte`) and its own code
  under `web/src/setup/`. Shared from `$lib`: `ApiClient`, `auth`,
  `theme`, `styles/theme.css`, the `ui/` primitives. Vite splits the
  shared code into common chunks; the printer page does not load the
  editor code and the reverse.
- Links: the printer page's top bar gets a **Setup** link; Setup's
  header has **Printer**. In the config-error and no-printer states the
  printer page's banner says "No printer is defined" (or "The config has
  errors") with a button to Setup.
- Hash routes inside Setup: `#/` home, `#/printer` builder, `#/file/<path>`
  editor, `#/board/<id>` board editor, `#/firmware`.

Why: one bundle, one login, one theme, one deploy, and still a page of
its own that can grow without touching the panel layout. A route inside
the printer page would load the editor into the shell and its layout
model; a separate program would duplicate auth and serving.

## 3. The daemon in the setup state

### 3.1 States

`ConfigState` gains a `kind` and structured diagnostics (both additive):

| `kind` | when | the daemon |
|---|---|---|
| `missing` | `serve` found no config file | comes up, serves web and API, drives nothing |
| `empty` | the file has no printer in it (today's "no printer is configured yet") | same |
| `errors` | the file does not load | same (today's `ConfigError`) |
| `ok` | loaded | as today |

The summary state stays `ConfigError` for the first three (no new
summary value: every client already handles it). `missing` is new:
`serve` without any config found no longer exits; it takes
`$XDG_CONFIG_HOME/kiseki/printer.kdl` (or `--config`, or
`$KISEKI_CONFIG`) as the target path, does not create it, and reports
`missing`. One-shot modes keep exiting. The first save creates the file
and its directory.

In these three states nothing is driven: no device is opened, no
heater, no motor. The config file API, the schema, the board list and
firmware status (as far as it needs no config) work.

### 3.2 Applying a saved config

Save writes the file; **Apply** is the existing `config.reload`. The UI
offers "Save and apply" as one button that calls `setup.write` then
`config.reload` and shows the `ReloadResult`. Reload's own rules hold:
refused while printing or paused; an invalid config leaves the running
session untouched; a reload ends the session (heaters off, devices
halted) before bringing up the new one, so the UI confirms Apply when
the summary is not `ConfigError` ("Applying ends the session: heaters
turn off and motors are released").

Writes themselves are refused while printing or paused (`state`): a
file edited under a running print would be loaded by the next
unattended reload. OPEN: whether a write while printing should be
allowed with apply refused (D5).

## 4. Config file API

All methods are WebSocket API methods (one client, one auth path).
Files are at most 512 KiB each (`too-large`), well under the 1 MiB
request limit.

### 4.1 Which files

| class | path | writable |
|---|---|---|
| `printer` | the daemon's config file | yes |
| `include` | a file it includes, resolved by the loader's search | yes when it lies in the config file's directory or below it; else read-only (shipped) |
| `board` | a board file the loader would find | yes when it lies in `<config dir>/boards/` (the user board directory); else read-only |
| `template` | `printers/*.kdl` in each include directory (the package's `configs/printers/`) | read-only |

Paths in the API are **file ids**, never raw paths from the client:
`printer`, `include:<relative path>`, `board:<board id>`,
`template:<name>`. The daemon resolves an id to a path and refuses
anything that resolves outside the allowed directories (`refused`). A
new board is created only as `board:<id>` in `<config dir>/boards/`
(`<id>` matches `[a-z0-9][a-z0-9.-]*`). A user board with the id of a
shipped one shadows it, as the loader already does; the editor says so.

### 4.2 Writes

- **Atomic**: write `<file>.tmp` in the same directory, fsync, rename.
- **Backup**: the previous content goes to `<data>/config-backups/
  <file id>/<UTC time>.kdl`, the last 20 kept. `setup.backups` lists
  them, `setup.read` reads one.
- **Optimistic concurrency**: every read returns `hash` (SHA-256 of the
  bytes, hex). A write carries `base_hash` (`null` for a new file); if
  the file on disk differs, the write fails with `conflict` and the
  current text and hash, so the UI can show both.
- **Validation before writing**: a write runs the same check as
  `setup.validate`. A draft with errors is still written when the
  request says `allow_errors: true` (the UI asks); the file is the
  user's. A file the KDL parser cannot read at all is written only with
  `allow_errors` too.
- **Refused** while printing or paused (`state`), on a read-only id
  (`refused`), over the size limit (`too-large`).

### 4.3 Keeping comments and formatting

PROPOSED: the **text is the source of truth** in the browser, and
structured edits are made **in the daemon** with the `kdl` crate's
document model, which keeps whitespace and comments on round trip.

- The browser holds the draft text. The tree is the daemon's outline of
  that text (`setup.outline`): nodes with names, arguments, properties
  and the byte range of each node, entry and child block.
- A form or tree action sends edit operations (`setup.edit`: set a
  property, set an argument, add a child, remove a node, move a node)
  against the draft text; the daemon applies them on the parsed
  document and returns the new text. Untouched nodes are byte-identical;
  a changed entry keeps its neighbours' formatting; a new node gets the
  indentation of its siblings.
- Fallback: when the draft does not parse as KDL, the tree and forms are
  disabled and only the raw text view edits; the outline says where it
  fails.
- A test in S1 asserts that every `.kdl` file in `configs/` parses and
  prints back byte-identical, and that a set-property edit on each node
  changes only that entry's bytes.

Rejected: a KDL parser in TypeScript (a second parser to keep in step,
and no maintained lossless KDL v2 parser to take); regenerating text
from the tree (loses comments, which the shipped configs use heavily).

### 4.4 Diagnostics

A new API type, used by validate, write, reload and `ConfigState`:

```json
{ "severity": "error", "file": "printer", "path": "/home/u/.config/kiseki/printer.kdl",
  "line": 72, "col": 32, "message": "unknown socket `main:X2`",
  "help": "`btt-skr-mini-e3-v3.0` steppers are: X, Y, Z, E" }
```

`file` is the file id when the file is one the API knows, else `null`.
`line`/`col` are 1-based, `null` for a file-wide problem. The UI maps a
diagnostic to a tree node by the node whose range holds the line. The
existing `errors: Vec<String>` stays beside it for older clients.

### 4.5 Validation of a draft

`setup.validate` loads the printer config (or a board file) with
**overrides**: a map from file id to draft text that the loader reads
instead of the disk. `kiseki-config` and `kiseki-board` get a
`LoadOptions::overrides` (a source hook used where they read a file
today). The result is the real loader's diagnostics and warnings,
plus a short summary when it loads (devices, axes, heaters, derived
firmware options per device). It never touches devices. Cost: one load,
a few milliseconds for the shipped configs (unmeasured); the UI
debounces at 400 ms.

## 5. Schema: the guidance source

### 5.1 What it is

Two schema files written by hand, in KDL, beside the parsers:
`crates/kiseki-config/schema/printer.schema.kdl` and
`crates/kiseki-board/schema/board.schema.kdl`, embedded with
`include_str!`, parsed into one `kiseki_kdl::schema::Schema` type, served
as JSON by `setup.schema`. Each node entry:

```kdl
node "stepper" parent="" repeat="keyed" {
    help "One motor: its socket on a device and how it moves."
    doc "config.md#kinematics-and-steppers"
    arg "name" type="name" required=#true help="Name the kinematics refers to"
    prop "motor" type="socket" kind="stepper" required=#true help="Device and board stepper socket, `main:X`"
    child "rotation-distance" type="f64" unit="mm" required=#true range="0.." help="Travel per motor revolution"
    child "microsteps" type="u32" default=16 enum="1 2 4 8 16 32 64 128 256"
    child "run-current" type="f64" unit="A" help="RMS current while moving"
    example "stepper \"stepper-x\" motor=\"main:X\" { rotation-distance 40; microsteps 16; }"
}
```

Types: `string`, `name`, `f64`, `i64`, `u32`, `bool`, `enum`, `socket`
(a board resource of `kind`, written `device:NAME`), `ref` (a name of
another node type, such as a stepper name in `kinematics`), `pin` (an
MCU pin of the board's chip), `duration`, `gcode` (multi-line text).
Children that are plain value nodes (`microsteps 16`) are listed as
`child` with a type; children with their own vocabulary are their own
`node` with `parent`.

### 5.2 Why it cannot drift

The parsers stay the authority; the schema is checked against them by
tests in `kiseki-config` and `kiseki-board`:

1. **Vocabulary recorder.** `kiseki_kdl::Ctx` gets an optional recorder
   (off unless a test turns it on; no cost in the daemon). `shape`,
   `unknown_child`, `v_enum` and the child dispatchers record, per node
   path, the allowed properties, argument count, allowed children and
   enum values the parser checked against. A test parses every file in
   `configs/` plus a generated fixture built from every schema
   `example`, and requires the recorded vocabulary and the schema to be
   **equal** at every path the recorder saw.
2. **Coverage.** Every schema node must be seen by the recorder (its
   `example` parses with no "unknown" diagnostic), and every node or
   property in a `configs/` file must be in the schema.
3. **Cardinality.** `repeat` (`single`, `keyed`, `list`) equals
   `MergeRules::kind` for every parent/child pair.
4. **Defaults.** For each property or child with a `default`, the
   example parsed with the default written out and with it left out
   gives equal typed results (where the typed config has `PartialEq`;
   the test lists the exceptions it skips).
5. **Doc links.** Every `doc` anchor names a heading that exists.

Help text and units are the only parts not machine-checked; they are
reviewed like docs.

OPEN: generating the vocabulary from the parsers instead (a declarative
rewrite of the parsers) would remove the second source but is a rewrite
of about 12 000 lines; not proposed (D3).

### 5.3 Board-aware data

`setup.board_resources(board id)` returns what a printer config can
name on a board, from `kiseki-board`'s model: steppers (socket, driver,
UART/SPI address, diag), heaters, pwm-outputs, thermistors, rtds,
inputs (pull, filter, shared pins), outputs, leds, neopixels, buses,
eddy probes, accelerometers, jumpers, headers with their pins, and the
MCU (chip, build target, bootloader, links). Forms list sockets from it
by kind and grey out those already used. For board files,
`setup.chip_pins(chip)` returns the pins and alternate functions
`kiseki-board` knows for that chip (`build_target`, timer and
peripheral tables); where it knows none, the pin field is free text.

## 6. The Setup page

### 6.1 Home

What is defined, its state, and the files. On an empty daemon: "No
printer is defined", with **Start a new printer** (blank or from a
template), **Import a file** (upload a `.kdl`, which becomes the draft
of `printer` and is validated before it is saved), and the board list.

### 6.2 Editor (both file kinds)

Three panes, one document:

- **Tree**: one row per node, `name "arg" key=value`, collapsed bodies,
  error and warning marks from diagnostics. Per node: add child (a list
  of what the schema allows there and is not yet present, `single`
  children hidden once used), duplicate, remove, move up/down.
- **Form** for the selected node: one field per schema argument,
  property and value child, typed (number with unit, enum select,
  socket picker, pin picker, toggle), default shown as placeholder,
  help under each field, doc link.
- **Raw KDL**: the text (CodeMirror 6, with KDL highlighting written as
  a small stream language), the diagnostics as gutter marks and a list.
  Tree, form and raw are views of the same draft; the raw view is the
  escape hatch for anything the forms do not cover.

Save, Save and apply, Revert, Backups. A dirty draft survives a reload
of the page (kept in `sessionStorage` keyed by file id and base hash).

### 6.3 Printer builder

The toolhead proposal (`docs/proposals/toolhead-proposal.md` section
3.3) replaces `extruder` in the Motion group by a Toolhead group and the
`e` checklist item by "a toolhead with an extruder and a heater".

A component view of the printer file:

| group | components (top-level nodes) |
|---|---|
| Machine | `machine`, `device` (board, link, jumpers, firmware) |
| Motion | `kinematics`, `stepper`, `axis` (limits, endstop, homing), `extruder` |
| Thermal | `heater`, `temperature-sensor`, `fan` |
| Probing | `eddy-probe`, `probing`, `z-tilt`, `bed-mesh`, `gcode-offset` |
| Buses and extras | `i2c-bus`, `spi-bus`, `accelerometer`, `resonance-test`, `stepper-mirror`, `led`, `neopixel`, `exclude-object` |
| Macros and plugins | `gcode-macro`, `plugin` |

- **Add component** opens a catalogue: each entry with a one-line help
  from the schema; adding one inserts the schema's `example` with names
  made unique and opens its form.
- **Guided forms** (S3) for: device, kinematics (picks the motion
  steppers), stepper (socket picker over the device's board, driver
  values from the board shown read-only: sense resistor, address),
  axis (endstop picker over board inputs or a probe), extruder, heater
  (output and sensor pickers, sensor type from the thermal tables),
  fan, temperature sensor, eddy probe from a board. Everything else
  opens the generic schema form; the tree covers all.
- **Checklist** of what a minimal printer still lacks, computed in the
  browser from the outline and the diagnostics: a device with a board
  and a link; kinematics with x, y, z; a stepper per kinematics name; an
  axis per motion axis with limits and an endstop or probe; homing for
  each; an extruder and its stepper (if `e` is set); a hotend heater
  with a sensor; firmware matching on every device (from §7). Each item
  links to the component that fixes it. The loader's diagnostics stay
  the authority; the checklist is guidance.
- **Includes**: the builder edits the top-level file. Components that
  come from an included file are listed with "from `<file>`", open
  read-only (or in that file's editor when it is writable), and offer
  **Remove here** (writes `remove <type> "<name>"`) and **Copy here to
  change** (copies the node into the top-level file, which overrides it
  by the merge rules).
- **New printer**: blank (format-version, one device, the rest from
  the checklist), or from a template, by copy (the template's text
  becomes the file) or by include (`include "printers/<name>.kdl"` and
  an empty override section). PROPOSED default: copy (D4).

### 6.4 Board editor

The editor of §6.2 on a board file, plus:

- **New board**: from a copy of a shipped board (text copied, id
  renamed), as `based-on` a shipped board (an empty override file), or
  blank with an MCU picker (the chips `build_target` knows).
- Pin picker from `setup.chip_pins`, marks pins used twice (the board
  parser's sharing rules decide; the picker only shows).
- The derived build target and the board hash shown from the last
  validation.

## 7. Firmware and flashing

### 7.1 What can be shown and done

| capability | where it comes from | slice |
|---|---|---|
| per device: board, chip, bootloader, link, method `ks-fw` would choose | the config and board model | S5a |
| the derived firmware options and where each came from | `kiseki_config::firmware_options` | S5a |
| expected build hash vs the hash the device reports, image id | a structured `DeviceState.firmware { expected, running, matches }` (new; today only `last_error` text) | S5a |
| a saved image for this build exists | `ks-fw` saved images (`firmware-builds/`) | S5a |
| request zip download, images zip upload | the existing `/api/firmware/request` and `/api/firmware/images` | S5a |
| flash from the daemon | `ks-fw flash --config F --device D --yes` as a child process | S5b |
| build on the host | `ks-fw build` as a child process, where cargo and the targets are installed | S5c |

### 7.2 Flash from the daemon (S5b)

The daemon does not link the flasher; it runs `ks-fw flash` as it
already runs `build-request` and `import`, as a **job** with a log:

1. `setup.flash.plan(device)` runs `ks-fw flash --dry-run` and returns
   its plan text and a `plan_hash`.
2. The UI shows the plan and the manual steps for that method (below),
   and asks the user to confirm by pressing **Flash `<device>`** in a
   dialog that names the board, the method and "the board resets: its
   heaters turn off and motors are released".
3. `setup.flash.start(device, plan_hash)`: refused while printing or
   paused, while any heater has a target above zero or reads above 50 C
   (OPEN: the threshold), or when the plan changed. The daemon ends the
   session (its devices closed, so `ks-fw` can lock them), runs the
   child, streams each line on topic `setup.job`, and on exit reloads
   the config, which brings the session back up and re-checks the
   build hash.
4. Unattended only: `ks-fw` asks even with `--yes` when it cannot
   identify the board, and with no terminal that is a refusal. The UI
   shows that refusal with the manual route ("put the board in its
   bootloader and give the port"), never guesses a port.

Manual steps the UI only explains: installing Katapult, a first flash
from other firmware, double-tapping reset, the RP2040 BOOT button, a
debug probe connection, DFU. Each method's text links to its section of
`docs/user/05-flashing.md`.

### 7.3 Build on the host (S5c)

`setup.build.start(device)` runs `ks-fw build --config F --device D`
as a job (minutes; no 60 s limit; one job at a time). Offered only when
`setup.firmware.status` reports a toolchain (`ks-fw` answers a new
`ks-fw toolchain --json` probe: cargo, targets, firmware sources).
Otherwise the page offers the request/import zips or the remote
builder (`ks-fw build --printer URL` on a desktop).

In a checkout `ks-fw` is not beside `ks-printer` unless built; a new
`serve --fw-tool PATH` names it (S5a).

## 8. Fault, stop, host loss, restart

| event | behaviour |
|---|---|
| browser closes mid-edit | nothing written; the draft is in the tab's `sessionStorage` |
| two editors on one file | the second write gets `conflict` with the current text |
| daemon restarts | it loads the file on disk; the page reconnects (existing socket) and re-reads |
| power loss during a write | the rename is atomic: the old or the new file, never half |
| apply fails | reload's invalid outcome: the old session runs on; diagnostics shown |
| emergency stop during a flash | the stop is a daemon action; with the session ended there is nothing to stop on that device. The flash child runs to its end; an aborted flash leaves the board in its bootloader, and the page says how to retry |
| daemon dies during a flash | the child runs on (own process group not killed); the next daemon start finds the device in its bootloader or running the new image; the page shows what the device reports |
| flash job and a reload or a print | refused while a job runs (`busy`) |

## 9. Auth

PROPOSED: the existing credential (named token or password) may read,
write and flash; there is no second level today and adding one is a
separate decision (D2). What protects hardware: refusals by state
(printing, paused, heaters warm, a job running), the confirmation
dialogs, and backups. On a loopback-only bind any local user can do all
of it, as they can drive the printer today.

Note: the default password `kiseki` is in force while no config sets
one. A daemon on a network in the setup state accepts it; the Setup
home shows a warning until `machine { password }` is set or a token
exists.

## 10. API contract (S1 and S5)

All over `/api/ws` as `{id, method, params}`; result or `ApiError`.
New error codes: `conflict` (HTTP 409 where mapped). Existing codes
used: `bad-request`, `not-found`, `refused`, `state`, `busy`,
`too-large`, `unavailable`, `io`. `API_VERSION` goes up by one minor
step (additive).

Common types (TypeScript notation, field names as on the wire):

```ts
type FileId = string;            // "printer" | "include:<rel>" | "board:<id>" | "template:<name>"
type FileKind = 'printer' | 'include' | 'board' | 'template';
interface FileInfo { id: FileId; kind: FileKind; path: string; writable: boolean;
  exists: boolean; size: number | null; hash: string | null;
  shadows?: FileId;               // a user board that hides a shipped one
  title?: string }               // board name, template header line
interface Diagnostic { severity: 'error' | 'warning'; file: FileId | null; path: string;
  line: number | null; col: number | null; message: string; help: string | null }
interface Span { start: number; end: number }          // byte offsets in the text
interface OutlineNode { name: string; span: Span; name_span: Span;
  args: { value: KdlValue; span: Span }[];
  props: { key: string; value: KdlValue; span: Span }[];
  children: OutlineNode[] | null; children_span: Span | null }
type KdlValue = string | number | boolean | null;     // numbers as written: see `raw`
type Edit =
  | { op: 'set-prop'; node: number[]; key: string; value: KdlValue | { raw: string } }
  | { op: 'remove-prop'; node: number[]; key: string }
  | { op: 'set-arg'; node: number[]; index: number; value: KdlValue | { raw: string } }
  | { op: 'set-child-value'; node: number[]; child: string; value: KdlValue | { raw: string } }
  | { op: 'add-node'; parent: number[]; index: number | null; text: string }   // KDL text of one node
  | { op: 'remove-node'; node: number[] }
  | { op: 'move-node'; node: number[]; to_parent: number[]; index: number };
// node paths are child indices from the document root: [3, 0] = first child of the 4th top-level node
```

| method | params | result | errors |
|---|---|---|---|
| `setup.state` | `{}` | `{ config: { kind: 'missing'\|'empty'\|'errors'\|'ok', file: FileId, path: string, diagnostics: Diagnostic[] }, summary: Summary, writable: boolean, why_not: string \| null, user_board_dir: string, fw_tool: boolean }` | |
| `setup.files` | `{}` | `{ files: FileInfo[] }` (printer, its includes, every board the search finds, templates) | |
| `setup.read` | `{ id, backup?: string }` | `{ info: FileInfo, text: string, hash: string }` | `not-found` |
| `setup.validate` | `{ target: FileId, drafts: { [id: FileId]: string } }` | `{ loads: boolean, diagnostics: Diagnostic[], summary: ValidateSummary \| null }` | `bad-request` |
| `setup.write` | `{ id, text, base_hash: string \| null, allow_errors?: boolean }` | `{ info: FileInfo, hash: string, diagnostics: Diagnostic[], backup: string \| null }` | `conflict` (with `{ text, hash }` in `data`), `refused`, `state`, `too-large`, `bad-request` (errors without `allow_errors`) |
| `setup.delete` | `{ id, base_hash }` | `{}` (user boards and includes only; backed up) | `refused`, `conflict` |
| `setup.backups` | `{ id }` | `{ backups: { name: string, time: string, size: number }[] }` | |
| `setup.outline` | `{ text: string, kind: FileKind }` | `{ nodes: OutlineNode[] } \| { parse_error: Diagnostic }` | |
| `setup.edit` | `{ text: string, edits: Edit[] }` | `{ text: string }` | `bad-request` (path or edit invalid) |
| `setup.schema` | `{ kind: 'printer' \| 'board' }` | `Schema` (below) | |
| `setup.board_resources` | `{ board: string, drafts?: {...} }` | `BoardResources` | `not-found` |
| `setup.chip_pins` | `{ chip: string }` | `{ chip, pins: { name, functions: string[] }[] } \| { known: false }` | |
| `config.reload` | (existing) | (existing `ReloadResult`, plus `diagnostics: Diagnostic[]`) | (existing) |
| `setup.firmware.status` | `{}` | `{ devices: FwDevice[], fw_tool: boolean, toolchain: boolean, job: Job \| null }` | |
| `setup.flash.plan` | `{ device }` | `{ plan: string, plan_hash: string, method: string, manual: string \| null }` | `unavailable`, `refused` |
| `setup.flash.start` | `{ device, plan_hash }` | `{ job: Job }` | `state`, `refused`, `busy`, `conflict` (plan changed) |
| `setup.build.start` | `{ device }` | `{ job: Job }` | `unavailable`, `busy` |
| `setup.job.cancel` | `{ job_id }` | `{}` (build only; a flash is not cancelled once writing) | `refused` |

Topic `setup.job` (subscribe as other topics): `{ job: Job, lines:
string[] }` per batch of output, then a last one with `job.state`
final. Topic `setup.files`: `{ id, hash }` when a file changes through
the API (other open editors show "changed elsewhere").

```ts
interface Schema { kind: 'printer' | 'board'; version: string; nodes: SchemaNode[] }
interface SchemaNode { name: string; parent: string;  // "" = top level; "stepper" = child of stepper
  repeat: 'single' | 'keyed' | 'list'; help: string; doc: string | null;
  args: Field[]; props: Field[]; values: Field[];   // values: plain value children
  children: string[]; example: string; required: boolean }
interface Field { name: string; type: string; kind?: string; unit?: string; default?: KdlValue;
  enum?: string[]; range?: [number | null, number | null]; required: boolean; help: string }
interface ValidateSummary { devices: { name: string; board: string; link: string;
  options: { key: string; value: string; from: string }[] }[]; axes: string[]; heaters: string[] }
interface FwDevice { name: string; board: string; chip: string; bootloader: string;
  link: string; method: string | null; expected: string | null; running: string | null;
  image_id: string | null; matches: boolean | null; saved_image: boolean; simulated: boolean }
interface Job { id: string; kind: 'flash' | 'build'; device: string;
  state: 'running' | 'ok' | 'failed' | 'cancelled'; started: string; exit: number | null }
```

`BoardResources` mirrors the board model: `{ id, name, mcu: { chip,
target, bootloader, links: string[] }, steppers: { name, connector,
driver, address, sense_ohm, diag }[], heaters, pwm_outputs,
thermistors, rtds, inputs, outputs, leds, neopixels, buses: { name,
kind }[], eddy_probes, accelerometers, jumpers, headers }`, each
resource `{ name, connector?, pin? }` at least. The daemon builder
fixes its exact fields in S1 and the web builder reads them from
`kiseki-api`'s generated TypeScript (`web/src/lib/api/types.ts`, as
today).

## 11. Testing

| what | how |
|---|---|
| file API | `kiseki-printer` tests with `config_error_daemon*` helpers and a temp dir: read, write with and without `base_hash`, conflict, atomic replace, backups, path confinement (`include:../../etc/passwd`, symlinks out of the dir), size limit, refusal while printing (a sim print in virtual time) |
| setup state | `serve` with no file, an empty file, a broken file: `setup.state.kind`; save a working config, `config.reload`, the sim devices come up (virtual time) |
| validation | overrides give the same diagnostics as the file on disk, for every file in `configs/` and a set of broken drafts |
| lossless edits | every `configs/**/*.kdl` round-trips byte-identical; each edit op changes only its bytes |
| schema | the five checks of §5.2 |
| flash job | a fake `ks-fw` script (`--fw-tool`) that prints and exits: plan, refusal while heating, log streaming, reload after |
| web unit | vitest: checklist rules, diagnostic to node mapping, form field from schema field, socket picker filtering, draft store |
| web check | `scripts/check-web.sh` covers the second entry unchanged (svelte-check, eslint and vitest read all of `src/`; `npm run build` builds both entries); one assertion added that `dist/setup/index.html` exists |
| by hand | a `web/scripts/setup-check.mjs` (playwright-core, like the other scripts) that defines a printer from an empty daemon |

Run it by hand on the simulator with an empty config:

```sh
cd web && npm ci && npm run build && cd ..
mkdir -p /tmp/ks-setup && : > /tmp/ks-setup/printer.kdl
cargo run --bin ks-printer -- serve --config /tmp/ks-setup/printer.kdl --sim \
    --listen 127.0.0.1 --data /tmp/ks-setup/data \
    --board-dir configs/boards --include-dir configs
# open http://127.0.0.1:8780/setup/
```

(For the dev server: `npm run dev` in `web/` with `--allow-origin
http://localhost:5173` on `serve`, then `http://localhost:5173/setup/`.)
OPEN for S1: that a `--sim` daemon started on an empty config brings
up simulated devices after the first save and reload; the sim source
reads the config at bring-up today, which suggests it does.

## 12. Costs

| cost | estimate |
|---|---|
| daemon binary | schema files ~60 KiB of text embedded; code for the API ~2 500 lines. Unmeasured. |
| daemon RAM | one parsed document per request; jobs keep at most 2 000 log lines. Negligible beside the machine. |
| web | the Setup bundle: CodeMirror 6 core + KDL mode about 150 KiB gzip (unmeasured), loaded only on `/setup/`; the printer page grows by one link |
| wire | schema JSON once per page load (~100 KiB, unmeasured); outline and validate per debounced edit (size of the file, 30 KiB for the largest shipped config) |
| CPU | a validation is one config load (unmeasured; ms on a desktop); none while idle |
| device, flash | none: no firmware change |

## 13. Build plan

| slice | what | crates / dirs | size | testable at the end |
|---|---|---|---|---|
| **S1a** daemon setup state + file API | `missing` state; `ConfigState.kind` and `Diagnostic`; `setup.state/files/read/write/delete/backups`; loader overrides; `setup.validate`; `setup.outline`, `setup.edit` (lossless); `conflict` code | `kiseki-api`, `kiseki-printer`, `kiseki-config` (overrides, file list), `kiseki-board` (overrides), `kiseki-kdl` (outline, edits) | ~2 000 lines + tests | Rust tests; `ks` or `websocat` can define a printer on an empty daemon |
| **S1b** schema | the two schema files, `kiseki_kdl::schema`, the recorder, the five tests, `setup.schema`, `setup.board_resources` | `kiseki-kdl`, `kiseki-config`, `kiseki-board`, `kiseki-printer` | ~1 500 lines + ~2 000 lines of schema text | the drift tests pass over `configs/` |
| **S2** Setup shell + editor | second Vite entry, links each way, home, file list, tree + form (generic, from schema) + raw (CodeMirror), diagnostics, save, apply, backups, conflict view, new board from copy/based-on/blank | `web/` (`setup/`, `src/setup/`), `kiseki-api` TS types | ~3 000 lines | define a printer in the raw view from an empty daemon on the sim, apply, see it come up; vitest |
| **S3** printer builder | component view, catalogue, guided forms (list in §6.3), socket pickers, checklist, includes handling, new printer from blank/template | `web/src/setup/` | ~2 500 lines | the same, through the builder only; `setup-check.mjs` |
| **S4** board editor niceties | MCU picker, `setup.chip_pins`, pin picker with sharing marks, derived target and hash | `kiseki-board` (pin tables export), `kiseki-printer`, `web/src/setup/` | ~1 200 lines | a new board based on a shipped one, its pins picked, validated |
| **S5a** firmware status | `DeviceState.firmware`, `setup.firmware.status`, `--fw-tool`, the page with options, match state and the request/import zips | `kiseki-api`, `kiseki-machine` (structured mismatch), `kiseki-printer`, `web/` | ~1 000 lines | mismatch shown on the sim (a sim device given another hash) |
| **S5b** flash from the daemon | plan, confirm, job, log topic, refusals, reload after | `kiseki-printer`, `kiseki-fwbuild` (dry-run plan output stable for parsing: `--json`), `web/` | ~1 200 lines | fake `ks-fw` in tests; real boards: hwtest |
| **S5c** build on the host | toolchain probe, build job | `kiseki-fwbuild`, `kiseki-printer`, `web/` | ~600 lines | build of one test config under the job |

Parallel work:

- **S1a and S2 in parallel**: the daemon builder works in `crates/`, the
  web builder in `web/` against §10. The web builder starts with a mock
  of the API (a `web/src/setup/mock.ts` answering the §10 methods from
  the files in `configs/`), switched off once S1a lands.
- **S1b in parallel with S1a** once S1a's `kiseki-api` types are in
  (S1b touches `kiseki-kdl` and the parsers' `Ctx` use, S1a the loader's
  file reading; the overlap is `kiseki-config/src/lib.rs` `LoadOptions`:
  S1a owns it).
- **S3 after S2** (same web files). **S4's daemon half** in parallel
  with S3. **S5a** daemon half in parallel with S2/S3; its web page after
  S2's shell.
- Not in parallel: two agents on `kiseki-printer/src/server.rs` or
  `core.rs` (S1a, S5a, S5b in order).

## 14. Older text this changes

- `docs/user/07-web-interface.md` says nothing on the page writes your
  config: still true of the printer page; Setup is a separate page and
  its user chapter will say so.
- `docs/config.md` "Format 1": an empty file stays an error for the
  loader; `serve` treats it as the setup state.
- `serve` with no config found: today a usage error; S1a changes it to
  the `missing` state (one-shots unchanged).
- `web/README.md` expects a configuration front end "as a further
  route"; this proposal makes it a further entry instead (§2).

## As built

**S1b (schema, board resources).**

- Schema files: the printer config's are one per topic
  (`crates/kiseki-config/schema/printer.schema.kdl`, `-thermal`,
  `-probing`, `-extras`), the board file's is
  `crates/kiseki-board/schema/board.schema.kdl`; the format is in
  `crates/kiseki-kdl/src/schema.rs`. A value child is written `value`
  (not `child`). Fields also carry `count` (arguments of a value child),
  `many` (variadic) and `repeat` (a repeated value child); nodes carry
  `open` (children from a plugin manifest) and `fixture=#false` (left out
  of the test document: `include`, `based-on`, `remove`, `plugin`).
  Kind-dependent nodes (`sensor-type`, `control`, `endstop`) list the
  union of every kind's fields; which kind a field belongs to is in its
  help.
- Drift checks built: 1 (recorder, equal at every recorded path), 2
  (coverage both ways), 3 (cardinality), 5 (doc links). Not built: 4
  (defaults): comparing the typed configs with a default written out and
  left out fails for most fields because the typed config keeps whether
  a value was written; it needs a per-field comparison. Enums checked by
  hand after the parse (a link's `id-suffix`, an axis name, `speed-khz`,
  `sample-rate`) are not recorded, so their schema words are unchecked.
- `setup.schema` as in §10; `Field` also has `count`, `many`, `repeat`;
  `SchemaNode` also has `open`.
- `setup.board_resources {board}`: no `drafts` yet (needs S1a's loader
  overrides). The result has the fields of `kiseki_api::setup_schema::
  BoardResources`: `path`, `vendor`, `revision`, `simulated`, `mcu {chip,
  target, family, bootloader, bootloader_offset, flash_kib}`, links with
  their kind, steppers with driver, UART bus and address, SPI bus, sense
  resistor and DIAG pin, thermistors with their pull-up, inputs with
  their pulls, `storage` (EEPROM, SD card), headers with their pins. A
  board file that does not load answers `refused`.
- `setup.chip_pins` is left to S4; no separate board list method (S1a's
  `setup.files` lists boards).

**S1a, S1b and S2 together.**

- Every `setup.*` method, `setup.schema` and `setup.board_resources`
  included, is a `SetupCall` (`kiseki_api::setup`), answered by the
  daemon's `Setup`; none is in `kiseki_api::METHODS` or the web
  fixture, and the hello lists `setup::METHODS` after the others. The
  Setup page's types (`web/src/setup/types.ts`) are written by hand
  against them. `setup.board_resources` searches the Setup's board
  directories, the user board directory included.
- The page runs against the daemon unchanged but for one point: a
  `conflict` over a file deleted since it was read carries a `null`
  hash. "New board, based on a shipped board" works since a board's base
  is looked up in the board search first, then beside the board file
  (`docs/board-definition.md`, "Basing one board on another").
- `web/scripts/setup-daemon-check.mjs` drives the built page against
  `ks-printer serve --sim` on an empty config.

**S3 against the daemon.**

- The daemon's `setup.board_resources` matches what the builder reads
  for every shipped board (compared field by field with the mock's
  reading of the board files): a socket driver is `null` (the mock wrote
  `"socket"`), a reset header pin is `reset`. Nothing was added to it.
  An abstract base board (`btt-octopus-v1.1`) answers `refused`; New
  printer shows the message and does not start on it.
- The simulated link is `sim=#true` on the shipped board: no board from
  `configs/sim/` is needed.
- Two presets changed after a bring-up on the simulator: Z gets its own
  speed limits (the kinematics' 300 mm/s asked more steps per second than
  a device emits), and a stepper whose board puts its driver on an SPI
  bus gets the `spi-bus` declared and named. With no free socket the
  preset leaves the socket out instead of naming a used or absent one.
- `setup.state`'s `config.changed` (files changed since the last load)
  drives the pill's "Saved, not applied"; the page polls `setup.state`
  every 2 s and reads `state.get`'s `last_error` when the config loads
  but the printer is not up.
- The page hides schema fields whose help starts "Refused", the
  kinematics' `test-*` kinds and `eddy-probe/calibration` (`tidySchema`);
  `SchemaNode.open` is not used (a plugin's settings show as plain nodes
  in the tree).

**S5a (firmware status).**

- `setup.firmware.status` is a `SetupCall` answered in
  `kiseki-printer/src/setup_firmware.rs`; its types are
  `kiseki_api::setup_firmware` (`FirmwareStatus`, `FwDevice`,
  `FlashMethod`). Differences from §10: no `job` (S5b); `FwDevice` has
  `methods` (each `{id, auto}`, `ks-fw`'s choice first, then the
  alternatives of `05-flashing.md`) and `no_method` in place of one
  `method`, plus `board_file`, `transport`, `options`, `unbuildable`,
  `why`, `saved_path`, `imported`, `can_interface` and `can_bitrate` (a
  CAN device's, from the config) and `mismatch_allowed` (a session that
  came up with `--allow-firmware-mismatch`); the result also carries the
  config's kind and first error, the daemon's search directories,
  `fw_tool` as a path with `fw_tool_from`, `package`, `release`,
  `saved_dir`, `data_dir` (the daemon's data directory, which the page's
  commands name as `KISEKI_DATA` in a release package), `toolchain_note`,
  `sim` and `session`. The page writes the hand-flashing commands from
  the method ids, and the heater step of "Before you flash" per method.
- A refused bring-up's record is what the last bring-up saw: a retry
  that fails for another reason (the board gone) clears it.
- The page polls the status 5 s after each answer, one call at a time,
  and not while the browser tab is hidden or the link is down.
- `DeviceState.firmware` is not added: the running build hash is in the
  machine's `DeviceStatus.build_hash` and a refused bring-up's
  `BoardMismatch` is kept by the daemon; both reach the page only through
  `setup.firmware.status`.
- `serve --fw-tool PATH` as proposed; `--sim-firmware-mismatch DEVICE`
  (new) makes a simulated device report another build hash.
- Saved images are found by file name in the current release's
  directory only; the key is not compared. The toolchain is a look
  (`cargo` on the `PATH`, firmware sources present), not S5c's probe.

**S4 (board editor).**

- `setup.chips` (new) lists the build table for the MCU picker;
  `setup.chip_pins {chip}` answers `{chip, known, info, pins_exact,
  notation, pins, sources, unknown, firmware_timers}` in place of §10's
  `{chip, pins} | {known: false}`: each pin's `functions` are objects
  (`kind`, `name`, `af`, `pwm_refused`, `led_refused`, `reserved_when`),
  and what the tables do not know is listed. Which timers the firmware
  drives is `kiseki_board::timers` (`reserved`, `pwm_refusal`,
  `led_refusal`), which the firmware build reads and a `kiseki-fw-support`
  test pins to its own checks; the board check warns about a `pwm=` or
  `timer=` on such a channel (a warning: a build option can leave it
  unused). Types:
  `kiseki_api::setup_board`; daemon: `kiseki-printer/src/setup_board.rs`.
  Only `kiseki-board`'s tables are read: the timer-channel tables
  (STM32G0B1, STM32H723), the RP2040's GPIO and PWM-slice rule, the build
  table. The firmware's own peripheral pin tables (`kiseki-fw-support`
  `tables.rs`: SPI, I2C, USART per family) are not exposed; no package
  pin lists or ADC tables exist.
- `setup.validate` of a board adds `summary.board` (chip, build facts,
  profile, flash, bootloader, offset, links, board hash, pin users with
  header aliases). `Board::pin_map` shares one enumeration with the
  board's pin-conflict check.
- The page computes a draft's pin users from its outline while it does
  not load (the daemon's summary once it does), so the picker works on a
  board with errors; it says the list is partial, and a `based-on` file
  keeps its base's users from the last summary that loaded. "Based on a shipped board" stays disabled (the base
  search rule is unchanged).
- A blank board is written from the schema's required nodes; values the
  page cannot know (vendor, revision, flash size, the bootloader but an
  RP2040's) are left out for the check to name. The check's help for a
  missing bootloader says what each answer means.

**S5b (flashing from the page).**

- The daemon runs `ks-fw flash` for one device as a job
  (`kiseki-printer/src/setup_flash.rs` for the tool, its log and its
  record; `core_flash.rs` for the job on the command thread). Types in
  `kiseki_api::setup_flash`.
- Polled, not a topic: `setup.flash.job {since}` answers the job and
  its lines from a line number (`next`, `dropped`); the page polls it
  while a job runs. No `setup.job` topic, no `Job.kind`, and
  `setup.flash.cancel {job_id}` in place of `setup.job.cancel`. The
  status carries `flash_job` (§10's `job`) and, per device,
  `flash_refusal` in place of the plan's `manual`.
- `setup.flash.plan` answers `{device, method, plan, exit, ok,
  plan_hash}`; the plan is the dry run's text, not `--json` (no change
  to `kiseki-fwbuild`). `plan_hash` hashes the device, the method and
  that text; the start runs the dry run again and refuses with
  `conflict` when it differs.
- Driven: `katapult-usb`, `katapult-can`, `rp2040-rom` as `ks-fw`'s own
  choice. A debug probe, a UF2 copy and boards with no method keep the
  by-hand guide.
- Refusals at the start (§7.2 step 3) plus: another job, a config write
  or an image import being applied, a failed dry run, a dry run that
  plans another method than the driven one the daemon chose, a tool
  that could not be stopped or a record that names no process, a
  session end a device did not confirm. `Machine::shutdown_report` gives
  each device's end; one that did not confirm is accepted only when its
  link failed and it is the flashed device or carries no motor. Heaters are
  read from the session, and one with no reading refuses; with no
  session (a board refused at bring-up) there is no reading, and the
  flash is allowed. A latched emergency stop does not refuse a flash;
  the session comes back halted.
- The session ends through the reload's teardown on the command thread,
  so no bring-up retry, reload or job can run between it and the tool.
  While the job holds the devices, queued commands, heater and fan
  calls, `job.start`, config writes and image imports answer `busy`;
  `estop` is taken.
- Cancel only before the tool starts: the decision to start it is made
  under the `flash` lock, where a cancel, an emergency stop or the
  daemon's stop taken until then wins; after it a cancel is refused and
  an emergency stop is told (in its event and the job's log) that the
  tool runs on. A daemon stop seen after the decision, before the
  spawn, starts no tool. A 20 minute limit, then SIGTERM to the tool's process
  group (`ks-fw` stops between Katapult blocks), SIGKILL 30 s later,
  and 30 s after that the daemon stops waiting (the bring-up and new
  flashes are held while that process lives, across a restart: its
  record stays, marked `stuck`). A daemon stop kills a dry run at once.
- The job's `board` says what it left the board in: from the exit
  status and, for exit 2, `ks-fw`'s closing line (`Nothing was
  touched.` / `Nothing was written.`); exit 1, a signal and the limit
  are `unknown`, treated as a partial image. The page's way back
  follows it per method.
- The tool's output goes to a file and the tool has its own process
  group. The daemon does not stop it when it stops, but the shipped
  systemd unit stops every process of the service, the tool included:
  there a daemon stop or restart interrupts the flash (whether the unit
  should keep the tool alive is an open question for the user). A
  record (`flash/job.json`: pid, start ticks, boot, wall-clock start
  for reading only), written before the tool starts, lets the next
  start follow a tool that survived, with its deadline counted on the
  uptime from the tool's start ticks, or report one that ended, never
  started or was cut by a reboot; its outcome is then `unknown`, with
  the log. A record without pid or ticks finds the tool by
  `KISEKI_FLASH_JOB` in the processes' environment; it is reported
  ended only when no process carries it, and holds the bring-up until
  removed when the processes cannot be listed.
- Job ids carry the daemon run (`flash-<run>-N`), so none repeats
  across restarts.
- `--sim` refuses to flash unless `--sim-flash` (with `--fw-tool`, for
  a stand-in, which must say so in its dry run); a successful flash
  then clears the device from `--sim-firmware-mismatch`.
  `crates/kiseki-printer/tests/fw-standin.sh` is that stand-in, one
  mode per outcome class of the real tool.
- Not run on a board: hwtests for each driven method.

## Decisions needed from the user

1. **Where Setup lives.** (a) a second Vite entry at `/setup/` sharing
   `$lib`; (b) a route inside the printer page; (c) a separate program.
   Recommend (a): separate code and bundle, one login and deploy.
   Cheapest to reverse: (a) to (b) is moving a root component.
2. **Who may write config and flash.** (a) the existing credential (any
   token or the password); (b) a new admin level (a token flag) for
   writes and flashing. Recommend (a) now: the same credential already
   drives motors and heaters; refusals and confirms guard hardware.
   Cheapest to reverse: (a), adding a level later only narrows it.
3. **Schema source.** (a) hand-written schema files checked against the
   parsers by a vocabulary recorder and coverage tests; (b) rewrite the
   parsers to be driven by a declarative schema. Recommend (a): no
   parser rewrite, drift caught by tests. Cheapest to reverse: (a).
4. **New printer from a template.** (a) copy the template's text; (b)
   `include` it and override. Recommend (a) as the default with (b)
   offered: one file the builder fully edits. Cheapest to reverse:
   either, it is one choice in a dialog.
5. **Writes while printing.** (a) refused; (b) allowed, apply refused.
   Recommend (a): a file changed under a print is a surprise at the
   next reload. Cheapest to reverse: (a).
6. **Structured edits in the daemon.** (a) daemon applies edits on the
   `kdl` crate's lossless document, browser holds text; (b) a KDL
   parser in TypeScript. Recommend (a): one parser, comments kept.
   Cheapest to reverse: (a), the API hides where edits happen.
7. **Flashing from the browser.** (a) S5a status + zips only for now;
   (b) also S5b, the daemon runs `ks-fw flash` unattended after a
   confirm; (c) also S5c, building on the host. Recommend (b) after
   S5a, (c) last: flashing from the page is what a new user needs, and
   `ks-fw` already refuses what it cannot identify. Cheapest to reverse:
   (a).
8. **Heater threshold for a flash.** Refuse when any heater has a
   target, and also when one reads above (a) 50 C, (b) 80 C, (c) no
   reading check. Recommend (a): a reset leaves a hot heater
   unregulated only while the board resets, but a probe flash leaves
   outputs as they are. Cheapest to reverse: any; it is one constant.
