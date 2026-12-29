# 10. The ks tool

`ks` is a command-line client for a running daemon. Almost everything it
does can also be done from the [web interface](07-web-interface.md),
which is the usual way to use Kiseki. Use `ks` in scripts, over ssh, and to
look into a problem.

This chapter has examples of the common tasks, then the interactive console,
and a [list of every command](#commands). It assumes a running daemon
([Running Kiseki](06-running-kiseki.md)).

## Using it

```sh
ks status              # state, boards, temperatures, position
ks home                # home every axis
ks gcode G1 X50 Y50 F6000
ks temps
ks estop               # the emergency stop
```

`ks` runs on the printer's computer, as the user that runs the daemon. It
connects through the daemon's Unix socket and needs no password.
`ks --socket SOCK` names another socket. From another computer, use ssh.

`ks status` shows each board's *image id*, which identifies the firmware it
runs: it is the `image id:` line that `ks-fw build` prints. A simulated
board has none.

When the daemon refuses something, the error says what to do:

```text
error: state: gcode.run: an emergency stop is latched; machine.recover first
```

## Printing

A print starts from a file in the `files/` folder of the
[data directory](14d-installer.md#the-data-directory). Every printer that
uses the same data directory shares that folder. Put files there with
`ks upload`, or with `cp`:

```sh
ks upload part.gcode
ks print part.gcode
```

`ks print` follows the job and shows its progress. Interrupting `ks`
leaves the job running; `--no-wait` returns as soon as the job starts.

* A file name ends in `.gcode`, `.gco` or `.g`, contains no directory and
  does not start with a dot. A file can be at most 256 MiB.
* The daemon refuses to replace or delete the file of its running job.
  Another daemon that uses the same data directory does not know that
  job: if it replaces or deletes the file, the running job keeps reading
  what it opened.

`ks pause`, `ks resume` and `ks cancel` control the job.
[Print jobs](06-running-kiseki.md#print-jobs) says exactly what they do.

To upload from another computer, name the printer and give the
[password or a token](06-running-kiseki.md#api-tokens):

```sh
read -rs KISEKI_TOKEN && export KISEKI_TOKEN
ks upload --http <printer>:8780 part.gcode
```

### Excluding an object

If the slicer labelled the objects in the file, you can cancel one object
while the rest of the plate prints.
[Supported G-code](14b-supported-gcode.md) describes the slicer settings
and what the printer does.

```sh
ks objects          # name, [excluded], [current], centre
ks exclude NAME
```

Both work while the job runs or is paused. The web interface has an
**Objects** panel for the same thing
([The Dashboard](07-web-interface.md#the-dashboard)), and the console
accepts `EXCLUDE_OBJECT NAME=<name>`.

`exclude` takes the rest of the line as the name, so a name with spaces
needs no quotes; one pair of single quotes around it is removed. It
accepts an exact name, a name that differs only in case, or a prefix that
matches exactly one object. An unknown or ambiguous name is refused with
the list of objects or of matches.

An exclusion belongs to its job. If the print ends and another starts
between listing the objects and excluding one, the request is refused
with "the job has changed" and nothing is excluded. Exclusions are lost
when the daemon restarts.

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

A line that starts with one of the `ks` command words runs that command.
Anything else is G-code. `help` lists the commands, and `help CMD` or
`CMD --help` shows one command's options. `sleep S` waits S seconds.
`quit` or Ctrl-D leaves; leaving changes nothing on the printer.

The console splits a line on white space and has no quoting, so a heater
or fan whose name contains a space cannot be named there. Give them names
without spaces.

Events from the printer, such as state changes, warnings, faults and
progress, are printed as they arrive, above the line you are typing.

While a line runs, Ctrl-C sends `abort`. You can go on typing, and what
you type next is handled as follows:

| command | while another line runs |
|---|---|
| `estop`, `M112`, `abort` | Sent at once, and never held. |
| `skip-dwell`, `clear-queue`, `pause`, `resume`, `cancel` | Sent at once. |
| `heater set`, `heater off`, `fan set`, `speed`, `flow` | Sent at once, and the console waits for the answer. |
| anything else, G-code included | Waits until the running line has ended. |

The heater, fan, speed and flow commands act at once while a macro or a
print runs. During homing or probing they are held until that operation
ends, and the command shows nothing until then.

The console also reads from a pipe or a file. It then runs the lines in
order, prints no prompt, and stops at the first failure with exit code 1:

```sh
printf 'enable\nhome\nG1 X10 F6000\nM114\nendstops\n' | ks console
```

### What the console accepts during a print

While a print runs or is paused, every console, the web interface's
included, and `ks gcode` accept only these lines:

| line | effect |
|---|---|
| `M112` | The emergency stop. |
| `M104 S..`, `M140 S..`, `SET_HEATER_TEMPERATURE ...` | The heater target changes at once. |
| `M106 S..`, `M107`, `SET_FAN_SPEED ...` | The fan changes at once. |
| `M220 S..`, `M221 S..` | The speed and flow factors change from the next move the printer plans. Motion already queued keeps the old value: about 2 s of it, or, when the moves are long and slow, the next few moves, which can be tens of seconds. |
| `SET_GCODE_OFFSET ...`, `GET_GCODE_OFFSET` | The live offset. The job's next move applies it. `MOVE=1` is refused. |
| `EXCLUDE_OBJECT NAME=..`, `EXCLUDE_OBJECT` | Cancel one labelled object, or list the objects. |
| `TURN_OFF_HEATERS` | Only while paused. |
| `SET_LED ...` | As from a file. |
| a plugin's command that says it does not move the printer | As the plugin's description says. |
| `M105`, `M114` | Report the temperatures and the position. |

Everything else is refused, including moves, homing, `G92`, `M84` and the
heat waits. The commands `home`, `enable`, `disable`, `recover` and
`reload` are refused as well. The `ks` commands `heater set`, `heater
off`, `fan set`, `speed`, `flow` and `offset` work during a print.

Some things to know about these changes:

* While printing, a hotend target below `min-extrude-temp` is refused.
  While paused you may cool the hotend, but heat it again before you
  resume, or the print fails at its next extruding move.
* If the file is waiting in its own `M109` or `M190`, your `M104` or
  `M140` changes what it waits for. Turning the heater off during that
  wait fails the print.
* `M221` accepts 1 to 1000 %. Check the number before you send it.
* Every print starts at 100 % speed and flow and puts both back to 100 %
  when it ends, however it ends. A factor set before the print does not
  carry into it, nor does one set while it finishes its last moves.

### Keys

| key | does |
|---|---|
| Left, Right, Ctrl-B, Ctrl-F | move by a character |
| Ctrl-Left, Ctrl-Right, Alt-B, Alt-F | move by a word |
| Home, End, Ctrl-A, Ctrl-E | go to the start or end of the line |
| Backspace, Delete | delete a character |
| Ctrl-K, Ctrl-U | delete to the end or to the start of the line; Ctrl-Y puts it back |
| Ctrl-W, Alt-D | delete the word before or after the cursor |
| Up, Down, Ctrl-P, Ctrl-N | history |
| Ctrl-R | search the history backwards; Enter puts the match on the line, Esc cancels |
| Tab | complete the command word, or a local path after `upload` and `batch` |
| Ctrl-L | redraw |
| Ctrl-C | abort the running line; at the prompt, clear the line |
| Ctrl-D | on an empty line, leave |

The last 1000 lines are kept in `$XDG_STATE_HOME/kiseki/history`, by
default `~/.local/state/kiseki/history`. A leading `~` in a local file
name is your home directory. Colours are off when `NO_COLOR` is set.

## Scripting

`ks` returns when a command has finished, and its [exit code](#exit-codes)
says how it went. The console also reads a pipe, as shown above, and
`ks batch FILE` runs a file of lines.

`ks model get` prints the printer's state as JSON, or a part of it.
`ks model watch` prints one JSON document per change, and the first is the
snapshot:

```sh
ks model get heaters.bed
# The snapshot has `.objects` and no `.changed`, so:
ks model watch heaters.bed:temp,target | jq -c '.changed // .objects'
```

`ks model list` names every object. [The API](14g-api.md) describes the
interface below `ks`, for programs of your own.

## The monitor

The daemon keeps live statistics of the printer: the motion, the queues
on each device, the links and the clocks. It serves them on its TCP port,
to the web interface's **Monitor** tab
([The Monitor tab](07-web-interface.md#the-monitor-tab)) and to `ks
monitor` in a terminal. Telemetry is on by default. `--no-telemetry`
turns it off, and a daemon started with `--no-listen` has no port to
serve it on.

A [one-shot command](14c-other-command-line-tools.md#one-shot-commands)
serves the same feed when you give it `--telemetry` and
`--listen ADDR:PORT`:

```sh
ks-printer run --config configs/printers/trident-manta-ebb36.kdl --sim --sim-pace 1 \
    --telemetry --listen 127.0.0.1:8780 data/test-data/test-print.gcode
ks monitor            # in a second terminal
```

| command | does |
|---|---|
| `ks monitor` | A full-screen view of the daemon at `127.0.0.1:8780`: on a terminal it starts `ks-tui` on its Monitor tab ([The terminal interface](08-terminal-interface.md#the-monitor-tab)). |
| `ks monitor --url HOST:PORT` | Another daemon, or a replay. The full-screen view then says on every panel that the feed is not the printer in the top bar, or that it is a recording. |
| `ks monitor --token TOKEN\|PASSWORD` | Log in to a daemon that needs it. Without `--token`, `KISEKI_TOKEN` is used, else the default password. Either is sent to the `--url` host in clear. `ks-tui` gets the token in its environment, not on its command line. |
| `ks monitor --plain` | One line of text per second instead of the full-screen view (also what it does when not on a terminal). |
| `ks monitor --record FILE` | Also record the feed to FILE, gzipped when the name ends in `.gz`. |

The feed has no TLS. Across a network, use an SSH tunnel
([Access](06-running-kiseki.md#access)).

The full-screen view is `ks-tui`, installed beside `ks`. When `ks-tui`
is missing or of another version, or when there is no session socket
for it (`XDG_RUNTIME_DIR` unset and no `ks --socket`), `ks monitor` on a
terminal says why in one line and shows the `--plain` summary instead.

Its keys are the Monitor tab's: Space pauses, `[` and `]` narrow and
widen the window, Up and Down pick the device, `q` quits. The keys of
the older built-in view do not act there: `p` (use Space), `+` and `-`
(use `]` and `[`), Tab and `d` (use Up and Down), Esc (use `q`).

[`ks-printer replay`](14c-other-command-line-tools.md#playing-back-a-recording)
plays a recording back.

## Commands

`ks [--socket SOCK] COMMAND ...`. Every command is also a word of the
console. `ks --help` lists them, and `ks COMMAND --help` describes one.

**State**

| command | does |
|---|---|
| `status [--verbose]` | The state of the printer: devices, position, heaters, sensors, fans, LEDs and the job. |
| `temps [--verbose]` | The heaters and temperature sensors only. |
| `endstops` | Reads every endstop now. |
| `log [--after SEQ] [--limit N]` | The event log, oldest first: the last 500 events, fewer when their messages are long. A message over 4 KiB is cut. |
| `model list` | Every object of the state ([Scripting](#scripting)), with its kind. |
| `model get [SELECT]...` | Objects as JSON. `SELECT` is an id (`heaters.bed`) or an id with field paths (`toolhead:live_position,homed`); with none, every object. |
| `model watch [--count N] [SELECT]...` | The selection's values, then one line of JSON per change, until interrupted or after N changes. Not in the console. |

`--verbose` adds diagnostics: heater duty, motor positions in microsteps,
the bed mesh correction at the toolhead, and each device's clock and link
counters.

**Motion**

| command | does |
|---|---|
| `enable`, `disable` | Enable or release the motors (`M17`, `M84`). |
| `home [AXIS]...` | Home the axes named, `x`, `y` or `z`, or all of them (`G28`). `home z --tap` homes Z by touching the bed with the nozzle. |
| `gcode LINE...` | Run one console line. Returns when its motion has ended. |
| `batch FILE\|- [--stats]` | Run a file's lines as console G-code, with lookahead across them and no job. Stops at the first failure. At most 1 MiB; for a larger file use `upload` and `print`. `-` reads standard input, not in the console. |
| `force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]` | A relative move without limits, homed or not. The axes moved become unhomed. |
| `force-move stepper=NAME distance=MM [speed=MM/S]` | Move one motor by itself, at most 5 mm where its axis has several. Its axis becomes unhomed. |
| `offset [z+MM\|z-MM ...]`, `offset [z=MM ...]` | Adjust or set the live G-code offset; x, y and z all work. With no argument, show it. Works while a print runs. |

**Printing**

| command | does |
|---|---|
| `files` | List the G-code files. |
| `upload LOCAL [NAME] [--http ADDR:PORT] [--token TOKEN\|PASSWORD]` | Copy a local file to the data directory, over the TCP port (default `127.0.0.1:8780`). |
| `delete NAME` | Delete a G-code file. |
| `print NAME [--no-wait]` | Print a file and follow the job to its end. Interrupting `ks` leaves the job running. From the console it never follows. |
| `print --run MACRO [KEY=VALUE]...` | Run one macro call as a job ([Macros](12-macros.md)). |
| `pause`, `resume`, `cancel` | Control the job. |
| `objects`, `exclude NAME` | List the running print's labelled objects, and cancel one ([Excluding an object](#excluding-an-object)). |

**Heaters, fans and factors**

| command | does |
|---|---|
| `heater set NAME TARGET`, `heater off NAME` | Set one heater's target in °C now, as `SET_HEATER_TEMPERATURE`; `off` is target 0. A target above the heater's `max-target` is refused. Works while a macro or a print runs. |
| `heater calibrate HEATER TARGET [FAN]` | Measure a heater's model, save it and use it ([Calibration](11-calibration.md#heaters)). |
| `heater calibrate HEATER TARGET --pid` | Measure a heater's PID gains, save them and use them ([PID instead of a model](11-calibration.md#pid-instead-of-a-model)). |
| `heater apply HEATER [--aggressive]` | Save and use the standard, or the more aggressive, gains of the heater's last PID calibration. |
| `fan set NAME DUTY` | Set a fan's duty now, `0` to `1` or `N%` (`fan set part 40%`). A fan driven by a rule (`with-motors`, `cool`) is refused. |
| `speed [PCT]`, `flow [PCT]` | Show the speed or flow factor in percent; with a number, set it, as `M220` and `M221`. |

`speed` and `flow` take 1 to 1000, as `120` or `120%`. A bare number is
percent, so a ratio such as `speed 1.2` would slow the print to a crawl:
a bare value below 10 is refused with a hint, and `speed 1.2%` means
1.2 %. Both factors are reset to 100 at the start and end of every job.

**Calibration**

| command | does |
|---|---|
| `mesh [show\|calibrate\|clear]` | Show, measure or clear the bed mesh ([Z tilt and bed mesh](11-calibration.md#z-tilt-and-bed-mesh)). |
| `probe-at X Y [--method tap]` | Measure the bed with the nozzle at X, Y; with `--method tap` by touching it there ([Homing Z by tap](13a-eddy-probe.md#homing-z-by-tap)). |
| `eddy status\|start\|accept\|abort` | The eddy probe and its calibration ([Calibrating the eddy probe](13a-eddy-probe.md#calibrating-the-eddy-probe)). |
| `eddy sensitivity\|apply-sensitivity` | Measure which `sensitivity` of the tap fits the coil, and save it ([The tap's sensitivity](13a-eddy-probe.md#the-taps-sensitivity)). |
| `eddy apply-offset` | Save the live Z offset in the tap's `adjust` ([Saving the Z offset](13a-eddy-probe.md#saving-the-z-offset)). |
| `resonance check\|measure X\|Y`, `resonance last [X\|Y]`, `resonance save X\|Y FILE`, `resonance apply X\|Y [SHAPER]` | Measure resonances and apply a shaper ([Measuring resonances](13e-accelerometer.md#measuring-resonances)). |
| `accel record NAME [--rate HZ] [--range G] [--seconds S] [FILE]` | Record an accelerometer at rest; nothing moves. |

**Stopping and recovering**

| command | does |
|---|---|
| `estop` | Emergency stop. |
| `abort` | End the running console command. |
| `skip-dwell` | End the `G4` being waited out now. |
| `clear-queue` | Drop every command that is waiting. |
| `recover` | Recover from a fault or an emergency stop. Homing is lost. |
| `reload` | Read the config file again. |
| `reconnect` | End the session and bring the boards up again. |

**Interactive**

| command | does |
|---|---|
| `console` | An interactive session with line editing ([The console](#the-console)). |
| `tui` | A full-screen session: starts `ks-tui` ([The terminal interface](08-terminal-interface.md)). |
| `monitor` | The live statistics of the printer ([The monitor](#the-monitor)). |

### Exit codes

| code | meaning |
|---|---|
| 0 | Done. |
| 1 | The printer answered with an error: a refusal, a failed line, a fault or a failed job. |
| 2 | The job that `ks print` followed was cancelled. |
| 3 | No `ks-printer` on the socket, or the connection was lost. |
| 64 | Usage error. |
| 130 | A signal ended the console or the TUI. |
