# 10. Other commands

`ks-printer` does more than run the daemon. It can check a config, run
G-code or print a file and then exit, manage the API tokens, and play
back a recording of the printer's statistics. This chapter describes
those commands, and `ks monitor`, which shows the statistics live. Read
[Running Kiseki](06-running-kiseki.md) first: the one-shot commands
behave like the daemon in most things, and this chapter describes only
where they differ.

```text
ks-printer check  [--config FILE] [OPTIONS]
ks-printer run    [--config FILE] [OPTIONS] FILE
ks-printer exec   [--config FILE] [OPTIONS] LINE...
ks-printer exec   [--config FILE] [OPTIONS] --file FILE [--stats]
ks-printer token  add|list|remove [--config FILE] [--data DIR] [NAME]
ks-printer replay [OPTIONS] FILE
```

## One-shot commands

A *one-shot command* starts the same core as the daemon, does one thing
and exits. It is useful for checking a config, in scripts, and for
experiments on the simulator.

| command | does |
|---|---|
| `check` | Loads and checks the config and prints a summary, or its errors. Opens no device. With `--effective` it prints the merged config instead. |
| `run FILE` | Prints FILE as a job, with progress, and with pause, resume and cancel. `print` is another name for it. |
| `exec LINE...` | Runs console lines in order, one per argument; `-` reads them from standard input. Stops at the first line that fails. |
| `exec --file FILE [--stats]` | Runs the file's lines as console G-code, with lookahead across them and no job; `-` reads standard input. `--stats` adds motion statistics. |

Every command but `check` brings the printer up, does its work and shuts
the printer down: every board is halted, the heaters are turned off and
the motors are released. As on the console, a move does not enable the
motors: start with `M17` or a `G28`, which turns them on before it
homes.

Unless you give `--socket` or `--listen`, a one-shot command opens no
socket, and no client can reach it. Unless you give `--data`, it uses a
temporary data directory of its own, removed when it exits.

On real boards, a one-shot command needs the boards for itself. If a
running daemon owns them, the command is refused: use `ks` instead. It is
also refused, with exit code 3, while the daemon's emergency stop is
latched. Start the daemon and run `ks recover` first.

On a terminal, `exec` shows on standard error how many lines it has run
(`250 lines`), redrawn every 100 lines and once more at the end when at
least 100 ran. The count is erased before any other output, and not
shown with `--quiet`.

### Checking a config

`ks-printer check` loads the config with everything it includes and
checks it, as the daemon would, then prints a summary. It exits 0 when
the config loads and 1 when it does not. Without `--sim`, it also refuses
what a real start refuses before opening anything: something the config
describes for which no firmware can be built. With `--sim`, it checks the
config as the simulator loads it.

A config built from includes is hard to read in pieces. `ks-printer check
--effective` prints it as one file: the includes merged, `remove` lines
applied, one node per line with a comment naming the file and line that
wrote it, and each value on the line that was written elsewhere. Values
set in your file and values kept from the included one are then easy to
tell apart.

```text
device "toolhead" board="sovol-zero-toolhead" {  // ../printers/sovol-zero.kdl:50
    link "can" interface="can0" id="toolhead" bitrate=1000000  // crankyfrank.kdl:39
}
```

* The merged config goes to standard output, and nothing else does. The
  check's warnings and errors go to standard error, and the exit code is
  the check's. A config whose files do not merge, because of a syntax
  error or a `remove` of something that is not there, prints only the
  errors.
* The output is valid KDL that loads to the same printer when saved beside
  the original config. Boards are looked for from there. A relative path
  written in an included file in another directory, such as a plugin's
  `path=` or a macro's `gcode file=`, is rewritten relative to the
  original config, with a comment saying so.
* The saved data (`<printer>.saved-data.kdl`) is merged in as the last
  layer, so the output already holds the calibrations.
* `ks-device board check --effective FILE` prints a board file with its
  `based-on` chain merged the same way.

### Running a G-code file

```sh
(echo M17; cat data/test-data/square.gcode) | ks-printer exec --config configs/printers/ender3-skr-mini-test-fixture.kdl \
    --sim --sim-start 20,20,3 --quiet --file - --stats
```

```text
18 lines ok; machine ready (motors enabled)
motion: 9 moves (9 queued), 1 dwells, 1 runs, 1 full stops inside runs; 689.6 mm planned over 7.975 s; junction speed mean 2.5 mm/s, max 5.0 mm/s; 0 unknown commands skipped
  device main: least queued motion 149.9 ms, 0.000 s below the 100 ms guarantee
  device main: 67 segments (4/s), 871 B (58 B/s), 176 classic CAN frames (12/s, plus one ack frame per segment back)
```

`least queued motion` is the smallest amount of motion a device had in
its queue during the run. It should stay above 100 ms. If the run set
heater targets, `--stats` also reports how closely each heater held its
target; `data/test-data/heat.gcode` is an example.

### Running a print job

```sh
ks-printer run --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim data/test-data/small-print.gcode
```

```text
running  53.7% line 26/58 layer 1 Z0.20 0:03:24 left ~0:02:56 hotend 200/200 bed 60/60
done 100.0% line 58/58 layer 2 0:03:38 left ~0:00:00 hotend 199/200 bed 60/60
job done: 58 lines of 58, 0:03:38 elapsed (0:00:00 paused); machine configured
```

On a terminal the progress is one live line, and the keys `p`, `r` and
`c` pause, resume and cancel. Otherwise a line is printed every 10 s of
machine time. A simulated run goes too fast for the keys; add
`--sim-pace 1` to run it at real time. Pause, cancel and the end of a job
behave as in the daemon
([Pause, cancel and how a job ends](06-running-kiseki.md#pause-cancel-and-how-a-job-ends)).

For the large `data/test-data/test-print.gcode`, 23 000 lines, use a
release build.

### Options

`--config` may be left out when `$KISEKI_CONFIG` or the XDG file names the
printer config
([Which printer config](06-running-kiseki.md#which-printer-config)). It
may stand before or after the command. The command's other
options and arguments may come in any order:
`ks-printer run --config CONFIG --sim FILE`. `ks-printer run --help`
lists them.

`check` takes only `--board-dir`, `--include-dir`, `--sim` and
`--effective`. `run` and `exec` take all of these:

| option | meaning |
|---|---|
| `--sim` | Simulate the config's boards. |
| `--sim-pace N` | Run simulated time at N times real time. Without it a one-shot command runs as fast as the computer allows. |
| `--sim-realtime` | Run the simulator on the real clock. Unlike `--sim-pace 1`, the run is not repeatable. |
| `--sim-seed N` | The simulation's random seed, for link jitter and bed bumps. The same seed gives the same run. Default 1. |
| `--sim-start X,Y,Z` | Where the simulated toolhead is before homing, in mm. |
| `--sim-bed-tilt C,BX,BY` | Tilt the simulated bed: an offset C in mm, and slopes BX and BY. |
| `--sim-bed-surface BOWL,TWIST,BUMPS` | Shape the simulated bed, in mm. |
| `--sim-rotor-error MOTOR:HARMONIC[:up\|:down]:POINTS` | Give a simulated motor a position error that repeats with its electrical cycle (four full steps), as a real stepper has. `HARMONIC` is the number of periods per cycle; `up` or `down` limits it to one direction of rotation (up: the driver's microstep counter counts up). `POINTS` is `SPEED/AMPLITUDE/PHASE[,...]` with rising speeds, in mm/s of motor travel (0.1 to 10000), µm (at most one full step) and degrees (at most 3600 either way). Between two points the phase goes straight from one number to the other: to pass 360, write `350` and `370`. `HARMONIC` is at most 64. Repeatable; errors of one motor add up. The motor must be one that moves the toolhead. Example: `belt-x:1:20/15/30,60/5/0`. Only the simulated accelerometer feels it: the config needs an `accelerometer`. Not with `--sim-realtime`. |
| `--sim-mscnt MOTOR:COUNTS` | Where the microstep counter (`MSCNT`, 0 to 1023) of a simulated motor's driver stands at the start. A real driver keeps its counter while it has power, also when the board or Kiseki restarts, so it can stand anywhere. Repeatable, once per motor. Default 0. Example: `belt-x:400`. |
| `--sim-firmware-mismatch DEVICE` | The simulated device `DEVICE` runs firmware that was not built for the config: it reports another build hash, and the bring-up refuses it as it would a real board. Repeatable. For trying the Setup page's Firmware tab. A name that is not a device of the config is refused at start, or, when the config does not load then, by each bring-up. |
| `--sim-pty`, `--sim-scale S` | With `--sim-realtime`: put each simulated device on a pseudo-terminal; run simulated time at S times real time. |
| `--unknown POLICY` | What to do with unknown G-code: `harmless` (the default: skip the harmless ones, refuse the rest), `error`, `warn` (skip all; unsafe on a real printer) or `ignore=M201,...`. A tool change `T<n>` is not skipped unless `ignore=` names it. See [Supported G-code](11-supported-gcode.md). |
| `--stop-at-corners` | Stop at every junction: lookahead off. |
| `--merge-tolerance U` | The segment merge tolerance of every motor, in microsteps, 0 to 1. Default: each device's `merge-tolerance` in the config. |
| `--allow-firmware-mismatch` | Bring a device up although its firmware was not built for this config (other options, board, link or chip), with a warning for each. For development. |
| `--force-can-reset` | Reset the CAN node ids although another host seems active, and do not wait for the boards' previous host to time out. Needed after a restart when a CAN device has `host-loss-timeout "off"`. Not with `--sim`. |
| `--board-dir DIR`, `--include-dir DIR` | Further search directories. Repeatable. |
| `--no-rt` | Do not ask for real-time thread priority. |
| `--socket PATH` | Serve the API on this Unix socket while the command runs, so that `ks --socket PATH` can watch or cancel it. |
| `--listen ADDR[:PORT]` | Serve the API on this TCP address while the command runs. A bare IP address uses port 8780. |
| `--telemetry` | Serve the monitor's feed on the `--listen` port, for `ks monitor`. Needs `--listen`. |
| `--data DIR` | The [data directory](01-getting-started.md#the-data-directory). The default is a temporary one, removed at exit, with no latch and no job journal. On real boards the daemon's emergency-stop latch is still read from the default data directory. |
| `--quiet` | Print only errors and the final line. |

The daemon takes the same simulator and machine options
([Options of ks-printer serve](06-running-kiseki.md#options-of-ks-printer-serve)).

### Exit codes and signals

| code | meaning |
|---|---|
| 0 | Done: the job finished, every line succeeded, or the config loads. |
| 1 | A line or the job failed, the printer faulted (an emergency stop included), `check` found errors, or the file cannot be read. |
| 2 | The job was cancelled, by a key or by another client. |
| 3 | Not ready: a config error, a missing device, a failed bring-up, a latched emergency stop, or a board owned by another program. |
| 64 | Usage error. |
| 70 | An internal error. The printer was halted. |
| 130 | A first Ctrl-C or SIGTERM: the job was cancelled, or the queue was cleared and the running line aborted. |
| 131 | A second Ctrl-C or SIGTERM: an emergency stop. When the second signal came during the shutdown, the boards were already halted. |

SIGUSR1 is an emergency stop, and the command then exits 1. A third
Ctrl-C or SIGTERM exits at once, with 131. SIGHUP is ignored: a one-shot
command does not reload its config.

## API tokens

`ks-printer token` adds, lists and removes the API tokens that let a
client log in to the daemon's TCP port. It works whether or not the
daemon runs, and does not load the config: it only takes the config
file's name, which names the printer.

```sh
ks-printer token add --config printer.kdl laptop    # prints the token, once
ks-printer token list --config printer.kdl          # the names only
ks-printer token remove --config printer.kdl laptop
```

`--data DIR` names the data directory that holds the tokens. A running
daemon sees a change within a second, and closes the connections of a
removed token. [Access](06-running-kiseki.md#access) explains when a
token is needed, where the file is, and how a client sends a token.

## Telemetry and the monitor

The daemon keeps live statistics of the printer: the motion, the queues
on each device, the links and the clocks. It serves them on its TCP port,
to the web interface's **Monitor** tab
([The Monitor tab](07-web-interface.md#the-monitor-tab)) and to `ks
monitor` in a terminal. Telemetry is on by default. `--no-telemetry`
turns it off, and a daemon started with `--no-listen` has no port to
serve it on.

A one-shot command serves the same feed when you give it `--telemetry`
and `--listen ADDR:PORT`:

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

### Playing back a recording

`ks-printer replay FILE` serves a recording made with `ks monitor
--record`, together with the web pages, on `127.0.0.1:8780`. It needs no
config and no printer. The web interface opens on the Monitor tab, says
that it shows a recording, and disables its emergency stop, since there
is nothing to stop.

| option | meaning | default |
|---|---|---|
| `--speed N` | Playback speed; 0 is as fast as possible. | 1 |
| `--no-skip` | Play the gaps in the recording instead of skipping them. | skip |
| `--listen ADDR[:PORT]` | The address to serve on. An address that is not loopback is open to the network with no login. | `127.0.0.1:8780` |
| `--static DIR` | The built web pages. | `web/dist`, if found |

Watch a replay in a terminal with `ks monitor`. With `--plain`, it ends
by itself when the recording does. To try the monitor without a printer,
play the recording that comes with the source:

```sh
ks-printer replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --speed 20 &
ks monitor --plain
```

[`docs/monitor.md`](../monitor.md) describes the feed, the recording
format and every figure the monitor shows.
