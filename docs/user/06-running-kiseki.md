# 6. Running Kiseki

This chapter explains how to run a printer from day to day: how to start
the Kiseki daemon, how to talk to it with the `ks` command, how to print,
home and recover from a fault, and who may control the printer. It
assumes that you have a printer config
([Printer configuration](03-printer-configuration.md)) and, for a real
printer, boards with Kiseki's firmware on them ([Flashing](05-flashing.md)).
You can follow all of it on the simulator first.

## The daemon and its clients

The normal way to run a printer is to start `ks-printer serve` and leave
it running. This program is the *daemon*. It owns the printer's boards,
keeps the printer's state, runs one print job at a time, and takes
commands from any number of *clients*.

The clients are:

* `ks`, the command-line client. Each `ks` command sends one request and
  prints the answer. `ks console` is an interactive session on the same
  commands, and also takes G-code.
* The web interface, which the daemon serves to a browser on its TCP
  port: a dashboard of panels, file upload, calibration and live charts.
  [The web interface](07-web-interface.md) describes it.
* `ks-tui`, a full-screen front end for a terminal, started with `ks tui`.
  [The terminal interface](08-terminal-interface.md) describes it.
* Your own programs, through the API ([Scripting](#scripting)).

All clients see the same printer. A command from one is seen by the
others, and they share one G-code interpreter: `G90` and `G91`, the feed
rate and the E position are the same for every client.

The daemon listens on a Unix socket, which only its own user can open,
and on a TCP port, by default `127.0.0.1:8780`. `ks` uses the socket. The
web interface uses the TCP port, and so do `ks upload` and `ks monitor`.
[Access](#access) explains who may connect.

`ks-printer` can also run a single command and exit, without the daemon:
check a config, run a file of G-code, print a file. Those one-shot
commands are in [Other commands](10-other-commands.md).

## States

The daemon reports the printer in one of these states. `ks status` shows
it on its first line, and the web interface and `ks-tui` show it in their
top bar.

| state | meaning |
|---|---|
| `config-error` | The config does not load. The daemon stays up so that you can see the errors (`ks status`) and fix them, then `ks reload`. |
| `no-device` | The config loaded, but a board is missing, off or does not answer. The daemon tries again every 2 s. |
| `connecting` | The daemon is bringing the boards up: identifying them, setting up the drivers and synchronising the clocks. |
| `idle` | The printer is up and no job runs. Console commands and G-code are accepted. |
| `printing` | A job is running, pausing or cancelling. |
| `paused` | A job is paused. |
| `faulted` | A fault stopped the printer. Only `recover` and `reconnect` bring it back. |
| `shutdown` | The daemon is shutting down. |

While the printer is `idle`, `ks status` also shows the machine's own
state: `configured` when the motors are released, `ready (motors
enabled)` when they are enabled. The motors are never enabled
automatically. Send `enable` (or `M17`) before you move from the console.
A print job enables them itself.

## Faults and the emergency stop

A *fault* is anything that leaves the printer in a state Kiseki cannot
vouch for: a board that reports an error, a link that fails, a board that
stops answering, a heater that leaves its limits, a move that does not
end where it should. On a fault the daemon turns every heater off and
halts every board. The motors stay enabled, so that Z keeps holding. The
axes lose their homing, and every waiting command is dropped. A running
print fails.

Nothing recovers by itself. While the printer is faulted, motion and
heater commands are refused. Find and fix the cause, then send `ks
recover` (or `M999`). `recover` clears the faults, synchronises the
clocks again and brings the printer back to `idle`, with every axis
unhomed. When a link was lost, `recover` is not enough; use `ks
reconnect` once the board is back ([Real devices](#real-devices)).

A printer left faulted releases its motors after `faulted-release-timeout`
in the `machine` node, 600 s by default. A `recover` before then cancels
the release.

The *emergency stop* is a fault you cause on purpose. It turns every
heater off and halts every board at once, without waiting for anything
queued, and cancels every waiting command. It is *latched*: it survives a
restart of `ks-printer`, and only a `recover` sent after the stop clears
it. `M999` does not clear it, so a G-code file cannot undo a stop. You can
send it from every client:

* `ks estop`, on the computer that runs the daemon;
* the **STOP** button of the web interface
  ([The emergency stop](07-web-interface.md#the-emergency-stop));
* Ctrl-\ pressed twice in `ks-tui`
  ([The emergency stop](08-terminal-interface.md#the-emergency-stop));
* the signal SIGUSR1 to `ks-printer`, which works even when no client
  can connect.

### Three ways to stop

Three commands stop something. They differ in what they stop and in the
state they leave.

| command | stops | afterwards |
|---|---|---|
| `abort` | The console command that is running: a move, homing, probing, a heat wait, a dwell. Refused during a print. | An aborted move or homing faults the printer, so `recover` is needed. An aborted resonance measurement does not fault. An aborted heat wait sets the targets to 0. Commands that were waiting still run. |
| `cancel` | The print job. | Motion stops along the path once the move under way has finished. Heaters and fans are turned off; the motors stay enabled and the axes homed. |
| `estop` | Everything, at once. | Every heater is off and every board halted. Waiting commands are cancelled. The motors stay enabled until `faulted-release-timeout`. Only `recover` clears it. |

## Starting

Start the daemon with the printer config:

```sh
ks-printer serve --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim   # simulated boards
ks-printer serve --config configs/printers/ender3-skr-mini-eddy.kdl                 # real boards
```

```text
Kiseki Printer 0.1
Using config: configs/printers/ender3-skr-mini-test-fixture.kdl
sim: virtual time, paced at 1x real time

Printer `ender3-skr-mini-test-fixture`
Print files in /home/you/.local/share/kiseki/files
      api: /run/user/1000/kiseki.sock (mode 0600)
      api: ws://127.0.0.1:8780/api/ws
telemetry: http://127.0.0.1:8780/#/monitor
  web app: http://127.0.0.1:8780/
```

Warnings about the config come first, each as `file:line:col: warning:
...`. Notices follow the addresses: whether a login is needed, and that
the web pages are not built when they are not. On a terminal the labels,
paths and the config are bold, notices yellow and failures red. Piped, or
with `NO_COLOR` set, the same lines are plain.

A release package includes the web pages. In a source checkout, build
them once before the daemon can serve them:

```sh
(cd web && npm ci && npm run build)
```

The daemon finds them in `web/dist` beside its program or a few
directories above it, then in the source tree it was built from.
`--static DIR` names another directory.

### Running as a service

To run the daemon as a systemd user service, adapt the unit in
`docs/user/examples/kiseki.service`. An install from a release package
([Installing from a release package](01-getting-started.md#installing-from-a-release-package))
offers to write one for you, `~/.config/systemd/user/kiseki.service`. It
runs `ks-printer serve` with `KISEKI_CONFIG` set to
`~/.config/kiseki/printer.kdl` and `KISEKI_DATA` set to the data
directory.

The installer writes the unit only when there is none. An upgrade keeps
an existing unit as it is, with your changes; remove it to have the next
install write a new one. When the printer config is missing, the
installer creates it empty, and then enables the unit without starting
it. Configure your printer in that file, check it with `ks-printer
check`, then start the service:

```sh
systemctl --user start kiseki
```

Until then, the enabled unit still starts at the next login or boot and
waits with the error "no printer is configured yet". The daemon needs
access to the serial devices (the group `dialout` or `uucp`), and
`loginctl enable-linger $USER` starts it without a login.

A unit from an install older than the program name `ks-printer` is
called `kiseki-printer.service` and starts `kiseki-printer`, which no
longer exists. Replace it:

```sh
systemctl --user disable --now kiseki-printer.service
rm ~/.config/systemd/user/kiseki-printer.service
cp docs/user/examples/kiseki.service ~/.config/systemd/user/   # then adapt it
systemctl --user daemon-reload
systemctl --user enable --now kiseki.service
```

### Which printer config

Every program that needs a printer config (`ks-printer`, `ks-fw` with a
printer config, `ks-device tick-bench` for the recorded profiles) looks
for it in this order:

1. `--config FILE`;
2. `$KISEKI_CONFIG`;
3. `$XDG_CONFIG_HOME/kiseki/printer.kdl`, or
   `~/.config/kiseki/printer.kdl` when `XDG_CONFIG_HOME` is unset, empty
   or not an absolute path.

The first two are taken as given: a file that is not there is an error
that names it. The third counts only when the file exists. An empty
`$KISEKI_CONFIG` counts as unset, but an empty `--config ""` is an error,
so that an unset shell variable cannot pick another printer's config. A
relative path is relative to the working directory. When the file came
from the variable or the XDG directory, the program says so (`using
printer config ... (from $KISEKI_CONFIG)`). When nothing is found, the
error names all three places. `ks-printer replay` takes no printer
config, and `ks-fw --board` and `--test-config` take no default.

Inside the config, an `include "<file>"` is looked for beside the
including file, then in each `--include-dir`. A board file is looked for
in each `--board-dir`, then in the config's directory, `boards/` beside
it and `../boards/`. A program run from a release package then also
searches the package's `configs/` for includes and `configs/boards/` for
boards. So the printer config `~/.config/kiseki/printer.kdl` can say
`include "printers/sovol-zero.kdl"` with no option. A config with no
printer in it yet gives one error, "no printer is configured yet", which
says what to put in it.

### Stopping the daemon

| signal | effect |
|---|---|
| SIGINT (Ctrl-C), SIGTERM | Cancel a running job and shut down: heaters off, boards halted, motors released. A second signal exits at once. |
| SIGUSR1 | Emergency stop. The daemon keeps running. |
| SIGHUP | Reload the config, and with it the password, and read the token file again. |

> **Warning:** shutting down releases the motors. On a printer whose Z
> axis falls when its motors are off, the bed or the gantry drops.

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

A device line ends with the *image id* that the board reported, which
identifies the firmware image it runs: it is the `image id:` line that
`cargo fw build` prints. The simulator reports none, and neither does
firmware too old to know it; the line then ends at `connected`. The
daemon only shows the id; it does not compare it with anything.

`ks` connects to `$XDG_RUNTIME_DIR/kiseki.sock`. `ks --socket SOCK`
names another socket. Every command is listed under
[ks commands](#ks-commands) at the end of this chapter, and errors say
what to do:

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

A line that starts with one of the `ks` command words runs that command.
Anything else is G-code. `help` lists the commands, and `help CMD` or
`CMD --help` shows one command's options. `sleep S` waits S seconds.
`quit` or Ctrl-D leaves; leaving changes nothing on the printer.

The console splits a line on white space and has no quoting, so a heater
or fan whose name contains a space cannot be named there. Give them names
without spaces.

Events from the printer, such as state changes, warnings, faults and
progress, are printed as they arrive, above the line you are typing.

While a line runs, Ctrl-C sends `abort`. These commands take effect at
once, even while another line runs: `estop`, `abort`, `skip-dwell`,
`clear-queue`, `pause`, `resume`, `cancel`, `heater set`, `heater off`,
`fan set`, `speed` and `flow`. Other lines wait their turn. The heater,
fan, speed and flow commands wait for their answer. It comes at once
while a macro or a print runs, but not during homing or probing: then it
comes when that operation ends, and the command shows nothing until
then. `estop` and `abort` are never held.

The console also reads from a pipe or a file. It then runs the lines in
order, prints no prompt, and stops at the first failure with exit code 1:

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

## Printing

A print starts from a file in the `files/` folder of the
[data directory](01-getting-started.md#the-data-directory). Every printer
that uses the same data directory shares that folder. Put files there
with `ks upload`, the web interface, any HTTP client, or `cp`:

```sh
ks upload data/test-data/small-print.gcode
curl -T data/test-data/small-print.gcode http://127.0.0.1:8780/api/files/small-print.gcode
ks print small-print.gcode
```

`ks print` follows the job and shows its progress. Interrupting `ks`
leaves the job running; `--no-wait` returns as soon as the job starts.

* A file name ends in `.gcode`, `.gco` or `.g`, contains no directory and
  does not start with a dot. A file can be at most 256 MiB.
* The daemon refuses to replace or delete the file of its running job.
  Another daemon that uses the same data directory does not know that
  job: if it replaces or deletes the file, the running job keeps reading
  what it opened.
* After a crash or a power cut, the next start shows the job as
  `interrupted`, with the line it reached. A job is never resumed, neither
  automatically nor by command.

### Pause, cancel and how a job ends

* **Pause.** No further line is read. Motion already queued runs out,
  which takes up to about 3 s with ordinary print moves. With long, slow
  moves, such as a Z lift or a purge, a pause takes as long as a cancel:
  every move already queued runs, a few at most. Heaters keep their
  targets. The toolhead is not parked, retracted or lifted.
* **Cancel.** Motion stops along the path. The move under way finishes
  first, and one more if the cancel comes just before its end. On a long,
  slow move that can take tens of seconds, with the heaters still on; use
  the emergency stop to halt at once. Then heaters and fans are turned
  off. The motors stay enabled and the axes stay homed.
* **When the request is seen.** Normally within about 0.1 s, and the job
  shows Pausing or Cancelling. During an extruding move longer than about
  1 s, such as a slow perimeter or a purge line, only at the end of that
  move, which can be several seconds.
* **End states.** A job ends as done, cancelled or failed. A G-code error
  or a refused line fails the job and leaves the printer idle. A fault
  fails the job and leaves the printer faulted, with the heaters off.

Progress counts the lines that have run, not the lines read ahead. A
`G28` in a file cannot be interrupted by a pause or a cancel.

### Excluding an object

If the slicer labelled the objects in the file, you can cancel one object
while the rest of the plate prints.
[Supported G-code](11-supported-gcode.md) describes the slicer settings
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

### What the console accepts during a print

While a print runs or is paused, the console and `ks gcode` accept only
these lines:

| line | effect |
|---|---|
| `M104 S..`, `M140 S..`, `SET_HEATER_TEMPERATURE ...` | The heater target changes at once. |
| `M106 S..`, `M107`, `SET_FAN ...` | The fan changes at once. |
| `M220 S..`, `M221 S..` | The speed and flow factors change from the next move the printer plans. Motion already queued keeps the old value: about 2 s of it, or, when the moves are long and slow, the next few moves, which can be tens of seconds. |
| `SET_GCODE_OFFSET ...`, `GET_GCODE_OFFSET` | The live offset. The job's next move applies it. `MOVE=1` is refused. |
| `EXCLUDE_OBJECT NAME=..`, `EXCLUDE_OBJECT` | Cancel one labelled object, or list the objects. |
| `TURN_OFF_HEATERS` | Only while paused. |
| `SET_LED ...` | As from a file. |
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

## Homing

`G28`, or `ks home`, homes each axis against its endstop: a fast
approach, a retract, a slow second approach and a retract. An axis that
is not homed refuses moves. `ks home x y` homes only the axes named.

**Sensorless homing** makes one approach and a retract, at the homing
`current=` if the config sets one. The run current is restored
afterwards, also when the homing fails or is cancelled. The motors stay
on throughout: the current, and for a SpreadCycle stepper the chopper,
change while they hold still.

**Z homing with an eddy probe** starts from any height. Z moves down
continuously until the probe reads about 4 mm, then goes on in checked
steps of 1 mm, and faults if the readings do not show the bed coming
closer.

* The probe must be calibrated first
  ([Calibrating the eddy probe](09-calibration.md#calibrating-the-eddy-probe)).
* The coil must be over the bed. Set `xy-position` in the Z axis's
  `homing` node, and `G28` moves the coil there first. Without it, `G28 Z`
  is refused when the coil is not over the bed; nothing moves, and the
  message names a `G1` that fixes it. A bare `G28` then homes X and Y,
  fails at Z, and leaves every axis unhomed. Home in three steps instead:
  `G28 X Y`, a `G1` that puts the coil over the bed, then `G28 Z`.
* A probe that never sees the bed, an unplugged coil for example, does
  not stop Z before the end of its travel. On a new setup, check `ks eddy
  status` first.
* The move to `xy-position` is watched by the eddy travel guard, which
  stops it if the bed comes too close under the coil
  ([Calibration](09-calibration.md#the-eddy-travel-guard)).

## Real devices

**A device is missing at start.** If a board is unplugged, off or has the
wrong id, the printer stays `no-device` and tries again every 2 s.

**A device is lost later.** If a cable is pulled or a board resets, the
printer faults and a running print fails. The board stops by itself.
Nothing reconnects automatically: once the board is back, run `ks
reconnect`.

**`reconnect`** ends the session and brings the boards up again. Heaters
are turned off and the motors are released, so Z may drop. Homing, heater
targets and the G-code modes are lost.

**On CAN, a reconnect, a reload and a restart wait.** The boards on a CAN
bus do not know that the session ended. They keep their node ids until
their *host-loss timeout* runs out, 5 s by default, and the new session
cannot take them before. The printer therefore stays `connecting` for
about that long, and the event log says "devices report a live host;
waiting for their host-loss timeout". If another host really is still
talking to them, the printer gives up after the timeout plus 2 s and
stays `no-device`.

With `host-loss-timeout "off"` on a CAN device, the timeout never runs
out. The printer then cannot come back after a reconnect, a reload or a
restart until you start it with `--force-can-reset` or power-cycle that
board. After a restart the daemon does not know which timeout the last
run set: if you have shortened it in the config since, the wait follows
the new value and can end too early. Try again after the old, longer
time.

**One owner per board.** `ks-printer` holds a lock on each of its boards
for as long as it runs. Another `ks-printer`, `ks-device` or a flash on
the same board is refused, with a message that names the owner. Run all
Kiseki programs as the same user, without `sudo`. A system service
without `XDG_RUNTIME_DIR` must set `KISEKI_LOCK_DIR` for every Kiseki
program.

## Reloading the config

`ks reload`, or SIGHUP, reads the config file again.

* If the file is unchanged, nothing happens.
* If it does not load, the errors are printed and the running printer is
  not touched. `ks reload` exits 1.
* If it changed, the session ends as for `reconnect`, which releases the
  motors, and the printer comes up with the new config. With a CAN device
  this takes about its host-loss timeout, and with the timeout `off` it
  needs `--force-can-reset` ([Real devices](#real-devices)).

A reload is refused while a print runs or is paused. A change to a
command-line option needs a restart.

If the config does not load when `ks-printer` starts, the daemon stays
up in the state `config-error`, and `ks status` shows the errors. Fix the
file, then `ks reload`.

## Access

Anyone who can talk to the daemon can move the printer and heat it. This
section says who can.

* **The Unix socket** can be opened only by the user that runs the
  daemon. `ks` uses it, and it never asks for a login.
* **The TCP port** listens on loopback, `127.0.0.1:8780`, by default.
  Any user of the same computer can open it and control the printer. On a
  shared computer, start the daemon with `--no-listen`, which opens no TCP
  port; there is then no web interface and no monitor.

A web page may connect only if it was loaded from the address and port
the browser used to reach the daemon, such as `http://127.0.0.1:8780` or
`http://192.168.1.5:8780`. On loopback, `localhost`, `127.0.0.1` and
`[::1]` all count. Any other page needs its origin named with
`--allow-origin`: a host name such as `http://printer.local:8780`, or a
forwarded port. A token or a password does not lift this rule. Without
it, any web page open in a browser on the same computer could drive the
printer through the loopback port.

### On the network: the password and API tokens

`--listen` with an address that is not loopback, such as `0.0.0.0:8780`
or a LAN address, puts the printer on the network. There, every request
under `/api/` and `/monitor/` needs the password or an API token: the
WebSocket, uploads and the monitor's feed. Only the login paths are open.
Without a login the daemon answers `401` and nothing else: no connection,
no upload, no state, and no emergency stop. The files of the web pages
hold no printer data and are served to anyone, so that a browser can show
the login form.

The daemon prints what it requires when it starts:

```text
API token or password required on 0.0.0.0:8780: 1 token(s) in /home/you/.local/share/kiseki/state/printer/tokens, password on (no TLS: keep it on a trusted network)
```

**The password** is set in the printer config, and is `kiseki` until you
set your own:

```kdl
machine {
    password "my own password"     // default "kiseki"
    // password #false             // no password: API tokens only
}
```

A password may not be empty, may not start or end with white space, and
may not be 64 hex characters, which is the shape of a token: clients
would send it unhashed. The password follows the config. `ks reload`,
SIGHUP and the API's `config.reload` apply a new one, and a changed or
removed password closes every connection that was opened with the old
one. A reload of a config that does not load keeps the password in
force.

While the default password is in force on a port that needs a login, the
daemon warns on its standard error and in the event log, and again
whenever a reload brings the default back:

```text
the default password "kiseki" opens 0.0.0.0:8780: set your own with `machine { password "..." }` in the printer config
```

> **Warning:** a config that does not load when the daemon starts gives
> the default password `kiseki`, whatever that config sets. Your own
> password, or `password #false`, takes effect only once the config
> loads. This is deliberate: a typing error in the config must not lock
> you out of a printer you reach over the network, and the daemon stays
> up so that you can fix it from the web page. Until the config loads,
> anyone on the network who knows the default password can use the
> printer. Fix the config at once, or stop the daemon. The daemon says so:
>
> ```text
> the printer config did not load, so the default password "kiseki" opens 0.0.0.0:8780 (a password the config sets, or `password #false`, takes effect only once it loads): fix the config and reload
> ```

A daemon that has run on the network with tokens only, and whose config
sets no password, accepts `kiseki` too, until you set your own password
or `password #false`.

With `password #false` and no token, the daemon refuses to start on a
network address:

```text
ks-printer: --listen 0.0.0.0:8780: an API token is required here: no API tokens and the password is off (`machine { password #false }`): create a token with `ks-printer token add --config CONFIG NAME`, or set a password (.../tokens)
```

**The password never travels as typed.** Every client (the web page,
`ks`, `ks-fw`, `ks-moonraker`) sends instead the lowercase hex of
SHA-256(`kiseki-password:` + password). That is 64 hex characters, the
shape of a token, and the daemon accepts it as one more token, named
`(password)`. A client takes what you enter as a token when it is exactly
64 hex characters, in either case, and as the password otherwise. Spaces,
tabs and line breaks around it are dropped; other characters, Unicode
spaces included, are part of the password.

**Wrong guesses are slowed down.** After 10 wrong tokens or passwords in
quick succession, counted together from every address, the daemon
answers each further wrong one only after about a second, so a password
cannot be guessed quickly over the network. A right one is never slowed.
While 8 wrong attempts are waiting for their answer, any further request
that carries a token or password gets `429 Too Many Requests` at once,
without being checked. That includes a right one, so a guessing attack in
progress can keep you out for a while. The Unix socket and connections
already open are not affected. After about 10 s without wrong attempts,
everything is answered at once again. A request without any token or
password is never slowed.

**API tokens** are for a device or a person that you may want to shut out
alone; the password opens the printer to everyone who knows it. Make one
token per device or person:

```sh
ks-printer token add --config printer.kdl laptop    # prints the token, once
ks-printer token list --config printer.kdl          # the names only
ks-printer token remove --config printer.kdl laptop
```

`token add` shows the token only once. If you lose it, remove it and add
a new one. A name is 1 to 64 of `A-Z a-z 0-9 . _ -`, and may not look
like a token. A name that already exists is refused.

The tokens are kept in `state/<printer>/tokens` in the data directory
(`--data`; by default `$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else
`~/.local/share/kiseki`), where `<printer>` is the config file's name.
The file has one `NAME TOKEN` per line, and blank lines and lines
starting with `#` are ignored. Its mode is 0600. The `token` commands
work whether or not the daemon runs, and take a lock, so two of them at
the same moment cannot lose a token.

* A file that the group or others may access is refused, and then no
  token works until you run `chmod 600` on it.
* A file that no longer parses, an editor half-way through writing it
  for example, keeps the tokens last read. Only a wrong mode stops every
  token.
* A token is exactly 64 hex characters, what `token add` prints. A line
  that holds anything else is refused, and the message names the line but
  never the token.

A running daemon reads the file again within a second of a change, and
at SIGHUP. A new token works at once. Removing a token closes every
connection that was opened with it, and the browsers that hold it show
the login form again.

**Using the password or a token.**

* **A browser** opens `http://<printer>:8780/`, gets the login form, and
  takes the password or a pasted token. The page hashes a password before
  it sends it. The browser keeps the result as a cookie and sends it with
  every request; the page itself never holds it. The cookie is
  `HttpOnly` and `SameSite=Strict`, lasts a year, and has the port in its
  name, so that two daemons on one host do not log each other out. **Log
  out** forgets it in that browser only. While the login form is shown,
  the page cannot stop the printer.
* **Other HTTP clients** send `Authorization: Bearer TOKEN` with every
  request, the WebSocket handshake included. For the password, TOKEN is
  its hash:

  ```sh
  TOKEN=$(printf '%s' "kiseki-password:my own password" | sha256sum | cut -d' ' -f1)
  curl -H "Authorization: Bearer $TOKEN" -T part.gcode http://printer:8780/api/files/part.gcode
  ```

* **`ks`** uses the Unix socket for every command but `upload` and
  `monitor`, which use the TCP port. Both take `--token TOKEN|PASSWORD`,
  or read the environment variable `KISEKI_TOKEN` when `--token` is not
  given. So do `ks-fw build --printer`, and `ks-moonraker` with
  `--daemon-token`. A password is hashed before it is sent:

  ```sh
  read -rs KISEKI_TOKEN && export KISEKI_TOKEN    # type it; it is not shown
  ks upload part.gcode --http printer:8780
  ks monitor --url printer:8780
  ```

  Other users of the computer can see a flag in the process list, but not
  `KISEKI_TOKEN`, so prefer the variable. `--token` wins over the
  variable, and an empty `--token ""` sends nothing even when
  `KISEKI_TOKEN` is set.

**Two options change the rules.** `--require-token` asks for the
password or a token on a loopback port too, for a daemon behind a reverse
proxy on the same host. `--disable-web-auth` does the opposite: no
request needs a login, on any address, and pages from any origin may
connect without `--allow-origin`. Anyone who can reach the port controls
the printer, and so could a page of another site opened in a browser on
the same network. It does not change where the daemon listens: add
`--listen 0.0.0.0` to open the port on every interface. The daemon prints
a warning at start. Use it only on a network where every device and every
browser is trusted.

**What the password and a token protect against.** The daemon is meant
for a trusted home or workshop network. A login stops accidents and
casual access: a page or a script aimed at the wrong printer, or someone
else on the network opening the printer's address. The default password
`kiseki` stops only the first of these; set your own.

> **Warning:** there is no TLS. The token, the password's hash and
> everything else travel in clear text, so anyone who can watch the
> network traffic can read them and use them. The hash does not protect
> the password either: it is a single unsalted SHA-256, so a password
> taken from the traffic is found by trying likely passwords at great
> speed. Never use a password here that you use anywhere else. Where that
> matters, keep the daemon on loopback and reach it through `ssh -L
> 8780:127.0.0.1:8780 printer-host`, or through a TLS reverse proxy on the
> printer host with `--require-token`.

The event log notes each login (`token laptop logged in from
192.168.1.30`, or `token (password) ...` for the password) and, at most
once a minute, the refused requests. It never shows a token or the
password. A token file that stops being accepted while the daemon runs is
also reported on the daemon's standard error, so `journalctl --user -u
kiseki` shows it even while every browser is logged out.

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

The state is published as a set of named *objects*: one for each
configured thing (`heaters.bed`, `fans.part`, `toolheads.t0`) and a few
single ones (`daemon`, `machine`, `motion`, `toolhead` for the active
toolhead, `job`, and others). `objects.list` lists them, and
`objects.schema` describes every field with its type, unit and class.
`objects.get` reads a selection: an object id with `null` for every
field, or with a list of field paths. `objects.subscribe` answers with
the selection's values, then sends only what changed, on the `objects`
topic. It sends at most every 0.25 s, or every `min_interval_s`, and
diagnostic figures such as clock samples never cause a message by
themselves:

```text
> {"id":3,"method":"objects.subscribe","params":{"select":{"heaters.bed":["temp","target"],"toolhead":["live_position"]}}}
{"id":3,"result":{"seq":413,"generation":1,"objects":{"heaters.bed":{"target":0.0,"temp":22.0},"toolhead":{"live_position":{"x":50.0,"y":50.0,"z":3.9991}}}},"seq":413}
{"topic":"objects","data":{"seq":415,"generation":1,"changed":{"heaters.bed":{"temp":22.4}},"added":[],"removed":[]}}
```

Every answer carries `seq`, the state it was given in. A new `generation`
means that a reloaded config changed the set of objects; `added` and
`removed` say how. `state.get` still answers the whole state document at
once. There is no `state` topic: follow the objects instead.

`ks model get` and `ks model watch` do the same from the shell. `watch`
prints one JSON document per line, and the first is the snapshot:

```sh
# The snapshot has `.objects` and no `.changed`, so:
ks model watch heaters.bed:temp,target | jq -c '.changed // .objects'
```

The device lines of the state carry the image id
(`machine.devices[].image_id`, `devices.<name>.image_id`).

Besides `gcode.run`, a few typed methods do what the web interface's
buttons do, without the console's parsing or its shared `G90` and `G91`
state:

| method | params | does |
|---|---|---|
| `machine.jog` | `x`, `y`, `z`, `e` (mm, relative), `speed` (mm/s) | One move in machine coordinates. Only homed axes, only inside the limits, E only when the hotend is hot. Refused during a job. |
| `heater.set_target` | `heater`, `target` (°C) | As `SET_HEATER_TEMPERATURE`, at once. See below. |
| `heater.off_all` | none | As `TURN_OFF_HEATERS`, only while the printer is idle. See below. |
| `fan.set` | `fan`, `duty` (0 to 1) | As `SET_FAN`, at once, as `heater.set_target`. A fan with a `with-motors` or `cool` rule is refused, and so is the fan that a heater calibration is using. |

```text
> {"id":4,"method":"machine.jog","params":{"z":-0.1}}
{"id":4,"result":{"output":[],"machine":"ready (motors enabled)"},"seq":431}
```

**`heater.set_target`** acts at once, also while a console command, a
macro or a job runs; it is not queued behind them. A target above
`max-target` is refused. While a job prints or a command runs, taking the
hotend from at or above its `min-extrude-temp` to below it is refused;
end the command with `machine.abort`, or pause or cancel the job first.
It waits only while homing, probing, Z tilt, a bed mesh or an eddy sweep
runs. A raise still waiting then is answered `cancelled` when a
`machine.abort`, `job.cancel` or `heater.off_all` is accepted, and any
request still waiting is answered `cancelled` when an `estop`,
`machine.recover`, `session.reconnect` or `config.reload` comes. A raise
sent while a cancelled job is still ending is set, then turned off by the
cancel.

**`heater.off_all`** works only while the printer is idle: no job, nothing
running, no eddy calibration session, not faulted. It is queued, so
heater changes queued before it run first. If it finds the printer not
idle when its turn comes, because a command queued before it opened an
eddy calibration session for example, the printer is faulted, which turns
every heater off. It is a convenience, not a safety stop; that is `estop`.

For [excluding an object](#excluding-an-object), `job.objects` returns
the running job's objects with their outlines and the bed limits, and
`job.exclude_object {name, job?}` excludes one. The `job` object carries
`current_object`, `excluded_objects` and `object_count`.

A G-code file in the data directory downloads with `GET
/api/files/NAME` on the TCP port, with a token where one is required:

```sh
curl -OJ http://127.0.0.1:8780/api/files/benchy.gcode
```

The API is not stable yet (`"api":0`). Its message types are defined in
`crates/kiseki-api`.

## ks commands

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
| `home [AXIS]...` | Home the axes named, `x`, `y` or `z`, or all of them (`G28`). |
| `gcode LINE...` | Run one console line. Returns when its motion has ended. |
| `batch FILE\|- [--stats]` | Run a file's lines as console G-code, with lookahead across them and no job. Stops at the first failure. At most 1 MiB; for a larger file use `upload` and `print`. `-` reads standard input, not in the console. |
| `force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]` | A relative move without limits, homed or not. The axes moved become unhomed. |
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
| `heater calibrate HEATER TARGET [FAN]` | Measure a heater's model ([Calibration](09-calibration.md#heaters)). |
| `fan set NAME DUTY` | Set a fan's duty now, `0` to `1` or `N%` (`fan set part 40%`). A fan driven by a rule (`with-motors`, `cool`) is refused. |
| `speed [PCT]`, `flow [PCT]` | Show the speed or flow factor in percent; with a number, set it, as `M220` and `M221`. |

`speed` and `flow` take 1 to 1000, as `120` or `120%`. A bare number is
percent, so a ratio such as `speed 1.2` would slow the print to a crawl:
a bare value below 10 is refused with a hint, and `speed 1.2%` means
1.2 %. Both factors are reset to 100 at the start and end of every job.

**Calibration**

| command | does |
|---|---|
| `mesh [show\|calibrate\|clear]` | Show, measure or clear the bed mesh ([Z tilt and bed mesh](09-calibration.md#z-tilt-and-bed-mesh)). |
| `probe-at X Y` | Measure the bed with the nozzle at X, Y. |
| `eddy status\|start\|accept\|abort` | The eddy probe and its calibration ([Calibrating the eddy probe](09-calibration.md#calibrating-the-eddy-probe)). |
| `resonance check\|measure X\|Y`, `resonance last [X\|Y]`, `resonance apply X\|Y [SHAPER]` | Measure resonances and apply a shaper ([Measuring resonances](09-calibration.md#measuring-resonances)). |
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
| `monitor` | The live statistics of the printer ([Other commands](10-other-commands.md)). |

### Exit codes of ks

| code | meaning |
|---|---|
| 0 | Done. |
| 1 | The printer answered with an error: a refusal, a failed line, a fault or a failed job. |
| 2 | The job that `ks print` followed was cancelled. |
| 3 | No `ks-printer` on the socket, or the connection was lost. |
| 64 | Usage error. |
| 130 | A signal ended the console or the TUI. |

## Options of ks-printer serve

`ks-printer serve [--config FILE] [OPTIONS]`. `--config` may stand
before or after `serve`, and the options may come in any order.
`ks-printer --help` lists the commands, and `ks-printer serve --help`
the daemon's options, grouped.

| option | meaning | default |
|---|---|---|
| `--board-dir DIR`, `--include-dir DIR` | Further directories to search for board files and included files, before the others ([Which printer config](#which-printer-config)). Repeatable. | none |
| `--sim` | Simulate the config's boards. | real boards |
| `--socket PATH` | The Unix socket for clients, mode 0600. Required when `XDG_RUNTIME_DIR` is not set. | `$XDG_RUNTIME_DIR/kiseki.sock` |
| `--listen ADDR[:PORT]` | The address of the web pages, the WebSocket API, uploads and the monitor's feed. A bare IP address (`0.0.0.0`, `192.168.1.5`, `::`) uses port 8780. | `127.0.0.1:8780` |
| `--no-listen` | Open no TCP port. Not with `--listen`. | |
| `--allow-origin ORIGIN` | A further web origin that may connect ([Access](#access)). Repeatable. | none |
| `--require-token` | Require the password or an API token on a loopback port too. | only off loopback |
| `--disable-web-auth` | Require no login on any address, and allow pages from any origin. Does not change `--listen`. Not with `--require-token` or `--no-listen`. | off |
| `--static DIR` | The built web pages. | `web/dist`, if found |
| `--no-telemetry` | No telemetry, and no feed for the web interface's Monitor tab. | telemetry on |
| `--telemetry-history-mb N` | Memory for the monitor's history, in MB, 4 to 1024. Not with `--no-telemetry` or `--no-listen`. | 32 |
| `--data DIR` | The [data directory](01-getting-started.md#the-data-directory): print files in `DIR/files/`, shared by every printer; this printer's tokens, emergency-stop latch and job journal in `DIR/state/<printer>/`. | `$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else `~/.local/share/kiseki` |
| `--no-rt` | Do not ask for real-time thread priority, as `realtime-priority #false` in the config. | asked for |
| `--force-can-reset` | Reset the CAN node ids even if another host seems active ([Real devices](#real-devices)). Not with `--sim`. | |

The simulator's options (`--sim-pace` and the others) and the remaining
machine options (`--unknown`, `--stop-at-corners`, `--merge-tolerance`,
`--allow-firmware-mismatch`) are the same as for the one-shot commands
([Other commands](10-other-commands.md#options)). Under `serve`, a
simulated printer runs at real time unless `--sim-pace` says otherwise.

The daemon exits with 0 after a clean shutdown, 1 for a usage error or
when it cannot start, and 70 when an internal error stopped it. After an
internal error the printer was halted and the emergency stop stays
latched.
