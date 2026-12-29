# 6. Running Kiseki

This chapter is about the daemon that runs your printer: how it is started
as a systemd service, what its states mean, what happens at a fault, and who
may connect to it. It assumes a
[printer config](03-printer-configuration.md) and, for a real printer,
[flashed boards](05-flashing.md).

You use the printer from a browser; [The web interface](07-web-interface.md)
describes that.

## The daemon

A printer is run by `ks-printer serve`. This program is the *daemon*. It
owns the printer's boards, keeps the printer's state, runs one print job at
a time, and takes commands from any number of *clients*:

| client | what it is |
|---|---|
| [the web interface](07-web-interface.md) | pages the daemon serves to a browser |
| [`ks-tui`](08-terminal-interface.md) | a full-screen interface for a terminal |
| [`ks-gui`](09-touchscreen-interface.md) | an interface for a touchscreen on the printer |
| [`ks`](10-ks-tool.md) | a command-line tool |
| [Fluidd or Mainsail](16-fluidd-and-mainsail.md) | through `ks-moonraker` |
| your own programs | through the [API](14g-api.md) |

All clients see the same printer and share one G-code interpreter: `G90` and
`G91`, the feed rate and the E position are the same for every client.

## The service

On a printer, the daemon runs as the systemd user service `kiseki.service`,
which the [installer](14d-installer.md#the-service) offers to set up.

```sh
systemctl --user start kiseki             # start it
systemctl --user stop kiseki              # stop it, for example to flash
systemctl --user restart kiseki
systemctl --user status kiseki            # is it running, and why not
journalctl --user -u kiseki -f            # follow its messages
systemctl --user enable --now kiseki      # start it now, and by itself from then on
```

A user service stops when you log out, and starts when you log in. To run it
from boot to shutdown, turn on *lingering*, once:

```sh
sudo loginctl enable-linger $USER
```

Stopping the service cancels a running print, turns the heaters off and
releases the motors. If the daemon crashes, systemd starts it again after 5
s; a print is not resumed.

The daemon needs access to the serial devices
([Access to the boards](05-flashing.md#access-to-the-boards)).

### Real-time priority

The daemon asks for real-time priority for the threads that feed motion and
talk to the boards, so that other programs on a busy computer do not delay
them. Many Linux systems do not allow it to a normal user, and the
`LimitRTPRIO` line in the unit cannot raise the user's own limit. The daemon
then runs at normal priority, and `ks log` shows `real-time priority refused`.
To allow it, run this once, then restart the computer:

```sh
echo "$USER - rtprio 50" | sudo tee /etc/security/limits.d/kiseki.conf
```

Logging out and in again is not enough with lingering on, because the
user's services keep running with the old limit.

### Changing its options

The unit runs `ks-printer serve` with the config named in `KISEKI_CONFIG`.
To add an [option](14c-other-command-line-tools.md#serve), such as
`--listen 127.0.0.1`, change the `ExecStart` line in
`~/.config/systemd/user/kiseki.service`. Then:

```sh
systemctl --user daemon-reload
systemctl --user restart kiseki
```

An upgrade of Kiseki keeps your unit. To write a unit by hand, adapt
[`kiseki.service`](examples/kiseki.service).

### Running it by hand

For the simulator, or to see its messages, run the daemon in a terminal.
Stop the service first. Ctrl-C ends it.

```sh
ks-printer serve                                # the printer config, real boards
ks-printer serve --sim                          # the same, simulated
ks-printer serve --config FILE --sim            # another config
```

It prints warnings about the config, then the addresses it listens on.
`0.0.0.0` means every address of the computer.

### Signals

| signal | effect |
|---|---|
| SIGINT (Ctrl-C), SIGTERM | Cancel a running job and shut down: heaters off, boards halted, motors released. A second signal exits at once. |
| SIGUSR1 | Emergency stop. The daemon keeps running. |
| SIGHUP | Reload the config, and with it the password, and read the token file again. |

## States

The daemon reports the printer in one of these states. The web interface and
`ks-tui` show it in their top bar, and `ks status` on its first line.

| state | meaning |
|---|---|
| `config-error` | The config does not load. The daemon stays up so that you can see the errors and fix them, on the [Setup page](07-web-interface.md#setup-the-config-editor) or in the file, then [reload](#reloading-the-config). |
| `no-device` | The config loaded, but a board is missing, off or does not answer. The daemon tries again every 2 s. |
| `connecting` | The daemon is bringing the boards up: identifying them, setting up the drivers and synchronising the clocks. |
| `idle` | The printer is up and no job runs. Console commands and G-code are accepted. |
| `printing` | A job is running, pausing or cancelling. |
| `paused` | A job is paused. |
| `faulted` | A fault stopped the printer. Only Recover and Reconnect bring it back. |
| `shutdown` | The daemon is shutting down. |

The work done in `connecting` is called *bring-up*: the daemon finds
each board, checks that it runs firmware built for this config, sets up
its stepper drivers, and synchronises its clock with the host's. A
failed bring-up leaves the printer in `no-device`, and the error names
the board and the reason.

The motors are released when the printer comes up. Homing and print jobs
turn them on. Send `M17` before you move from the console.

## Faults and the emergency stop

A *fault* is anything that leaves the printer in a state Kiseki cannot
vouch for: a board that reports an error, a link that fails, a board that
stops answering, a heater that leaves its limits, a move that does not
end where it should. On a fault the daemon turns every heater off and
halts every board. The motors stay enabled, so that Z keeps holding. The
axes lose their homing, and every waiting command is dropped. A running
print fails.

Nothing recovers by itself. While the printer is faulted, motion and heater
commands are refused. Find and fix the cause, then press **Recover** in the
web interface, or send `M999` or `ks recover`. This clears the faults,
synchronises the clocks again and brings the printer back to `idle`, with
every axis unhomed. When a link was lost, recovering is not enough:
**Reconnect** once the board is back ([Losing a board](#losing-a-board)).

A printer left faulted releases its motors after `faulted-release-timeout`
in the `machine` node, 600 s by default. A `recover` before then cancels
the release.

The *emergency stop* is a fault you cause on purpose. It turns every
heater off and halts every board at once, without waiting for anything
queued, and cancels every waiting command. It is *latched*: it survives a
restart of `ks-printer`, and only a `recover` sent after the stop clears
it. `M999` does not clear it, so a G-code file cannot undo a stop. You can
send it from every client:

* the **EMERGENCY STOP** button of the web interface, **STOP** on a
  phone ([The emergency stop](07-web-interface.md#the-emergency-stop));
* `ks estop`, on the computer that runs the daemon;
* the G-code `M112`, on any console, in a print file or in a macro
  ([Emergency stop](14b-supported-gcode.md#emergency-stop));
* a button wired to a board
  ([An emergency stop button](03i-other-settings.md#an-emergency-stop-button));
* Ctrl-\ pressed twice in `ks-tui`
  ([The terminal interface](08-terminal-interface.md));
* the signal SIGUSR1 to `ks-printer`, which works even when no client
  can connect.

### Three ways to stop

Three commands stop something. They differ in what they stop and in the
state they leave. In the web interface, **Cancel** is in the Job panel and
**Abort** in the Machine panel, under **More**. In a terminal they are
`ks abort`, `ks cancel` and `ks estop`.

| command | stops | afterwards |
|---|---|---|
| Abort | The console command that is running: a move, homing, probing, a heat wait, a dwell. Refused while a job is printing or paused. | An aborted move or homing faults the printer, so you must recover. An aborted resonance measurement does not fault. An aborted heat wait sets the targets to 0. Commands that were waiting still run. |
| Cancel | The print job. | Motion stops along the path once the move under way has finished. Heaters and fans are turned off; the motors stay enabled and the axes homed. |
| Emergency stop | Everything, at once. | Every heater is off and every board halted. Waiting commands are cancelled. The motors stay enabled until `faulted-release-timeout`. Only **Recover** clears it. |

## Print jobs

You start a print from the web interface's **Files** panel, or upload and
start one with **Upload & Print…** in the **Job** panel, which also controls
the running print. `ks` does the same
[in a terminal](10-ks-tool.md#printing). Print files are kept in `files/` in
the [data directory](14d-installer.md#the-data-directory), and every printer
that uses that directory shares them.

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
* **After a crash or a power cut**, the job is shown as `interrupted`, with
  the line it reached. It cannot be resumed.

Progress counts the lines that have run, not the lines read ahead. A
`G28` in a file cannot be interrupted by a pause or a cancel.

## Losing a board

**A device is missing at start.** If a board is unplugged, off or has the
wrong id, the printer stays `no-device` and tries again every 2 s.

**A device is lost later.** If a cable is pulled or a board resets, the
printer faults and a running print fails. The board stops by itself. Nothing
reconnects automatically: once the board is back, press **Reconnect** in the
Machine panel, or run `ks reconnect`.

**Reconnecting** ends the session and brings the boards up again. Heaters
are turned off and the motors are released. Homing, heater targets and the
G-code modes are lost.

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
the same board is refused, with a message that names the owner. A flash
from the Setup page is the exception: the daemon releases its boards for
it and takes them back afterwards. Run all
Kiseki programs as the same user, without `sudo`. A system service
without `XDG_RUNTIME_DIR` must set `KISEKI_LOCK_DIR` for every Kiseki
program.

## Reloading the config

A reload reads the config file again. Press **Reload config** in the Machine
panel, or **Save and apply** on the Setup page, or run `ks reload`.

* If no setting changed, nothing happens: homing and temperatures stay.
  Comments and layout do not count, except that an edit which moves a
  `gcode-macro` to other lines is a change.
* If it does not load, the errors are shown and the running printer is not
  touched.
* If it changed, the session ends as for `reconnect`, which releases the
  motors, and the printer comes up with the new config. With a CAN device
  this takes about its host-loss timeout, and with the timeout `off` it
  needs `--force-can-reset` ([Losing a board](#losing-a-board)).

A reload is refused while a print runs or is paused. A reload asked for
while the printer is `connecting` waits for the connection to finish and
then runs. A change to a command-line option needs a restart.

If the config does not load when `ks-printer` starts, the daemon stays up in
the state `config-error` and shows the errors. Fix the file, then reload.

## Access

Anyone who can talk to the daemon can move the printer and heat it. It can
be reached in two ways:

* **The TCP port** serves the web interface, the monitor and the API. By
  default it listens on port 8780 of every address of the computer, and asks
  for the password. Only an
  [upload from a slicer](06a-access-in-detail.md#uploads-from-a-slicer),
  which can start a print, needs none.
* **The Unix socket** can be opened only by the user that runs the
  daemon. `ks` uses it, and it never asks for a login.

### The password

The password is `kiseki` until you set your own in the printer config. Do
that before you leave the printer on a network:

```kdl
machine {
    password "my own password"
}
```

A browser stays logged in for a year, or until you choose **Log out**. While
the login form is shown, the page cannot stop the printer: use the power
switch, or `ks estop` on the printer's computer.

If the config does not load when the daemon starts, the password is `kiseki`
until it does, so that a typing error cannot lock you out.

> **Note:** The daemon is meant for a home or workshop network that you
> trust. There is no encryption: someone who can watch the network traffic
> can log in with what they see.

### On this computer only

To keep the printer off the network, add `--listen 127.0.0.1` to the service
([Changing its options](#changing-its-options)). The port then needs no
login. From another computer, forward it over ssh and open
`http://127.0.0.1:8780/` there:

```sh
ssh -L 8780:127.0.0.1:8780 <printer-host>
```

Any user of the printer's computer can open that port. `--no-listen` opens
none at all, which leaves `ks` and `ks-tui`.

### API tokens

A program logs in with an *API token*. Make one for each program or person,
on the printer's computer:

```sh
ks-printer token add laptop          # prints the token, once
ks-printer token list                # the names only
ks-printer token remove laptop
```

Removing a token closes the connections that use it. The Kiseki programs
read a token, or the password, from the environment variable `KISEKI_TOKEN`:

```sh
read -rs KISEKI_TOKEN && export KISEKI_TOKEN    # type it; it is not shown
```

`--token` works too, but shows the secret in the process list.
[Access in detail](06a-access-in-detail.md) has the exact rules: which web
pages may connect, wrong guesses, the token file, and the options that turn
the login off or on.

## Which printer config

Kiseki's programs look for the printer config in this order:

1. `--config FILE`;
2. the file named by `$KISEKI_CONFIG`;
3. `$XDG_CONFIG_HOME/kiseki/printer.kdl`, which is
   `~/.config/kiseki/printer.kdl` by default.

When they find none, the error names all three places. Only
`ks-printer serve` starts without one: it drives nothing, and waits until
you write a config, on the
[Setup page](07-web-interface.md#setup-the-config-editor) or by hand, and
reload.

Inside the config, an `include "<file>"` is looked for beside the including
file, then in each `--include-dir`, then in the directory above the
including file's if that is Kiseki's own `configs/` (a directory of that
name with `boards/`, `macros/`, `machines/` and `printers/` in it). A board file is looked for in each
`--board-dir`, then in the config's directory, in `boards/` beside it and in
`../boards/`. An installed release then also searches its own `configs/` and
`configs/boards/`, so `include "printers/sovol-zero.kdl"` works from a
config anywhere.
