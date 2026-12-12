# 7. Other commands

`kiseki-printer` can also run a single command and exit, without staying
up as a service. This is useful for checking a config, for scripts and for
experiments on the simulator. This chapter covers those one-shot commands
and `kiseki-monitor`.

## One-shot commands

```text
kiseki-printer --config FILE [OPTIONS] check
kiseki-printer --config FILE [OPTIONS] run FILE
kiseki-printer --config FILE [OPTIONS] exec LINE...
kiseki-printer --config FILE [OPTIONS] exec --file FILE [--stats]
```

| command | does |
|---|---|
| `check` | Loads and validates the config and prints a summary. Opens no device. |
| `run FILE` | Prints FILE as a job, with progress, pause, resume and cancel. `print` is another name for it. |
| `exec LINE...` | Runs console lines in order, one per argument; `-` reads them from stdin. Stops at the first line that fails. |
| `exec --file FILE [--stats]` | Runs the file's lines as console G-code, with lookahead across them and no job. `--stats` adds motion statistics. |

Except for `check`, each command brings the printer up, does its work and
shuts the printer down: every device is halted, heaters are turned off and
the **motors are released**.

As on the console, `exec` lines do not enable the motors. Start with
`M17`.

On real devices a one-shot command needs the boards for itself. If a
running `kiseki-printer` owns them, the command is refused; use
`kiseki-cli` instead. It is also refused (exit code 3) while an emergency
stop is latched: start `kiseki-printer` and run `kiseki-cli recover`
first.

### Options

Options go before the command.

| option | meaning |
|---|---|
| `--sim` | Simulate the config's devices. |
| `--pace N` | With `--sim`: run at N times real time. Without it a one-shot command runs as fast as possible. |
| `--realtime` | With `--sim`: run on the real clock. |
| `--seed N` | The simulation's random seed (link jitter). |
| `--sim-start X,Y,Z` | Where the simulated toolhead is before homing. |
| `--sim-bed-tilt C,BX,BY`, `--sim-bed-surface BOWL,TWIST,BUMPS` | An uneven simulated bed. |
| `--sim-pty`, `--sim-scale S` | With `--sim --realtime`: put the simulated devices on ptys. |
| `--unknown POLICY` | What to do with unknown G-code: `harmless` (default), `error`, `warn` or `ignore=M201,...`. See [Supported G-code](08-supported-gcode.md#everything-else-the-unknown-command-policy). |
| `--stop-at-corners` | Turn lookahead off. |
| `--merge-tolerance U` | The segment merge tolerance in microsteps, 0 to 1. |
| `--allow-firmware-mismatch` | Bring the printer up although a device's firmware was not built for this config (other options, board, link or CPU), with a warning per device. Command line only, in every mode. For tests. |
| `--force-can-reset` | Reset CAN node ids although another host seems to be active. |
| `--board-dir DIR`, `--include-dir DIR` | Extra search directories; repeatable. |
| `--no-rt` | Do not ask for real-time thread priority. |
| `--telemetry[=PATH\|ADDR:PORT]` | Publish telemetry; see [below](#telemetry-and-the-monitor). |
| `--quiet` | Print only errors and the final line. |
| `--socket PATH`, `--listen ADDR:PORT` | Listen for clients, so that `kiseki-cli --socket PATH` can watch or cancel the run. |
| `--data DIR` | The data directory. The default is a temporary one that is removed at exit. |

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
(echo M17; cat configs/printers/square.gcode) | kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl \
    --sim --sim-start 20,20,3 --quiet exec --file - --stats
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
held its target. `configs/printers/heat.gcode` is an example.

### Running a print job

```sh
kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim run configs/printers/small-print.gcode
```

```text
running  53.7% line 26/58 layer 1 Z0.20 0:03:24 left ~0:02:56 hotend 200/200 bed 60/60
done 100.0% line 58/58 layer 2 0:03:38 left ~0:00:00 hotend 199/200 bed 60/60
job done: 58 lines of 58, 0:03:38 elapsed (0:00:00 paused); machine configured
```

On a terminal the progress is one live line, and the keys `p`, `r` and `c`
pause, resume and cancel. Otherwise a line is printed every 10 s of
machine time. A simulated run in virtual time is too fast for the keys;
add `--pace 1`.

Pause, cancel and the end states of a job behave as described in
[Running Kiseki](06-running-kiseki.md#pause-cancel-and-how-a-job-ends).

For the large `configs/printers/test-print.gcode` (23 000 lines) use a
release build.

## Telemetry and the monitor

The daemon serves its telemetry to the web Monitor page by itself
([Running Kiseki](06-running-kiseki.md#the-web-pages)). With
`--telemetry`, `kiseki-printer` (the daemon or a one-shot) also publishes
the live statistics about motion, the links and the devices on a raw
socket, which `kiseki-monitor` displays.

```sh
kiseki-printer --config configs/printers/trident-manta-ebb36.kdl --sim --pace 1 --telemetry \
    run configs/printers/test-print.gcode
kiseki-monitor                # in a second terminal
```

By default telemetry goes to a Unix socket in the runtime directory.
`--telemetry=PATH` names another socket and `--telemetry=ADDR:PORT` uses
TCP. The telemetry socket has no authentication, so keep it on loopback.

| invocation | does |
|---|---|
| `kiseki-monitor` | terminal UI on the default socket |
| `kiseki-monitor PATH` or `HOST:PORT` | another socket, or TCP |
| `kiseki-monitor --plain` | one line per second |
| `kiseki-monitor --record run.jsonl.gz` | also record to a file |
| `kiseki-monitor --replay run.jsonl.gz --speed 4` | replay a recording |
| `kiseki-monitor --web 127.0.0.1:8765` | serve the web monitor (build `web/` first) |

To try the monitor without a printer, replay the included recording:

```sh
kiseki-monitor --replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --speed 20 --plain
```

The reference is [`docs/monitor.md`](../monitor.md).
