# Lag compensation

An example plugin for Kiseki, complete and small, to start your own from.
Each motor runs ahead of its commanded position by a fixed time: at the
speed `v` it is `lag * v` further on, and at rest exactly where it was told
to be. This makes up for a drive that follows its command late by that
time. It has not been tested on a printer.

The chapter
[Writing a plugin](../../../docs/user/18-writing-a-plugin.md) of the user
guide walks through the files.

| file | contents |
|---|---|
| `plugin.kdl` | what the plugin has and what it may do |
| `src/main.rs` | its program, which Kiseki starts |
| `src/lib.rs` | its motion stage, a library that Kiseki loads |
| `sim-printer.kdl` | a simulated printer that uses it |
| `tests/program.rs` | a test of the program alone |

## Try it

From the top directory of a checkout of Kiseki, build Kiseki and the plugin,
and copy the plugin's two files to where `plugin.kdl` names them:

```sh
cargo build --release --bin ks-printer --bin ks
cargo build --release -p lag_compensation
install -D -t examples/plugins/lag-compensation/bin target/release/lag_compensation
install -D -t examples/plugins/lag-compensation/lib target/release/liblag_compensation.so
```

Start a simulated printer. `--no-listen` keeps it off the network:

```sh
target/release/ks-printer serve --sim --no-listen \
    --board-dir configs/boards --include-dir configs/printers \
    --config examples/plugins/lag-compensation/sim-printer.kdl
```

In a second terminal, open the console and type the commands below it:

```sh
target/release/ks console
```

```text
LAG_STATUS
enable
home
G90
G1 X150 Y150 F6000
LAG_GAIN GAIN=0.5
LAG_DISABLE
LAG_ENABLE
LAG_SET MOTOR=stepper-x LAG=0.0015
```

`target/release/ks model get ext.lag_compensation` shows what Kiseki itself
reports about the stage.

## Use it

Outside a checkout, `cargo build --release` in this directory puts both
files in `target/release`. Copy them to `bin` and `lib`, and name the
directory in the printer config:

```kdl
plugin "lag_compensation" path="~/kiseki-plugins/lag-compensation" {
    lag "stepper-x=0.0008 stepper-y=0.001"
}
```

`lag` gives for each stepper the time in seconds, from 0 to 0.01. On a
CoreXY printer the steppers are the two belt motors. A lag that a motor
cannot follow is refused with the largest one that fits. For Z this is less
than it could be, because the plugin takes the highest speed and
acceleration of the toolhead for every motor.

| command | what it does |
|---|---|
| `LAG_SET MOTOR=name LAG=seconds` | Sets one motor's lag until the plugin starts again; 0 takes the stage off. |
| `LAG_GAIN GAIN=x` | Scales the lead of every motor, 0 to 1.5. |
| `LAG_ENABLE` | Switches the lead on, also after it was stopped. |
| `LAG_DISABLE` | Switches the lead off. |
| `LAG_STATUS` | Says for each motor whether the lead is on, and in what share of the motion it was held back. |

**In a print**, every one of these commands stops the motion for a moment:
Kiseki waits for the moves before it to end, as `M400` does, and the nozzle
stands still for about 0.2 s. That can leave a blob, so put the line where
the nozzle is not on the part. The console refuses the commands while a
file prints, so the gain cannot be changed by hand then.

**All motors lead, or none does.** When the stage of one motor breaks its
limits, or one motor cannot have a stage, the lead goes off on every motor
and the event log says why. It stays off until `LAG_ENABLE`. If a motor in
`lag` is the reason, take it out first, with `LAG_SET` and `LAG=0` or in
the config. A print fails when the limits are broken.

**`LAG_DISABLE` is not remembered for good.** Kiseki keeps the gain and
the switch with the stage, and the stage goes with the machine. A new start
of either the plugin or the machine alone keeps them. The lead comes back
on, with a gain of 1, after:

* a new start of Kiseki;
* a config reload that changes the plugin's `lag`;
* a new start of the plugin while the machine is not up.

To keep it off, take the plugin out of the config.

The gain changes the lead at a limited rate, not smoothly: the motor's
speed steps by that rate for as long as the change lasts.
