# 6. Running Kiseki

The normal way to run a printer is to start `ks-printer` and leave it
running. It owns the printer's devices, runs one print job at a time, and
takes commands from any number of clients: the command-line client
`ks`, its interactive console and TUI, and the web pages.

## Starting

```sh
ks-printer serve --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim   # simulated devices
ks-printer serve --config configs/printers/ender3-skr-mini-eddy.kdl                 # real devices
```

```text
Kiseki Printer 0.1
Using config: configs/printers/ender3-skr-mini-test-fixture.kdl
sim: virtual time, paced at 1x real time

Printer `ender3-skr-mini-test-fixture`
Print files in /home/you/.local/share/kiseki/files
      api: /run/user/1000/kiseki.sock (mode 0600)
      api: ws://0.0.0.0:8780/api/ws
telemetry: http://0.0.0.0:8780/#/monitor
  web app: http://0.0.0.0:8780/
API token or password required on 0.0.0.0:8780: 0 token(s) in /home/you/.local/share/kiseki/state/ender3-skr-mini-test-fixture/tokens, password on (no TLS: keep it on a trusted network)
the default password "kiseki" opens 0.0.0.0:8780: set your own with `machine { password "..." }` in the printer config
```

`0.0.0.0` means every address of the computer: open
`http://<printer-host>:8780/` from any computer on the network (or
`http://127.0.0.1:8780/` on the printer host itself) and enter the
password (see [Access](#access)).

On a terminal the labels, paths and the config are bold, notices
yellow and failures red; piped or with `NO_COLOR` set the same lines are
plain. Warnings about the config come first, each as
`file:line:col: warning: ...`.

The web pages must be built once before they can be served:

```sh
(cd web && npm ci && npm run build)
```

To run Kiseki as a service, adapt the systemd user unit in
`docs/user/examples/kiseki.service`. A release package install
(`scripts/install.sh`, [Getting started](01-getting-started.md#installing-from-a-release-package))
offers to write one for you, `~/.config/systemd/user/kiseki.service`,
that runs `ks-printer serve` with `KISEKI_CONFIG` set to
`~/.config/kiseki/printer.kdl` (see "Which printer config" below). It
writes the unit only when there is none: an upgrade keeps an existing
unit as it is, so your changes to it stay (remove it to have the next
install write a new one). The installer creates that file empty when it
is missing and then enables the unit without starting it: configure your
printer in the file, check it with `ks-printer check`, then `systemctl
--user start kiseki`. Until then the enabled unit still starts at the
next login or boot and waits with the "no printer is configured yet"
error. The unit needs
no `--board-dir`: a program run from a release package finds the
package's boards and configs by itself (below). The Monitor tab needs
nothing more (see [The web pages](#the-web-pages)).

**Moving from an older install.** Before the programs were renamed
(K-714) the unit was `kiseki-printer.service` and started
`kiseki-printer`. On such a host, stop and remove the old unit and
install the new one (`ExecStart` is `ks-printer`):

```sh
systemctl --user disable --now kiseki-printer.service
rm ~/.config/systemd/user/kiseki-printer.service
cp docs/user/examples/kiseki.service ~/.config/systemd/user/   # then adapt it
systemctl --user daemon-reload
systemctl --user enable --now kiseki.service
```

A tree deployed with `scripts/deploy.sh` has only `bin/ks-printer`,
`bin/ks`, `bin/ks-device` and `bin/ks-fw` now: the script no longer ships
`kiseki-*` binaries, and the next deploy re-points `~/kiseki/current` at a
tree without them, so an old unit stops working until it is replaced.

### Which printer config

Every program that needs a printer config (`ks-printer`, `ks-fw` in
printer-config mode, `ks-device tick-bench` for the recorded profiles)
looks for it in this order:

1. `--config FILE`;
2. `$KISEKI_CONFIG`;
3. `$XDG_CONFIG_HOME/kiseki/printer.kdl` (`~/.config/kiseki/printer.kdl`
   when `XDG_CONFIG_HOME` is unset, empty or not an absolute path).

An empty `$KISEKI_CONFIG` counts as unset; an empty `--config ""` is an
error (it does not fall through to the other two). `$KISEKI_CONFIG` is
taken as given, so a file that is not there is the loader's error naming
it; the XDG file counts only when it exists. A relative path resolves
against the working directory. When the file came from the variable or the
XDG directory the program says so (`using printer config ... (from
$KISEKI_CONFIG)`). With nothing found the error names all three places.
`ks-printer replay` takes no printer config; `ks-fw --board` and
`--test-config` take no default.

Inside the file, `include "<file>"` is looked for beside the including
file, then in each `--include-dir`; a board, in each `--board-dir`, the
config's directory, `boards/` beside it and `../boards/`. A program run
from a release package searches the package's `configs/` (includes) and
`configs/boards/` (boards) after all of those, so the printer config
`~/.config/kiseki/printer.kdl` can say `include "printers/sovol-zero.kdl"`
with no option ([Printer configuration](03-printer-configuration.md#the-example-configs)).
A config with no printer in it yet is one error, "no printer is
configured yet", that says what to put in it.

### Options

`serve` runs the daemon and needs the printer config (see above):
`ks-printer serve [--config FILE] [OPTIONS]`. `--config` is accepted before or after the
subcommand, and the options in any order. `ks-printer --help` lists the
commands, `ks-printer serve --help` the daemon's options grouped, and
`ks-printer check --help` and so on for each command.

| option | meaning | default |
|---|---|---|
| `--board-dir DIR`, `--include-dir DIR` | extra directories to search for board files and included files, before the defaults (see "Which printer config") | a release package's `configs/boards/` and `configs/` |
| `--sim` | use simulated devices | real devices |
| `--socket PATH` | the Unix socket for clients | `$XDG_RUNTIME_DIR/kiseki.sock` |
| `--listen ADDR[:PORT]` | the address for the web pages, the WebSocket API and uploads; a bare IP address (`0.0.0.0`, `192.168.1.5`, `::`) uses port 8780; `--listen 127.0.0.1` keeps it on this computer | `0.0.0.0:8780` (every address) |
| `--no-listen` | do not open a TCP port (not with `--listen`) | |
| `--allow-origin ORIGIN` | on a port that needs a login: only these web origins (and the printer's own addresses) may connect; on a loopback port without one: a further origin; repeatable (see [Access](#access)) | every origin where a login is needed |
| `--require-token` | require an API token or the password on a loopback port too (see [Access](#access)) | only off loopback |
| `--disable-web-auth` | never require an API token or password, on any address, and allow pages from any origin; the default listen address is then `127.0.0.1:8780`, and `--listen 0.0.0.0` puts the unprotected printer on the network (see [Access](#access)) | off |
| `--static DIR` | the built web pages | `web/dist` |
| `--no-telemetry` | no telemetry: no sampler, no Monitor tab feed | on |
| `--telemetry-history-mb N` | memory for the Monitor tab's history, MB (4 to 1024; not with `--no-listen`, which serves no Monitor tab) | 32 |
| `--data DIR` | the [data directory](01-getting-started.md#the-data-directory): print files in `DIR/files/` (shared by every printer), this printer's tokens, latch and job journal in `DIR/state/<printer>/` | `$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else `~/.local/share/kiseki` |
| `--no-rt` | do not ask for real-time thread priority | asked for |

The simulation options and the remaining G-code options are the same as
for the one-shot commands; see [Other commands](07-other-commands.md#options).

### Stopping

| signal | effect |
|---|---|
| SIGINT (Ctrl-C), SIGTERM | Cancel a running job and shut down: heaters off, devices halted, **motors released**. A second signal exits at once. |
| SIGUSR1 | Emergency stop. The program keeps running. This works even when no client can connect. |
| SIGHUP | Reload the config (and with it the password), and read the token file again. |

The exit code is 0, 1 for a usage or config error, or 70 if an internal error
stopped the program. In
that case the printer was halted and the emergency stop stays latched.

## A first session with ks

```sh
ks status
ks enable
ks home x y
ks gcode G1 X50 Y50 F6000
ks gcode M114
```

```text
printer ender3-skr-mini-test-fixture: idle
machine configured
position X not homed Y not homed Z not homed
device main (btt-skr-mini-e3-v3.0): connected, image id 1a2b3c4d
heater hotend: 22.0 / 0 °C
...
X:50.0000 Y:50.0000 Z:? E:0.0000 (not homed: Z)
```

A device line ends with the image id the board reported: which firmware
image it runs, the `image id:` line of `cargo fw build`. The simulator and
firmware older than the image id report none, and the line ends at
`connected`. The API has it as `machine.devices[].image_id` and
`devices.<name>.image_id`. The daemon only shows it: it does not compare
it with any image (the flash's come-back check does that).

`ks` connects to `$XDG_RUNTIME_DIR/kiseki.sock`; `--socket SOCK`
names another socket.

## Rules to know

* **Motors are not enabled automatically.** Send `enable` or `M17` before
  moving from the console. A print job enables them itself.
* **All clients share one G-code interpreter.** `G90`/`G91`, the feed rate
  and the E position are the same for every client.
* **Nothing recovers by itself.** After a fault the printer accepts only
  `recover` and `reconnect`, and homing is lost.
* **An emergency stop is latched.** It survives a restart of
  `ks-printer` and is cleared only by a `recover` sent after it.

### Three ways to stop

| command | stops | afterwards |
|---|---|---|
| `abort` | The console command that is running: a move, homing, probing, a heat wait or a dwell. Refused during a print. | An aborted move or homing faults the machine (`recover` needed); an aborted resonance measurement does not. An aborted heat wait sets the targets to 0. Commands that were waiting still run. |
| `cancel` | The print job. | Motion stops along the path once the move under way has finished. Heaters are turned off and the motors stay enabled. |
| `estop` | Everything, immediately. | Every heater is off and every device halted. The motors stay enabled and are released after `faulted-release-timeout`. Waiting commands are cancelled. `M999` does not clear it; only `recover` does. |

## ks commands

**State**

| command | does |
|---|---|
| `status` | The state of the printer: devices, position, heaters, sensors, fans, LEDs and the job. |
| `temps` | Temperatures only. |
| `endstops` | Reads every endstop now. |
| `log [--after SEQ] [--limit N]` | The event log (the last 500 events, fewer if their messages are long; a message over 4 KiB is cut). |
| `model list` | Every object of the object model (see Scripting) with its kind. |
| `model get [SELECT]...` | Objects as JSON. `SELECT` is an id (`heaters.bed`) or an id with field paths (`toolhead:live_position,homed`); none reads every object. |
| `model watch [--count N] [SELECT]...` | The selection's values, then one line of JSON per change, until interrupted (or after `N` changes). Not in the console. |

`status --verbose` and `temps --verbose` add diagnostics, such as heater
duty, motor positions in microsteps, the bed mesh correction at the
toolhead, and each device's clock and link counters.

**Motion**

| command | does |
|---|---|
| `enable`, `disable` | Enable or release the motors (`M17`, `M84`). |
| `home [x] [y] [z]` | Home (`G28`). |
| `gcode LINE...` | Run one console line. Returns when its motion has ended. |
| `batch FILE\|- [--stats]` | Run a file's lines as console G-code, with lookahead across them and no job. Stops at the first failure. At most 1 MiB; for a larger file use `upload` and `print`. |
| `force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]` | A relative move without limits, homed or not. The moved axes become unhomed. |
| `offset [z+MM\|z-MM ...]`, `offset [z=MM ...]` | Adjust or set the live G-code offset. With no argument, show it. It works while a print runs. |

**Printing**

| command | does |
|---|---|
| `files`, `upload LOCAL [NAME]`, `delete NAME` | List, add and remove G-code files. |
| `print NAME [--no-wait]` | Print a file and follow its progress. Interrupting the client leaves the job running. |
| `print --run MACRO [KEY=VALUE]...` | Run one macro call as a job; see [Macros](09-macros.md). |
| `pause`, `resume`, `cancel` | Control the job. |
| `objects`, `exclude NAME` | List the running print's labelled objects, and cancel one; see [below](#excluding-an-object). |

**Calibration**

| command | does |
|---|---|
| `mesh [show\|calibrate\|clear]` | The bed mesh. |
| `probe-at X Y` | Measure the bed with the nozzle at X, Y, using the Z probe (switch or eddy; X, Y and Z homed). It prints, for example, `probe at X150.000 Y125.000 (nozzle X150 Y100, switch probe): bed z=-0.0420 mm, samples -0.0418 -0.0422, spread 0.0004 mm`. `bed z` is the bed's height there relative to where Z homing measured it, + = higher (closer to the nozzle). The eddy probe reads at the `probing` `scan-height` without descending; `probe-at` refuses, before moving, a `scan-height` whose readings could fall outside the calibration. |
| `heater calibrate HEATER TARGET [FAN]` | Measure a heater's model. This takes several minutes and prints the `control "model" { ... }` text for the config. Start with a cold heater. |
| `heater set NAME TARGET`, `heater off NAME` | Set one heater's target in °C now (`off` is target 0), the same as `SET_HEATER_TEMPERATURE`. A target above the heater's `max-target` is refused. Works while a macro or a print runs. |
| `fan set NAME DUTY` | Set a fan's duty now, `0` to `1` or `N%` (`fan set part 40%`). A fan driven by a rule (`with-motors`, `cool`) is refused. |
| `speed [PCT]`, `flow [PCT]` | Show the speed or flow factor in percent (the `factors` object); with a number (`speed 120` or `speed 120%`, 1 to 1000) set it, as `M220` and `M221`. A bare number is percent, so a fan-style ratio would slow the print: a bare value below 10 (`speed 1.2`) is refused with a hint; write `speed 1.2%` for 1.2 %. Reset to 100 at the start and end of every job. |
| `eddy status\|start\|accept\|abort` | Eddy probe calibration; see [below](#calibrating-the-eddy-probe). |
| `resonance check\|measure X\|Y`, `resonance last`, `resonance apply X\|Y` | Resonance measurement for input shaping; see [below](#measuring-resonances). Simulator only. |
| `accel record NAME [--rate HZ] [--range G] [--seconds S] [FILE]` | Record an accelerometer at rest, for testing a sensor and its link; nothing moves. See [below](#recording-an-accelerometer-at-rest). Simulator only. |

**Stopping and recovering**

| command | does |
|---|---|
| `estop` | Emergency stop. |
| `abort` | End the running console command. |
| `skip-dwell` | End the `G4` that is being waited out. |
| `clear-queue` | Drop every waiting command. |
| `recover` | Recover from a fault or an emergency stop. |
| `reload` | Reload the config. |
| `reconnect` | End the session and bring the devices up again. |

**Interactive**

| command | does |
|---|---|
| `console` | An interactive session with line editing. |
| `tui` | A full-screen session: starts `ks-tui` ([The TUI](#the-tui)). |

### Exit codes

| code | meaning |
|---|---|
| 0 | done |
| 1 | the printer answered with an error: a refusal, a failed line, a fault or a failed job |
| 2 | the followed job was cancelled |
| 3 | no `ks-printer` on the socket, or the connection was lost |
| 64 | usage error |
| 130 | a signal ended the console or the TUI |

Errors carry a code and say what to do:

```text
error: state: gcode.run: an emergency stop is latched; machine.recover first
```

## The console

```text
$ ks console
connected to ender3-skr-mini-test-fixture (idle); `help` for commands, `quit` to leave
kiseki> enable
machine ready (motors enabled)
kiseki> G4 S600
^C
abort requested for gcode.run (it ends at its next check; estop is the reliable stop)
error: cancelled: aborted (machine.abort): dwell ended: aborted; the rest of the queue was dropped
kiseki> quit
```

A line that starts with one of the `ks` command words runs that
command. Anything else is G-code. `help` lists the commands (`help
CMD` or `CMD --help`: one command's options), `sleep S`
waits, and `quit` or Ctrl-D leaves. Leaving changes nothing on the
printer.

Events from the printer, such as state changes, warnings, faults and
progress, are printed as they arrive, above the line you are typing.

While a line runs, Ctrl-C sends `abort`. The commands `estop`, `abort`,
`skip-dwell`, `clear-queue`, `pause`, `resume`, `cancel`, `heater set`,
`heater off`, `fan set`, `speed` and `flow` take effect at once; other
lines wait their turn. (Not in a script read from a pipe: its lines run
in order.)

The console splits a line on whitespace and has no quoting: a heater or fan name with a space cannot be typed there (use names without spaces).

These heater, fan, speed and flow words wait for their answer. It comes
at once while a macro or a print runs, but not while a homing or a probing
operation is running: they are answered when it ends and releases the
machine, and the word shows nothing until then. `estop` and `abort` are
never held.

The console also reads from a pipe or a file. It then runs the lines in
order, prints no prompt and stops at the first failure with exit code 1:

```sh
printf 'enable\nhome\nG1 X10 F6000\nM114\nendstops\n' | ks console
```

### Keys

| key | does |
|---|---|
| Left, Right, Ctrl-B, Ctrl-F | move by a character |
| Ctrl-Left, Ctrl-Right, Alt-B, Alt-F | move by a word |
| Home, End, Ctrl-A, Ctrl-E | go to the start or end of the line |
| Backspace, Delete | delete a character |
| Ctrl-K, Ctrl-U | delete to the end or to the start; Ctrl-Y puts it back |
| Ctrl-W, Alt-D | delete the word before or after the cursor |
| Up, Down, Ctrl-P, Ctrl-N | history |
| Ctrl-R | search the history backwards; Enter puts the match on the line, Esc cancels |
| Tab | complete the command word, or a local path after `upload` and `batch` |
| Ctrl-L | redraw |
| Ctrl-C | abort the running line; at the prompt, clear the line |
| Ctrl-D | on an empty line, leave |

The last 1000 lines of history are kept in
`$XDG_STATE_HOME/kiseki/history` (by default
`~/.local/state/kiseki/history`). Colours are off when `NO_COLOR` is set.
A leading `~` in a local file name is your home directory.

## The TUI

```sh
ks tui [--http ADDR:PORT] [--token-file FILE]
# or: ks-tui [--socket SOCK] [--tab NAME] [--http ADDR:PORT] [--token-file FILE | --token TOKEN]
```

`ks tui` starts `ks-tui`, the full-screen terminal front end, which is
installed next to `ks` (it is looked for there, then on `PATH`; without
it, `ks tui` says "`ks-tui` is not installed next to ks or on PATH" and
exits 1). `ks tui` also refuses, with exit 1, a `ks-tui` of another
version than itself: install both from one package. It passes
`--socket` (given to `ks`), `--http`, `--token` and `--token-file` on.
Both need a terminal on stdin and stdout; from a pipe they refuse with
exit 64.

Every screen has the same frame:

* a **top bar**: the printer, its state (`idle`, `printing 61% · 28s
  left`, `paused`, `HALTED`, `no connection`, ...), each heater as
  `now/target`, the devices with a working link, and the **STOP** chip
  at the right,
* the **tabs** 1 to 7: Dashboard, Tune, Files, Calibrate, Monitor,
  Console, Machine. The Dashboard (shown first), Tune, Files, Console
  and Machine are built so far; Calibrate and Monitor say which stage
  brings them,
* a **banner** under the tabs while the machine is halted (red, with the
  reason), while the TUI has no connection to the daemon (amber), and for
  10 s after a stop that was not sent (red),
* a **footer** with the keys that work now.

### The Dashboard

The Dashboard shows six panels: **Job**, **Toolhead** and **Live tune**
on the left, **Temperatures** in the middle (with **Objects** under it
while the job's file labels objects), **Console** and **Machine**
on the right (three columns at 140 columns or more; at 100 to 139 the
Temperatures, Console and Machine panels share the right column). It
needs a terminal of at least 100 x 28; a smaller one shows the other
tabs' compact view and says so.

One panel has the focus (its border is in the accent colour); Tab and
Shift-Tab move it, `z` shows the focused panel alone with more detail,
and Esc goes back (`z` on the Console panel goes to the Console tab).
The footer lists the focused panel's keys; **a key acts only in the
focused panel and only when the footer shows it**. A key that cannot
act now is still shown, crossed out, and the panel says why above its
keys (pressing it shows the reason in the footer and sends nothing).
`?` shows every key and the reasons in full.

| panel | shows | keys |
|---|---|---|
| Job | the file, its state, a progress bar with the percentage, elapsed and remaining time, line, Z, speed and flow | `p` pause, `r` resume, `c` cancel… |
| Toolhead | X, Y, Z with the homed marks, the bed outline, the jog step | arrows jog X and Y, PgUp/PgDn jog Z, `[` `]` step (0.1, 1, 10, 50 mm), `s` type a step, `h` home all |
| Live tune | Z offset, speed, flow, part fan | ↑↓ choose a row, ←→ change it (Z offset by 0.01, 0.05, 0.10 or 0.25 mm, `[` `]` choose, 0.01 to start; speed and flow by 5 %; fan by 10 %), `e` type a value |
| Temperatures | each heater's temperature, target and power (more heaters than rows: the rows scroll with ↑↓ and say how many more there are), a chart of what the TUI has seen since it started (one sample a second, 30 minutes kept; the daemon keeps no history) | ↑↓ choose a heater, `t` type its target, `o` all heaters off…; zoomed: `[` `]` chart span |
| Console | the newest log lines | Enter opens the console line, PgUp/PgDn scroll, `f` follow |
| Objects (while the job labels objects) | the job's objects drawn on the bed, the current one in the accent colour, excluded ones dimmed and crossed out, and their list | ↑↓ choose, `x` exclude…, `g` read again |
| Machine | devices and their links, machine state, homed axes, the command queue; zoomed: everything of the Machine tab | `r` recover…, `n` reconnect…; zoomed: the Machine tab's keys |

Moves (jog, home) and all heaters off are refused while a job prints,
as on the web page, with the same reasons; targets, fans, speed, flow
and the Z offset work during a job. Keys marked … ask first: the panel shows the
question with `y` and "any other key". **Only `y` acts**, and only half
a second after the question appeared (a quick double press does not
confirm); any other key, pressing the same key again included, leaves
things as they are. The question goes away after 10 s, when an
emergency stop is sent, when the connection is lost or when what it
asked about changed (the job ended, for example); a `y` that comes after
that does nothing. `y` cancels whatever job runs when the daemon reads
it: the question is withdrawn as soon as the TUI sees another job, but
a job that ends and another that starts within a moment of the `y` is
not seen in time (the web page has the same limit; the daemon's
`job.cancel` names no job).

**Held keys.** A terminal cannot tell a held key from presses, so a key
that moves or adjusts (the jog keys, and ←→ in Live tune) is taken by
runs: the first event of a run acts, and every further event of the same
key less than a second after the one before it is dropped; a run ends
after a second without that key. So a held key acts once, however fast
or slow the keyboard repeats and also when a slow link delivers the
keys in bursts ("held key: one step per press; wait a second between
presses, or ..." in the footer, naming the other way: the jog's `s`
step field, Live tune's `e` field, or a larger Z step with `[ ]`).
Press again after a second for each further step, or type the value.
A terminal whose repeat delay is a second or more takes its first
repeat as a second press. As on the web page, one request of a kind
waits for its answer before the next is sent ("not sent: waiting for
the last jog"), so a jog never queues behind another and no further jog
is sent after the key is let go; the jog already under way runs to its
end (one step: a 50 mm step takes about 2.5 s at the jog speed;
Ctrl-\ twice stops it). The Z offset has no total limit (the web page
has none either): each run is one step.

**Enter** is taken by runs the same way wherever it sends something or
submits what sends (print, run a macro, submit a form or a field, close
the search onto a file): every Enter event continues Enter's run, and
one that continues a run does nothing ("held key: Enter acts once per
press" in the footer). So a held Enter prints once, opens a macro's form
once and never runs it, closes the search and never prints the match.
The console line is the exception: Enter there sends the line typed.
**A field, a form, the search, the console line or a question never
inherits a held key**: further events of the key that opened it are
dropped while that key is held (a held `u` types no `u` into the upload
field; a held `d` neither answers nor withdraws its question). A run
ends after a second without that key, or when you type or delete a
character in the field, form or line: so Enter right after typing a
value is a new press, but Enter, ←, Enter within a second acts once,
and so does Enter on a file, ↓, Enter. To act twice on purpose, wait a
second between the presses.

Typed values (a target, a jog step, a factor, a fan duty) go through a
field at the panel's bottom: Enter sets, Esc leaves it. A value that is
not a plain number or is out of range is refused there with the reason
and nothing is sent, and so is Enter when the key that opened the field
is off now (the state went stale, the machine halted): the field stays
with the reason. A field whose Enter was refused, or that was open
across a halt, a stop, a lost connection or a reconnect, is stale: it
says so, and Enter is refused until the text is edited (any edit), so a
value typed for a state that is gone is never sent by a later Enter. A
field takes at most 16 characters and says so. Each request is logged
("→ pause the job", then "pause the job: done" or the daemon's
refusal); a refusal also shows in the panel's title for 10 s.

`:` opens the console line from any tab at the screen's bottom (it takes
the same lines as `ks console`; Esc closes it). Tab completes; with
several candidates a popup lists them with each command's help, or why
it would be refused now; ↑↓ choose, Tab or Enter insert, Esc closes.
After Enter the line closes and the footer shows the newest log line
until the next key.

### The Tune, Files and Machine tabs

These tabs use the Dashboard's rules: focus, zoom, the footer, questions,
fields and held keys work the same, and a panel that shows the same
thing as on the Dashboard is the same panel.

**Tune** (`2`): Live tune with its zoomed detail, **Fans and outputs**,
Temperatures and Objects (shown also without a job).

**Files** (`3`): **Files**, **Macros** and the Job panel.

| panel | shows | keys |
|---|---|---|
| Files | the daemon's G-code files, name and size, sorted (by name, A to Z first), the running job's file marked `printing`; an upload under way with a bar; zoomed: the directory and the picked file's size in bytes | ↑↓ choose, PgUp/PgDn by 10, Enter print, `d` delete…, `u` upload…, `x` stop the upload, `/` search, `s` sort (name ↑, name ↓, size ↓, size ↑), `g` list again |
| Macros | the config's macros by group, with their descriptions and the number of parameters; zoomed: hidden macros too (marked), the picked macro's parameters | ↑↓ choose, Enter run (a macro with parameters opens a form), `g` read again |
| Fans and outputs | every fan with a bar and its duty; how it is set (by hand, held on by its heater, or by a rule); LEDs with their colours | ↑↓ choose a fan, ←→ −/+10 %, `e` type a duty (fans set by hand only) |

* **The pick** is kept by name in every list with actions (files,
  macros, objects, fans): when the list changes, the same item stays
  picked. When the picked item goes (another client deleted or renamed
  the file, for example), nothing is picked: the panel says "NAME is not
  listed any more" and Enter, `d`, `x` do nothing until you pick again
  with ↑↓. A search picks its first match when the picked file is not
  among the matches (as you type, so you see it).
* **Print** (Enter) starts the picked file. It is refused while a job
  exists ("A job is printing: one at a time"), as on the web page, and
  does not ask. A held Enter prints once.
* **Delete** (`d`) asks "Delete NAME (SIZE) from the daemon's G-code
  directory? It cannot be undone."; the file of the running job cannot
  be deleted. The question is withdrawn when that file changes or goes.
* **Search** (`/`) cuts the list to names that contain the text (case
  ignored) as you type; Enter keeps the search, Esc clears it.
* **Upload** (`u`) asks for the path of a local file (`~/` is the home
  directory; a relative path is from the directory ks-tui was started
  in) and sends it under its own name, exactly as it is, to the
  daemon's G-code directory, as `ks upload` does. Only a regular file
  is taken: a directory, a FIFO, a device or a file that cannot be read
  is refused in the field with the reason, as is a file over the
  daemon's 256 MiB limit. A file of that name already there is replaced
  after a question; the running job's file cannot be replaced. An upload
  works while the machine is halted (it touches no motor or heater, as
  on the web page), and goes on across a halt or a lost session: its
  bar stays. The upload goes over the daemon's TCP port, not over the
  Unix socket: `--http ADDR:PORT` (default `127.0.0.1:8780`) says where.
  A port on another address than loopback, or a daemon started with
  `--require-token`, needs an API token or the password:
  `--token-file FILE` (its first line) or `KISEKI_TOKEN`; `--token
  TOKEN` works too, but shows in the process list (`ps`) for as long as
  ks-tui runs, so prefer the file. Without one the upload is refused and
  the field says so. The token is never drawn or logged. On an address
  other than loopback the TCP port has no TLS: the credential (a
  password is sent hashed, but the hash is itself a credential) and the
  file cross the network in clear. A daemon started with `--no-listen`
  cannot take uploads from the TUI.
* **The upload's bar** says "connecting to ADDR" at 0 % until the
  connection is made (`x` then: "stopped before anything was sent"),
  then "sending", and counts the bytes handed to the
  connection, not the bytes the daemon has (they can be well ahead on a
  slow link); then "sent, awaiting the daemon". `x` stops it and frees
  the panel for another upload at once: stopped before its last byte
  was sent, the daemon keeps nothing of it; after that, the daemon may
  keep the file ("the daemon may keep the file"), and the list is read
  again. The list is read again when any upload ends.
* **Macros** run with Enter: a macro without parameters runs at once; a
  macro with parameters opens a form with a row per parameter (↑↓ or
  Tab between rows; an empty row takes its default; a number out of the
  macro's range, or a missing required value, is refused there and
  nothing runs). The line sent is the macro's name and its parameters
  as `NAME=value` (a value with spaces in double quotes). A held Enter
  runs a macro once, and a form it opens takes no Enter of that hold
  (press Enter again to run it).
* **Exclude** (`x`, Objects panel) asks "Exclude NAME from FILE? It is
  not printed from now on; this cannot be undone." naming the object;
  the question is withdrawn when the job ends or the object is excluded
  meanwhile. The last object that still prints cannot be excluded
  (cancel the job instead). The daemon takes the exclusion in its
  command queue: while the job waits for its heaters it lands when they
  are up.
* **Fans** set by a rule show the rule and cannot be set by hand; a fan
  held on by its heater shows that. LEDs are shown only: setting them
  is not served by the daemon yet.
* The daemon serves only the files' names and sizes: no modified time,
  print time, filament or thumbnail.

**Machine** (`7`): the **Machine** panel in its full form and Fans and
outputs. The Machine panel shows each device with its board and link
(a lost link with the reason), the machine state and its reason, the
homed axes, the command queue, the daemon's version and instance, the
emergency-stop latch, the config file with its errors and warnings,
each device's clock and drivers, and the steppers. Its keys:

| key | does | asks |
|---|---|---|
| `r` | recover after a fault: clears the latch; homing is lost, heaters stay off | yes |
| `n` | reconnect: ends the session and brings the machine up on new links | yes |
| `l` | reload the config (if it changed, the session ends and comes up with the new config; if it has errors, nothing changes) | yes |
| `a` | abort the running command (not a job: cancel that); the question names the command and is withdrawn when it ends or another one runs | yes |
| `c` | clear the queue: every waiting command is answered cancelled | yes |
| `k` | skip the running dwell | no |
| `e` | motors on | no |
| `m` | release the motors (homing is lost; an axis nothing holds may drop) | yes |

Whether the motors are on now is not served by the daemon; the panel
does not guess.

### The Console tab

The Console tab is the console in full screen: a status panel (state,
position, G-code offset, heaters, sensors, fans, the job with a progress
bar, layer, elapsed and remaining time), a scrolling log of what you
typed, the answers and the events, and the console's line, which takes
the same lines and keys as `ks console`.

| key | does |
|---|---|
| Ctrl-\ twice | **emergency stop**, from every tab, while a line runs, with a question, a field or the `:` line open |
| PgUp, PgDn | scroll the log a page (Shift-Up, Shift-Down: a line; End: back to the newest) |
| Esc | leave the console line (its text stays); then 1 to 7 switch tabs, Enter or `:` come back, `q` quits |
| Alt-1 to Alt-7 | switch tabs from anywhere |
| Ctrl-C | abort the running line |

### The emergency stop: Ctrl-\ twice

Press **Ctrl-\ twice within 1.5 s** to send an emergency stop
(`estop`). The first press only arms it: the top bar shows "press Ctrl-\
again to stop" and nothing is sent. Any other key in between disarms it,
and so does waiting longer than 1.5 s. Each further press within 1.5 s of
the one before sends another stop, so holding the keys down stops too.
The top bar then shows "STOP sent", and "STOP sent: halted" once the
daemon answers.

The stop goes on a connection of its own, from a thread of its own: a
running line, a slow answer, a daemon that does not answer or a busy
screen does not delay it, and nothing on that connection can hold up
the keys. While that connection is down the chip shows "STOP (no
link)", and a double press sends nothing: the banner shows "STOP NOT
SENT: no connection to the daemon" (with the reason when it is not
simply that no daemon is there, such as an API version that does not
match), and the stop is never sent later. If the daemon does not answer
within 2 s, the top bar says "STOP sent, no answer in 2 s"; the stop is
not repeated, but it waits in the daemon's connection and **acts if the
daemon reads it later** (a daemon stopped with Ctrl-Z or SIGSTOP and
then resumed halts). If instead the daemon's side closed or reset that
connection before answering (the daemon was killed or restarted), the
top bar says "STOP sent, no answer, connection gone": that stop will not
act later; check the printer and stop again once the TUI is connected.
Once four stops are unanswered, further presses send nothing more and
say "STOP NOT SENT: the daemon has not answered the 4 stops already
sent" (repeats count on one log line). The banner shows one stop outcome
at a time, the newest.

What counts as Ctrl-\: the key itself (byte 0x1C), Ctrl-4 (most
terminals send the same byte), Alt-Ctrl-\, and the forms a terminal
with the kitty keyboard protocol sends for Ctrl-\ and Ctrl-4. Typing
`estop` on the console line works as before. A terminal multiplexer
whose prefix key is Ctrl-\ (tmux or screen set up that way) takes the
key itself: use its "send prefix" binding twice (in tmux,
`send-prefix`, which you must have bound to a key), or type `estop`.
Keyboard layouts that need AltGr for `\` may not produce Ctrl-\ at all;
type `estop` there.

A paste never stops, even when the pasted text holds the Ctrl-\ byte,
and is never run: one pasted line goes into the console line (without
control characters) for you to check and run with Enter; a paste of
several lines inserts nothing and says so (put them in a file and use
`batch FILE`). This needs a terminal that marks pastes (bracketed
paste: almost all do); tmux marks them only for `paste-buffer -p`, its
usual paste key binding included, and a paste it does not mark is
typing as far as the TUI can tell. So an unmarked paste that holds two
Ctrl-\ bytes **stops the machine**, and an unmarked paste of several
lines **runs each line** as if typed.

### When the daemon goes away

The TUI stays open when the daemon stops or the connection breaks: the
state says `no connection`, the banner says it reconnects, and it tries
again every second. The last state stays on screen, dimmed and titled
"last known", until the daemon sends a new one. The same happens if the
daemon sends a state this TUI cannot read (a daemon of another build):
"last known, the state does not parse", with the reason in the log. A line typed while
there is no connection is answered "not connected: not sent" and is
never sent later, and so is a line still queued when a session ends;
`quit` and `q` still leave, also while a daemon does not accept the
connection or does not answer it. One exception: while a line runs on a
daemon that stopped answering (stopped with Ctrl-Z, for example), `q`
and Ctrl-D leave only once the line ends, as in `ks console`; Ctrl-C
asks for an abort and Ctrl-\ twice still stops. Leaving the TUI changes
nothing on the printer. Colours are off when `NO_COLOR` is set.

## Printing

A print starts from a file in the data directory's `files/` folder,
which every printer using that data directory shares. Put
files there with `ks upload`, the web page's Files panel, any HTTP
client, or `cp`:

```sh
ks upload data/test-data/small-print.gcode
TOKEN=$(printf '%s' "kiseki-password:kiseki" | sha256sum | cut -d' ' -f1)   # the password's hash (see Access)
curl -H "Authorization: Bearer $TOKEN" -T data/test-data/small-print.gcode http://127.0.0.1:8780/api/files/small-print.gcode
ks print small-print.gcode
```

* File names end in `.gcode`, `.gco` or `.g`, contain no path and do not
  start with a dot. A file can be at most 256 MiB.
* The file of the running job cannot be replaced or deleted through this
  printer's daemon. Another printer's daemon using the same data
  directory does not know that job: a file it replaces or deletes is
  only unlinked, the running job keeps reading what it opened.
* After a crash or power cut, the next start shows the job as
  `interrupted`, with the line it reached. A job is never resumed
  automatically.

### Pause, cancel and how a job ends

* **Pause.** No further line is read. Motion that is already queued runs
  out, which takes up to about 3 s with ordinary print moves. With long
  slow moves (a Z lift, a purge) a pause takes at least as long as a
  cancel: every move already queued runs, a few of them at most.
  Heaters keep their targets. The toolhead is not parked, retracted or
  lifted.
* **Cancel.** Motion stops along the path. The move under way finishes
  first, and one more if the cancel comes just before its end: on a long
  slow move (a Z lift, a purge) that can take tens of seconds, with the
  heaters still on. Use the emergency stop to halt at once. Then heaters
  and fans are turned off. The motors stay enabled and the axes stay
  homed.
* **When the request is seen.** Normally within about 0.1 s (the job
  shows Pausing or Cancelling). During an extruding move longer than
  about 1 s (a slow perimeter, a purge line), only at that move's end:
  up to several seconds.
* **End states.** A job ends as done, cancelled or failed. A job fails on
  a G-code error or a refused line, which leaves the machine ready, or on
  a fault, which leaves it faulted with the heaters off.

Progress counts the lines that have been executed, not the lines that have
been read ahead. A `G28` in a file cannot be interrupted by pause or
cancel.

### Excluding an object

If the slicer labelled the objects in the file, you can cancel one object
while the rest of the plate prints.
[Supported G-code](08-supported-gcode.md#object-labels-and-excluding-an-object)
describes the slicer settings and what the printer does.

```sh
ks objects          # name, [excluded], [current], centre
ks exclude NAME
```

Both work while the job runs or is paused. The web Dashboard has an
Objects panel for the same thing, and the console accepts
`EXCLUDE_OBJECT NAME=<name>`.

`exclude` takes the rest of the line as the name, so a name with spaces
needs no quotes. It accepts an exact name, a name that differs only in
case, or a prefix that matches exactly one object. An unknown or ambiguous
name is refused with the list of objects or matches.

An exclusion is bound to its job. If the print ends and another starts
between listing the objects and excluding one, the request is refused with
"the job has changed" and nothing is excluded.

From the API, `job.objects` returns the objects with their outlines and
the bed limits, and `job.exclude_object {name, job?}` excludes one. The
state document's `job` carries `current_object`, `excluded_objects` and
`object_count`. Exclusions are not kept across a daemon restart.

### What the console accepts during a print

While a print runs or is paused, the console and `ks gcode` accept
only these lines:

| line | effect |
|---|---|
| `M104 S..`, `M140 S..`, `SET_HEATER_TEMPERATURE ...` | The heater target changes at once. |
| `M106 S..`, `M107`, `SET_FAN ...` | The fan changes at once. |
| `M220 S..`, `M221 S..` | The speed and flow factors change from the next move the printer plans: what is already queued (about 2 s of motion, or the next few moves when they are long and slow, which can be tens of seconds) keeps the old value; K-820 tracks bounding this by time. `factors.set` does the same without going through the console. |
| `SET_GCODE_OFFSET ...`, `GET_GCODE_OFFSET` | The live offset. The job's next move applies it. `MOVE=1` is refused. |
| `EXCLUDE_OBJECT NAME=..`, `EXCLUDE_OBJECT` | Cancel one labelled object, or list the objects; see [Supported G-code](08-supported-gcode.md#object-labels-and-excluding-an-object). |
| `TURN_OFF_HEATERS` | Only while paused. |
| `SET_LED ...` | As from a file. |
| `M105`, `M114` | Report temperatures and position. |

Everything else is refused, including moves, homing, `G92`, `M84` and the
heat waits. `home`, `enable`, `disable`, `recover` and `reload` are
refused as well.

Notes on heater changes:

* While printing, a hotend target below `min-extrude-temp` is refused.
  While paused you may cool the hotend. Heat it again before you resume,
  or the print fails at its next extruding move.
* If the file is waiting in its own `M109` or `M190`, your `M104` or
  `M140` changes what it waits for. Turning the heater off during that
  wait fails the print.
* `M221` accepts 1 to 1000 %. Check the number before you send it.
* Every print starts at 100 % speed and flow and puts both back to
  100 % when it ends, however it ends. A factor set before the print
  does not carry into it, nor does one set while it finishes its last moves.

## Homing

`G28`, or `ks home`, homes each axis against its endstop: a fast
approach, a retract, a slow second approach and a retract. An axis that is
not homed refuses moves.

**Sensorless homing** makes one approach and a retract, at the homing
`current=` if the config sets one. The run current is restored afterwards,
also when the homing fails or is cancelled. The motors stay switched on
throughout: the current and (for a SpreadCycle stepper) the chopper change
while they hold still.

**Z homing with an eddy probe** starts from any height. Z moves down
continuously until the probe reads about 4 mm, then continues in checked
1 mm steps, and faults if the readings do not show the bed coming closer.

* The probe must be calibrated first; see
  [Calibrating the eddy probe](#calibrating-the-eddy-probe).
* The coil must be over the bed. Set `xy-position` in the Z axis's
  `homing` block so that `G28` moves there first. Without it, `G28 Z`
  is refused when the coil is not over the bed (nothing moves) and names
  a `G1` that fixes it. A bare `G28` homes X and Y, fails at Z and so
  leaves every axis unhomed. Home in three steps instead: `G28 X Y`, a
  `G1` that puts the coil over the bed, then `G28 Z`.
* A probe that never sees the bed, for example with an unplugged coil,
  does not stop Z before the end of its travel. On a new setup, check
  `ks eddy status` first.

## Z tilt and bed mesh

`Z_TILT_ADJUST` probes the bed and levels it with the Z motors. It repeats
until the spread is small enough, then homes Z again:

```text
z-tilt: probe pass 0 (switch probe): X10.0 Y40.0 z=0.1095, X150.0 Y240.0 z=0.0698, X290.0 Y40.0 z=-0.1702 -> spread 0.2797 mm
z-tilt: round 1 corrections: z-front-left +0.1391 mm, z-rear +0.1250 mm, z-front-right -0.2641 mm
z-tilt: probe pass 1 (switch probe): X10.0 Y40.0 z=-0.0036, X150.0 Y240.0 z=-0.0040, X290.0 Y40.0 z=-0.0040 -> spread 0.0003 mm
z-tilt: done after 1 round(s), spread 0.0003 mm; total ...; Z homed again
```

Each `z` is the bed's height at that point (the X/Y printed is where the
probe measured) relative to where Z homing measured it (+ = higher). With
a Z homing `position` other than 0, it is the trigger height minus that
`position`.

The same with the eddy probe as the Z endstop (the simulated eddy
Trident; the coil reads 20 mm behind the nozzle, without touching the
bed):

```sh
ks-printer exec --config configs/sim/trident-eddy.kdl --sim --sim-start 150,150,10 \
    --sim-bed-tilt 0.2,0.001,-0.0005 M17 G28 Z_TILT_ADJUST
```

```text
z-tilt: probe pass 0 (eddy probe): X10.0 Y60.0 z=0.1179, X150.0 Y260.0 z=0.0780, X290.0 Y60.0 z=-0.1615 -> spread 0.2794 mm
z-tilt: round 1 corrections: z-front-left +0.1391 mm, z-rear +0.1247 mm, z-front-right -0.2637 mm
z-tilt: probe pass 1 (eddy probe): X10.0 Y60.0 z=-0.0051, X150.0 Y260.0 z=-0.0052, X290.0 Y60.0 z=-0.0057 -> spread 0.0006 mm
z-tilt: done after 1 round(s), spread 0.0006 mm; total ...; Z homed again
```

With the eddy probe, a point whose bed lies outside what the calibration
covers at `scan-height` is refused with "level it by hand first" (any
corrections of the run are undone first).

**A bed further off level.** When a screw needs more than
`max-correction`, but the whole need stays within `max-total-correction`
and `max-skew`, Z tilt first takes coarse steps of at most
`max-correction` each, parked with the nozzle over the middle of the
pivots, and checks after each that the bed moved as the configured
pivots predict; then it homes Z again and levels as usual. The switch
Trident with its rear 2 mm high (`--sim-bed-tilt 0,0,-0.01035`):

```text
z-tilt: probe pass 0 (switch probe): X10.0 Y40.0 z=-0.6211, X150.0 Y240.0 z=1.4487, X290.0 Y40.0 z=-0.6212 -> spread 2.0700 mm
z-tilt: coarse step 1 (77 % of the need, more than max-correction): z-front-left -0.9956 mm, z-rear +2.0000 mm, z-front-right -1.0044 mm
z-tilt: probe pass after coarse step 1 (switch probe): X10.0 Y40.0 z=-0.1996, X150.0 Y240.0 z=0.2778, X290.0 Y40.0 z=-0.1992 -> spread 0.4774 mm
z-tilt: coarse step 1 check: the bed moved as the pivots predict within 0.0004 mm (limit 0.5400 mm)
z-tilt: within max-correction after 1 coarse step(s); Z homed again (reference corrected by -0.0003 mm); normal rounds from pass 0
z-tilt: probe pass 0 (switch probe): X10.0 Y40.0 z=-0.1436, X150.0 Y240.0 z=0.3341, X290.0 Y40.0 z=-0.1434 -> spread 0.4777 mm
z-tilt: round 1 corrections: z-front-left -0.2988 mm, z-rear +0.5997 mm, z-front-right -0.3009 mm
z-tilt: probe pass 1 (switch probe): X10.0 Y40.0 z=-0.0172, X150.0 Y240.0 z=-0.0175, X290.0 Y40.0 z=-0.0172 -> spread 0.0003 mm
z-tilt: done after 1 coarse step(s) and 1 round(s), spread 0.0003 mm; total z-front-left -1.2944 mm, z-rear +2.5997 mm, z-front-right -1.3053 mm; Z homed again
```

If the bed moves differently from the prediction (pivots in the wrong
order or wrong place, a motor running the wrong way), the step is undone
and the run stops with a message about the pivots; Z stays homed. With
the eddy probe the travels after a coarse step run at 50 mm/s, so that a
travel guard stop there keeps X and Y homed and the undo can run. A bed
needing more than the caps allow is refused before any Z motor moves,
with how far to turn each screw by hand (motors released, then `G28` and
run again). `z-tilt { coarse #false }` turns coarse steps off. Nothing of
this has run on hardware.

**The eddy travel guard.** With the eddy probe, the low moves of probing
and homing watch the coil: the move across to a point (`probe-at`,
`Z_TILT_ADJUST`, `BED_MESH_CALIBRATE`), the move down to `scan-height`
before it, and Z homing's move to its `xy-position` (also Z tilt's move
back there after its corrections). If the bed under the coil comes
within the guard height the motors stop at once and the command is
refused, for example:

```text
probing at X150 Y0 (eddy probe at X150 Y20): travel stopped by the eddy travel guard: the bed came within 1.00 mm of the nozzle's level under the coil at X150 Y42.906 (nozzle X150 Y22.906), 2.00 mm higher than at the homing point; stopped at X150 Y22.181 (3.7 ms after the trigger), reading 0.98 mm there; Z lifted to 6. Level the bed by hand first. X and Y stopped abruptly at 200 mm/s (more than 50 mm/s) and are no longer homed: home X Y.
```

The printer stays ready and Z is lifted. A stop above 50 mm/s may lose
steps, so the axes that stopped must be homed again (`G28 X Y`) before
the next move; at 50 mm/s or less (the Ender 3's probing speed) they stay
homed. A stop during Z homing (`G28`, `G28 Z`) fails the homing after it
has moved, so X, Y and Z are all not homed afterwards (the message says
so): home all axes (`G28`) once the bed is level. With Z not homed the
guard lifts Z blind (it cannot check the top) at most once until Z homes
again; after that a stop leaves Z where it stopped, and a homing whose
coil already reads near the bed is refused before it moves ("Z did not
move"). Raise Z yourself then (`FORCE_MOVE Z=<mm>`, or by hand with the
motors released) until `eddy probe` reads well above the bed. Repeated
homing attempts therefore cannot walk an unhomed Z into its top. The
count lives in the running daemon: a restart of `ks-printer` (or a
new connection to the printer) allows one more blind lift.

**Raise Z first when it was not lifted.** Whenever a stop could not lift
Z (the blind lift already used, Z at its `position-max`, or the lift
failed), the nozzle may be only a fraction of a millimetre above the bed,
and homing X and Y is not watched by the guard. The message then says to
raise Z first, then home ("raise Z first ... then home all axes (G28)",
or "... then home X Y"): do it in that order.

The guard sees only the bed under the coil, not under the nozzle: a clip
or anything that is not metal is not seen. On a tilted bed the bed under
the nozzle can be higher than under the coil, by the slope times the
distance between them, whichever way the toolhead moves. The guard
height is therefore set from two settings in `probing`
([chapter 3](03-printer-configuration.md)): `guard-slope`, the bed slope
it must cover (default 2.5 %), and `guard-height`, the closest the bed
may come under the coil (default 1 mm, less when `scan-height` is low);
the larger counts. With the defaults:

- **Ender 3 with the Eddy USB** (coil 40 mm to the left of and 10 mm in
  front of the nozzle): a bed tilted by up to 2.5 %, in any direction, is
  caught before the nozzle reaches it on every guarded move (guard height
  1.15 mm, 1.19 mm on the way down to the scan height). Above that the
  nozzle can reach the bed before the guard stops it: level by hand
  first, or raise `guard-slope` (3 % needs `scan-height 2.65`). The other
  side of it: a probing travel stops when the bed under the coil comes
  within 1.145 mm, only 0.355 mm closer than the 1.5 mm a measurement
  still accepts (`scan-height 2.5` less the depth 1). A bed at the edge of
  what probing accepts, with a bump, clip or screw head between two points
  more than that higher, stops the travel although both points would
  measure. Such a stop says the bed came within 1.15 mm, about 1.36 mm
  higher than at the homing point, somewhere between two points. Level the
  bed better by hand (the usual fix), remove what is raised, or raise
  `scan-height` (each 0.1 mm adds 0.1 mm of margin);
  [config reference](../config.md#probing), "False stops".
- **Trident eddy test configuration** (coil 20 mm behind the nozzle,
  200 mm/s, homing moves at 300 mm/s): up to 3.8 % in any direction.

`guard-height "off"` turns the guard off: then none of these moves is
watched and **a bed that is out (a screw turned by hand, a bed knocked
after homing) can be driven into the nozzle**. Keep it on unless clips,
screws or magnets under the sheet stop the moves falsely.

Level the bed by hand roughly before the first probing. An eddy probe
whose readings fail during a guarded move stops it and faults the
printer (`M999` after fixing the cause). Nothing of the guard has run on
hardware.

After Z tilt's corrections with the eddy probe Z is
homed again at the homing point (the bed moved there too), with Z still
homed and shifted by the predicted move, so the homing stops at its
approach floor if the coil fails; if it fails, Z is left unhomed.
Nothing of eddy Z tilt has run on hardware.

`BED_MESH_CALIBRATE` (or `G29`, or `ks mesh calibrate`) probes the
grid of the config's `bed-mesh` node and applies the result to later
moves. `BED_MESH_CLEAR` drops it. The compensation fades out between the
heights `fade-start` and `fade-end`.

`BED_MESH_CALIBRATE MESH_MIN=120,80 MESH_MAX=180,120` measures only a
rectangle of your choice. Outside the measured area, moves use the values
at its edge.

### Probing only where the print goes

Put `BED_MESH_CALIBRATE ADAPTIVE=1` in the slicer's start G-code, after
`G28`. Before the job starts, Kiseki reads the whole file and finds the
box around every extruding move. The mesh then covers only that box, at
the spacing of the configured grid. `ADAPTIVE_MARGIN=5` grows the box by
5 mm on every side.

```text
bed-mesh: print area X200.0..240.0 Y140.0..195.0 (the file's extruding moves, margin 0 mm)
bed-mesh: measuring X185.0..255.0 Y117.5..217.5, 2 x 3 points (configured 5 x 5 over X10..290 Y40..240)
```

Things to know:

* Purge lines, skirts and brims extrude, so they count. A purge line along
  the front edge stretches the box to it.
* Moves inside macros that the file calls are not seen. For the same
  reason, set `M82`/`M83` and `G90`/`G91` in the slicer's start G-code
  itself and not only inside a start macro.
* When the print area is not known, the whole configured region is
  measured and a note says why. This happens on the console, in a macro
  job, in a file without extruding moves, and after a `G92 X` or `G92 Y`
  that follows `G28`. The print is never stopped for this reason.

## The web pages

`http://<printer-host>:8780/` (after the password) opens the Dashboard (`#/control` leads there
too): a grid of panels you can rearrange in Edit layout (kept in this
browser). The default has Job (pause, resume, cancel), Temperatures,
Live tune (Z offset by 0.01, 0.05, 0.10 or 0.25 mm down or up, one
step at a time; speed, flow, part fan), Toolhead (position, homing,
jog, extrude), Objects, Console (the shared console and the event log),
Files (print, download, delete, upload), Macros and Machine (devices,
Recover, Reconnect, Reload config). Fans and outputs, Events, Bed mesh
and Input shaper can be added from the panel library. Most panels have a
basic and an advanced view. Two more tabs are shipped: Monitor
(`#/monitor`, the telemetry charts, below) and Calibrate (`#/calibrate`;
`#/calibration` leads there), and each tab's panels can be rearranged
the same way. A layout saved by an earlier version keeps its Dashboard and
gains the Monitor and Calibrate tabs. The top bar keeps the printer's state, the heaters and the
emergency stop in view: click the state for the Machine actions, a
heater for its target. The page reconnects by itself.

The emergency stop stays clickable while the page is disconnected or
reconnecting. A click then cannot reach the printer: nothing is sent,
not even later once the connection is back, and a red line under the
top bar says "Emergency stop NOT sent ... The printer was NOT stopped";
it stays until you close it or a later stop is sent. Press the stop
again once the page is connected, or stop the printer at the machine
(its power switch, or `ks estop` on the printer's computer). The stop
is disabled only while the page must log in (its title says "Connect to
use the emergency stop") and in a recording (below), never because the connection is down.
On a touch screen the stop acts when your finger lifts off it, also
for the tap that stops a scrolling page (a browser spends that tap on
the scroll for every other button, so a first tap on Pause during a
scroll may do nothing: tap again); a finger that rests on it or slides
onto it sends nothing. Every tap is one stop request.

Cancelling a job, deleting or replacing a file, excluding an object,
turning all heaters off, and reconnecting, reloading the config,
aborting or clearing the queue ask a question first, in the panel,
naming what they act on; only the question's own button acts, and only
half a second after it appears, so a double click never confirms. A
question left alone goes away after 10 s, and at once if what it asks
about changes. Each question can be switched off under the settings
menu's "All settings…". The emergency stop never asks. Abort ends the
running command: a move, homing or probe under way stops and faults
the machine; a heat wait ends with every heater set to 0; a dwell with
nothing moving ends. On a touch screen the sliders are locked against
a stray touch: tap the lock beside one to use it; it locks again 5 s
after you let go of it (the same setting changes this). The Console
keeps the last 50 lines typed in this browser; "All settings…" clears
them.

* **Jog** moves one axis by the chosen step (0.1, 1, 10 or 50 mm) at
  20 mm/s, in machine coordinates: the G-code offset does not apply and the
  console's `G90`/`G91` stays as it was. Only homed axes move, and only
  inside the configured limits: a jog that would leave them is refused and
  nothing moves. Extrude and Retract move the filament by 1, 5 or 10 mm at
  2 mm/s, and only when the hotend is hot enough. Jogging is refused while
  a job prints or is paused. The jog buttons wait for the running jog to
  end before they take another click. To stop a jog part way, press the
  emergency stop or use `machine.abort`: both fault the machine (recover
  afterwards), so prefer small steps to stopping a long one.
* **Heaters**: type a target and press Set, or Off. A target above the
  heater's `max-target` is refused. "All heaters off" sets every target
  to 0, and only works when the printer is idle: no job printing or
  paused, nothing running (no homing, probing, Z tilt, mesh, heater
  calibration, console command), no eddy calibration session, not
  faulted. Otherwise it is disabled and the panel says why. It is a
  convenience, not a safety stop: in an emergency use the emergency stop.
* **Fans**: a slider for each fan you set by hand. A fan driven by a
  `with-motors` or `cool` rule shows the rule instead.
* **Macros**: one button per macro that is not hidden. A macro with
  parameters opens a small form first. It runs as a console line, so it
  shows in the console.

Which controls are enabled follows the daemon's state:

| control | idle | printing or paused | faulted (also after an emergency stop) | no device, config error, connecting, shut down |
|---|---|---|---|---|
| jog, home | yes | no | no | no |
| heater target, fan | yes | yes: given to the job | no | no |
| all heaters off | only when nothing runs | no | no (a fault already turned every heater off) | no |
| print | yes | no | no | no |
| macros | yes | yes; the job refuses one not allowed during a print | no | no |
| emergency stop | always | always | always | always |

During a print a heater or fan change is handled like the console line
`SET_HEATER_TEMPERATURE` or `SET_FAN`: at once, and a hotend target below
the extrusion minimum is refused while printing (pause first). "All
heaters off" is not available during a print, paused or not: use Off on
each heater, cancel the job, or, in an emergency, the emergency stop. A
refusal is shown in the banner at the top.

While a job with labelled objects runs or is paused, the Objects panel
shows the bed from above with each object's outline, or a dot at its
centre, and a list of the objects. The object being printed is filled
orange with a thick outline; excluded ones are dashed and crossed out.
Click an object on the plate or in the list (or Tab to it and press
Enter), then confirm with Exclude. A refusal appears in the panel with
the reason. Small objects on a large bed are shown zoomed in; the Zoom
box switches between them and the whole bed. The panel has been checked
by component tests and in a browser against the simulator, not yet
against a real print.

The Calibrate tab holds the guided calibration (the eddy probe
calibration and the resonance measurement described below);
`#/calibration?section=resonance` opens the resonance part.

**Bed mesh** (from the panel library) draws the mesh held as a height
map seen from above, front (lowest Y) at the bottom: blue below 0,
orange above, the neutral surface at 0, on a scale symmetric about 0.
Hover or focus a point for its height. **Measure mesh** (the console's
`BED_MESH_CALIBRATE`) and **Level Z** (`Z_TILT_ADJUST`) ask first and
need X, Y and Z homed (a Home all button is offered); the advanced view
adds the points as a table, Clear mesh and the correction at the
toolhead now. **Input shaper** shows the shaper in force per axis and
the last resonance measurement since the daemon started, with a link to
the Calibrate tab.

The Monitor tab (`#/monitor`) is a tab of panels like the Dashboard:
Monitor controls (the time window, pause, zoom out, the devices shown),
a health strip, queue health, the toolhead trace, segment queues,
motors, motion, thermal, links and clocks, telemetry events and host
cost. Every chart on a tab shares one time view: drag across a chart to
zoom them all; the keys 1 to 4 (window), space (pause), `-` (zoom out)
and Esc (back to live) act on the tab whose monitor panel has the focus,
or, with nothing focused, when only one tab has monitor panels. Each
panel says inside it why it has no data (telemetry off, not logged in,
busy, waiting for the host). It is fed by the daemon itself: telemetry
is on by default, and the daemon serves the page's two requests
(`/monitor/ws`, `/monitor/history`) on its own port with the same login as
the other pages. It keeps a history of the stream in memory, 32 MB by
default (`--telemetry-history-mb N`, 4 to 1024): the last 5 minutes at full
rate and, on a Trident, about an hour of per-second minima and maxima
before that. The history is gone when the daemon restarts. At most 8
browser pages with monitor panels are served at once (each page opens
one feed, whatever its number of monitor panels); a ninth gets "too many monitor
connections". `--no-telemetry` turns telemetry off; the page then says
"Telemetry is off on this daemon". With `--no-listen` there is no port to
serve the page from, so the daemon keeps no monitor history either.

A fault in the monitor's own code does not stop a print: the daemon logs
"monitor failed: ...; telemetry off until the daemon restarts; printing is
not affected", the Monitor tab shows the message, and the page stays off
until the daemon is restarted. A fault anywhere else in the daemon still
halts the printer.

`ks monitor` is the terminal version of the same feed, and
`ks-printer replay FILE` serves a recording to the page: it opens on the
Monitor tab, the top bar says "Recording" with a banner that no printer
is connected, and the emergency stop is disabled (there is nothing to
stop). A page that has reached a printer's API never calls itself a
recording, whatever the monitor feed says (a reverse proxy may send
`/monitor/` elsewhere): its stop stays enabled; see
[Other commands](07-other-commands.md#telemetry-and-the-monitor).

### Your own tabs, appearance and keys

**Tabs.** "New tab" (at the end of the tabs) asks for a name, an icon
and a starting grid (12 columns of 88 px rows like the Dashboard, 5
columns of 100 px, 2 columns of 500 px, 5 × 5 rows that fit the
window, or your own), then opens the tab in Edit layout: add panels
from the library and Save. In Edit layout the Tab menu renames,
changes the icon, duplicates, moves and deletes a tab (it asks first,
naming the tab and how many panels go with it); the shipped Dashboard,
Monitor and Calibrate tabs are hidden rather than deleted and the same
menu shows them again. Tabs can also be dragged in the tab strip while
editing. A tab's address (`#/tune`) stays the same after a rename.
Edit layout keeps every change across tabs until Save; Undo and Redo
(or `Ctrl+Z` and `Ctrl+Shift+Z`) step through them, and Cancel asks
before dropping them. "Restore the shipped layout" in the Tab menu puts
back one shipped tab; "Empty this tab" empties one of yours.

**Layout files.** "Layout file" in Edit layout (and the Layout section
of the settings) exports this tab or every tab, copies the text,
imports a file or pasted text after showing which tabs it adds and
which it replaces (with their panel counts, whether they are hidden,
and how many tabs are shown after it), and restores the shipped tabs.
If the layout changed between the preview and Apply, the preview is
shown again with what the file does now. Layouts are kept in this
browser only: export a file to move them to another browser or keep a
copy. If another tab or window of the browser saves a layout while you
edit, the edit bar says so; Save then asks whether to keep yours, take
theirs (your changes are dropped) or export yours first.

**Appearance.** The settings' Appearance section picks the colour
scheme, an accent colour (blue, violet, teal, magenta or slate),
comfortable or compact spacing and whether to reduce motion (the
system's setting by default). The heater colours, the state colours and
the red emergency stop never change with the accent, and the stop keeps
its place and size in both spacings.

**Keys.** Press `?` for the list: `g` then a digit goes to that tab, `e`
opens Edit layout, `,` the settings, `/` the console line, `d` switches
light and dark. No shortcut acts on the printer: there is no key for
stop, pause, cancel, home or heaters. `/` only moves your typing into
the console line (it gets a clear ring, and a line under it says Enter
sends): what you type there and send with Enter goes to the printer
like any console line. Esc leaves the line (a line recalled from the
history with the Up arrow is dropped by the first Esc). Keys do nothing
while you type in a field or a menu or question is open; the settings
can turn them off.

### On a phone

Below 900 px wide the tabs are a bar at the bottom of the screen (the
first four, then More) and each tab is one column of its panels, top to
bottom as they stand on a wide screen. The top bar keeps the printer's
name, its state (tap it for the machine) and the emergency stop; the
heaters follow on a second row (tap one to set a target). Boxes that
open from the top bar slide up from the bottom and never cover the bar
or the stop. Tap a panel's title to fold it to its header (each browser
remembers it per panel). In Edit layout a phone moves panels up and
down the column with their arrows and adds or removes them; the grid
itself (columns, rows, sizes) is arranged on a wider screen. Every
button that acts on the printer is at least 44 px high on a touch
screen; sliders are locked until you tap their lock (the setting
"slider lock"); no swipe acts on the printer and the page does not
reload when pulled down. A tap on a bed mesh point shows its height;
a table wider than the screen scrolls inside its panel, with a shade
at the edge that has more. On the narrowest phones (under 380 px) Edit
layout is in the settings only.

The first time the pages open, a note at the top says how tabs and
panels work and where the stop is; "Got it" hides it for good in that
browser.

### A camera

Add the Camera panel (Edit layout, Panels, Machine) and tap "Set the
camera's address". Kiseki does not serve a camera: give the address of
one on your network, for example a stream from mjpg-streamer
(`http://192.168.1.20:8080/?action=stream`), a snapshot
(`.../?action=snapshot`, refreshed every 2 s by default) or a video file
the browser plays. Options: rotate, mirror, upside down, fill or whole
picture, a label, when a picture counts as stalled. Limits:

- only `http:` and `https:` addresses; on a page opened over https an
  http camera is blocked by the browser (the panel says so);
- your printer's login (the cookie a browser keeps after you enter the
  password or a token) never goes to a camera unless you allow it. Every camera is
  loaded without cookies, which works only if the camera allows other
  pages to show it (a CORS header, `Access-Control-Allow-Origin`). If it
  does not, the panel says so and offers to load it the plain way. Then
  the browser sends the login cookie if the camera is on the printer's
  own address (another port included), and also if a camera elsewhere
  redirects to the printer's address, which a page cannot find out
  beforehand: tick it only for a camera you trust. A camera behind the
  same address and port as the page (a path such as `/webcam/` through
  a proxy) always gets the cookie, so the panel waits for that choice.
  Without a login there is no cookie and every camera loads
  as it is;
- the address is kept in this browser's layout; the choice to load an
  address the plain way is kept in this browser only, never in a layout,
  so a layout file someone gives you cannot make it; exporting a layout
  drops a user name and password written in the address;
- a snapshot or video shows the time of its last frame and "Stalled"
  when none came for the stall time; a snapshot camera that stops
  answering keeps its last picture with its time, marked stalled, and is
  tried again (less often the longer it fails, at least every 30 s) until
  it answers; a stream shows when it started (the browser does not
  report a stream's frames): if it freezes, Retry; a camera whose first
  picture does not come within the stall time is shown as failed, with
  the reason when the panel can tell (no answer, or no CORS header);
- nothing is fetched while the page is hidden or the panel is off screen
  or folded.

## Calibrating the eddy probe

An eddy probe must be calibrated before it can home Z. The calibration
records the probe's reading at each height above the bed. You bring the
nozzle down to the bed by hand to mark Z = 0, and the printer does the
rest.

```sh
ks enable
ks home x y
ks eddy start          # moves to the calibration X/Y; Z is not homed
ks force-move z=-5     # move down ...
ks force-move z=-0.6   # ... until the nozzle just touches the bed
ks eddy accept         # this position is Z = 0: sweep, fit, save
ks home z
```

```text
this position is Z = 0; up to the top, then sampling every height on the way down
51 points 0.000..5.000 mm, 3005098..3062101 Hz, fit RMS 0.0009 mm (largest 0.0025 mm); written to /tmp/kiseki-sim-ender3-skr-mini-test-fixture.saved-data.kdl
```

> **`force-move` moves blind.** Each move goes exactly as far as you type,
> and nothing stops it at the bed. Use small steps near the bed.

The calibration is saved in `<printer>.saved-data.kdl` beside the config
(its saved data, loaded after the config; under `--sim` in `$TMPDIR`). It
holds the chip settings it was made with: change `drive-current` or
another chip setting and the probe is not calibrated until you run the
calibration again (the config check warns). A `<printer>.eddy-probe.kdl`
from an older version is no longer read: calibrate again.
`eddy status` shows the calibration and a current reading, and
`eddy abort` ends a session. While a session is open, X/Y moves, homing
and prints are refused.

In the browser, the Calibrate tab (`#/calibrate`) guides you through the same steps with
buttons for the Z moves.

## Measuring resonances

Input shaping needs the frequency at which each axis rings. With an
accelerometer on the toolhead, Kiseki can measure it: it shakes one axis
through a range of frequencies for about a minute, listens to the sensor,
and suggests an `input-shaper` line. Without a sensor, print the
[ringing tower](09-macros.md#ringing-tower) instead.

> **Not tried on hardware.**
>
> * Firmware that reads the sensor is built for STM32G0 boards only (the
>   EBB36) and has never run.
> * **None of this has run on a real printer.** It runs on the simulator
>   only.

### What you need

* An ADXL345 or an ST LIS2DW12 (800 or 1600 Hz only) on a board of your
  printer with an STM32G0 or STM32F103 (the EBB36's ADXL345, the Sovol
  Zero toolhead's LIS2DW12 on `SPI2`), declared in the config:

  ```kdl
  spi-bus "accel" from="tool:SPI2"     // the bus the sensor is on
  accelerometer "toolhead" from="tool:ADXL345" bus="accel"
  resonance-test {
      accel "toolhead" axes="x y"
      max-accel 6000
  }
  ```

  The committed Trident config does not declare one yet.
  `configs/sim/corexy-accel-ebb36.kdl` is an example for the simulator; see
  [config.md](../config.md) "Accelerometer and resonance test".
* Firmware that can read the chip: STM32G0 boards only so far, never run
  on hardware ([04-building-firmware.md](04-building-firmware.md)).
* On a bed-slinger, a sensor on the bed for Y: a toolhead sensor does not
  move with the bed.

### Check, then measure

Home the axis you measure, move the toolhead to the middle, and raise Z
well clear of the bed (only the measured axis has to be homed; nothing
checks Z for you).

```sh
ks resonance check x
```

```text
X: sweep 5 to 130 Hz in 62.7 s at up to 6000 mm/s², accelerometer `toolhead` on `tool` at 1600 Hz (answered, chip id 0xe5)
travel -5.01 to +0.00 mm from 150.00 and peak 30.5 mm/s (a stop at any moment included), 260 of 384 segments/s, smallest lobe 1.18 microsteps
```

`check` moves nothing. It configures the sensor (one exchange with its
board), so an unplugged or missing sensor is refused here. The travel and
the speed are the worst case if the measurement is stopped at any moment:
a stop early in the sweep travels further than the sweep itself (5 mm
instead of 2.6 mm on the default range). Then:

```sh
ks resonance measure x
ks resonance measure y
```

Each takes a little over a minute. The axis shakes and buzzes, rising in
pitch. The movement is small (up to a few millimetres at the start, then
hardly visible), and the toolhead ends where it began. In the console
(`ks console`) type the same words without `ks`; in upper
case (`RESONANCE …`) the line is G-code and is refused: a G-code file or
macro never starts a measurement. Options:
`--from HZ` and `--to HZ` narrow the range, `--max-accel MM/S2` lowers the
acceleration, `--accel NAME` picks another sensor. Keep the expected
resonance inside the range.

The sweep may use more acceleration than your printing `max-accel`, but
only if you raise `resonance-test max-accel` yourself. With a low value the
sweep is too small for the motors and is refused, for example:

```text
X would move less than one microstep (0.0125 mm) above 40.8 Hz at resonance-test max-accel 500 mm/s²: set resonance-test max-accel to at least 5070 mm/s² to reach 130 Hz, or measure up to 40 Hz
```

High acceleration can make a motor skip steps without Kiseki noticing:
home again after the first run at a new value.

### On the web page

The same steps are on the daemon's web page: open the **Calibrate** tab
and its **Resonance** section (`#/calibration?section=resonance`). Enter **From**, **To** and
**Acceleration** to narrow the range or lower the acceleration. An empty
field uses the config's value. Write numbers with digits and a decimal
point; a comma or anything else is refused with a message and **Check** is
disabled. Press **Check X** (or **Check Y**) and read the figures: the
sensor and its chip id, the range, the acceleration, the travel and the
speed with a stop at any moment included. After a passing check with empty
fields the page also shows the config's cap and range and does not accept
values outside them.

**Measure X** is offered once a check of X with the same values has passed;
the page says how long the axis will shake and at what acceleration before
you press it, and sends that range and acceleration. A check is a snapshot:
it is discarded after 60 s, and sooner when the page sees the machine
change (a config reload or reconnect, the machine leaving ready, a print,
another command or G-code, the toolhead moving). Applying a shaper, from
this page or another client, discards the check of that axis only. Check
again then. The page
cannot see everything, so if the daemon's figures for a run differ from the
announced ones (the toolhead was somewhere else, say), it says so in a red
box while the run goes on and with the result. If the config now allows
less than was checked, the daemon refuses and nothing moves.

While it runs the page shows the daemon's progress lines (one per 10 Hz),
with **Stop the measurement** (the same as `ks abort`, below) and
the **Emergency stop**. The measurement belongs to the daemon: closing or
reloading the page, or losing the connection, does not stop it, and a
second browser or the CLI sees it too.

Each axis then gets a result card: the resonances, a plot of the measured
response with the predicted response after each shaper and the fitted
resonances marked, the table below with a text mark for the 10 % target,
the config text with a **Copy** button, and **Apply now** per shaper (the
same as `resonance apply`, with the daemon's answer shown in full). If the
latest run of an axis gave no result, the card shows its message first and,
below it, the result of an earlier run if there is one: its config text can
be copied, but it cannot be applied. After a config reload or reconnect the
card says the measurement was cleared. Nothing on the page writes your
config.

### Reading the result

```text
X: resonance 48.0 Hz, damping 0.081, peak gain 6.3
type       Hz  damping  remaining  worst ±5%    length    corner
zv       47.9     0.08       <1 %        7 %   10.5 ms  0.052 mm  <- suggested
mzv      47.8     0.08       <1 %        4 %   15.7 ms  0.079 mm
zvd      47.9     0.08       <1 %       <1 %   20.9 ms  0.105 mm
40971 samples, 0 lost, 0 FIFO overflows, alignment within 1.6 ms, scale 1.00
put this in the config (or `resonance apply` to try it until restart):
axis "x" { input-shaper "zv" frequency=47.9 damping=0.08 }   // measured, remaining vibration under 1 %, at most 7 % if the resonances are up to 5 % off
```

(From the simulator, with `--from 20 --to 70`.)

| column or line | meaning |
|---|---|
| resonance | each ringing frequency found, with its damping |
| remaining | the predicted ringing left after a corner, compared with no shaper |
| worst ±5% | the same if the real frequency is up to 5 % off |
| length, corner | how long the shaper is and how much it rounds a corner: shorter is better |
| `<- suggested` | the shortest shaper whose remaining and worst are both 10 % or less |
| "no shaper reaches the 10 % target" (flagged) | none does; the one with the smallest worst case is suggested |
| "(poorly resolved)" | a resonance the fit cannot pin down. If that makes the prediction unknown the output says so: check with a test print |

### Using it

Paste the `input-shaper` line into the `axis` block of your config. To try
it first without editing:

```sh
ks resonance apply x          # the suggested one
ks resonance apply x mzv      # or another type
```

`apply` sets the shaper now, until the daemon restarts, the config is
reloaded or the session reconnects. It is refused during a print and never
changes your config file. It uses the latest measurement of the axis: if
that one gave no result (stopped, refused), `apply` is refused rather than
using an older one; measure again. If the resonances were poorly resolved
(no figure backs the suggestion), `apply` is refused: judge the line that
`resonance last` shows and paste it yourself if you want it. If no shaper
reaches the 10 % target, `apply` sets the best one and says that it is
above the target, with its figures.

`ks resonance last` shows the results again. They are cleared when
the config is reloaded with a change, the session reconnects or the daemon
restarts: a result belongs to the machine it was measured on. After a
reload or reconnect `last` and `apply` say it was cleared; measure again.

The predicted remaining vibration is for the commanded motion; it does not
include a floor from step granularity. On the simulated plant that floor
was about 27 % of a small move's ringing at 16 microsteps (7 % at 64, 2 %
at 256), and no shaper removes it. Whether real motors show it is not
known: hardware test 310 measures it.

### Stopping it

* `ks abort` (from a second terminal) stops the shaking within
  about a second (0.75 s at most at the low end, 0.31 s at 130 Hz). The
  toolhead stays where the stop leaves it (up to about 5 mm from the start
  on the default range; the message says how far), the motors stay homed,
  there is no fault, and there is no result. If the sweep had already
  completed, the message says so and the toolhead is back at its start.
* `ks estop` stops everything at once; `recover` afterwards.
* Closing the client does **not** stop it.

Other commands you send meanwhile wait and run afterwards, from wherever
the measurement left the toolhead (`clear-queue` drops them; `estop`
cancels them). A print started while a measurement runs is refused; one
sent before the measurement began runs after it.

### If it refuses

| message contains | do |
|---|---|
| `not homed` | home the axis |
| `towards its maximum first`, `towards its minimum first` | the sweep, a stop during it and a 1 mm margin do not fit there: move by the amount the message names |
| `reaches … mm/s, above the velocity limit` | a stop early in the sweep is faster than the sweep (30.5 mm/s on the default range): start higher, with the `--from` the message names (a lower `--max-accel` does not help), or raise the axis' `max-velocity` if it is set very low |
| `axis is too short` | start higher with the `--from` the message names; if it names none, this axis cannot be measured over that range |
| `less than one microstep` | do what the message says: raise `resonance-test max-accel` (or your `--max-accel`, which it names), or lower `--to` |
| `did not answer its configuration` | the sensor is missing, unplugged or not in the board's firmware |
| `no accelerometer measures` | name the sensor in `resonance-test` |
| `may only narrow`, `may only lower` | the option goes beyond the config; change the config |
| `above its max-accel` | lower `resonance-test max-accel` |
| `this firmware image has no accelerometer` | the board's firmware cannot read the sensor |
| `bus error`, `sent nothing for 500 ms` | check the sensor's cable |
| `do not follow the motion`, `follows the motion at only` | check that the sensor is firmly fixed to what moves, and the wiring |
| `no resonance found between` | widen the range |
| `no usable response above` | check the mounting; try a higher `max-accel` |
| `check the accelerometer's range setting` | if you narrowed the range, this can simply mean the resonance is **above** it: measure the full range |
| `too many lost samples`, `cannot be lined up with the motion` | see the sample rates below |
| `an eddy probe calibration session is open` | `eddy accept` or `eddy abort` |

### Sample rates on CAN

For a sensor on a CAN toolhead use `sample-rate 1600` (the default) on a
1 Mbit/s bus, 800 on a 500 kbit/s bus: those are the rates known to fit.
Above them, expect lost samples, or samples too late to be lined up with
the motion, and a refused measurement; the message then names the rate
that fits your bus, for example "set resonance-test sample-rate to 800
(the highest rate known to fit a 500 kbit/s bus)".

### Recording an accelerometer at rest

`accel record` streams one accelerometer, named as in the config, for a
while and summarises what arrived. Nothing moves, and the motors may be
released. It is meant for checking a sensor and its link before
measuring, and for the hardware tests:

```sh
ks accel record toolhead --rate 1600 --range 16 --seconds 60 rest.csv
```

`--rate` is 800, 1600 or 3200 Hz (default 1600; the LIS2DW12 has no
3200), `--range` is 2, 4, 8 or 16 g (default 16), and `--seconds` is
above 0 and at most 120, the device's stream limit (default 10). A rate
or range the device refuses (3200 Hz on a LIS2DW12, a rate too fast for
its CAN bus, a wrong chip) is reported as refused, with the device's
reason. `abort` ends a recording early and keeps what it has. During a
print it is refused, and while it runs every move, a measurement and
`job.start` are refused. A number too big for its field is refused
naming the values allowed. If the answer is lost (the connection
dropped), the recording is still kept: `accel.data` with `id` 0 reads
the latest one.

It prints:

* the configuration: the chip and its id, rate, range, how long it ran
  and how it ended;
* the counts: samples, batches by status (`ok`, `overflow`, `bus error`,
  ...), gaps in the sample indices with the samples lost and how many of
  those the device dropped itself, the chip's FIFO overflows, refused
  batches;
* per axis: the mean and the RMS about the mean in g (the noise at
  rest), the lowest and highest raw word, and how many low bits are zero
  in every raw word (2 on a LIS2DW12, whose 14-bit words are
  left-justified);
* the sample-timing fit over the whole stream and, when there were
  overflows, over each stretch between them: device ticks per sample and
  the real rate in Hz, the reads used and those left out as late, the
  largest residual above the line, and the stated error in ticks and ms;
* each device's clock model uncertainty at the start, at the end and at
  most, the accelerometer's device first. These are the live models'
  figures, read every 50 ms during the recording;
* the alignment bound, computed as `resonance.measure` computes it from
  the final clock models once the stream has ended, so it can be
  compared with a refusal such as "bound 15.5 ms". It is the worst
  sample's fit error plus the accelerometer device's clock uncertainty at
  that sample, plus the largest clock uncertainty among the motion
  devices; the line prints the bound, those three terms in ms, and (with
  more than one stretch) the stretch that held the worst sample. A
  measurement refuses at 3 ms and names the larger term: "the timing
  fit" (the read times bend away from one line) or "the clock model of
  device X". A recording has no run, so the motion devices' term is read
  at the stop and the samples are all of the stream, not a run's window
  (the batch after a FIFO overflow, which a measurement skips, is
  counted).

With a FILE it also writes every sample and every read the fit uses as
CSV, with the columns `kind,index,tick,x,y,z,residual,late`:

| kind | index | tick | x, y, z | residual | late |
|---|---|---|---|---|---|
| `sample` | sample index from the stream's start | device tick from its stretch's fit | raw words as the chip gave them | | |
| `read` | index of the newest sample at the read | device tick of the read | | ticks above its stretch's fitted line | `1` if left out as late |

A field is empty where there is no value: `tick` of a sample and
`residual` and `late` of a read in a stretch without a fit. The
device tick rate is in the summary, so ticks convert to seconds.

## Real devices

**A device is missing at start.** If a board is unplugged, off, or has the
wrong id, the printer stays in the state `no-device` and tries again every
2 s.

**A device is lost later.** If a cable is pulled or a board resets, the
machine faults and a running print fails. The board stops by itself.
Nothing reconnects automatically: once the board is back, run
`ks reconnect`.

**`reconnect`** ends the session and brings the devices up again. Heaters
are turned off and the **motors are released, so Z may drop**. Homing,
heater targets and G-code modes are lost.

**On CAN, `reconnect`, a reload and a restart wait.** The devices on a CAN
bus do not know the session ended; they hold their node ids until their
host-loss timeout runs out (5 s by default), and the new session may not
take them before. So the printer stays in `connecting` for about that
long, and the event log says
"devices report a live host; waiting for their host-loss timeout". If
that host is really still alive (another program), the printer gives up
after the timeout plus 2 s and stays in `no-device`. With
`host-loss-timeout "off"` on a CAN device the timeout never runs out: the
printer never comes back after a reconnect, a reload or a restart until
you start it with `--force-can-reset` (or power-cycle that board). After a
restart the printer does not know which timeout the last run set: if
you have since shortened it in the config, the wait follows the new
value and can end too early; try again after the old, longer time.

**One owner per board.** `ks-printer` holds a lock on each of its
boards for as long as it runs. Another `ks-printer`, `ks-device`
or a flash on the same board is refused, with a message that names the
owner. Run all Kiseki programs as the same user, without `sudo`. A system
service without `XDG_RUNTIME_DIR` must set `KISEKI_LOCK_DIR` for every
Kiseki program.

## Reloading the config

`ks reload`, or SIGHUP, reads the config file again.

* If the file is unchanged, nothing happens.
* If it does not load, the errors are printed and the running printer is
  not touched.
* If it changed, the session ends as for `reconnect` (**motors
  released**) and the printer comes up with the new config. With a CAN
  device this takes about its host-loss timeout (5 s by default), and
  with the timeout `off` it needs `--force-can-reset`; see
  [`reconnect`](#real-devices).

A reload is refused while a print runs or is paused. Changes to
command-line options need a restart.

If the config does not load when `ks-printer` starts, the program
stays up in the state `config-error`, and `status` shows the errors.

## Access

The Unix socket can be opened only by its owner.

The TCP port listens on every address of the computer by default
(`0.0.0.0:8780`), so the printer is on the network and needs the
password or a token (below). With `--listen 127.0.0.1` it stays on this
computer: then no login is needed, but **any local user can open it and
control the printer**, so on a shared computer use `--no-listen` (the
Unix socket alone) instead.

**Which web pages may connect.** Where a login is needed, a page from
any address may connect (a host name such as `http://printer.local:8780`,
a forwarded port): the password or token is all that protects the
printer. The browser's login cookie is `SameSite=Strict`, so a page of
another site cannot use a login your browser already has, but it can
log in itself if it knows the password: a malicious site opened in a
browser on your network can reach the printer through that browser (by
DNS rebinding) and, with the default password `kiseki`, control it.
**Set your own password.** `--allow-origin ORIGIN` (repeatable)
restricts this to those origins and the printer's own addresses
(`http://<address it was reached on>:8780`); a token or password does
not lift that restriction. On a loopback port without a login a page may
connect only from the address it reaches the printer on
(`http://127.0.0.1:8780` or `http://localhost:8780`) or from an origin
named with `--allow-origin`: there nothing else stops a page of another
site, opened in a browser on the same computer, from driving the
printer.

The cookie does not tell ports apart: another web service on the
printer's host (`http://<printer-host>:8000`, say) counts as the same
site, and a page it serves can use the login of a browser that has one.
If you run untrusted web pages on the printer host, restrict the daemon
with `--allow-origin`.

### On the network: the password and API tokens

An address that is not loopback (the default `0.0.0.0:8780`, a LAN
address given with `--listen`) puts the printer on the network. There, **every request under
`/api/` and `/monitor/` needs the password or an API token**: the
WebSocket, uploads, the Monitor tab's feed, the login paths excepted.
Without one the daemon answers `401` and nothing else: no connection, no
upload, no state, **no emergency stop**. The web pages' own files (which
hold no printer data) are served without one, so a browser can show the
login form.

**The password** is set in the printer config, and is `kiseki` until you
set your own:

```kdl
machine {
    password "my own password"     // default "kiseki"
    // password #false             // no password: API tokens only
}
```

A password may not be empty, start or end with a space, tab or line
break, or be 64 hex characters (that is a token's shape: clients would
send it unhashed). It follows the config: `ks reload`, SIGHUP or the
API's `config.reload` apply a new one, and **a changed or removed
password closes every connection that was opened with the old one**. A
reload of a config that does not load keeps the password it had.

**A config that does not load when the daemon starts gives the default
password `kiseki`**, whatever that config sets: your own password, or
`password #false`, takes effect only once the config loads (fix it, then
`ks reload` or SIGHUP). This is deliberate: a typo in the config must not
lock you out of a printer you reach over the network, and the daemon
stays up so you can fix it from the web page. The price is that, until
the config loads, anyone on the network who knows the default password
can use the printer; if that matters, fix the config at once or stop the
daemon. The daemon says so on its stderr and in the log:

```text
the printer config did not load, so the default password "kiseki" opens 0.0.0.0:8780 (a password the config sets, or `password #false`, takes effect only once it loads): fix the config and reload
```

While the default password is in use on a port that needs a login
because the config sets none, the daemon starts but warns, on its stderr
and in the log (again when a reload brings the default back):

```text
the default password "kiseki" opens 0.0.0.0:8780: set your own with `machine { password "..." }` in the printer config
```

An update to a version with the password also opens a daemon that
already ran on the network with tokens only to `kiseki`, until you set
your own password or `password #false`.

The password never travels as typed: every client (the web page, `ks`,
`ks-fw`, `ks-moonraker`) sends lowercase hex of
SHA-256(`kiseki-password:` + password) instead, 64 hex characters, the
shape of a token, and the daemon accepts that as one more token named
`(password)`. Whatever you enter in a client is taken as a token when it is
exactly 64 hex characters, in either case, and as the password otherwise
(spaces, tabs and line breaks around it are dropped; other characters,
Unicode spaces included, are part of the password).

**Wrong guesses are slowed down.** After 10 wrong tokens or passwords in
quick succession (from any address, counted together), the daemon
answers each further wrong one only after about a second, so a password
cannot be guessed quickly over the network. A right one is never slowed.
While 8 wrong attempts wait for their answer, any further request with a
token or password gets `429 Too Many Requests` at once without being
checked (a right one too, so a guessing attack in progress can keep you
out for a while); the Unix socket and connections already open are not
affected. After about 10 s without wrong attempts everything answers at
once again. A request with no token or password at all is never slowed.

With `password #false` and no token, the daemon **refuses to start** on
such an address, the default included:

```text
ks-printer: listen on 0.0.0.0:8780: an API token or password is required here: no API tokens in .../tokens and the password is off (`machine { password #false }`): create a token with `ks-printer token add --config CONFIG NAME`, or set a password, or listen on this machine only with --listen 127.0.0.1
```

**API tokens** are for a device or person that should be removable alone
(the password opens the printer to everyone who knows it). Make one token
per device or person:

```sh
ks-printer token add --config printer.kdl laptop    # prints the token once
ks-printer token list --config printer.kdl          # names only
ks-printer token remove --config printer.kdl laptop
```

The tokens are in `state/<printer>/tokens` in the data directory (`--data`,
default `$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else
`~/.local/share/kiseki`; `<printer>` is the config file's name), one `NAME TOKEN` per line, mode
0600. The commands work whether or not the daemon runs, and take a lock,
so two `token` commands at the same moment cannot lose one of them. A
token is exactly 64 hex characters, what `token add` prints; a name has
1 to 64 of `A-Z a-z 0-9 . _ -` and may not look like a token (64 hex
characters, so a reversed `TOKEN NAME` line is refused instead of putting
a secret in the log). A file that the group or others may read is
refused, and then no token works until you run `chmod 600` on it. A file
that no longer parses (an editor half-way through writing it, say) keeps
the tokens last read: only a wrong mode stops every token. `token add`
shows the token only once; if you lose it, remove it and add a new one.

A running daemon reads the file again within a second of a change, and at
SIGHUP. A new token works at once. **Removing a token closes every
connection that was opened with it**, and the browsers that hold it see
the login form again.

Using the password or a token:

* **A browser** opens `http://<printer>:8780/`, gets the login form and
  enters the password or pastes a token (the page hashes a password
  before it sends it). The browser keeps the result as a cookie (`HttpOnly`,
  `SameSite=Strict`, one year; its name includes the port, so two daemons
  on one host do not log each other out) and sends it with every request;
  the page itself never holds it. "Log out" in the bar forgets it in that
  browser only. The form is one field, "Enter token or password (default
  'kiseki'):", and a "Connect" button. While it is shown the page cannot
  stop the printer: use the power switch, or `ks estop` on the printer
  host. A login in
  another tab of the same browser is noticed at once (and within 30 s
  in any case).
* **Other clients** send `Authorization: Bearer TOKEN` with every request,
  the WebSocket handshake included; for the password, TOKEN is its hash:

  ```sh
  TOKEN=$(printf '%s' "kiseki-password:my own password" | sha256sum | cut -d' ' -f1)
  curl -H "Authorization: Bearer $TOKEN" -T part.gcode http://printer:8780/api/files/part.gcode
  ```

* `ks` uses the Unix socket, which never needs a login, for every
  command but `upload` and `monitor`, which use the TCP port. Both take
  `--token TOKEN|PASSWORD`, or read the environment variable
  `KISEKI_TOKEN` when `--token` is not given (`--token` wins); so do
  `ks-fw build --printer` and `ks-moonraker` (`--daemon-token`). With
  neither, `ks upload`, `ks monitor` and `ks-moonraker` send the default
  password `kiseki`, so on the printer host they work with a daemon that
  keeps it. A password is hashed before it is sent:

  ```sh
  read -rs KISEKI_TOKEN && export KISEKI_TOKEN    # type it, not shown
  ks upload part.gcode --http printer:8780
  ks monitor --url printer:8780
  ```

  A flag is visible to other users of the computer in the process list;
  `KISEKI_TOKEN` is not, so prefer it. An empty `--token ""` sends
  nothing, even with `KISEKI_TOKEN` set.

`--require-token` asks for the password or a token on a loopback port
too, for a daemon behind a reverse proxy on the same host.

`--disable-web-auth` does the opposite: no request needs a login on any
address, so anyone who can reach the port controls the printer. With it
the listen address stays `127.0.0.1:8780` (this computer) unless you
give `--listen`: `--listen 0.0.0.0` puts it on the network for anyone.
The page may come from any origin too, whatever
`--allow-origin` says; that also means a page of another site, opened in
a browser on the same network, could drive the printer. The daemon
prints a warning at start. Use it only on a network where every device
and every browser is trusted.

**What the password and a token protect against.** The daemon is meant
for a trusted home or workshop network. They stop accidents and casual
access: a page or script aimed at the wrong printer, someone else on the
network opening the printer's address. The default password `kiseki`
stops only the first of these: set your own. **There is no TLS**: the
token, the password's hash and everything else travel in clear text, so
anyone who can watch the network traffic can read and reuse them. The
hash does not protect the password either: it is one unsalted SHA-256,
so a password taken from the traffic is found by trying likely
passwords at great speed on any computer. **Never use a password here
that you use anywhere else.** Where that matters, keep the
daemon on loopback (`--listen 127.0.0.1`) and reach it through `ssh -L 8780:127.0.0.1:8780
printer-host`, or through a TLS reverse proxy on the printer host with
`--require-token`.

The log notes each login (`token laptop logged in from 192.168.1.30`;
`token (password) ...` for the password) and, at most once a minute,
refused requests; it never shows a token or the password. A token
file that stops being accepted while the daemon runs (a wrong mode, a
file that no longer parses) is also written to the daemon's stderr, so
`journalctl --user -u kiseki` shows it even while every browser is
logged out.

## Scripting

The API is one JSON message per line on the Unix socket. Each answer
carries the `id` of its request.

```sh
echo '{"id":1,"method":"state.get"}' | nc -U "$XDG_RUNTIME_DIR/kiseki.sock"
```

```text
{"type":"hello","api":0,"daemon":"0.1.0","printer":"ender3-skr-mini-test-fixture","instance":"...","methods":[...]}
> {"id":1,"method":"gcode.run","params":{"line":"M114"}}
{"id":1,"result":{"output":["X:50.0000 Y:50.0000 Z:3.9991 E:0.0000"],"machine":"ready (motors enabled)"},"seq":412}
> {"id":2,"method":"subscribe","params":{"topics":["event"]}}
```

The published state is also a set of named objects: one per configured
thing (`heaters.bed`, `fans.part`, `toolheads.t0`) and a few singletons
(`daemon`, `machine`, `motion`, `toolhead` for the active toolhead, `job`,
...). `objects.list` lists them, `objects.schema` describes every field
with its type, unit and class, and `objects.get` reads a selection: an
object id with `null` for every field or a list of field paths.
`objects.subscribe` answers with the selection's values and then sends
only what changed, on the `objects` topic (at most every 0.25 s, or
`min_interval_s`; diagnostic figures such as clock samples never cause a
message by themselves):

```text
> {"id":3,"method":"objects.subscribe","params":{"select":{"heaters.bed":["temp","target"],"toolhead":["live_position"]}}}
{"id":3,"result":{"seq":413,"generation":1,"objects":{"heaters.bed":{"target":0.0,"temp":22.0},"toolhead":{"live_position":{"x":50.0,"y":50.0,"z":3.9991}}}},"seq":413}
{"topic":"objects","data":{"seq":415,"generation":1,"changed":{"heaters.bed":{"temp":22.4}},"added":[],"removed":[]}}
```

Every answer carries `seq`, the state it was given in. A new `generation`
means a reloaded config changed the set of objects (`added`, `removed`).

`ks model get` and `ks model watch` do the same from the
shell, one JSON document per line for `watch`:

```sh
# The first line is the snapshot (it has `.objects`, no `.changed`), so:
ks model watch heaters.bed:temp,target | jq -c '.changed // .objects'
```

Besides `gcode.run`, a few typed methods do what the control page's
buttons do, without the console's parsing or its shared `G90`/`G91` state:

| method | params | does |
|---|---|---|
| `machine.jog` | `x`, `y`, `z`, `e` (mm, relative), `speed` (mm/s) | one move in machine coordinates; homed axes, inside the limits, E only when hot; refused during a job |
| `heater.set_target` | `heater`, `target` (°C) | as `SET_HEATER_TEMPERATURE`, at once, also while a console command, a macro or a job runs (an action: not queued behind them); above `max-target` refused; while a job prints or a command runs, taking the hotend from at or above its `min-extrude-temp` to below is refused (`machine.abort` ends the command; pause or cancel the job first); a raise still waiting (behind a homing, say) when a `machine.abort`, `job.cancel` or `heater.off_all` is accepted is answered `cancelled`, and any request still waiting when an `estop`, `machine.recover`, `session.reconnect` or `config.reload` comes is too. A raise sent while a cancelled job is still ending is set and then turned off by the cancel. Waits only while a homing, probing, Z tilt, bed mesh or eddy sweep runs |
| `heater.off_all` | none | as `TURN_OFF_HEATERS`, only while the printer is idle (no job, nothing running, no eddy calibration session, not faulted): refused otherwise. Queued, so heater changes queued before it run first. Should it find the printer not idle when its turn comes (a command queued before it opened an eddy calibration session), the machine is faulted, which turns every heater off. Not a safety stop: that is `estop` |
| `fan.set` | `fan`, `duty` (0 to 1) | as `SET_FAN`, at once as `heater.set_target`; a fan with a `with-motors` or `cool` rule is refused, and so is the fan a `heater.calibrate` records with |

```text
> {"id":4,"method":"machine.jog","params":{"z":-0.1}}
{"id":4,"result":{"output":[],"machine":"ready (motors enabled)"},"seq":431}
```

A G-code file of the directory downloads with
`GET /api/files/NAME` on the TCP port (with the token where one is
required):

```sh
curl -H "Authorization: Bearer $TOKEN" -OJ http://127.0.0.1:8780/api/files/benchy.gcode
```

The control page, the calibration page, `ks` and
`ks-printer run` read these objects. `state.get` still answers the
whole state document at once; there is no `state` topic any more
(subscribing to it is refused as an unknown topic): follow the objects
instead.

The API is not stable yet (`"api":0`). The message types are defined in
`crates/kiseki-api`.

## Not built yet

* Pause does not park, retract or lift the toolhead.
* A job cannot be resumed after a fault or a power loss.
* There is no filament change and no support for more than one tool.
* The bed mesh has no rapid eddy scan, and the probe has no temperature
  compensation.
* The [accelerometer measurement](#measuring-resonances) works on the
  simulator only. Until then use the test prints: the [ringing tower](09-macros.md#ringing-tower)
  for input shaping and `PA_TOWER` for pressure advance.
