# Host binaries: `ks-printer`, `ks`, `ks-device` (ACCEPTED)

Status: ACCEPTED 2026-12-03 (ksk-jlr9). Every choice here is DECIDED by
the user (2026-12-03) in `docs/decisions.md` ("Host binaries"), except the
one OPEN point in section 5 (a heater neither extruder nor bed). Slices
0 to 5 are built on the simulator (sections 15 to 19; the review's fix
round in section 20), none run on hardware. Where this text and `docs/daemon-proposal.md` differ, this text wins
once accepted (section 10 lists the differences).

## Binary names (K-714)

Every program has the prefix `ks`; crate and package names do not change
(`-p kiseki-cli`, `crates/kiseki-printer`, `kiseki_printer::` stay).

| crate | binary |
|---|---|
| `kiseki-printer` | `ks-printer` |
| `kiseki-cli` | `ks` |
| `kiseki-fwbuild` | `ks-fw` (`cargo build-fw` keeps working) |
| `kiseki-device` | `ks-device` |
| `kiseki-moonraker` | `ks-moonraker` (added later, K-719) |
| `kiseki-uf2` | `ks-uf2` |
| `kiseki-sim` | `ks-sim` |
| `kiseki-proto` | `ks-schema-dump` |

The systemd unit is `kiseki.service` (user decision 2026-12-13;
`systemctl stop kiseki`; example `docs/user/examples/kiseki.service`).
The text below uses the binary names of this table; where it names a
test path or crate, it means the crate. Environment variables
(`KISEKI_*`), the `~/kiseki` deploy directory, `kiseki.sock` and the
`kiseki/...` endpoints keep their names.

Migration: an install that runs `kiseki-printer.service` (`ExecStart`
`kiseki-printer`) must disable and remove that unit and install
`kiseki.service` (`ExecStart` `ks-printer`; commands in
`docs/user/06-running-kiseki.md`). `scripts/deploy.sh` no longer ships
`kiseki-*` binaries, so the first deploy after the rename breaks the old
unit. Hardware-test issues written before K-714 name the programs by
their old names (`docs/hardware-test-queue.md`).

## 1. What it is and is not

**Is:** a restructuring of the three host binaries so that every path that
moves a printer goes through one core (the daemon's command queue, estop
latch, job runner, session handling):

| binary | crate | role |
|---|---|---|
| `ks-printer` | `crates/kiseki-printer` (renamed from `kiseki-daemon`) | owns a printer. Daemon by default (listens as today); one-shot subcommands `run` (alias `print`), `exec`, `check` bring up, act through the same core, exit with a defined code |
| `ks` | `crates/kiseki-cli` | client of a running `ks-printer` only (no `--daemon` flag); interactive `console` |
| `ks-device` | `crates/kiseki-device` (new) | device-level debug tool: identify, endpoint calls, drivers, bench, bootloader, CAN listing; no printer config semantics beyond what it reads today |
| `kiseki-monitor` | unchanged | telemetry tap client; attaches to `ks-printer --telemetry` (user decision 6); as built later: no binary, see `docs/monitor.md` |

**Is not:** a change to the machine layer, the planner, the wire protocol
or `PROTOCOL_VERSION`; a new transport for the API; authentication; the
telemetry-over-WebSocket merge (future bean ksk-039p).

## 2. `ks-printer` grammar

As built since K-729 each mode is a subcommand with its own options and
the config is the global `--config FILE` (before or after the subcommand):
`ks-printer serve --config FILE [OPTIONS]` (daemon),
`ks-printer check|run|exec --config FILE ...`, `ks-printer token
add|list|remove --config FILE ...`, `ks-printer replay FILE` (no config;
`ks-printer --help`). The grammar
below is the design as proposed.

```text
ks-printer --config FILE [COMMON] [DAEMON]                 daemon (default)
ks-printer --config FILE [COMMON] check                    load and check the config, print the summary
ks-printer --config FILE [COMMON] [ONESHOT] run FILE       FILE as a print job (alias: print FILE)
ks-printer --config FILE [COMMON] [ONESHOT] exec LINE...   console lines (one per argument, ';' starts a comment; '-' = stdin)
ks-printer --config FILE [COMMON] [ONESHOT] exec --file FILE [--stats]
                                                              a G-code file as console G-code, no job (today's `gcode`)

COMMON  : [--board-dir DIR]... [--include-dir DIR]... [--no-rt]
          [--sim [--sim-seed N] [--sim-pace N | --sim-realtime] [--sim-pty] [--sim-scale S]
                 [--sim-start X,Y,Z] [--sim-bed-tilt C,BX,BY] [--sim-bed-surface B,T,U]]
          [--unknown POLICY] [--stop-at-corners] [--merge-tolerance U]
          [--allow-firmware-mismatch] [--force-can-reset] [--telemetry[=PATH|ADDR:PORT]]
DAEMON  : [--socket PATH] [--listen ADDR:PORT | --no-listen] [--allow-origin O]...
          [--static DIR] [--data DIR]
ONESHOT : [--socket PATH] [--listen ADDR:PORT] [--data DIR] [--quiet]
```

`print FILE` is an alias of `run FILE` (user decision 2026-12-03): same
parsing, same behaviour, same exit codes.

Options precede the subcommand (one parser; a subcommand word ends the
options). The debug command is `exec --file` (decision 1): a file of
console lines is exactly what `exec` already means, run with continuous
lookahead (section 4), and `--stats` prints today's motion statistics.

### Defaults: daemon vs one-shot

| | daemon | one-shot (`run`, `exec`) | `check` |
|---|---|---|---|
| Unix socket | `$XDG_RUNTIME_DIR/kiseki.sock` | none; `--socket` opts in | none |
| TCP/WebSocket | `127.0.0.1:8780` | none; `--listen` opts in | none |
| telemetry tap | `--telemetry` opts in | same | none |
| data directory | `$XDG_DATA_HOME/kiseki/<printer>/` | private temporary directory, removed at exit; `--data` opts in (then journal and latch file as the daemon) | none |
| estop latch file | `DIR/estop-latched` | in memory (none with the temp dir) | — |
| job journal | `DIR/job.json` (`job-sim.json`) | none with the temp dir | — |
| device locks | taken (ksk-67fo) | taken on real devices, exactly as the daemon: a one-shot against a board the daemon owns is refused before a byte is sent, hint `use ks` | not opened |
| `--sim` time | virtual, held to real time (`--sim-pace` default 1) | virtual, as fast as the CPU allows; `--sim-pace N` holds it to N x; `--sim-realtime` real clock | — |
| bring-up retry | every 2 s (`no-device`) | once; failure exits 3 | — |
| `--sim-pty`, `--sim-scale` | real time only (refused with virtual time) | same | — |

Two `--sim` one-shots in parallel share nothing: no socket, no port, no
data directory, no lock (simulated devices take no lock), so tests, CI and
agent workspaces cannot collide (user decision 2).

### Exit codes (one-shot and `check`)

| code | meaning |
|---|---|
| 0 | done (`run`: job `done`; `exec`: every line answered OK; `check`: loads) |
| 1 | failed: a line answered with an error (`exec` stops at the first, decision 8), the job `failed`, the machine faulted, or `check` diagnostics |
| 2 | job cancelled (not by a signal: `job.cancel` from another client with `--socket`/`--listen`) |
| 3 | not ready: config error, no device, bring-up failed, firmware mismatch, latched at start, board owned by another process |
| 64 | usage |
| 70 | a daemon thread panicked (as today) |
| 130 | stopped by SIGINT/SIGTERM (first signal: clean cancel or abort) |
| 131 | second signal: halted at once (estop path) |

### Signals in one-shot

| signal | `run` | `exec` |
|---|---|---|
| first SIGINT/SIGTERM | `job.cancel` (motion stopped, heaters and fans off), then end of run, exit 130 | `queue.clear` + `machine.abort`, then end of run, exit 130 |
| second | `estop` (latch in memory), halt, exit 131 | same |
| SIGUSR1 | `estop` as the daemon; the run ends with exit 1 | same |
| SIGHUP | ignored (no reload in one-shot) | same |

End of a one-shot (any exit after bring-up): the daemon's shutdown path
(every device halted, heaters off, motors released; decision 4). Today's
standalone `print` leaves motors enabled on real devices; this changes it.

### Progress output

`run` subscribes (in process, `LocalClient`) to `job` and `log`: on a
terminal one live line (lines, bytes, layer, Z, elapsed, remaining,
heaters, queue), otherwise a plain line every 10 s of machine time, as
today's `print`; terminal keys `p`/`r`/`c` as today. `exec` prints each
line's output as answered. At the end of a `--sim` run: machine time, wall
time, speed-up (today's `gcode` footer). `--quiet`: only errors and the
final line. The renderers (state summary, job line) move to a pure
formatting module `kiseki_api::text` (no I/O) so `ks` prints the
same text.

## 3. Data flow of a one-shot

```text
main -> load config -> DaemonOptions { retry: None, latch_file/journal: per data dir,
                                        source: sim | config's devices }
     -> Daemon::start -> LocalClient (in process, no server unless opted in)
     -> wait session ready (polls state.get) | not ready -> exit 3
     -> run:  internal call `start_job_path(PATH)` (not on the wire) -> follow job and objects topics
        exec: one `gcode.batch` request (section 4) -> output -> exit code
     -> DaemonHandle::shutdown -> exit
```

`run FILE` takes any path. It is not copied into a G-code directory: the
job runner gets the path through a core entry that is reachable only from
the process itself (`DaemonHandle::start_job_path`), so the wire API keeps
its rule that `job.start` names a file in the G-code directory.

## 4. API additions

| method / change | class | does |
|---|---|---|
| `gcode.batch {lines, stats}` | queued | runs lines through the console interpreter as ONE queued command with continuous lookahead (the print-time queue streams across lines, as today's `gcode`); stops at the first error; result: per-line output, the failing line, and with `stats` the motion statistics. `machine.abort` ends it; the allow-list of slice 3b does not apply (it is a console command, refused while a job runs, as `gcode.run`) |
| `machine.endstops` | queued | level and triggered state of every endstop |
| `heater.calibrate {heater, target, fan?}` | queued, long | today's `calibrate`; ends with the config text; `machine.abort` ends it with heaters off |
| `probe.at {x, y}` | queued | one switch-probe measurement |
| `mesh.get` | read | the applied mesh, grid and statistics (or none) |
| state document `sensors[]` | — | temperature sensors without a heater (name, temp) |
| state document `leds[]` | — | LED names and last value |
| log events `progress` | — | Z-tilt and mesh calibration progress (today printed live by the REPL) |
| G-code `SET_FAN FAN=NAME SPEED=0..1` | — | named fans (M106 drives the part fan only) |

Every addition changes `API_VERSION` 0's surface but not its number (still
0, no compatibility promise yet) and the web fixture.

## 5. Gap table: the standalone mode and where each piece goes

`machine` REPL commands (`machine_cmd.rs` `one`):

| REPL | through `ks-printer` | kind |
|---|---|---|
| `status` | `state.get`; `ks status` | available |
| `endstops` | `machine.endstops`; `ks endstops` | new method |
| `home [x y z]` | `machine.home`, `G28` | available |
| `move X Y Z F` | `G1` / `G0` via `gcode.run` | available (word dropped: G-code) |
| `position` | `M114`, state document `position` | available |
| `enable` / `disable` / `recover` | `machine.enable` / `disable` / `recover` | available |
| `shutdown` | `estop` (latched) or `M84` + heaters off | dropped: the daemon has one stop, the latch; an unlatched halt is a second, weaker meaning |
| `quit` / `exit` | client console | client |
| `sleep S` | client console `sleep` (local wait); `G4` for a queued dwell | client |
| `temps` | state document `heaters[]` + new `sensors[]`; `ks temps` | state doc addition |
| `heat H T` | `M104`/`M140` (named heaters: `M104 T`, bed `M140`) | available; a heater neither extruder nor bed: OPEN (needs a named-heater G-code, bean) |
| `wait H` | `M109`/`M190` | available (same caveat) |
| `fan F D` | `SET_FAN FAN=F SPEED=D` | new G-code |
| `led L B` | `SET_LED` | available |
| `calibrate H T [fan]` | `heater.calibrate`; `ks heater calibrate` | new method |
| `z-tilt` | `Z_TILT_ADJUST` + progress events | available (events new) |
| `mesh calibrate` / `clear` | `BED_MESH_CALIBRATE`/`G29`, `BED_MESH_CLEAR` | available |
| `mesh show` | `mesh.get`; `ks mesh` | new method |
| `probe-at X Y` | `probe.at`; `ks probe-at` | new method |
| `eddy-probe` | `eddy.status` | available |
| `eddy-probe-calibrate start/accept/abort` | `eddy.start` / `accept` / `abort` | available |
| `force-move ...` | `machine.force_move`, `FORCE_MOVE` | available |
| any G-code line | `gcode.run` | available |

Flags of the standalone mode:

| flag | goes to | kind |
|---|---|---|
| `--config`, `--board-dir`, `--include-dir`, `--no-rt` | `ks-printer` (exist) | available |
| `--sim`, `--sim-seed`, `--sim-realtime`, `--sim-pace`, `--telemetry` | `ks-printer` (exist; one-shot defaults differ, section 2) | available |
| `--sim-start`, `--sim-bed-tilt`, `--sim-bed-surface` | `ks-printer` sim options (`SimOptions`) | new option |
| `--sim-scale` | `ks-printer`, real-time sim only | new option |
| `--pty` | `ks-printer --sim-pty` (the `SerialLink` path; real time) | new option |
| `--unknown` | `ks-printer` (into `DaemonOptions::unknown`) | new option |
| `--stop-at-corners`, `--merge-tolerance` | `ks-printer` (`MachineOptions`) | new option |
| `--allow-firmware-mismatch` | `ks-printer` | new option |
| `--force-can-reset` | `ks-printer` | new option |
| `config` subcommand | `ks-printer check` | renamed |
| `gcode FILE` | `ks-printer exec --file FILE --stats` | renamed |
| `print FILE` | `ks-printer run FILE` (or `print FILE`, alias) | renamed |

## 6. `ks` (client only)

```text
ks [--socket SOCK] COMMAND
  status | temps | endstops | mesh | log [--after SEQ] [--limit N]
  gcode LINE... | home [x] [y] [z] | force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]
  enable | disable | recover | reconnect | estop | abort | clear-queue | reload
  files | upload LOCAL [NAME] [--http ADDR:PORT] | delete NAME
  print NAME [--no-wait] | pause | resume | cancel
  heater calibrate H T [FAN] | probe-at X Y | eddy status|start|accept|abort
  console                      interactive session
```

`SOCK` defaults to `$XDG_RUNTIME_DIR/kiseki.sock`; a one-shot with
`--socket` is reachable the same way. `--daemon` is refused with "ks
is the daemon client; drop --daemon". The old positional `--daemon SOCK`
becomes `--socket SOCK`.

`console`: a prompt that reads lines. A line whose first word is a
`ks` command (lower-case words above, plus `sleep S`, `quit`) runs
that command; any other line is `gcode.run`. Events of the `log` topic are
printed between prompts. Ctrl-C at the prompt does nothing to the printer;
Ctrl-C while a line is waiting sends `machine.abort` (estop stays the
command `estop`). Leaving the console changes nothing on the printer (it
replaces the `machine` session, which released motors at its end). The
host-liveness rule (ksk-ah7s) is now the daemon's: the session keeps the
devices alive, not the client.

Depends on `kiseki-api` and `serde_json` only (no machine, no host crates).

## 7. `ks-device`

Name `ks-device` (decision 7). New crate `crates/kiseki-device`, one
binary; moves `main.rs` (device commands), `bench.rs`, `devices_cmd.rs`,
`can_open.rs` unchanged in behaviour. Grammar is today's device grammar
minus `--config` and `--daemon`. Depends on what those files use today:
`kiseki-host`, `kiseki-link` (feature `socketcan`; gone since the slice 6 fix round, SocketCAN is built on Linux always), `kiseki-proto`,
`kiseki-sim`, `kiseki-board`, `kiseki-config`/`kiseki-gcode` for `bench
--config/--gcode`. Flash stays in `cargo build-fw --flash`; `bootloader`
stays here. `ks-device` and `ks-printer` take the same device locks
(ksk-67fo), so they never fight over a board.

## 8. Behaviour on fault, stop, host loss, restart

| event | daemon | one-shot |
|---|---|---|
| machine fault | as today (state `faulted`, recover) | the run ends, exit 1, shutdown path |
| estop (API, SIGUSR1) | latch, persisted | latch in memory, run ends exit 1 |
| link lost | fault, `session.reconnect` | exit 1 |
| process killed | device host-loss timeout releases drivers (unchanged) | same |
| restart | journal reports `interrupted`, latch file honoured | nothing kept with the temp dir; with `--data DIR` the same files as the daemon, so a one-shot after a latched daemon comes up latched (exit 3); without `--data` on real devices it reads (never writes or clears) the latch file of the default data directory and refuses before any device is opened while it is set or unreadable (exit 3, naming `ks recover`; user decision 2026-12-03); `--sim` and `check` do not look at it |
| thread panic | halt, exit 70 | same |

The safety argument of `docs/daemon-proposal.md` sections 13 and 16 is
unchanged: a one-shot is the daemon with no listener and a short life.

## 9. Testing (simulator, virtual time)

| test | how |
|---|---|
| one-shot `run` / `exec` / `exec --file --stats` end to end | spawn `CARGO_BIN_EXE_ks-printer <mode> --config CONFIG --sim` on the example configs; exit codes 0/1/3/64 |
| no listener in one-shot | after a run, no socket file in a temp `XDG_RUNTIME_DIR`, no TCP listener (two runs in parallel in one test) |
| signals | today's `crates/kiseki-daemon/tests/signal.rs` pattern: SIGINT once (130, job cancelled), twice (131) |
| `gcode.batch` lookahead | in-process `LocalClient`: the batch's motion statistics equal today's `gcode` numbers on the same file (stops, junction speeds), virtual time |
| new methods | in-process tests per method; `kiseki-api` round-trip; web fixture regenerated |
| `ks console` | pty against a `--sim --socket` one-shot (real time, short) |
| `ks-device` | the device tests move with the code (`--sim` (was `--sim-bench` for `bench`), `home-sim`) |

Tests on the standalone path today, and where they go:

| test | migrates to |
|---|---|
| `crates/kiseki-cli/tests/eddy_session.rs` (X/Y refused during eddy calibration, via `machine`) | `ks-printer exec --config CONFIG --sim` with the eddy methods, or in-process (slice 6; already covered by daemon slice 1 tests in part) |
| `crates/kiseki-cli/tests/interactive_liveness.rs` (ksk-ah7s: reads do not keep a dead host alive, interactive `machine`) | daemon host-liveness tests exist (ksk-ah7s); this one is deleted with the standalone (slice 6) |
| `machine_cmd.rs` unit tests (parsing) | deleted with it; parser tests of `ks-printer` replace them |
| `crates/kiseki-daemon/tests/{signal,ownership,real_device}.rs` | renamed binary (slice 0) |
| `crates/kiseki-fwbuild/tests/printer.rs` comment naming `ks --board-dir` | text only |
| `crates/kiseki-monitor/tests/schema.rs` (`source: "ks 0.1.0"` sample) | sample text, unchanged (it is recorded data) |

## 10. Where this changes `docs/daemon-proposal.md`

| daemon-proposal | here |
|---|---|
| s1: one long-running process per printer; "the only process that opens the device links" | the same core also runs as a short one-shot process; still exactly one owner per board (locks) |
| s1/s12: binary `kiseki-daemon`, crate `kiseki-daemon` | crate `kiseki-printer`, binary `ks-printer` (K-714) |
| s4: method list | adds section 4's methods |
| s4: `ks --daemon` as the CLI client | `ks` without the flag |
| s9: slices | this plan adds slices 0 to 6 below; daemon slices 4 (tokens), 5 (extensions) unchanged |

A pointer to this doc is added at the top of `docs/daemon-proposal.md`; its
text is not edited.

## 11. Rename blast radius (slice 0)

Crate `kiseki-daemon` -> `kiseki-printer` (lib `kiseki_printer`), binary
`kiseki-daemon` -> `kiseki-printer` (`ks-printer` since K-714); no compatibility alias. Touches:
`Cargo.toml` (workspace member), `crates/kiseki-daemon/` (move), every
`CARGO_BIN_EXE_kiseki-printer` (`tests/signal.rs`, `ownership.rs`,
`real_device.rs`), `kiseki-cli` (uses `kiseki-api` only; text), systemd
example `docs/user/examples/kiseki-daemon.service` -> `kiseki-printer.service`
(later `kiseki.service`, K-714),
`docs/user/06-running-kiseki.md` and `01`, `03`, `04`, `08`, `README.md`,
`docs/dev/01`, `02`, `09`, `10`, `docs/development.md`, `docs/monitor.md`,
`docs/host-architecture.md`, `docs/protocol.md`, `AGENTS.md` (status, repo
map), `web/` (text naming the daemon), `.config/nextest.toml` (binary
filters if any). Historical docs (proposals, handoffs, completed beans)
keep the old name.

Open hwtest beans naming `kiseki-daemon` (procedures rewritten in slice 0 by
a binary-name swap only, since the behaviour is identical):
ksk-yy3i (196), ksk-x37f (198), ksk-u50a (200), ksk-vuuz (201), ksk-e2i4
(220), ksk-vzct (225), ksk-1v55 (226), ksk-0ynh (227), ksk-h0d7 (231),
ksk-xdnq (239), ksk-8tv5 (243), ksk-7a2b (097), ksk-vqjl (033).

Open hwtest beans naming `ks --config` (the standalone path; NOT
rewritten until slice 6, since the path stays): ksk-09w7 (195), ksk-03vg
(132), ksk-2np0 (152), ksk-3r07 (232), ksk-1n0n (040), ksk-acws (058),
ksk-brox (179), ksk-71pu (049), ksk-0ynh (227), ksk-f41s (224), ksk-9xbc
(050), ksk-bqk5 (135), ksk-4z4l (epic), ksk-kr7x (043), ksk-mvdz (091),
ksk-9bvx (136), ksk-h0d7 (231), ksk-c3ih (176), ksk-s0br (181), ksk-fsnw
(223), ksk-f7w0 (062), ksk-intw (133), ksk-gicx (247), ksk-ygtz (222),
ksk-jnvq (epic), ksk-hs6h (039), ksk-pz1o (228), ksk-o1yy (190), ksk-kvz2
(184), ksk-qz6z (229), ksk-o6np (180), ksk-pkmu (066), ksk-u7ed (038),
ksk-ssun (230), ksk-tlnm (165), ksk-tt7q (090), ksk-xpca (246), ksk-ywgi
(120), ksk-xe5h (065), ksk-zlqm (187). Device-level commands
(`ks identify`, `driver ...`, `bootloader`) in hwtest beans are
rewritten to `ks-device` in slice 4.

## 12. Costs

Host only; no flash, RAM or wire cost on devices. One-shot start-up adds
the daemon's threads (command, intake, publisher) to a run that today has
the machine's own: unmeasured, expected well under 10 ms. `gcode.batch`
holds one interpreter as `gcode` does today; the per-line output is kept
in memory (a 50 MB file of silent lines keeps only non-empty output;
unmeasured). Binary sizes: `ks` shrinks to the API client.

## 13. Build plan

| slice | content | crates | size |
|---|---|---|---|
| 0 | rename `kiseki-daemon` -> `kiseki-printer` (crate, binary, systemd unit, docs, AGENTS.md, daemon hwtest procedures by name swap); no behaviour change; lands alone first | kiseki-daemon -> kiseki-printer, docs, beans | mechanical, ~0 new lines, ~40 files; sonnet |
| 1 | one-shot core: subcommands `check`, `run`, `exec LINE...`; private defaults (no listener, temp data dir, retry none, virtual time as fast as possible); exit codes; signals; progress renderer into `kiseki_api::text`; `start_job_path` | kiseki-printer, kiseki-api | ~900 lines incl. tests |
| 2 | `gcode.batch` + `exec --file [--stats]`; the standalone flags as options (`--unknown`, `--stop-at-corners`, `--merge-tolerance`, `--allow-firmware-mismatch`, `--force-can-reset`, `--sim-*`, `--sim-pty`) | kiseki-printer, kiseki-api, kiseki-machine (stats as a value if not already) | ~600 |
| 3 | API gaps: `machine.endstops`, `heater.calibrate`, `probe.at`, `mesh.get`, `sensors[]`/`leds[]`, progress events, `SET_FAN`; web fixture | kiseki-api, kiseki-printer, kiseki-gcode, web (types only) | ~800 |
| 4 | `kiseki-device` crate: move device commands; `ks` keeps `--config` (standalone) and `--daemon` for now; device hwtest procedures renamed | kiseki-device (new), kiseki-cli | mechanical, ~4700 lines moved |
| 5 | `ks` client grammar: `--daemon` refused, `--socket`, new read commands, `console` REPL; the standalone `--config` branch stays as is | kiseki-cli | ~600 |
| 6 | GATED on epic ksk-esyi (hwtests 196 to 201 passed on hardware): delete `machine_cmd.rs` and its tests, migrate `eddy_session.rs`, rewrite the standalone hwtest procedures to `ks-printer run/exec`, user guide page 06 | kiseki-cli, docs, beans | -1600 lines, ~45 beans |

Beans: epic ksk-jlr9; slice 0 ksk-i0jg, 1 ksk-ifx4, 2 ksk-ljpg, 3 ksk-uwtq, 4 ksk-x7kz, 5 ksk-mtl4, 6 ksk-s4w3; future telemetry topic ksk-039p.

Slices 1 to 5 depend on 0; 2 on 1; 3 and 4 are independent of each other;
5 on 3 (read commands); 6 on all and the hwtests. Each slice that claims
hardware behaviour (1: one-shot on the SKR; 5: console against the daemon on
the SKR) adds its hwtest bean under ksk-esyi when built.

## 14. User decisions (2026-12-03, all DECIDED)

1. Debug command: `exec --file FILE [--stats]`, through `gcode.batch`.
2. Crate and library renamed to `kiseki-printer` with the binary (the binary is `ks-printer` since K-714); no alias.
3. The standalone path stays as a hidden `ks --config ...` until slice 6.
4. A one-shot on real devices ends through the daemon's shutdown path (heaters off, motors released).
5. One-shot data directory: private temporary directory, removed at exit; `--data` opts in.
6. A one-shot against a board another process owns is refused by the device lock, with a hint to use `ks`.
7. Device tool: `kiseki-device`, its own crate (binary `ks-device` since K-714).
8. `exec` stops at the first failing line, exit 1.
9. `run FILE` has the alias `print FILE`.

The user confirmed every other choice of this document ("everything else is
fine"). OPEN: G-code for a heater that is neither extruder nor bed.

## 15. Slice 1 as built (ksk-ifx4; simulator only)

Built: `ks-printer --config FILE ... check | run FILE | print FILE |
exec LINE...`; with no subcommand the daemon exactly as before (since
K-716: `ks-printer check|run|exec CONFIG ...`, the daemon `ks-printer
CONFIG`; since K-729: the global `--config FILE` again, the daemon is
`ks-printer serve --config FILE`, and `--sim-seed`, `--sim-pace`,
`--sim-realtime`).

| piece | where |
|---|---|
| grammar, defaults, signal thread, private data directory, terminal keys, footer | `crates/kiseki-printer/src/main.rs` |
| `wait_ready`, `run_job`, `exec_lines`, `split_lines`, `Signals`, exit-code constants | `crates/kiseki-printer/src/oneshot.rs` (library, so the loops run in virtual time in tests) |
| `DaemonHandle::start_job_path` / `LocalClient::start_job_path` | `core.rs`: the path is kept by (client, request id) beside a normal queued `job.start` naming the file's name; the job takes the path instead of resolving the name in the G-code directory. Not reachable from the wire |
| `kiseki_api::text`: `hms`, `job_line`, `job_end_line` | `crates/kiseki-api/src/text.rs` (pure formatting) |

How a one-shot runs: the config loads (a failure is exit 3); `run` checks
the file is readable (exit 1 before any device is touched); the data
directory is `--data DIR` (then the latch file and journal as the daemon)
or a new `$TMPDIR/kiseki-printer-<pid>-<n>` (mode 0700, no latch file, no
journal, removed on every exit path); `DaemonOptions::retry = None`, no
reload loader; the server starts only for `--socket`/`--listen` (no web
app, no extra origins); `wait_ready` polls the state until `idle` (exit 0
path) or `no-device`/`config-error`/`faulted` (exit 3; an ownership refusal
gets the hint "a running ks-printer owns this printer; send it commands
with ks"); then `run_job` or `exec_lines`; then
`Daemon::shutdown` (every device halted, heaters off, motors released) and
the exit code.

Signals: the signal thread counts SIGINT/SIGTERM in `Signals` and sends the
emergency stop itself (lock-free `estop_from_signal`) on the second and on
SIGUSR1; the loops look at `Signals` every 100 ms of the daemon's clock and
send `job.cancel` (`run`) or `queue.clear` + `machine.abort` (`exec`) on
the first. A third SIGINT/SIGTERM exits at once (131, no shutdown path; the
devices' host-loss timeout is the backstop). A signal during bring-up lets
it finish, then the run ends through the shutdown path with 130/131. A second
stop that arrives during or after the shutdown also exits 131 when it was
counted before the exit code is read (ksk-b3cn); its emergency stop then
reaches devices the shutdown has already halted, so 131 means two stops
were counted, not that a halt was still needed.

Differences from sections 2 and 3 (smaller options taken; DECIDED by the
user 2026-12-03, `docs/decisions.md` "Host binaries"):

- The progress line has the job fields and the heaters (from the `state`
  topic) but not the queue figures of today's `print` line: they are not
  in the API's `JobStatus`. The end of a `--sim` run prints machine time,
  wall time and the speed-up on stderr; no motion statistics (slice 2's
  `--stats`).
- `exec` does not enable the motors: lines run as console G-code through
  the daemon, which refuses moves while the motors are released; start with
  `M17` (`run` enables as `job.start` does).
- Daemon-only options (`--no-listen`, `--allow-origin`, `--static`) with a
  subcommand, and `--socket`/`--listen`/`--data`/`--telemetry`/`--quiet`
  with `check`, are usage errors (64). Without a subcommand a usage error
  stays exit 1, as before.
- `machine.abort` did not end a console dwell (`G4`); since ksk-gkco (user
  decision 2026-12-03) it ends an idle dwell without a fault, so a first
  signal during a long `G4` in `exec` exits 130 at once
  (`a_first_stop_ends_an_exec_dwell_promptly`).
- `--sim-pty`, `--sim-scale` and the other slice-2 options do not exist yet
  (built in slice 2, section 16).

Tests: `crates/kiseki-printer/tests/integration/oneshot.rs` (in process, virtual time:
`run` by path, codes 0/2/130/131/1 for done, cancel by another client,
first stop, second stop, emergency stop with heaters off; `exec` order,
first-error stop, abort of a running move; bring-up once with code 3 and
the owner hint), `tests/oneshot_bin.rs` (the binary, `--sim`, real time:
codes 0/1/3/64 of `check`, `run`, `print`, `exec`; `--quiet`; two one-shots
in parallel with no listening socket of any kind and nothing left in
`TMPDIR` or `XDG_RUNTIME_DIR`; SIGINT once 130, twice 131). Hardware: test
251 (ksk-ifx4's hwtest bean) runs `run`/`exec` on the SKR and checks the
end state; not run.

## 16. Slice 2 as built (ksk-ljpg; simulator only)

Built: the API request `gcode.batch`, `ks-printer ... exec --file FILE
[--stats]` and the standalone mode's simulator and planner flags as
`ks-printer` options. `ks` is unchanged (slices 4, 5).

| piece | where |
|---|---|
| `gcode.batch {lines, stats}` -> `BatchResult {lines, output[{line,text}], failed {line,text,error}, stats, machine}`; `BatchStats`, `BatchDeviceStats` | `crates/kiseki-api/src/lib.rs`; web types and fixture in step |
| the batch on the command thread (`console_batch`, `batch_answer`) | `crates/kiseki-printer/src/core.rs` |
| `exec_batch` (the one-shot loop) | `crates/kiseki-printer/src/oneshot.rs` |
| `batch_stats_lines` (the report text) | `crates/kiseki-api/src/text.rs` |
| the options, `exec --file` parsing, file or stdin reading | `crates/kiseki-printer/src/main.rs` |

How a batch runs: one queued command. Each line goes through the console
interpreter (`Interpreter::run_line`, the same modal state as `gcode.run`)
without waiting for its motion, so the print-time queue plans across the
lines exactly as the standalone `gcode FILE` (`Interpreter::run`); after the
last line (or the failing one) `Machine::wait_idle` lets the queued motion
run to its end, then the answer goes out, with one entry on the `console`
topic (`gcode.batch: N lines`, the output, the failure). A failing line ends
the batch; the failure is in the result (`failed`), not an error answer, so
the output before it is kept. Before each line the batch looks for an
emergency stop since it was queued, a `machine.abort` (the queue's mark) and
the daemon's shutdown, and ends `cancelled` on any; a stop while motion
streams ends it through the machine as for `gcode.run` (abort: the machine
faults; estop: halted and latched). `queue.clear` drops what waits behind the
batch, never the running batch. Refused (`state`) while a job prints, is
paused or is starting; `machine.abort` can end it (`is_abortable`).

`exec --file FILE [--stats]` (`-`: stdin) reads every line of the file (raw:
blank and comment lines kept so line numbers match the file) and sends them
as one batch; prints the output, on a failure `line N \`TEXT\`: message` on
stderr and exit 1; with `--stats` it prints `N lines ok; machine STATE` and
the motion lines of today's `gcode` (moves, dwells, runs, stops, distance,
planned time, junction mean and max, unknown commands skipped; per device the
least queued motion and segments, bytes and CAN frames with their rates over
the batch's machine time), on stdout, also with `--quiet`. Signals as for
`exec` (first: `queue.clear` + `machine.abort`, 130).

Options (section 5's table): `--sim-start X,Y,Z`, `--sim-bed-tilt C,BX,BY`,
`--sim-bed-surface BOWL,TWIST,BUMPS` (`SimOptions`, the surface over the
config's X/Y travel as in `ks`), `--sim-pty` and `--sim-scale S`
(real-time simulation only: they need `--sim-realtime`), `--unknown POLICY`
(`DaemonOptions::unknown`), `--stop-at-corners`, `--merge-tolerance U`
(`MachineOptions::queue`), `--allow-firmware-mismatch` (`MachineOptions`),
`--force-can-reset` (`OpenOptions`, real devices). They apply to the daemon
and every subcommand. A `--sim-*` option without `--sim`, `--sim-pty` or
`--sim-scale` without `--sim-realtime`, and `--force-can-reset` with `--sim`
are usage errors (64 with a subcommand, 1 for the daemon).

Differences from sections 4 and 5 (smaller options taken; DECIDED by the
user 2026-12-03; the `G4` point since decided, ksk-gkco):

- The statistics have no simulated-CAN-bus line (frames counted on the
  simulator's bus, today's `gcode` on a CAN config) and no heater-hold
  lines: the bus belongs to the simulator, not to the core, and the heaters
  are in the state document. The junction maximum and the per-device queue
  figures are since the session started (the machine keeps no per-batch
  maximum); counts and distances are of the batch. On a one-shot the
  session is the batch's, so they match today's numbers.
- An error found only by the final wait (a fault while the last queued
  motion ran) is reported on the batch's last line: the queue does not say
  which line queued the motion that failed.
- `M114` inside a batch reports the position as queued (lookahead), as in
  today's `gcode`, not after the motion: a later line's motion may not have
  run yet.
- Not compared bit for bit with today's `gcode FILE`: the test asserts the
  lookahead's effect instead (ten collinear moves are one run with no stop
  and a non-zero mean junction speed; the same moves with `M400` between
  them are ten runs).
- `machine.abort` ends an idle dwell (`G4` with nothing moving) without a
  fault, the batch's later motion dropped and the batch answered
  `cancelled` (ksk-gkco, user decision 2026-12-03; daemon proposal
  section 14).

Tests: `crates/kiseki-printer/tests/integration/batch.rs` (in process, virtual time:
lookahead and the statistics, the first-error stop and `exec_batch`'s exit
codes, refusal during a job, a first stop aborting a running batch with 130,
an emergency stop ending a batch with the machine faulted and heaters off);
`tests/oneshot_bin.rs` `exec_file_with_stats_and_the_sim_options` (the
binary, `--sim`: `--stats` output, the first-error stop, an unreadable file,
stdin, the new options accepted and their usage errors 64). Hardware: test
251 (ksk-gma4) gained an `exec --file --stats` step; not run.

## 17. Slice 3 as built (ksk-uwtq; simulator only)

Built: every section 4 addition but `gcode.batch` (slice 2), so everything
the standalone `machine` prompt does is reachable through `ks-printer`
(section 5's table), except heating a heater that is neither extruder nor
bed (OPEN, unchanged). `ks` is unchanged (client commands: slice 5);
no web page shows the new data (types and fixture in step only).

| piece | where |
|---|---|
| `machine.endstops` (queued) -> `{endstops[...], output}`; `heater.calibrate {heater, target, fan?}` (queued) -> `{heater, model, rms, seconds, samples, config_text, output}`; `probe.at {x, y}` (queued) -> `{nozzle, probe, z, samples, spread, output, machine}`; `mesh.get` (read) -> `{mesh, age_s}`; `StateDoc.sensors[]`, `StateDoc.leds[]`; `Event.progress` | `crates/kiseki-api/src/lib.rs` (30 methods); `web/src/lib/api/types.ts`, fixture regenerated |
| the methods on the command thread (`execute`, `CommandThread::calibrate`), `mesh.get` on the intake from the last look, the `progress` events (`Shared::progress_event`), the new state arrays (`build_doc`) | `crates/kiseki-printer/src/core.rs`; conversions and the standalone texts in `convert.rs` |
| `Status` carries sensors, LEDs, neopixels and the mesh (the publisher's one look); `Machine::calibrate_heater_with` (progress per phase, a stop check) and the calibration looking at the abort flag | `crates/kiseki-machine/src/machine.rs` |
| G-code `SET_FAN FAN= SPEED=` (`Command::NamedFan` -> `queue_fan`); `Interpreter::progress` (Z tilt and mesh lines as they happen) | `crates/kiseki-gcode/src/lib.rs` |

Classes and refusals: as section 4. The queued three go through the
intake's rules (idle or faulted only, refused with the latch set, queue
bound) and the command thread's (refused while faulted or shut down, a
`machine.abort` before the start cancels them); then the machine's own
guards apply unchanged (endstops: any state from Connected; `probe.at`:
X, Y, Z homed, nothing queued, inside the travel, not during an eddy
calibration session; the calibration: Connected, Configured or Ready, a
heater of the config, target in `(0, max-target]`, a manual fan).
`machine.abort` can end `heater.calibrate`, `probe.at` and
`machine.endstops` (`is_abortable`).

Heater calibration safety (the part that energises a heater): it is the
machine's `calibrate_heater` (the standalone command's code), so the
device's thermal rules and the host's runaway monitor stay in force
throughout. New: every 250 ms it looks at the machine's abort flag and at
the daemon's stop check (the queue's abort mark, an emergency stop since
the request was queued); either ends it with the heater's manual duty
dropped and its target 0 (answer `refused`, "aborted; the heater is off",
no fault). The stop check closes the window where an abort lands between
the command's start and the calibration clearing the machine's flag. An
emergency stop halts the machine (every heater off, faulted) and the
calibration ends on the fault (`fault`). A daemon shutdown aborts it
through the same flag, then shuts the machine down. Tests below show the
simulated heater output off after each.

Differences from section 4 (smaller options taken; DECIDED by the user
2026-12-03, `docs/decisions.md`):

- Progress events carry `progress` (`z-tilt`, `bed-mesh`,
  `heater-calibrate`) on the ordinary `event` topic; the lines also stay in
  the answer (Z tilt, mesh) as before. Heater calibration emits one line per
  phase (starting temperature, heating, coasting, each hold) and, if it
  ends early after starting, `ended: <reason>`; a refusal before the start
  is only the answer.
- `leds[]` holds both `led`s and `neopixel` chains (`kind`); a neopixel's
  `colors` are as set, before the brightness cap.
- `mesh.get` answers from the publisher's last look (`age_s`); while an
  operation holds the machine it may be that old.
- `SET_FAN` was not on the console allow-list during a print; changed by
  the user 2026-12-03: it is, applied at once like `M106`
  (`set_fan_during_a_print`).
- `machine.endstops` is refused while faulted (the standalone prompt reads
  it there).

Tests: `crates/kiseki-printer/tests/integration/gaps.rs` (virtual time, in process):
the state arrays on the Trident example with a neopixel added (`led` and
neopixel values after `SET_LED`, sensors reading, `SET_FAN` and its
refusals); `machine.endstops`, `probe.at` (refused unhomed and outside the
travel), `Z_TILT_ADJUST` progress events in the answer's order,
`BED_MESH_CALIBRATE` progress and `mesh.get` (none, then the grid, in
force), refusals while faulted and `mesh.get` answered then; a full
`heater.calibrate` on the Ender 3 (result shape, the four phase events in
order, the heater off after) and its refusals (unknown heater, target out
of range, unknown fan); abort, emergency stop and shutdown in the hold
phase, each with the simulated heater output off and target and duty 0
afterwards. `kiseki-gcode` `set_fan_parses`. Hardware: test 252 (ksk-xkyc);
not run.

## 18. Slice 4 as built (ksk-x7kz; simulator and host tests only)

`crates/kiseki-device`, binary `ks-device`: `bench.rs`, `devices_cmd.rs`,
`can_open.rs` moved unchanged (with their tests); its `main.rs` is the
device half of the old `kiseki-cli/src/main.rs` (every command, `--serial`,
`--can`, `--id`, `--sim` (K-715; first `--sim-bench`), `--schema-dir`, `--force-can-reset`,
`--can-fixed-ids`, `--bitrate`), with the `--daemon` and `--config` branches
removed. Features: `socketcan` (host, link, machine), as the old crate (removed in the slice 6 fix round: SocketCAN is built on Linux always).
Nothing is shared with the standalone path (`machine_cmd.rs` and
`daemon_cmd.rs` used none of the moved code), so no library module was
needed.

`ks` keeps `--daemon` and `--config` unchanged. For the moved
commands it prints a one-line error naming `ks-device` and exits 64
(`impl`; the list is `MOVED` in its `main.rs`); with no command it prints
a short usage and exits 64. Its dependencies on `kiseki-board`,
`kiseki-sim` and `kiseki-proto` are gone.

Differences from today: `tick-bench --config FILE` used to be taken by the
old `--config` branch before reaching `bench` (the standalone `machine_cmd`
parser), so it never ran; in `ks-device` it reaches `bench` as the
usage text says. A plain `ks` now exits 64 where it used to run a
device command; an unrelated error still exits 1.

Callers rewritten: `crates/kiseki-printer/tests/ownership.rs` runs the plain
`--serial ... identify` refusals through `ks-device` (a second
`sibling_bin`), the `--config ... machine` ones through `ks`; the
flash refusal texts name `ks-device --serial <tty> identify` (they said
`ks --port`, which never existed); `fw/README.md`, `README.md`,
user guide pages 01, 02, 04, 05, 08, 09, dev guide 01 and 02,
`docs/hardware-test-queue.md` (new `$DEVICE` next to `$CLI`), `protocol.md`,
`tmc2209.md`, `thermal.md`, `katapult-interface.md`, `board-definition.md`,
`rp2040.md`, `AGENTS.md` repo map, `.claude/agents/bench.md` and the
procedures of the open beans (`$CLI` -> `$DEVICE`, `ks` ->
`ks-device` for device commands only; completed beans and results kept).
Historical text (decisions rows, proposals, handoffs) is unchanged.

## 19. Slice 5 as built (ksk-mtl4; simulator only, hardware test 253)

`ks [--socket SOCK] COMMAND` is the client (`crates/kiseki-cli/src/client.rs`;
`daemon_cmd.rs` is gone). `--daemon` is refused with "ks is the
daemon client; drop --daemon" (exit 64), as section 6 says; open hwtest
procedures and the user guide were rewritten to `--socket` or no flag.
The standalone `--config ...` path (`machine_cmd.rs`) is unchanged and
named only in `main.rs`'s comment, not in the usage text; the moved
device words still get the `ks-device` hint, except where the word is
now a client command (`home`).

Commands: section 6's grammar plus `batch FILE|- [--stats]` (`gcode.batch`;
section 6 had no word for it), `skip-dwell` (`machine.skip_dwell`,
ksk-autx), `mesh calibrate|clear` (the G-code) and `help`. `status` shows
the state document's sensors and LEDs; `temps` heaters and sensors.
Queued calls outside the console (`gcode`, `home`, `force-move`,
`endstops`, `batch`, `heater calibrate`, `probe-at`) subscribe to `event`
and print the progress events of their call as they arrive (events
already kept are skipped by `seq`). Rendering lives in `kiseki_api::text`
(`status_text`, `temps_text`, `job_summary`, `log_line`, `event_line`,
`batch_failure_line`). Exit codes: 0, 1 (an error answer), 2 (followed
job cancelled), 3 (no daemon or connection lost), 64 (usage); DECIDED (user, 2026-12-03).

Structure: a `Transport` trait (the socket with a read timeout; in the
tests an in-process `LocalClient`, so commands and the console run in
virtual time), a `Conn` that waits for a response in steps of 50 ms and
calls a `Watcher` between them. The console (`console.rs`) has one
connection and an `Inputs` source (a stdin thread plus the Ctrl-C handler
in the binary; timed scripts in the tests). While a line waits, its
watcher reads the inputs: Ctrl-C sends `machine.abort`; on a terminal a
typed immediate word (`estop`, `abort`, `skip-dwell`, `clear-queue`,
`pause`, `resume`, `cancel`) is sent at once and its answer printed when it
comes; anything else is queued. Events (topic `event`, subscribed after
reading the last kept `seq`) are printed as `[level] text` or `[name] text`
for progress. From a pipe or file the lines run strictly in order, no
prompt, and the first failing line ends the console with exit 1.
`print` in the console starts the job without following it. The words of
the old prompt that became G-code answer with the replacement
(`position` -> `M114`, ...). The user-visible choices are rows in
`docs/decisions.md` ("Host binaries"), DECIDED by the user 2026-12-03.

Differences from section 6: the immediate words typed while a line runs
(section 6 only said estop stays the command `estop`); scripts stop at
the first failure; `batch`, `skip-dwell`, `mesh calibrate|clear`, `help`
added. No API method was added; no web change.

Tests: `crates/kiseki-cli/src/tests_client.rs` (in-process daemon on the
simulated Ender 3, virtual time: command mapping and rendering, refusals
and usage errors, batch with statistics and a failing line, skip-dwell of
a running dwell, heater calibration with live progress, a script that
stops at the first failure, a script with immediate words in order,
Ctrl-C aborting a running dwell while a typed line waits, estop typed
during a dwell, Ctrl-C at the prompt, events shown); `client.rs` unit
tests (arguments, `--daemon`, exit codes); `tests/client_bin.rs` (the
real binaries, `ks-printer serve --config CONFIG --sim --sim-pace 20 --socket`: status, batch
`--stats`, skip-dwell, refused 1, usage 64, `--daemon` 64, scripted
console, no daemon 3; realtime test group); `kiseki-api` fixture test of
the sensor/LED/event rendering. Not run on hardware (hardware test 253);
the terminal Ctrl-C path of the binary (signal handler -> input) is not
tested automatically (the tests inject the input).

## 20. Review fix round (ksk-jlr9; simulator only)

The review of slices 0 to 5 (5 should-fix, 6 minor) was acted on; two
findings wait for the user and are unchanged: `exec` splitting on every
`;` (a comment's text runs as a line) and a one-shot without `--data`
not seeing the daemon's persisted estop latch.

- **Output never panics in a one-shot.** Every line `ks-printer`
  writes goes through `outln!`/`out!`/`errln!` (a write error ignored), and
  the machine layer's stderr diagnostics through `note!` (they are written
  on the fault-release and shutdown paths). A closed stdout or stderr
  (`run FILE | head`) no longer panics; the run ends through the
  daemon's shutdown (heaters off, motors released) with its usual code
  and the private directory removed. A panic on the one-shot's own thread
  is caught (`catch_unwind` around the run) and goes through the failed
  thread path: halt, exit 70. Test: `tests/oneshot_bin.rs`
  `a_closed_stdout_and_stderr_end_by_the_shutdown_path` (the real binary,
  both pipes closed; failed with exit 101 before the fix).
- **An abort just before a line's operation starts is not lost.** The
  daemon looks at its abort mark again after each console and batch line
  and raises the machine's flag again (the line's `begin_op` had cleared
  it); the motion thread ends an idle dwell whose abort was raised before
  it took the dwell (the kick was already consumed, so the dwell ran its
  whole time). Tests: `tests/control.rs`
  `abort_in_the_window_before_a_{console,batch}_dwell_starts_is_not_lost`,
  placed by the test hook `DaemonHandle::inject_abort_in_window` (each
  fails without either half of the fix).
- **`skip_dwell` answers honestly on a run dwell**: the dwell's start is
  cleared when the motion thread takes the request and set again after
  its commit, so a request while the last piece may be committed answers
  `false` instead of `true` and being dropped. No deterministic test (the
  window is inside one motion step); argued in the code.
- **`ks batch` over the request limit** (1 MiB, the daemon's
  `MAX_REQUEST`; the client's copy is checked against it by a test) is
  refused before sending, exit 1, naming `print` and `exec --file`.
- **`heater.calibrate`** restores the fan's duty from before, refuses a
  heater-linked fan, and asks the caller's stop check outside the machine
  lock (lock order: the daemon's queue lock, then the machine's). Tests:
  `kiseki-machine` `periph` `calibration_refuses_a_heater_linked_fan`,
  `calibration_asks_stop_outside_the_machine_lock` (deadlocks without
  the fix), `thermal` `calibration_identifies_the_hotend` (duty restored).
- Bookkeeping: slice 0's bean completed; the hwtest procedures 241, 089,
  172, 083, 167 name the current tools; hardware test 254 covers the
  run-dwell split; the `gaps.rs` rig removes its directory also when its
  construction panics. The new user-visible choices are rows in
  `docs/decisions.md`, DECIDED by the user 2026-12-03.

## 21. Second fix round (ksk-jlr9; user decisions 2026-12-03; simulator and host only)

- **`exec` lines**: each argument of `exec LINE...` is one line, passed
  to the interpreter as written; `;` is no longer a separator and starts
  a comment as in G-code (`exec 'G28' 'G1 X10'`). A commented-out heater
  line copied from a slicer file no longer heats. `exec --file`/`batch`,
  `ks console` and `ks gcode` never split on `;` (checked).
  Tests: `oneshot` `exec_arguments_are_one_line_each_and_read_stdin`;
  `oneshot_bin` `exit_codes_of_check_run_print_exec_and_usage`
  (`exec ... 'G1 X1 ; M104 S200' 'M105 ; M104 S240' M105` sets no heater;
  order and the first-error stop as before).
- **The persisted latch on real devices**: a one-shot without `--data`
  and without `--sim` reads `<default data dir>/estop-latched` (read only)
  after the config loads and before any device is opened; set, or
  unreadable for any reason but "not found" (a missing directory counts as
  not found), it refuses with exit 3 naming the file, the reason and
  `ks recover` (`oneshot::check_persisted_latch`). `--data` comes
  up latched as before; `--sim` and `check` do not look. Tests: `oneshot`
  `a_persisted_latch_refuses_a_real_one_shot` (absent directory, absent
  file, set, empty, a directory at the path); `oneshot_bin`
  `a_real_one_shot_refuses_on_the_persisted_latch` (the real binary
  without `--sim`, `XDG_DATA_HOME` in a temporary directory: refused, file
  unchanged; `--sim` unaffected; without the file it goes past the check).
  Limit (delta review finding 3, documented, no behaviour change): only
  the default data directory of the user running the one-shot is read
  (`default_data`, same resolution as the daemon's default: printer =
  config file stem). A daemon run with `--data DIR`, as another user, with
  another `XDG_DATA_HOME`/`HOME` or from a config of another name leaves
  its latch where this check does not look; the one-shot then proceeds as
  clear. Passing the same `--data DIR` to the one-shot makes that latch
  count (it comes up latched).
  Hardware test 251 has the step.
- Every PROPOSED row of "Host binaries" is DECIDED (user, 2026-12-03);
  the heater G-code point stays OPEN.

## 22. Third fix round (ksk-jlr9; delta review; simulator and host only)

- **Any thread's panic halts** (finding 2): the panic hook still only
  records the thread and starts the 3 s exit timer; a `fatal-watch`
  thread (a daemon participant of the clock's world) sees the record
  and runs `fail_exit` (halt, exit 70) whichever thread failed, so a
  one-shot's `keys` or signal thread, or a helper panicking during the
  shutdown, no longer ends the process by the timer without a halt.
  `fail_exit` runs once per process; the one-shot's `daemon.shutdown()`
  is under `catch_unwind`. Test: `oneshot_bin`
  `a_panic_in_any_oneshot_thread_halts_and_exits_70` (the real binary,
  paced so the run outlasts the exit timer; a helper during the run and
  one during the shutdown; exit 70 within the run, latch written).
- **The re-raised abort ends with its command** (finding 4): after a
  `gcode.run` or `gcode.batch` whose mark is set the machine's abort flag
  is cleared. Test: `control`
  `abort_flag_is_cleared_at_the_end_of_its_command`.
- **Test hooks out of release builds** (finding 5): feature
  `test-hooks`, enabled only by the crate's own tests.
- **Persisted-latch limit documented** (finding 3): section 21.
- hwtest 254's procedure uses `print --no-wait` (finding 1); 251 to 253
  checked: their client commands do not block where a later step is
  meant to run meanwhile.

## 23. Fourth fix round (ksk-jlr9; delta review 2; simulator and host only)

- Daemon mode's final `daemon.shutdown()` is now under `catch_unwind` too (section 22 covered one-shot only): a panic in it halts and exits 70 (test `signal` `a_panic_in_the_daemon_shutdown_halts_and_exits_70`); a thread failure recorded during the server shutdown or pacer join now exits 70, not 0.
- Not fixed, tracked in ksk-1afb: a daemon thread's own guard halting while the shutdown runs may still collide (not tested under load); a panic inside the halt leaves it possibly partial until the 3 s exit; in `--sim` a wedged participant can keep the watcher from waking.

## 24. Slice 6 as built (ksk-s4w3; simulator only)

User decision 2026-12-03: the removal started once hwtests 196 to 201
passed on hardware (session of 2026-12-03), without waiting for the rest
of epic ksk-esyi.

Removed: `crates/kiseki-cli/src/machine_cmd.rs` (1626 lines) and its
dispatch; `ks`'s `socketcan` feature and its dependencies on
`kiseki-config`, `kiseki-gcode`, `kiseki-machine`, `kiseki-host` and
`kiseki-link` (`kiseki-config` and `kiseki-machine` stay as
dev-dependencies of the in-process client tests). `ks --config
...` (anywhere on the line) is refused with exit 64 and a hint naming the
`ks-printer` one-shots and the daemon with `ks console`
(test `client_bin` `the_removed_standalone_path_is_refused_with_a_hint`).

Tests:

| removed / changed | what it proved | covered now by |
|---|---|---|
| `kiseki-cli/tests/eddy_session.rs` | X/Y refused during an eddy calibration session (machine layer, CLI path) | `kiseki-printer/tests/integration/eddy.rs` `xy_motion_is_refused_during_a_session` (in-process through the daemon: G1/G0/G28 X, `machine.home` X/Y, X/Y `machine.force_move`, Z homing, nothing moved) |
| `kiseki-cli/tests/interactive_liveness.rs` | a session with motors enabled that sends nothing keeps the drivers (1 s host-loss timeout, bare config) | new `kiseki-printer/tests/integration/idle_liveness.rs` (daemon enabled, then 30 s virtual idle, bare config at 1 s: still `ready`, no error); device-side gap measurements in `kiseki-machine/tests/integration/liveness.rs` (ten virtual minutes, USB, CAN, RP2040) |
| `kiseki-printer/tests/ownership.rs`, standalone `--config ... machine` as the second owner (two tests) | a second owner is refused before it sends a byte, naming the owner | the same tests with a `ks-printer ... exec M114` one-shot as the second owner (refused, owner named, the pty master still has 0 bytes) |
| `ownership.rs` `an_interactive_cli_session_owns_its_printer_until_it_ends` | the owner holds the lock for its whole life with motors enabled; released after it ends | `a_running_oneshot_owns_its_printer_until_it_ends` (a one-shot `exec M17 "G4 S120"` owns it; a second one-shot and `ks-device` refused; SIGINT ends it; `ks-device identify` then works) |
| `ownership.rs` `a_cli_session_keeps_its_boards_identity_across_a_reset` | an owner keeps the board's USB identity across a reset | `the_daemon_keeps_a_usb_board_while_absent_and_across_re_enumeration` (the daemon is the owner that spans resets; a one-shot ends on a lost link) |
| `machine_cmd.rs` unit tests (argument parsing) | the standalone parser | the parser tests of `ks-printer` (`main.rs`) |

Capability table (every standalone capability against its replacement):

| standalone | replacement | note |
|---|---|---|
| `--config FILE ... config` | `ks-printer --config FILE check` | same summary, board-file locations and warnings |
| `machine "A; B"` (scripted, virtual time) | `ks-printer --config FILE [--sim] exec LINE...` (one-shot), or `ks batch`/`console` against the daemon | `exec` takes G-code lines; REPL words map below |
| `machine` (interactive prompt, real time) | daemon `ks-printer --config FILE [--sim]` + `ks console` | the console teaches the old words (decision row of ksk-mtl4) |
| REPL: quit gate (`quit` twice) and release warnings | none needed | a client that ends releases nothing; the motors release on `disable`, estop, daemon stop |
| REPL: end of input releases the motors | none needed | as above; ending a one-shot runs the daemon's shutdown (decision 4) |
| `status` | `ks status [--verbose]`, `state.get` | gap 2, closed by ksk-5mvm: drivers not yet released and forced fans in `status`; clock figures, background samples, link counters and the simulated toolhead under `--verbose` (`diagnostics` in the state document) |
| `endstops` | `ks endstops`, `machine.endstops` | |
| `home [x y z]` | `ks home`, `G28` | |
| `move X Y Z F` | `G1`/`G0` | |
| `position` | `M114`, state `position`; `ks status --verbose` | motor-frame position, the bed mesh line (`motor - logical = mesh x fade`) and every motor in microsteps (ksk-5mvm; were ksk-km1o, ksk-gnj9) |
| `enable` / `disable` / `recover` | `ks enable` / `disable` / `recover` | |
| `shutdown` | `ks estop` (latched) or `M84` with heaters off | dropped by section 5 |
| `sleep S` | console `sleep S`; `G4` | |
| `temps` | `ks temps [--verbose]` | gap 2 closed by ksk-5mvm (control mode and °C per ADC code under `--verbose`, a forced fan in `status`); thermal warnings are `warn` events `thermal: ...` (gap 3, closed in the gap round) |
| `heat H T` / `wait H` | `M104`/`M140`, `M109`/`M190` | a heater neither extruder nor bed: OPEN (section 5) |
| `fan F D` | `SET_FAN FAN=F SPEED=D` | |
| `led L B` | `SET_LED LED=L BRIGHTNESS=B` | |
| `mesh neopixel NAME R G B [W] [@a-b]` | `SET_LED LED=NAME RED= GREEN= BLUE= [WHITE=] [INDEX=\|RANGE=]` | |
| `calibrate H T [fan]` | `ks heater calibrate`, `heater.calibrate` | |
| `z-tilt` | `Z_TILT_ADJUST` (progress events) | |
| `mesh calibrate` / `clear` / `show` | `BED_MESH_CALIBRATE`/`G29`, `BED_MESH_CLEAR`, `ks mesh` | |
| `probe-at X Y` | `ks probe-at`, `probe.at` | |
| `eddy-probe` | `ks eddy status`, `eddy.status` | chip ids, calibration, reading, poll timing (`polls`) and the far advice (gap 1, closed in the gap round) |
| `eddy-probe-calibrate start/accept/abort` | `ks eddy start/accept/abort` | machine-layer messages now name these |
| `force-move ...` | `ks force-move`, `FORCE_MOVE`, `machine.force_move` | |
| any G-code line | `gcode.run`, `exec`, console | |
| `gcode FILE\|-` | `ks-printer ... exec --file FILE\|- --stats` | per-device CAN frames, link counters, the simulated CAN bus total and load (gap 4) and the heater hold lines (ksk-5mvm; were ksk-v9hw, ksk-pylt) |
| `print FILE` (progress line, `p`/`r`/`c` keys, Ctrl-C cancels, second halts) | `ks-printer ... run FILE` (alias `print`) | second signal estops (latched in memory); exit codes of section 2 |
| `--board-dir`, `--include-dir`, `--no-rt`, `--sim`, `--sim-seed`, `--sim-realtime`, `--sim-pace`, `--telemetry` | the same `ks-printer` options | |
| `--pty`, `--sim-start`, `--sim-scale`, `--sim-bed-tilt`, `--sim-bed-surface` | `--sim-pty` and the same `--sim-*` options | |
| `--unknown`, `--stop-at-corners`, `--merge-tolerance`, `--allow-firmware-mismatch`, `--force-can-reset` | the same `ks-printer` options | |
| SIGINT/SIGTERM: halt, motors kept enabled, exit 130 | one-shot: first signal cancels or aborts (130), second estops (131); the daemon's shutdown releases the motors | decided in section 2 and decision 4 |
| `print` on real devices exits without releasing the motors | a one-shot ends through the daemon's shutdown (motors released) | decision 4 |

Gaps with no replacement in the first round (1 and 3 are closed by the gap round below; 2, 4, the mesh readout, the microsteps and the heater hold lines by ksk-5mvm, "Printer diagnostics in the state document", below):

1. **Eddy poll timing.** `eddy-probe` printed the device's poll
   statistics (polls with data since the last query, each poll's min,
   max and typical µs, the longest interval between polls) and, for a
   `far` reading, the advice to check a numeric height before homing Z.
   `eddy.status` shows neither. Used by hardware tests that read the
   real SCL period without an analyser (`docs/eddy-probe.md`, tests
   195, 246). Smallest replacement: one more line in `eddy.status`'s
   `output` from `Machine::eddy_probe_status().eddy_polls` (daemon only,
   no API type or wire change).
2. **Status and temps diagnostics.** Not in the state document: per
   device clock model (ppm, uncertainty, samples) and the background
   clock-sample count, the drivers not yet confirmed released, the
   simulated toolhead (`--sim`), each heater's control mode and °C per
   ADC code, a fan forced on by the device. Used by bring-up and
   thermal hardware tests and by developers. Smallest replacement:
   optional fields in `DeviceState`, `HeaterState`, `FanState` rendered
   by `ks status`/`temps` (an API addition; web fixture).
3. **Thermal warnings.** `temps` printed `Machine::take_thermal_warnings`
   (a temperature sensor failing or coming back, a `cool` fan at its
   fault duty: warnings, not faults); the daemon never drains them, so
   no client sees them. Smallest replacement: the publisher drains them
   into `warn` events and the log.
4. **Simulated CAN bus total.** `gcode` on a CAN simulation printed every
   frame on the simulated bus (both directions) and the load of classic
   CAN at 1 Mbit/s; `exec --file --stats` has only the segment frames per
   device. Developer-only. Smallest replacement: a sim-only line in the
   one-shot's statistics.

Messages that named the standalone commands now name the current ones
(the machine layer's eddy messages say `ks eddy start|accept|abort`;
the flash tool's ownership refusal says "end that ks-printer or
ks-device run"). The open hwtest procedures that spell `ks
--config` are rewritten separately (beans, not this slice's commit).

Gap round (simulator only; the shapes in B and C are PROPOSED in
`docs/decisions.md`):

| gap | what was built | where | tests |
|---|---|---|---|
| CAN build of the daemon | no feature (fix round, PROPOSED in `docs/decisions.md`): SocketCAN is compiled whenever the target is Linux (`kiseki-link`'s `socketcan_io` under `cfg(all(feature = "std", target_os = "linux"))`, the `socketcan` dependency Linux-only; every crate above gates by `cfg(target_os = "linux")`); the `socketcan` feature is gone from `kiseki-link`, `kiseki-host`, `kiseki-sim`, `kiseki-machine`, `kiseki-device` and `ks-printer`; on another OS a CAN device is refused at bring-up; the vcan tests are `#[ignore]`d with their setup named | the crates' `Cargo.toml`; `docs/development.md` "SocketCAN"; user guide pages 1, 4 and 5 | builds; vcan tests not run (no `vcan0` here); no CAN hardware run |
| 1. eddy poll timing | `EddyStatusResult` gains `polls` (`EddyPolls`: `polls`, `poll_min_us`, `poll_typical_us`, `poll_max_us`, `interval_max_us`; `null` when the probe is not working) and `polls_error`; `output` gains the line `  eddy probe polls with data since the previous \`eddy status\` by any client: N, each MIN..MAX us (typical T us), longest interval between polls I us` (or `  eddy probe polls with data: none measured (simulator, or no conversion)`), and for a far reading `  reading: far (amplitude-high): ...` followed by `  Before homing Z, hold the nozzle a few mm above the bed and check that a numeric height appears here.`; `ks eddy status` prints `output`. Each `eddy.status` starts a new poll window, one for the whole device (not per client: a second client's call takes the window; the first call after bring-up covers the time since boot) | `kiseki-api`, `ks-printer` `core.rs`/`eddy.rs`, web types and fixture | `kiseki-printer/tests/integration/eddy.rs` `status_reports_poll_timing_and_far_advice` |
| 3. thermal warnings | the publisher thread drains `Machine::try_take_thermal_warnings` after each state refresh (never waiting for the machine lock) into one `warn` event `thermal: <warning>` each, kept in the event log (`log.get`); the machine already writes its `machine: WARNING: ...` line to stderr. The machine raises each warning once per change, so a standing fault gives one event, not one per poll. Read-only: no fault or heater path changed | `kiseki-machine` `machine.rs`, `ks-printer` `core.rs` | `kiseki-printer/tests/integration/daemon.rs` `thermal_warnings_become_warn_events_once_per_change` (Trident example, `bay` sensor open for 10 s: two events, machine idle; reading again: two events) |

### Printer diagnostics in the state document (ksk-5mvm; simulator only)

The five readouts left without a replacement (gaps 2 and 4, the bed mesh
readout, motor microsteps, the heater hold line; beans ksk-dtbw,
ksk-km1o, ksk-gnj9, ksk-v9hw, ksk-pylt, merged) are back, kept by the
daemon (user decisions 2026-12-03 in `docs/decisions.md`). What is in the
state document and how it is published: `docs/daemon-proposal.md`
section 17. Clients:

| old readout | now |
|---|---|
| `status`: clock ppm, uncertainty, samples per device; background samples | `ks status --verbose`: `device NAME: clock +47.2 ppm, uncertainty 289.2 us, 30 samples; link sent ... received ...` and `background clock samples: N` |
| `status`: drivers not yet confirmed released | `ks status` (always): `drivers not yet confirmed released (retried every second): NAMES` |
| `status`: simulated toolhead | `ks status --verbose`: `simulated toolhead: X.. Y.. Z..` (`--sim`) |
| `temps`: control mode, °C per ADC code | `ks temps --verbose` (and `status --verbose`): `  heater NAME: duty D %, bang-bang, 0.14 °C/ADC code here` |
| `temps`: fan forced on by the device | `ks status`: `fan NAME: 100 % (forced on by the device: heater link or cooling backstop)` |
| `position`: mesh readout, microsteps | `ks status --verbose`: `motor position: X.. Y.. Z..`, `  bed mesh at X Y: logical Z, motor Z, motor - logical = mesh x fade`, `  stepper NAME: DEV:I at N usteps (MM mm)` |
| `gcode` on a CAN simulation: bus frames and load | `exec --file --stats` / `ks batch --stats`: `  simulated CAN bus: N frames, R/s over the run, R/s over the planned motion (up to L % of classic CAN at 1000 kbit/s)` (an upper bound: every frame of the run over the planned motion time) and per device `  link NAME: sent ... received ...` |
| `gcode`: heater hold line | the same statistics and the end of a job (`ks-printer run`, `ks print`): `  heater NAME: held T °C within -a/+b °C over N readings; now T °C, target T °C`, over the run only (a heater with no target in the run prints nothing; a target not settled by the end: `...; target T °C not reached by the end; now T °C`) |

`M114` is unchanged (logical position only).

## 25. Console line editor and `ks tui` as built (ksk-opou; simulator and pty only)

User request 2026-12-03. `ks` gained:

* `editor.rs`: a line editor as a pure state machine (key in; buffer,
  cursor, action out): movement and kill keys, history with the typed
  line kept, reverse search, Tab completion (`ConsoleCompleter`: the
  command words; local paths after `upload` and `batch`), horizontal
  scrolling by display width; the history file
  (`$XDG_STATE_HOME/kiseki/history`, else `~/.local/state/kiseki/history`,
  1000 lines, errors ignored); `expand_tilde`, used where `upload` and
  `batch` open their local file (so the one-shot CLI does it too).
* `console.rs`: one runner (`run_front`) for every front end through the
  `Front` trait (inputs, output lines with a `Kind`, events, busy, state
  documents). `PlainFront` is the console as before (pipes, files, a
  terminal on stdin only): script semantics, exit codes and output
  unchanged. The runner drops the daemon's event of this connection's own
  upload once (`Conn::uploaded`), since the answer said the same.
* `term.rs`: `LineFront`, the editor on the terminal in raw mode
  (crossterm through `ratatui::crossterm`); each output line clears the
  prompt line, prints, and redraws the prompt with the typed text and
  cursor. Ctrl-C is a key: abort while a line runs, else the editor's.
  SIGTERM/SIGHUP (and a SIGINT from outside) end the session through the
  front end's restore; a panic hook restores the terminal; a lost daemon
  returns through the same drop. Colours unless `NO_COLOR`.
* `tui.rs`: `ks tui`, a ratatui front end (`TuiFront`, generic
  over the back end so tests draw on `TestBackend`): status panel from
  the object model (`objects.subscribe`, drawn as the state document
  view; OM2), scrollback log (5000 entries, wrapped, PgUp/PgDn,
  Shift-Up/Down, End follows), the editor's input line, a footer. Three
  panel columns from 90 columns, two below, one status line on small
  terminals, none on tiny ones. No mouse capture (it would take the
  terminal's own text selection away). Refused without a terminal (exit
  64).

No wire, API or daemon change. Daemon file names are not completed for
`print`/`delete` (the front end has no connection of its own; bean).
Tests: editor unit tests, the runner's upload-event rule, TUI rendering
tests (tiny terminals, scrollback), and TUI sessions over the shared
runner against the simulated daemon in virtual time (a job in progress,
an estop latch with Ctrl-C abort, scrollback and follow, a small
terminal); the existing console tests unchanged. Run by hand in tmux
against `ks-printer --sim`: the upload case, type-ahead redraw, a
print and an estop in the TUI, a lost daemon from both front ends
(terminal restored, exit 3).

