# 10. Other commands

`ks-printer` can also run a single command and exit, without staying
up as a service. This is useful for checking a config, for scripts and for
experiments on the simulator. This chapter covers those one-shot commands
and `ks-printer replay`; the terminal monitor is `ks monitor`.

## One-shot commands

```text
ks-printer check --config CONFIG [OPTIONS]
ks-printer run --config CONFIG [OPTIONS] FILE
ks-printer exec --config CONFIG [OPTIONS] LINE...
ks-printer exec --config CONFIG [OPTIONS] --file FILE [--stats]
```

| command | does |
|---|---|
| `check` | Loads and validates the config and prints a summary. Opens no device. With `--effective` it prints the merged config instead (see below). |
| `run FILE` | Prints FILE as a job, with progress, pause, resume and cancel. `print` is another name for it. |
| `exec LINE...` | Runs console lines in order, one per argument; `-` reads them from stdin. Stops at the first line that fails. |
| `exec --file FILE [--stats]` | Runs the file's lines as console G-code, with lookahead across them and no job. `--stats` adds motion statistics. |

Except for `check`, each command brings the printer up, does its work and
shuts the printer down: every device is halted, heaters are turned off and
the **motors are released**.

As on the console, `exec` lines do not enable the motors. Start with
`M17`.

On a terminal, `exec` shows the number of lines processed (`250 lines`) on
stderr, redrawn on one line every 100 lines and once more at the end when
at least 100 ran. It is wiped before any other output and not shown with
`--quiet`.

On real devices a one-shot command needs the boards for itself. If a
running `ks-printer` owns them, the command is refused; use
`ks` instead. It is also refused (exit code 3) while an emergency
stop is latched: start `ks-printer` and run `ks recover`
first.

### `check --effective`

A config built from includes is hard to read in pieces. `ks-printer
check --effective` prints it as one file: the includes merged, `remove`
lines applied, one node per line with a comment naming the file and line
that wrote it (and each value on it that was written elsewhere). Values
set in your file and values kept from the included one are then easy to
tell apart.

```text
device "toolhead" board="sovol-zero-toolhead" {  // ../printers/sovol-zero.kdl:50
    link "can" interface="can0" id="toolhead" bitrate=1000000  // crankyfrank.kdl:39
}
```

* The merged config goes to standard output, nothing else; the check's
  warnings and errors go to standard error, and the exit code is the
  check's: 1 when the config does not load, or (without `--sim`) when a
  real start refuses it. A config whose files do not
  merge (a syntax error, a `remove` of something that is not there)
  prints only the errors.
* The output is valid KDL that loads to the same printer when saved beside
  the original config: boards are looked for from there, and a relative
  path written in an included file in another directory (a plugin's
  `path=`, a macro's `gcode file=`) is rewritten relative to it, with a
  comment saying so. The saved data (`<printer>.saved-data.kdl`) is
  merged in as the last layer, so the text already holds the calibrations.
* `ks-device board check --effective FILE` prints a board file with its
  `based-on` chain merged the same way.

### Options

`--config` may be left out when `$KISEKI_CONFIG` or the XDG file names the
printer config ([Running Kiseki](06-running-kiseki.md), "Which printer
config").

The command comes first, then options (`--config CONFIG` among them,
before or after the command) and the command's own arguments in any order:
`ks-printer run --config CONFIG --sim FILE`. `ks-printer run --help` lists them. `check` takes only
`--board-dir`, `--include-dir` and `--sim`.

| option | meaning |
|---|---|
| `--sim` | Simulate the config's devices. |
| `--sim-pace N` | With `--sim`: run at N times real time. Without it a one-shot command runs as fast as possible. |
| `--sim-realtime` | With `--sim`: run on the real clock. |
| `--sim-seed N` | The simulation's random seed (link jitter, bed bumps). |
| `--sim-start X,Y,Z` | Where the simulated toolhead is before homing. |
| `--sim-bed-tilt C,BX,BY`, `--sim-bed-surface BOWL,TWIST,BUMPS` | An uneven simulated bed. |
| `--sim-pty`, `--sim-scale S` | With `--sim --sim-realtime`: put the simulated devices on ptys; run simulated time at S times real time. |
| `--unknown POLICY` | What to do with unknown G-code: `harmless` (default), `error`, `warn` or `ignore=M201,...`. See [Supported G-code](11-supported-gcode.md#everything-else-the-unknown-command-policy). |
| `--stop-at-corners` | Turn lookahead off. |
| `--merge-tolerance U` | The segment merge tolerance in microsteps, 0 to 1. |
| `--allow-firmware-mismatch` | Bring the printer up although a device's firmware was not built for this config (other options, board, link or CPU), with a warning per device. Command line only, in every mode. For tests. |
| `--force-can-reset` | Reset CAN node ids although another host seems to be active, and do not wait for the devices' previous host to time out. Needed after a restart, reconnect or reload when a CAN device has `host-loss-timeout "off"`. |
| `--board-dir DIR`, `--include-dir DIR` | Extra search directories; repeatable. |
| `--no-rt` | Do not ask for real-time thread priority. |
| `--telemetry` | Serve the monitor feed on the `--listen` port; see [below](#telemetry-and-the-monitor). |
| `--quiet` | Print only errors and the final line. |
| `--socket PATH`, `--listen ADDR[:PORT]` | Listen for clients (a bare IP address uses port 8780), so that `ks --socket PATH` can watch or cancel the run. |
| `--data DIR` | The [data directory](01-getting-started.md#the-data-directory) (print files in `DIR/files/`, this printer's state in `DIR/state/<printer>/`). The default is a temporary one that is removed at exit; on real devices the daemon's emergency-stop latch is still read from the default data directory. |

### Exit codes and signals

| code | meaning |
|---|---|
| 0 | Done: the job finished, every line succeeded, or the config loads. |
| 1 | A line or the job failed, the machine faulted, `check` found errors, or the file cannot be read. |
| 2 | The job was cancelled. |
| 3 | Not ready: a config error, a missing device, a failed bring-up, a latched emergency stop, or a board owned by another process. |
| 64 | Usage error. |
| 70 | An internal error; the machine was halted. |
| 130 | Ctrl-C or SIGTERM: the job was cancelled, or the line was aborted. |
| 131 | A second Ctrl-C or SIGTERM: emergency stop. Also when a second stop comes during or after the shutdown and was counted: its halt then reaches devices already halted. |

SIGUSR1 is an emergency stop.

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

`least queued motion` is the smallest amount of motion a device had in its
queue during the run. It should stay above 100 ms.

If the run set heater targets, `--stats` also reports how well each heater
held its target. `data/test-data/heat.gcode` is an example.

### Running a print job

```sh
ks-printer run --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim data/test-data/small-print.gcode
```

```text
running  53.7% line 26/58 layer 1 Z0.20 0:03:24 left ~0:02:56 hotend 200/200 bed 60/60
done 100.0% line 58/58 layer 2 0:03:38 left ~0:00:00 hotend 199/200 bed 60/60
job done: 58 lines of 58, 0:03:38 elapsed (0:00:00 paused); machine configured
```

On a terminal the progress is one live line, and the keys `p`, `r` and `c`
pause, resume and cancel. Otherwise a line is printed every 10 s of
machine time. A simulated run in virtual time is too fast for the keys;
add `--sim-pace 1`.

Pause, cancel and the end states of a job behave as described in
[Running Kiseki](06-running-kiseki.md#pause-cancel-and-how-a-job-ends).

For the large `data/test-data/test-print.gcode` (23 000 lines) use a
release build.

## Telemetry and the monitor

The daemon serves its live statistics (motion, the links, the devices) by
itself, on its TCP port: to the web Monitor page
([Running Kiseki](06-running-kiseki.md#the-web-pages)) and to
`ks monitor`. A one-shot has the same feed with `--telemetry` and
`--listen ADDR:PORT` (`--telemetry` alone is refused: nothing would read
it); there is no separate telemetry socket and no `kiseki-monitor`
program any more.

```sh
ks-printer run --config configs/printers/trident-manta-ebb36.kdl --sim --sim-pace 1 \
    --telemetry --listen 127.0.0.1:8780 data/test-data/test-print.gcode
ks monitor            # in a second terminal
```

| invocation | does |
|---|---|
| `ks monitor` | terminal UI of the daemon at `127.0.0.1:8780` |
| `ks monitor --url HOST:PORT` | another daemon |
| `ks monitor --token TOKEN\|PASSWORD` | with an API token or the password (a daemon that needs one; without `--token`, `KISEKI_TOKEN`) |
| `ks monitor --plain` | one line per second instead of the UI |
| `ks monitor --record run.jsonl.gz` | also record to a file (gzip when the name ends in `.gz`) |
| `ks-printer replay run.jsonl.gz --speed 4` | serve a recording and the web pages on `127.0.0.1:8780` |

`ks monitor` needs the daemon's TCP port; a daemon started with
`--no-listen` has no monitor. The feed has no TLS: use a tunnel across a
network. `replay` needs no config and no machine, and the Monitor page of
the built web app works against it offline (`--listen ADDR:PORT`, `--no-skip`
to play gaps in the recording, `--static DIR` for the web files). Watch a
replay in the terminal with `ks monitor`, which ends by itself with
`--plain` when the recording does.

To try the monitor without a printer, replay the included recording:

```sh
ks-printer replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --speed 20 &
ks monitor --plain
```

The reference is [`docs/monitor.md`](../monitor.md).
