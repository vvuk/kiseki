# 15. Writing a plugin

A *plugin* adds commands of your own to Kiseki, written in a programming
language rather than as a [macro](12-macros.md). It can watch the printer,
compute, move the machine, and correct the motion of the motors while the
printer prints. This chapter walks through a complete one, the lag
compensation plugin in `examples/plugins/lag-compensation`, and shows how to
make your own from it.

You need Rust, and a checkout of Kiseki's source. Everything here runs on
the simulator. "Plugins" in [`docs/config.md`](../config.md#plugins) is the
reference: every node of a manifest, every rule, and what a plugin in
another language must do.

> **Warning:** A plugin runs as the same user as Kiseki and can move the
> machine. A motion stage runs inside Kiseki itself, and a crash in it stops
> the print. Try a new plugin on the simulator first.

## What the example does

A motor or its drive may follow its command a little late. The example lets
each motor run ahead by that time, the *lag*. At 100 mm/s, a lag of 0.001 s
puts the motor 0.1 mm ahead. At rest the motor stands exactly where it was
told to.

It has the two parts that a plugin can have:

* The *program* is an ordinary process. Kiseki starts it, sends it the
  plugin's commands, and starts it again if it stops by itself.
* The *motion stage* is a shared library. Kiseki loads it and calls one
  function in it for the motor's offset, many times for each move.

Most plugins need the program alone. A correction that must hold in every
instant of a move needs a stage, because a program is too slow for that.

```mermaid
flowchart LR
    M["plugin.kdl"]:::host --> K["Kiseki"]:::host
    K <-->|commands, state| P["program<br/>src/main.rs"]:::host
    K -->|speed| S["motion stage<br/>src/lib.rs"]:::host
    S -->|offset| K
    P -.->|"configures, through Kiseki"| S
```

Follow "Try it" in the plugin's
[README](../../examples/plugins/lag-compensation/README.md) now. It builds
the plugin and runs it on a simulated printer in a few commands.

## The manifest

`plugin.kdl` says what the plugin has and what it may do. Kiseki reads it
with the printer config, before it runs anything of the plugin.

```kdl
plugin "lag_compensation" version="0.1.0" api=0 license="MPL-2.0"

extension exec="bin/lag_compensation"
needs "motion" "stage"

option "lag" type="string"

stage "lag" kind="motor-offset" lib="lib/liblag_compensation.so" {
    control "gain" default=1 min=0 max=1.5
    control "enabled" default=1 min=0 max=1
}

command "LAG_GAIN" group="calibration" during-job=#true {
    description "Scale the lead of every motor"
    param "GAIN" type="number" min=0 max=1.5
}
```

`extension` names the program. `needs` lists what it may ask of Kiseki; a
call that needs another word is refused.

An `option` is a setting that the owner of the printer writes in the
`plugin` node of the printer config. An option is one value, so the example
takes the lag of all motors in one string and takes it apart itself. A
number with `min` and `max` is better where it is enough, because
`ks-printer check` then finds a wrong value.

A `command` is declared with its parameters as a macro is. Kiseki checks the
values before the program sees them. A `bool` parameter takes `true` or
`false` in lower case; `TRUE` and `1` are refused. In a print file, a
command of a plugin waits for the moves before it to end, as `M400` does,
and the toolhead stands still until it is done. This leaves a short stop,
about 0.2 s. The console refuses the command while a file prints.

`during-job=#true` is for a command that moves nothing. It runs during a
print, from the file and from the console, and the motion goes on. Kiseki
refuses it everything but reading, setting controls and setting the plugin's
own state. It should answer at
once: a print skips a command that takes longer than the moves already
queued, and refuses what it still asks for after that. `set_stage` then
fails, and the program should go back to its old value, as `LAG_GAIN` does
([Commands during a print](../config.md#commands-during-a-print)).

While an emergency stop is latched, Kiseki refuses every command of a
plugin, also one that only reports. The program keeps running, so put what
the user needs to know then in the fields of its `object`, which
`set_state` sets and the state shows.

A `control` is a number that the program can change without taking the stage
off, also while the printer moves. A change from a print file holds from the
first move after the line, one from the console about 0.3 s later. So
`LAG_GAIN` is made for finding a value while a test piece prints.

The names of a stage and its controls are written with `_`, like the names of
plugins. The names of options are written with `-`, like the other nodes of
the printer config.

## The program

The program uses the crate `kiseki-ext`. A plugin that only has commands is
as short as this:

```rust
use kiseki_ext::{Error, Printer};

fn main() -> Result<(), Error> {
    let p = Printer::connect("hello", env!("CARGO_PKG_VERSION"))?;
    p.serve(|_printer, command| match command.name.as_str() {
        "HELLO" => Ok(vec!["Hello.".to_string()]),
        other => Err(format!("no command {other}").into()),
    })
}
```

The function gets each command and returns the lines of its answer. An
error stops the macro or print that made the call.

The example also does something without being asked: it puts its stage on
the motors when the machine is up. So its `main` has a loop of its own in
place of `serve`:

```rust
let state = Some(vec!["state".to_string()]);
p.subscribe([("machine".into(), state), (format!("ext.{PLUGIN}"), None)].into())?;
loop {
    let waits = plugin.look_after(&mut p)?;
    let until = waits.then(|| p.last_now() + 1.0);
    match p.next_command_until(until) {
        Next::Command(c) => {
            let r = plugin.run(&mut p, &c);
            p.finish(&c, r)?;
        }
        Next::Changed | Next::Time => {}
        Next::Closed => return Ok(()),
    }
}
```

`subscribe` names what the program wants to follow, here the state of the
machine and what Kiseki reports about this plugin. `next_command_until`
returns when a command comes, when something followed has changed, or when
the time is up. After each of them `look_after` compares what should be, the
fields of `Plugin`, with what is, `Printer::stages`, and puts right what
differs. A command only changes what should be and calls the same function.
It does not matter what happened in between, which makes this form a good
one to copy. The commands with `during-job` set the controls themselves,
because `look_after` may also put a stage on a motor.

Five habits of the example are worth keeping:

* **A wrong option does not end the program.** Kiseki would only start it
  again, up to five times. The example says what is wrong in the event log,
  and answers every command with it.
* **Some refusals pass by themselves.** Kiseki changes a stage only at rest,
  and says `busy` while anything moves, is measured or is recorded. The
  codes `state` and `fault` mean that the machine is not up. The example
  tries again after a second on these. Any other refusal comes again, so the
  example reports it once and waits for `LAG_ENABLE`.
* **What stops stays stopped.** When the stage has broken its limits, the
  print has failed for a reason. The example does not switch the lead on
  again until somebody asks. It does the same when the owner of the printer
  took the stage off a motor by hand, which `gone` in the stage's state
  says.
* **All motors or none.** On a CoreXY, one belt that is corrected alone
  bends every corner. The example puts the stage on each motor switched
  off, and switches all of them on together. If one motor cannot have it, no
  motor leads.
* **The program may start in the middle of anything.** The stage stays in
  force without the program, also during a print. A new start asks Kiseki
  which motors have it, takes over the gain in force, and takes the stage
  off a motor that should have none. It gives each stage its lag as a *tag*
  when it configures it, so that `LAG_STATUS` can say which lag a stage
  from before has.

The state has no field that says that nothing moves any more, so the
example asks again once a second. Keep what it does then small: it reads two
objects, and stops at the first motor that is refused with `busy`.

Take the time from `Printer::now` and wait with `Printer::sleep`, never
with the clock of the computer. The simulator has a time of its own.

### Where the toolhead was

A plugin that reads a sensor of its own needs to know where the toolhead was
at each reading. `Printer::positions_at` says so for any time of the last two
minutes, in any kind of move:

```rust
let t = p.now()?;
let height = my_sensor.read()?;
let past = p.positions_at(&[t])?;
if let Past::At(at) = &past.positions[0] {
    let [x, y, _z] = at.position;
    // `None` for an axis that was not homed.
}
```

Ask for many times in one call. The rows of a `Stream` have their time in
the first column, on the same clock. The call waits until every time is
known, so do not ask for a time far ahead.

* `position` is where the motors had the toolhead, with input shaping in it.
  A bed mesh in force moves the Z motors, and that shows in Z.
* `usteps` has the microsteps of each motor in the order of
  `past.steppers`, with pressure advance and the offset of a motion stage.
* `reference_epochs` changes for a motor when its axis is homed again, or
  when it was off. Do not compare positions with different epochs.
* `Past::Missing` stands for a time that is too long ago, or that lies
  around a fault. A fault also hides the last moments before it, and after a
  recover nothing from before it is left.

## The motion stage

The library uses the crate `kiseki-stage`. The stage is a type with two
traits. `FromParams` makes one from the bytes that the program sends, in a
format of your choice. `MotorOffset` does the work:

```rust
impl MotorOffset for Lead {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(self.max_offset, self.max_rate, &[])
    }

    fn uses_position(&self) -> bool {
        false
    }

    fn eval(&self, _motor: u32, controls: &[f64], _pos: &[f64], vel: &[f64], out: &mut [f64]) {
        let &[gain, enabled] = controls else {
            return out.fill(0.0);
        };
        let lag = self.lag * gain * enabled;
        for (offset, v) in out.iter_mut().zip(vel) {
            *offset = (lag * v).clamp(-self.max_offset, self.max_offset);
        }
    }
}

export_motor_offset!(Lead);
```

`eval` gets the speeds at several instants, in microsteps per second, and
writes the offset for each, in microsteps. The offset must be exactly 0
where the speed is 0, and must depend on nothing but what `eval` is given.

`bounds` is a promise: the largest offset, and how fast it may change.
Kiseki checks it when the stage is installed and while it runs. A stage that
breaks it is switched off and the print fails. The example computes both
limits in its program from the motor's highest speed and acceleration,
`steppers.<name>.max_velocity` and `max_accel` in the state, and `eval` keeps
the first one itself.

The motor does not get your offset exactly. Kiseki sends its motion to the
board in segments, which may differ from the ideal path by the
`merge-tolerance` of the [device](../config.md#devices-and-links): 0.1
microsteps by default, 0.25 on CAN. With 16 microsteps and 40 mm per turn,
0.1 microsteps is 1.25 µm. The difference can also add a ripple of its own,
so correcting one harmonic of an error can leave a few tenths of a
micrometre at another. A smaller tolerance lessens this and costs more
segments, so fine ripples can be corrected only up to a lower speed.

`uses_position` is `false` because the speed is enough. Such a stage goes on
when the printer is homed in the middle of a print. One that uses the
position is switched off by every homing, and the plugin must configure it
again ([Writing a motion stage](../config.md#writing-a-motion-stage)).

A stage that uses the position and needs the motor's electrical angle
relates the two through the driver's microstep counter `MSCNT`
([Driver registers](14g-api.md#driver-registers)). At rest a motor stands in
the middle of its microstep. So the counter at stage position `p` is

`MSCNT + mscnt_step × (p - usteps - 0.5)`

with `MSCNT` and `usteps` from one answer of `driver.reg.read`, and
`steppers.<name>.mscnt_step` from the state. Read the counter again after
every start, because the driver keeps it when the board restarts. The
simulator starts it at 0, where a program that forgets this seems to work.
Start the simulator with `--sim-mscnt MOTOR:400` to see whether yours does.

The driver also counts the steps that the stage's own offset adds, while `p`
leaves them out. With the offset `o`, in microsteps, the counter is

`MSCNT + mscnt_step × (p + o - usteps - 0.5)`

An offset that depends on the electrical angle therefore depends on itself.
Solve it at the corrected position `p + o`: begin with `o = 0`, compute the
offset from the angle there, and repeat with the result until it no longer
changes. A stage that takes the angle at `p` alone leaves part of the error
it is meant to remove. In one case that was 1.3 µm of 20 µm.

## Your own plugin

1. Copy the directory `examples/plugins/lag-compensation` out of the
   checkout, and go into the copy. Leave out `bin` and `lib`, or delete
   them.
2. Choose a name of lower-case letters, digits and `_`, and put it in the
   place of `lag_compensation` in every file. The plugin, its package, its
   program and its library all have this one name:

   ```sh
   grep -rl lag_compensation . | xargs sed -i 's/lag_compensation/my_plugin/g'
   ```

3. In `Cargo.toml`, let both crates come from the version of Kiseki that
   your printer runs, either from the repository with its `tag`, or from a
   checkout:

   ```toml
   kiseki-ext = { path = "/path/to/kiseki/crates/kiseki-ext" }
   kiseki-stage = { path = "/path/to/kiseki/crates/kiseki-stage" }
   ```

4. If you need no motion stage, delete `src/lib.rs`, take `[lib]` and
   `kiseki-stage` out of `Cargo.toml`, take the `stage` node and the word
   `"stage"` out of `plugin.kdl`, and begin `src/main.rs` with the short
   program above. Declare its commands in `plugin.kdl`, and in
   `sim-printer.kdl` take out the options that it does not have.
5. Build it, and put both files where `plugin.kdl` names them. Do this again
   after every change. `install` also replaces a program that is running,
   which `cp` cannot:

   ```sh
   cargo build --release
   install -D -t bin target/release/my_plugin
   install -D -t lib target/release/libmy_plugin.so
   ```

6. Check the config. This lists the plugin's commands and says when a file
   is missing:

   ```sh
   ks-printer check --config sim-printer.kdl \
       --board-dir /path/to/kiseki/configs/boards \
       --include-dir /path/to/kiseki/configs/printers
   ```

7. Start the simulator with the same arguments, `ks-printer serve --sim
   --no-listen` in place of `ks-printer check`, and open `ks console` in a
   second terminal.

Build for the computer that Kiseki runs on. A program and a library for
another processor do not start there.

After a new build, install the files again and restart Kiseki. A new version of
Kiseki may need a new build of the plugin; the event log then says so.

## When it does not work

| what you see | what to do |
|---|---|
| A command answers "plugin NAME is not running" and a reason | The program ended or never started. `ks log` has what it printed. |
| `ks log` says that a stage could not be loaded | The `.so` file is missing, is for another processor, or was built with another version of `kiseki-stage`. Build it again and copy it. |
| "forbidden" | The call needs a word in `needs`. |
| A stage is refused with a table of speeds | Its offset changes too fast to be sent to the motor at the printer's highest speed. The table has what it needs and what there is. |
| The print failed and `ks log` names the stage | The offset went beyond what `bounds` promises. |
| A command is refused while a file prints | The console accepts only commands with `during-job` then. Write another one in the print file, where it leaves a short stop. |
| The motion stops for a moment at a plugin's command in a print file | Kiseki waits for the motion to end before a command without `during-job`. Put the line where the nozzle is not on the part. |
| `ks log` says that the print goes on without a command | The program did not answer in time, does not run, or the moves were too short to wait for it. The end of the job says how many lines were skipped. |
| `forbidden` or `busy` in a command with `during-job` | It may only read and set controls. |
| `cancelled` in a command with `during-job` | The print went on without it. Nothing it asks for is done any more. |
