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
and on a TCP port, by default port 8780 on every address of the
computer. `ks` uses the socket. The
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

The work done in `connecting` is called *bring-up*: the daemon finds
each board, checks that it runs firmware built for this config, sets up
its stepper drivers, and synchronises its clock with the host's. A
failed bring-up leaves the printer in `no-device`, and the error names
the board and the reason.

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
* the G-code `M112`, on any console, in a print file or in a macro
  ([Emergency stop](11-supported-gcode.md#emergency-stop));
* the **EMERGENCY STOP** button of the web interface, **STOP** on a
  phone ([The emergency stop](07-web-interface.md#the-emergency-stop));
* Ctrl-\ pressed twice in `ks-tui`
  ([The terminal interface](08-terminal-interface.md));
* the signal SIGUSR1 to `ks-printer`, which works even when no client
  can connect.

### Three ways to stop

Three commands stop something. They differ in what they stop and in the
state they leave.

| command | stops | afterwards |
|---|---|---|
| `abort` | The console command that is running: a move, homing, probing, a heat wait, a dwell. Refused while a job is printing or paused. | An aborted move or homing faults the printer, so `recover` is needed. An aborted resonance measurement does not fault. An aborted heat wait sets the targets to 0. Commands that were waiting still run. |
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
      api: ws://0.0.0.0:8780/api/ws
telemetry: http://0.0.0.0:8780/#/monitor
  web app: http://0.0.0.0:8780/
API token or password required on 0.0.0.0:8780: 0 token(s) in /home/you/.local/share/kiseki/state/ender3-skr-mini-test-fixture/tokens, password on (no TLS: keep it on a trusted network)
the default password "kiseki" opens 0.0.0.0:8780: set your own with `machine { password "..." }` in the printer config
```

`0.0.0.0` means every address of the computer. Open
`http://<printer-host>:8780/` from any computer on the network, or
`http://127.0.0.1:8780/` on the printer's computer itself, and enter the
password ([Access](#access)).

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

On a printer, the daemon runs as the systemd user service
`kiseki.service`. The installer offers to write it
([Installing from a release package](01-getting-started.md#installing-from-a-release-package)
says what it contains), and step 6 of
[Setting up a real printer](01-getting-started.md#setting-up-a-real-printer)
starts it. To write one by hand, adapt the unit in
`docs/user/examples/kiseki.service`.

```sh
systemctl --user start kiseki             # start it
systemctl --user status kiseki            # is it running, and why not
journalctl --user -u kiseki -f            # follow its messages
```

The daemon needs access to the serial devices (the group `dialout` or
`uucp`), and `sudo loginctl enable-linger $USER` lets it start at boot
and keep running when you log out.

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
`ks-printer serve` is the exception: with none of the three it starts
without a printer, takes the XDG file as its config, and waits until
one is written there (by the setup page, or by you) and applied with a
config reload. It drives nothing until then, as with a config that is
empty or does not load.

Inside the config, an `include "<file>"` is looked for beside the
including file, then in each `--include-dir`. A board file is looked for
in each `--board-dir`, then in the config's directory, `boards/` beside
it and `../boards/`. A program run from a release package or a
`deploy.sh` tree then also searches that tree's `configs/` for includes
and `configs/boards/` for boards. So the printer config
`~/.config/kiseki/printer.kdl` can say
`include "printers/sovol-zero.kdl"` with no option. A config with no
printer in it yet gives one error, "no printer is configured yet", which
says what to put in it.

### Stopping the daemon

| signal | effect |
|---|---|
| SIGINT (Ctrl-C), SIGTERM | Cancel a running job and shut down: heaters off, boards halted, motors released. A second signal exits at once. |
| SIGUSR1 | Emergency stop. The daemon keeps running. |
| SIGHUP | Reload the config, and with it the password, and read the token file again. |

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
device main (btt-skr-mini-e3-v3.0): connected
heater hotend: 22.0 / 0 °C
...
X:50.0000 Y:50.0000 Z:? E:0.0000 (not homed: Z)
```

On a real board the device line goes on with the *image id* that the
board reported, `connected, image id 5d03b7f1`. It identifies the
firmware image the board runs: it is the `image id:` line that
`ks-fw build` prints ([Building firmware](04-building-firmware.md)).
The simulator reports none, and neither does firmware too old to know
it. The daemon only shows the id; it does not compare it with anything.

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
TOKEN=$(printf '%s' "kiseki-password:kiseki" | sha256sum | cut -d' ' -f1)   # the password's hash
curl -H "Authorization: Bearer $TOKEN" -T data/test-data/small-print.gcode http://127.0.0.1:8780/api/files/small-print.gcode
ks print small-print.gcode
```

`curl` must log in like any other client on a port that needs one; the
example uses the default password ([Access](#access)).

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

## Homing

`G28`, or `ks home`, homes each axis against its endstop: a fast
approach, a retract, a slow second approach and a retract. An axis that
is not homed refuses moves. `ks home x y` homes only the axes named.
With the motors released, homing turns them on first (every motor, as
`M17` does); a homing that is then refused leaves them on.

**Sensorless homing** makes one approach and a retract, at the homing
`current=` if the config sets one. The run current is restored
afterwards, also when the homing fails or is cancelled. The motors stay
on throughout: the current, and for a SpreadCycle stepper the chopper,
change while they hold still.

**Z homing with a probe** needs the probe over the bed. Set `xy-position`
in the Z axis's `homing` node, and `G28` moves there first. What else
depends on the probe is on its page:

* An [eddy probe](19a-eddy-probe.md#homing-z) must be calibrated before
  the first homing. Check `ks eddy status` on a new setup: a probe that
  never sees the bed does not stop Z.
* A [load cell](19b-load-cell.md#homing-z) and a
  [switch probe](19c-endstops-and-switch-probes.md#a-switch-probe) touch
  the bed. Clean the nozzle first when it is the probe.

## Real devices

**A device is missing at start.** If a board is unplugged, off or has the
wrong id, the printer stays `no-device` and tries again every 2 s.

**A device is lost later.** If a cable is pulled or a board resets, the
printer faults and a running print fails. The board stops by itself.
Nothing reconnects automatically: once the board is back, run `ks
reconnect`.

**`reconnect`** ends the session and brings the boards up again. Heaters
are turned off and the motors are released. Homing, heater targets and
the G-code modes are lost.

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

* If no setting changed, nothing happens: homing and temperatures stay.
  Comments and layout do not count, except that an edit which moves a
  `gcode-macro` to other lines is a change.
* If it does not load, the errors are printed and the running printer is
  not touched. `ks reload` exits 1.
* If it changed, the session ends as for `reconnect`, which releases the
  motors, and the printer comes up with the new config. With a CAN device
  this takes about its host-loss timeout, and with the timeout `off` it
  needs `--force-can-reset` ([Real devices](#real-devices)).

A reload is refused while a print runs or is paused. A reload asked for
while the printer is `connecting` waits for the connection to finish
and then runs; `ks reload` waits with it. A change to a command-line
option needs a restart.

If the config does not load when `ks-printer` starts, the daemon stays
up in the state `config-error`, and `ks status` shows the errors. Fix the
file, then `ks reload`.

## Access

Anyone who can talk to the daemon can move the printer and heat it. This
section says who can. It starts with the three usual arrangements: the
printer used from any computer on your network, which is the default,
from its own computer only, and from scripts. The rules behind them
follow in [Access in detail](#access-in-detail).

The daemon has two doors:

* **The Unix socket** can be opened only by the user that runs the
  daemon. `ks` uses it, and it never asks for a login.
* **The TCP port** serves the web interface, the monitor and the API. By
  default it listens on port 8780 of every address of the computer,
  `0.0.0.0:8780`.

### On your network

This is how the daemon starts unless you tell it otherwise. The printer
is on the network, and every request on the TCP port needs the password
or an API token. To use it:

1. **Set a password** in the printer config. Until you do, the password
   is `kiseki`, which anyone can guess.

   ```kdl
   machine {
       password "my own password"     // default "kiseki"
   }
   ```

2. **Open the printer in a browser**, at `http://<printer>:8780/` from
   any computer on the network, or at `http://127.0.0.1:8780/` on the
   printer's computer itself. A host name such as
   `http://printer.local:8780/` works too. Enter the password in the
   login form and choose **Connect**. The browser stays logged in for a
   year, or until you choose **Log out**. While the login form is shown,
   the page cannot stop the printer: use the power switch, or `ks estop`
   on the printer's computer.

The daemon says what it requires when it starts:

```text
API token or password required on 0.0.0.0:8780: 1 token(s) in /home/you/.local/share/kiseki/state/printer/tokens, password on (no TLS: keep it on a trusted network)
```

Every request under `/api/` and `/monitor/` needs the password or a
token: the WebSocket, uploads and the monitor's feed. Only the login
paths are open. Without a login the daemon answers `401` and nothing
else: no connection, no upload, no state, and no emergency stop. The
files of the web pages hold no printer data and are served to anyone, so
that a browser can show the login form.

While the default password is in force on a port that needs a login, the
daemon warns on its standard error and in the event log, and again
whenever a reload brings the default back:

```text
the default password "kiseki" opens 0.0.0.0:8780: set your own with `machine { password "..." }` in the printer config
```

> **Note:** if the config does not load when the daemon starts, the
> password is `kiseki` until it does, whatever the config sets. That way a
> typing error cannot lock you out of a printer that you reach over the
> network: log in, correct the config on the web page and reload. Until
> then, anyone on your network who knows that default can log in. The
> daemon says so:
>
> ```text
> the printer config did not load, so the default password "kiseki" opens 0.0.0.0:8780 (a password the config sets, or `password #false`, takes effect only once it loads): fix the config and reload
> ```

A web page from any address may connect once it has logged in: the
password or token is all that protects the printer. The browser's login
cookie is `SameSite=Strict`, so a page of another site cannot use a
login your browser already has. It can still log in by itself if it
knows the password. A malicious site opened in a browser on your network
can reach the printer through that browser, by a trick called *DNS
rebinding*, and with the default password `kiseki` it can control the
printer. Set your own password.

The cookie does not tell ports apart either. Another web service on the
printer's computer, such as `http://<printer>:8000`, counts as the same
site, and a page it serves can use the login of a browser that has one.
If the printer's computer serves web pages you do not trust, restrict
the daemon with `--allow-origin ORIGIN`, which you can repeat. Only those
origins and the printer's own addresses may connect then, login or not.

The daemon is meant for a trusted home or workshop network. A login stops
accidents and casual access: a page or a script aimed at the wrong
printer, or someone else on the network opening the printer's address.
The default password `kiseki` stops only the first of these, so set your
own.

> **Note:** there is no TLS. Someone who can watch the network traffic can
> read what a browser or `ks` sends to log in, and log in with it. They can
> also work out a simple password from it, so use one that you use nowhere
> else. On a network you do not trust, keep the daemon on
> its own computer, as the next section shows, and reach it through
> `ssh -L 8780:127.0.0.1:8780 printer-host`, or through a TLS reverse
> proxy on the printer's computer with `--require-token`.

### On this computer only

To keep the printer off the network, start the daemon with
`--listen 127.0.0.1`. For the service, add it to the `ExecStart` line of
`~/.config/systemd/user/kiseki.service`, then run
`systemctl --user daemon-reload` and `systemctl --user restart kiseki`.
The installer never rewrites an existing unit, so the change stays.

The port then listens on loopback only, and needs no login. `ks` works
through the socket as always, and a browser on the same computer opens
`http://127.0.0.1:8780/` directly. To use the printer from another
computer, forward the port:

```sh
ssh -L 8780:127.0.0.1:8780 <printer-host>    # then open http://127.0.0.1:8780/ there
```

Any user of the same computer can open the loopback port, and so control
the printer. On a computer that others use too, start the daemon with
`--no-listen` instead, which opens no TCP port at all. There is then no
web interface and no monitor, and `ks` still works through the socket.

Without a login, only the web origin a page needs to reach the printer
protects it: a page may connect only if it was loaded from the address
and port the browser used to reach the daemon, such as
`http://127.0.0.1:8780`. `localhost`, `127.0.0.1` and `[::1]` all count.
Any other page needs its origin named with `--allow-origin`, such as the
web interface's development server, `http://localhost:5173`. Without
this rule, any web page open in a browser on the same computer could
drive the printer through the loopback port.

### From a script or another program

A program that is not a browser can use the password too, but an *API
token* is better. A token belongs to one device or person, and you can
shut that one out alone; the password opens the printer to everyone who
knows it. Make one token per device or person, on the printer's
computer:

```sh
ks-printer token add --config printer.kdl laptop    # prints the token, once
ks-printer token list --config printer.kdl          # the names only
ks-printer token remove --config printer.kdl laptop
```

`token add` shows the token only once. If you lose it, remove it and add
a new one. A running daemon notices a new or removed token within a
second. Removing a token closes every connection that was opened with
it, and the browsers that hold it show the login form again.

`ks` uses the Unix socket for every command but `upload` and `monitor`,
which use the TCP port. Both take `--token TOKEN|PASSWORD`, or read the
environment variable `KISEKI_TOKEN` when `--token` is not given. So do
`ks-fw build --printer`, and `ks-moonraker` with `--daemon-token`:

```sh
read -rs KISEKI_TOKEN && export KISEKI_TOKEN    # type it; it is not shown
ks upload part.gcode --http printer:8780
ks monitor --url printer:8780
```

Other users of the computer can see a flag in the process list, but not
`KISEKI_TOKEN`, so prefer the variable. `--token` wins over the variable,
and an empty `--token ""` sends nothing even when `KISEKI_TOKEN` is set.
With neither, `ks upload`, `ks monitor` and `ks-moonraker` send the
default password `kiseki`, so they work on the printer's computer with a
daemon that still has it.

Any other HTTP client sends `Authorization: Bearer TOKEN` with every
request, the WebSocket handshake included. To use the password instead,
send its hash as TOKEN, as described under
[The password](#the-password):

```sh
TOKEN=$(printf '%s' "kiseki-password:my own password" | sha256sum | cut -d' ' -f1)
curl -H "Authorization: Bearer $TOKEN" -T part.gcode http://printer:8780/api/files/part.gcode
```

### Access in detail

#### The password

A password may not be empty, may not start or end with white space, and
may not be 64 hex characters, which is the shape of a token: clients
would send it unhashed.

The password follows the config. `ks reload`, SIGHUP and the API's
`config.reload` apply a new one, and a changed or removed password closes
every connection that was opened with the old one. A reload of a config
that does not load keeps the password in force.

`password #false` turns the password off, leaving API tokens only. With
no token either, the daemon refuses to start on a network address, the
default one included:

```text
ks-printer: listen on 0.0.0.0:8780: an API token or password is required here: no API tokens in .../tokens and the password is off (`machine { password #false }`): create a token with `ks-printer token add --config CONFIG NAME`, or set a password, or listen on this machine only with --listen 127.0.0.1
```

A config that sets no password at all gets the default, even on a daemon
that has so far been used with tokens only. It accepts `kiseki` until you
set your own password or `password #false`.

The password never travels as typed. Every client (the web page, `ks`,
`ks-fw`, `ks-moonraker`) sends instead the lowercase hex of
SHA-256(`kiseki-password:` + password). That is 64 hex characters, the
shape of a token, and the daemon accepts it as one more token, named
`(password)`. A client takes what you enter as a token when it is exactly
64 hex characters, in either case, and as the password otherwise. Spaces,
tabs and line breaks around it are dropped. Other characters, Unicode
spaces included, are part of the password.

#### Wrong guesses

After 10 wrong tokens or passwords in quick succession, counted together
from every address, the daemon answers each further wrong one only after
about a second, so a password cannot be guessed quickly over the network.
A right one is never slowed, and neither is a request that carries no
token or password.

While 8 wrong attempts are waiting for their answer, any further request
that carries a token or password gets `429 Too Many Requests` at once,
without being checked. That includes a right one, so a guessing attack in
progress can keep you out for a while. The Unix socket and connections
already open are not affected. After about 10 s without wrong attempts,
everything is answered at once again.

#### The token file

The tokens are kept in `state/<printer>/tokens` in the
[data directory](01-getting-started.md#the-data-directory), where
`<printer>` is the config file's name. The file has one `NAME TOKEN` per
line. Blank lines and lines starting with `#` are ignored. Its mode is
0600.

A name is 1 to 64 of `A-Z a-z 0-9 . _ -`, and may not look like a token.
A name that already exists is refused. A token is exactly 64 hex
characters, what `token add` prints.

The `token` commands work whether or not the daemon runs. They take a
lock, so two of them at the same moment cannot lose a token. A running
daemon reads the file again within a second of a change, and at SIGHUP.
When the file is wrong:

| the file | what happens |
|---|---|
| the group or others may access it | Refused. No token works until you run `chmod 600` on it. |
| it no longer parses, as when an editor is half-way through writing it | The tokens last read stay in force. |
| a line holds something other than a name and a token | Refused. The message names the line but never the token. |

#### The browser's login

The page hashes a password before it sends it. The browser keeps the
result as a cookie and sends it with every request; the page itself never
holds it. The cookie is `HttpOnly` and `SameSite=Strict`, lasts a year,
and has the port in its name, so that two daemons on one host do not log
each other out. **Log out** forgets it in that browser only.

#### Two options that change the rules

`--require-token` asks for the password or a token on a loopback port
too, for a daemon behind a reverse proxy on the same host. Pages from
every origin may then connect, as on any port that needs a login.

`--disable-web-auth` does the opposite: no request needs a login, on any
address, and pages from any origin may connect, whatever `--allow-origin`
says. Anyone who can reach the port controls the printer, and so could a
page of another site opened in a browser on the same network. With this
option the port stays on this computer, `127.0.0.1:8780`, unless you
give `--listen`; `--listen 0.0.0.0` puts the unprotected printer on the
network. The daemon prints a warning at start. Use it only on a network
where every device and every browser is trusted.

#### What the log shows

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
toolhead, `job`, and others). A toolhead's id is its tool number
(`toolheads.t0` for `tool=0`); it gives its config `name` and its
`heater`, `part_fan` and `extruder_steppers` by id (`heaters.hotend`). `objects.list` lists them, and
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
| `fan.set` | `fan`, `duty` (0 to 1) | As `SET_FAN_SPEED`, at once, as `heater.set_target`. A fan with a `with-motors` or `cool` rule is refused, and so is the fan that a heater calibration is using. |

```text
> {"id":4,"method":"machine.jog","params":{"z":-0.1}}
{"id":4,"result":{"output":[],"machine":"ready (motors enabled)"},"seq":431}
```

**`heater.set_target`** is not queued behind a running console command,
macro or job. A target above `max-target` is refused. While a job prints
or a command runs, taking the hotend from at or above its
`min-extrude-temp` to below it is refused. End the command with
`machine.abort`, or pause or cancel the job first. Otherwise:

| when | what happens |
|---|---|
| nothing runs, or a console command, macro or job runs | The target is set at once. |
| homing, probing, Z tilt, a bed mesh or an eddy sweep runs | The request waits until that ends. |
| a waiting raise, when a `machine.abort`, `job.cancel` or `heater.off_all` is accepted | It is answered `cancelled`. |
| any waiting request, when an `estop`, `machine.recover`, `session.reconnect` or `config.reload` comes | It is answered `cancelled`. |
| a raise sent while a cancelled job is still ending | The target is set, then turned off by the cancel. |

**`heater.off_all`** works only while the printer is idle: no job, nothing
running, no eddy calibration session, not faulted. It is queued, so
heater changes queued before it run first. If it finds the printer not
idle when its turn comes, because a command queued before it opened an
eddy calibration session for example, the printer is faulted, which turns
every heater off. It is a convenience, not a safety stop; that is `estop`.

**A session** is for a program that moves the machine step by step.
`gcode.run` answers when its motion has finished, so a series of them
stops after every line. In a session each call is answered as soon as it
is accepted, and the moves run on as one:

| method | params | does |
|---|---|---|
| `session.open` | none | Waits for its turn in the queue, then answers with the number of the session. Everything else queued waits until the session ends, and a job is refused from the moment you ask for the session. |
| `session.call` | `session` and one of the operations below | Runs one operation. A move is answered once it is queued. |
| `session.close` | `session` | Ends the session. Answered when its motion has finished. |
| `motion.position` | none | `queued`, where the queued motion ends, and `live`, where the toolhead is. In mm, `null` for an axis that is not homed. Works outside a session too. One client may have 16 of these waiting. |
| `motion.moves` | `moves`: up to 1024 of the numbers that `session.call` answers as `moves` | For each, `start` and `end` of what it moved, `cruise` (the longest part in which every motor has a constant speed, or `null`) and `cut_short`. Seconds on the daemon's clock. `cruise` has its own `start` and `end`, the `speed` along the path in mm/s, the `position` of the toolhead at its start (X, Y, Z, E in mm, machine frame), and `motors`: for each stepper its microsteps `usteps` at the start, its `speed` in microsteps per second and the `reference_epoch` of the count. `null` while the queue may still change them, at most until shortly before the move. The last 4096 are kept. |
| `motion.history` | `times`: up to 1024 times, in seconds on the daemon's clock | Where everything was at those times, for the last two minutes. `steppers` names the motors, and `positions` has one entry per time: `position` (X, Y, Z in mm, machine frame, `null` for an axis that was not homed), and for each motor its microsteps `usteps` and the `reference_epochs` of the count. An entry that has only `missing` gives the reason: `old` (longer ago than is kept, or before the last recover), `pending` (in the future, or in a move that still holds the machine, such as homing or probing: ask again) or `gap` (around a fault). Works outside a session too. |

| operation | does |
|---|---|
| `move`: `x`, `y`, `z`, `e` (mm, absolute), `feed` (mm/s) | A straight move in machine coordinates. `G92` and the G-code offset do not apply. |
| `gcode`: a line | One line of G-code, or a macro. |
| `pa`: `advance`, `smooth_time` | Sets pressure advance. |
| `home`: `axes` (none: all) | Homes. Answered when done. |
| `idle`: `{}` | Waits until everything queued has run. |

```text
> {"id":5,"method":"session.open"}
{"id":5,"result":{"session":1},"seq":440}
> {"id":6,"method":"session.call","params":{"session":1,"move":{"x":60,"feed":100}}}
{"id":6,"result":{"output":[],"machine":"ready (motors enabled)"},"seq":441}
> {"id":7,"method":"session.close","params":{"session":1}}
```

You can send calls ahead without waiting for the answers. When one is
refused, the calls the daemon received before it sent that answer are not
run, and are answered `cancelled`. A call that arrives after that runs,
even if you had not read the refusal when you sent it. So before you send a
move that depends on another one, such as a travel that needs a lift, wait
for the answer to the first. `session.close` always closes.

A session ends early when you call `machine.abort`, when its connection
closes, or when its client sends nothing for 300 s while nothing is queued.
A program that needs a longer pause sends a call that waits, such as
`TEMPERATURE_WAIT` or a `G4` followed by `idle`. If you send
`session.close` and then disconnect, the session ends normally.

The 300 s limit does not find every program that is stuck. Any request
counts, so one that only polls the state keeps its session open, and so
does a plugin with a timer running. `machine.abort` (in a job
`job.cancel`) and `estop` always work.

`machine.abort` also drops a job that waits to start behind the command it
ends. The `job.start` is answered `cancelled`, and the event log says so. A
job that is already starting or printing is not affected: the abort is
refused, and `job.cancel` ends the job.

The toolhead comes to rest at the end of the move under way or the one
after it, and the machine stays ready. An arc, and a move that feeds
filament, stop within about a second of motion. A long travel move without
filament runs to its end; only `estop` stops it at once. An abort during a
homing faults the machine, as it does on the console.

What a session set on the heaters and fans:

- A target or fan speed that was accepted but was still waiting behind the
  dropped motion is applied at the end if it is lower than the present one.
  An `M104 S0` that was answered always takes effect.
- When the client has left or gone silent, the heaters this session raised
  are turned off. A heater that somebody else has set since is left alone,
  also when they set the same target.
- After `session.close` or `machine.abort` the heaters keep their targets.

`G90`/`G91` and `M82`/`M83` go back to what they were before the session.
The console shows the G-code lines a session ran, except its moves, and
every call that was refused. The event log says how many moves it made.

**Driver registers.** Two methods give a program a register of a
stepper's TMC2209 or TMC5160, for example its microstep counter `MSCNT`
(106):

| method | params | does |
|---|---|---|
| `driver.reg.read` | `motor`: the stepper's name; `reg`: the register's address | Reads a register that can be read. |
| `driver.reg.write` | the same and `value` | Writes the microstep table of a TMC5160 (`reg` 96 to 105) while the motors are released. Every other register is refused: Kiseki sets it itself, or it is not safe to change. |

A plugin needs the word `driver-registers` in its `needs` to read, and
`driver-write` to write.

Both answer with the `value`, and with `usteps` and `reference_epoch` of
the stepper at the same moment. They are refused while anything moves or
is queued. During a job only a plugin command that the job itself runs may
use them, after an `idle`. While a session is open only its client may.
A read of `MSCNT` or `MSCURACT` (107) right after a move takes about
0.1 s, because it waits until the driver reports that the motor stands
still.

> **Warning:** a microstep table sets the current of each motor coil, and
> Kiseki does not check what is in it. A wrong table can heat the motor and
> the driver to about twice what your `run-current` does, or make the
> current jump. The table stays in the driver after the program that wrote
> it has ended. If a write fails or is interrupted, for example by an
> emergency stop, the table may be damaged. `M999` and a restart do not
> repair it: switch the motor supply off and on before you enable the
> motors again. That also brings back the driver's own table.

A table is lost when the driver loses its supply, and nothing writes it
again for you.

**Where a motor stands.** `steppers.<name>` has the motor's position in
microsteps (`usteps`), its driver and its settings. A position is worth
nothing any more once the motor was released or homed. The field
`reference_epoch` is another number after every such change, so keep it
with whatever you note about a position, and compare. Throw away what you
noted when `ks-printer` itself was started again: the numbers then start
over. From a fault until `M999` the position is not known and `usteps` is
`null`. The topic `event`
tells of the same changes as they happen. Such an event has the field
`motors`:

```text
{"topic":"event","data":{...,"message":"x homed","motors":{"change":"homed","axis":"x","motors":[{"name":"stepper-x","usteps":-1205,"reference_epoch":4294967311}]}}}
```

`change` is `enabled`, `disabled`, `homed` (also when the axis was homed
before), `unhomed`, `faulted`, `recovered` or `driver-setup`. In `faulted`,
and in the `disabled` at the end of a session, `usteps` is `null`, because
the motors stopped at a place that is not known.

For [excluding an object](#excluding-an-object), `job.objects` returns
the running job's objects with their outlines and the bed limits, and
`job.exclude_object {name, job?}` excludes one. The `job` object carries
`current_object`, `excluded_objects` and `object_count`.

A G-code file in the data directory downloads with `GET
/api/files/NAME` on the TCP port, with a token or the password's hash
where a login is required, as in [Printing](#printing):

```sh
curl -H "Authorization: Bearer $TOKEN" -OJ http://127.0.0.1:8780/api/files/benchy.gcode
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
| `heater calibrate HEATER TARGET [FAN]` | Measure a heater's model, save it and use it ([Calibration](09-calibration.md#heaters)). |
| `heater calibrate HEATER TARGET --pid` | Measure a heater's PID gains, save them and use them ([PID instead of a model](09-calibration.md#pid-instead-of-a-model)). |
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
| `mesh [show\|calibrate\|clear]` | Show, measure or clear the bed mesh ([Z tilt and bed mesh](09-calibration.md#z-tilt-and-bed-mesh)). |
| `probe-at X Y` | Measure the bed with the nozzle at X, Y. |
| `eddy status\|start\|accept\|abort` | The eddy probe and its calibration ([Calibrating the eddy probe](19a-eddy-probe.md#calibrating-the-eddy-probe)). |
| `resonance check\|measure X\|Y`, `resonance last [X\|Y]`, `resonance save X\|Y FILE`, `resonance apply X\|Y [SHAPER]` | Measure resonances and apply a shaper ([Measuring resonances](19e-accelerometer.md#measuring-resonances)). |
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
| `--listen ADDR[:PORT]` | The address of the web pages, the WebSocket API, uploads and the monitor's feed. A bare IP address (`0.0.0.0`, `192.168.1.5`, `::`) uses port 8780. `--listen 127.0.0.1` keeps the port on this computer. | `0.0.0.0:8780`, every address; `127.0.0.1:8780` with `--disable-web-auth` |
| `--no-listen` | Open no TCP port. Not with `--listen`. | |
| `--allow-origin ORIGIN` | On a port that needs a login: the only web origins that may connect, beside the printer's own addresses. On a loopback port without a login: a further origin that may connect. Repeatable ([Access](#access)). | every origin where a login is needed |
| `--require-token` | Require the password or an API token on a loopback port too. | only off loopback |
| `--disable-web-auth` | Require no login on any address, and allow pages from any origin. The port then stays on this computer unless `--listen` says otherwise. Not with `--require-token` or `--no-listen`. | off |
| `--static DIR` | The built web pages. | `web/dist`, if found |
| `--fw-tool PATH` | The `ks-fw` the daemon runs for the firmware build request, the images upload ([Through the daemon](05-flashing.md#through-the-daemon)) and flashing from the Setup page ([Flashing from the Setup page](05-flashing.md#flashing-from-the-setup-page)). In a checkout, give `target/debug/ks-fw` after `cargo build --bin ks-fw`. | the `ks-fw` beside `ks-printer` in a release package or a `scripts/deploy.sh` deploy; none in a checkout |
| `--sim-flash` | With `--sim` and `--fw-tool`: let the Setup page flash, running the `--fw-tool` program. For tests only: the daemon runs only a tool whose dry run says it touches no board, such as `crates/kiseki-printer/tests/fw-standin.sh`, and refuses a real `ks-fw`, which would reach a real board on this computer. A successful flash of a device named with `--sim-firmware-mismatch` makes it report the build its config needs. | a `--sim` daemon does not flash |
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
