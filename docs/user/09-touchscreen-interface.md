# 9. The touchscreen interface

`ks-gui` shows a running `ks-printer` on a display attached to the
printer's computer, and lets you work the printer from it with your
finger: start and watch a print, set temperatures, move the head, run
the calibrations that need you standing at the machine, and stop the
printer. It draws on the Linux framebuffer, with no desktop, and runs
only on Linux. Read [Running Kiseki](06-running-kiseki.md) first: the
display talks to the daemon described there, on its socket.

![Home on an 800 x 480 display during a print: the job's progress, the heaters, and the live tune, with the STOP button at the top right](images/gui-medium-home.png)

## Setting it up

`ks-gui` is in the release package for Linux, in `bin/`, beside the
other programs ([Getting started](01-getting-started.md)). It needs:

* a framebuffer device, `/dev/fb0` unless you say otherwise. HDMI and
  DSI displays on a Raspberry Pi, and most small SPI panels with a
  kernel driver, have one;
* read access to the touch panel's input device (`/dev/input/eventN`),
  usually through the `input` group, and write access to the
  framebuffer, usually through the `video` group;
* the daemon's socket. Run as the same user as `ks-printer`, it finds it
  by itself.

Try it by hand first, from a console on another computer (over SSH), with
the daemon running:

```sh
ks-gui
```

It finds the touch panel and the backlight by itself and names them on
stderr. Tap the STOP button once: it turns white and reads TAP AGAIN.
Wait three seconds and it goes back. Touch each edge of the button: if a
touch at an edge does not arm it, the panel is turned or mirrored against
the display (see [Touch and rotation](#touch-and-rotation)).

Look at the colours too. STOP is red: if it shows blue, the panel is
wired blue-green-red (BGR), which nothing in the system reports; set
`display { channel-order "bgr" }` in the settings file, or pass
`--fb-order bgr`. Colours swapped together with smearing or fading
point at the display's kernel driver (the pixel clock edge), not at
the channel order.

On some displays (DRM panels with a device-tree `rotation`) only the
text console is turned, not the framebuffer: if the picture is turned,
set `rotate`.

To dim the screen `ks-gui` must be able to write the backlight, which
many systems let only root do. The example udev rule
[`examples/60-kiseki-backlight.rules`](examples/60-kiseki-backlight.rules)
gives the `video` group that right; its comment says how to install it.

To start it at boot, use the example unit
[`examples/ks-gui.service`](examples/ks-gui.service). Its comments say
what to put in for the user and the socket. It takes the text console
off the display while `ks-gui` runs, so console messages and the
cursor do not draw over it, and clears the screen when `ks-gui` ends.
Where `ks-gui` is updated often, use the user unit
[`examples/ks-gui-user.service`](examples/ks-gui-user.service)
instead: an update is `systemctl --user restart ks-gui` with no sudo,
but it cannot take the text console off the display (its comments say
what to do about that).

To try it without a display, `ks-gui --preview 127.0.0.1:8090` serves
the screen to a browser on that address, and mouse presses on the
picture are touches. Only that computer can open it.

## Flags

| flag | what it does |
|---|---|
| `--socket SOCK` | the daemon's socket (default: the daemon's own default) |
| `--fb DEVICE` | the framebuffer (default `/dev/fb0`) |
| `--fb-order rgb`, `bgr` | the panel's colour order; `bgr` swaps red and blue in what is drawn. With `--preview` the page shows the swapped picture, so red appears blue there |
| `--touch DEVICE`, `auto`, `none` | the touch panel; `auto` takes a device that says it is a touch screen |
| `--touch-swap-xy`, `--touch-invert-x`, `--touch-invert-y` | how the panel sits on the display; `=false` turns one off |
| `--rotate 0`, `90`, `180`, `270` | turn the picture clockwise on the display |
| `--backlight DIR`, `auto`, `none` | the backlight under `/sys/class/backlight` |
| `--theme graphite`, `paper` | dark or light |
| `--performance full`, `normal`, `lite`, `auto` | see [Performance](#performance) |
| `--settings FILE` | another settings file |
| `--check-settings` | print every setting in force, where it came from, the file's problems and what does not fit the display, then exit |
| `--size WxH` | with `--check-settings`: the display to check the layout against (default: the framebuffer's size); with `--preview`: the page's size (default 800 x 480) |
| `--preview ADDR`, `--format rgb565`, `xrgb8888` | draw to a browser instead of a framebuffer |
| `--fixture FILE` | draw a saved state document instead of following the daemon; the stop stays live |

A flag beats the settings file.

## Sizes

The screen's arrangement follows the display's size in pixels, after
rotation.

| display | layout |
|---|---|
| under 220 px on both sides, such as 160 x 160 or 160 x 128 | glance: a status display, with the stop along the whole bottom edge |
| at least three times as wide as high, and 300 px high, such as 1920 x 360 | strip: the rail at the left, Home as one row of panels (the job and the heaters; with the live tune or the machine from 1600 px wide), the stop over the full height at the right |
| at least 960 x 540, such as 1024 x 600 | large: the top bar, the rail, Home in three columns |
| at least 640 x 400, such as 800 x 480 | medium: the top bar, the rail, two columns |
| anything else, such as 480 x 272 or 320 x 240 | small: the top bar, four screens on the rail (Files and Calibrate are on More's menu), one panel at a time |

![The large layout at 1024 x 600: the job, the heaters and the live tune in three columns](images/gui-large-home.png)

![The strip at 1920 x 360: the rail, the job, the heaters and the live tune in one row, and the stop at the right](images/gui-strip-home.png)

![The small layout at 480 x 272](images/gui-small-home.png)

On the glance layout there is no rail. It shows the state, the time
left, the job's progress and up to three temperatures. While the printer
is idle it offers Preheat (a page of the presets) and Home; while it
prints, Pause and Cancel; while it is halted, the reason and Recover. A
tap on a reason too long for its place shows it whole. Nothing else: a
calibration ends with the stop.

The smallest glance display is 120 x 120. Every control on it is at
least 32 px high, and no text is cut. Where the room runs out, the glance
leaves things out in this order, the last first:

1. the stop (never left out);
2. a red line (the stop not sent, or not working), which takes the whole
   room;
3. while halted, Recover and its question;
4. the amber line (the stop's connection down, the daemon's connection
   lost, no touch, a refusal, the settings file's problems), but not while
   a question or the presets need its place;
5. Pause or Resume and Cancel while printing; Preheat and Home while idle.
   Cancel is offered only where its question fits above the row, from
   about 135 px high;
6. the state line;
7. the job's progress (the state line then gives the percentage);
8. the temperatures.

Below 120 px on either side, the display shows only the stop and one
line above it (a red line, the halt, a warning or the state), and the
log says the display is too small.

![The glance layout at 160 x 160 during a print](images/gui-glance-printing.png)
![The glance layout at 160 x 160 while idle: Preheat and Home](images/gui-glance-idle.png)

## The screens

The rail on the left (on a small portrait display, along the bottom)
holds the screens. Without a rail (`rail "none"`), every screen other
than Home has a Home button at the left of the top bar (on the strip, in
the name card). A screen's controls show only what the daemon
reports; a control the daemon would refuse now is greyed, with the
reason above it, and a refusal from the daemon is an amber line under
the top bar with its reason.

| screen | what it shows and does |
|---|---|
| Home | The job: file, progress, time left and the finishing time. The heaters. While printing: Pause or Resume, Objects (exclude one), Cancel, and the live tune (Z offset by a step, speed, flow, the part fan). While idle: Print a file, Preheat, the position, Home all, Motors off, and the macro buttons the settings name. |
| Files | The printer's G-code files. A tap chooses one; Print and Delete. |
| Move | The position with its homed marks. Jog by a step; home all, X and Y, or Z; motors off; extrude and retract. |
| Heat | Each heater's temperature and target. A tap on a heater opens the number pad: type a target, or take a preset. One heater off, All heaters off. |
| Calibrate | The heaters, the eddy probe, the load cell, Level Z, the bed mesh and the input shaper ([Calibration](#calibration)). |
| More | The macros, the machine (versions, devices, Reconnect, Reload config), the last events, and This display: its version, the settings in force and their problems. |

![Heat on an 800 x 480 display: the heaters and the number pad](images/gui-medium-heat.png)
![Move on an 800 x 480 display](images/gui-medium-move.png)
![More on an 800 x 480 display](images/gui-medium-more.png)

A press acts when the finger lifts inside the button; a held button does
not repeat. A list scrolls under the finger: a finger that moves more
than 10 px drags and never taps.

### Questions

Cancel, Delete, Print, All heaters off, Reconnect, Reload config,
Recover and every calibration start ask first (the settings file can
turn some of them off; Recover always asks). The button you pressed
becomes **Keep**, and the answer appears where there was no control
before. So a double tap lands on Keep, and a tap aimed at a neighbouring
button cannot answer. The answer takes no touch for half a second, and
the question goes away after 10 s, or when what it is about changes.

## The emergency stop

The red STOP button is on every screen, in the same place: the right end
of the top bar, the whole bottom edge on the glance layout, the full
height at the right on the strip. Nothing ever covers it, and no setting
moves it, hides it or changes how it works.

It takes two taps:

1. The first tap arms it. It turns white and reads **TAP AGAIN**.
   Nothing is sent.
2. A second tap within 3 s stops the printer at once, on the stop's own
   connection to the daemon. It does not wait for anything else the
   display is doing.

The stop disarms after 3 s without a second tap, or at once at a touch
anywhere else. A finger that slides onto it, or off it, is no tap.

If the stop could not be sent (no connection to the daemon), a red line
says **Couldn't send emergency stop: printer NOT stopped.**, and stays
until you close it or a later stop is sent. Stop the printer another
way. While the stop's own connection is down, an amber line says so.

Right after a touch of the stop, and while it is armed, the controls
near it take no touch for 2 s and are drawn greyed, so a slightly low
second tap cannot clear the halt or start anything. On the glance layout
that is every control.

After a stop, a red banner gives the reason and offers **Recover**,
which asks first.

![The halt banner on an 800 x 480 display, Recover's question asked: Clear the halt, and Keep](images/gui-medium-ask-recover.png)

With the backlight off, the first touch only turns it on, so with the
screen dark the stop takes three taps.

## Calibration

Calibrate shows one tool at a time, in the order a new printer needs
them: Heaters, Eddy probe, Load cell, Level Z, Bed mesh, Input shaper. A
tool with several steps shows one step, its number and the next button.
Results are saved in the saved-data file and used at once; there is
nothing to copy into the config.

A start that heats or moves something asks first and says what will
happen. A run started anywhere (here, the web interface, the console) is
shown with its progress. **Abort** is one tap and never asks; it appears
in a place of its own that is empty while nothing runs, and its label
says when it halts the machine (`Abort (halts)`). The tool that runs is
marked in the list, and Calibrate opens on it; otherwise it opens where
you left it.

![Calibrate on an 800 x 480 display: the bed mesh page](images/gui-medium-calibrate.png)

| tool | its steps |
|---|---|
| Heaters | Choose the heater and the method, set the target, watch it run, read the result. |
| Eddy probe | Home X and Y, start the session, lower the nozzle onto paper with the Z keys, wait for the sweep, home Z. With a `tap` block, **Tap** opens [the tap](#the-tap). |
| Load cell | Read it at rest and pressed, home, measure the delay, home Z again. |
| Level Z | One button: levels Z with `Z_TILT_ADJUST` or `QUAD_GANTRY_LEVEL`, whichever the config is set up for, then homes it. |
| Bed mesh | Measure or clear the mesh; the grid shows it from above. |
| Input shaper | Choose X or Y, measure it, apply the result to that axis. |

Level Z, Bed mesh and Input shaper offer to home first when the axes they
need are not homed.

### The tap

**Tap** on the Eddy probe page is there when the probe has a `tap` block.
**Next** and **Back** go through its three steps:

* **Home Z** shows the result of the last homing by tap and whether a
  correction is in force. **Tap Z** homes Z by touching the bed.
* **Save Z offset** adds the live Z offset to the tap's `adjust`, saves it and
  sets the live offset to 0.
* **Sensitivity** shows the value in use. **Measure** touches the bed for about
  two minutes and recommends a value, and **Use it** saves that value.

**Tap Z** and **Measure** press the nozzle on the bed, so clean both first.
**Abort (halts)** always ends the measurement of the sensitivity. It ends a
homing by tap only if this display started it and has not lost its connection
since; otherwise use **STOP**. Afterwards recover. The nozzle may still press
on the bed: home all axes, which lifts it first. Homing X and Y alone does not
lift it, nor does a Z `hop` of 0: then raise Z first. Every button that acts asks first, and none works
while a job prints or is paused. See [Homing Z by
tap](13a-eddy-probe.md#homing-z-by-tap).

### Heaters

Model suits a hotend and starts cold; PID may start warm
([Heaters](11-calibration.md#heaters) compares them). The target starts
at the first preset's temperature for the hotend and the bed, and at 60°
for another heater; − and + move it by 5°, from 30° up to what the
heater allows.

The last step says **Saved and in use** with the figures. After a PID
calibration, **More aggressive** (**Aggressive** on small displays)
changes to gains that recover sooner and overshoot more, and **Standard
gains** (**Standard**) changes back. If the result could not be saved it
is not used either: the page says why, and **Config text** shows the
lines.

**Last result** on the first step shows the heater's last calibration
again, for as long as `ks-printer` keeps it.

### Load cell

**Read** moves nothing and asks nothing. Read once at rest, then again
while you press the nozzle up gently: the second reading shows the change
in brackets. [Load cell](13b-load-cell.md) says what the numbers should
be. A load cell command started from another interface shows as a running
command, without an Abort; the STOP works as always.

When readings fail, the page stays at the first step: check the load cell
before you home with it.

### What is listed

Calibrate lists only what the printer can do, as the daemon reports it:
Bed mesh needs a `bed-mesh` in the config, Level Z a `z-tilt` or
`quad-gantry-level`, Eddy probe an eddy probe, Load cell a load cell
that is the Z probe, and Input shaper an accelerometer measuring X or Y
in `resonance-test`. Heaters is always listed. On the input shaper page
an axis the config does not measure has its Measure button disabled,
with the reason in the note. A config reload that removes the page being
shown returns Calibrate to its first page. A daemon that does not say
what the printer can do, or a config that does not load, leaves the
others listed; Eddy probe and Load cell appear only once the daemon
reports that probe.

[Calibration](11-calibration.md) says what each procedure does.

The glance layout has no Calibrate.

## Touch and rotation

Three settings describe how the touch panel sits on the display, and
`rotate` how the picture is turned on it. They are applied in this
order: the panel's X and Y swapped (`swap-xy`), then mirrored
(`invert-x`, `invert-y`), which gives the point on the display; then
the rotation turns that point into the picture's. So set the touch
flags for the panel as it is glued to the display, once, and change
`rotate` alone to turn the picture.

To find the touch flags: start with all three off and `rotate 0`, and
touch the screen's top left corner, then its top right.

* The press shows at the other end of the same edge: `invert-x` (or
  `invert-y` for the left and right edges).
* Moving along the top edge moves the press down the side: `swap-xy`,
  then check the mirrors again.

Then set `rotate`, and check that a touch at each edge of the STOP button
arms it.

With a quarter turn, an 800 x 480 display shows a 480 x 800 picture, the
small portrait layout. A `layout` block names the size after rotation.

## Performance

| level | what changes |
|---|---|
| `full` | The number pad slides in when it opens. |
| `normal` | No slide. |
| `lite` | No slide. The printer's values come at most once a second. |
| `auto` | Starts as `normal`. When three of the last five whole-screen frames each took over 50 ms (drawing, turning and writing to the framebuffer), it switches to `lite` until `ks-gui` restarts. One slow frame does nothing. |

`auto` is the default. No level changes the stop, how fast a press on
it is sent, or what a value says.

## The settings file

`ks-gui` reads `~/.config/kiseki/gui.kdl` (`$XDG_CONFIG_HOME/kiseki/gui.kdl`)
once at start, or the file named by `--settings`. The commented example
[`examples/gui.kdl`](examples/gui.kdl) has every key at its default;
copy it and change what you need. The file is never written by
`ks-gui`; a change takes effect at the next start.

| key | values | default |
|---|---|---|
| `format-version` | 1 | 1 |
| `display { device }` | a framebuffer | `/dev/fb0` |
| `display { channel-order }` | `rgb`, `bgr` (a panel wired BGR) | `rgb` |
| `display { backlight }` | `auto`, `none`, a directory | `auto` |
| `display { brightness }` | percent, 10 to 100 | 100 |
| `display { dim after-s= to= }`, `dim #false` | seconds 10 to 86400; percent 5 up to the brightness | 120 s, 20 % |
| `display { off after-s= while-printing= }`, `off #false` | seconds 60 to 86400; bool | 1800 s, `#false` |
| `display { rotate }` | 0, 90, 180, 270 | 0 |
| `touch { device }` | `auto`, `none`, a device | `auto` |
| `touch { swap-xy invert-x invert-y }` | bool | `#false` |
| `touch { drag-px }` | 4 to 40 px | 10 |
| `theme "…" accent="…"` | `graphite`, `paper`; `blue`, `violet`, `teal`, `magenta`, `slate` | `graphite`, `blue` |
| `screens "…" …` | `home files move heat calibrate more` | all six |
| `home { macro "NAME" label= ask= }` | up to 4 macro buttons on Home while idle (medium layouts and larger) | none |
| `preheat "NAME" hotend= bed=` | up to 4 presets; `hotend=` sets the active toolhead's `heater`, whatever it is called | PLA 215/60, PETG 240/80, ABS 245/100 |
| `jog-steps`, `extrude-steps` | 4 and 3 lengths in mm | 0.1 1 10 50; 1 5 10 |
| `tune-steps z= speed= flow= fan=` | one step of the live tune | 0.01 mm, 5 %, 1 %, 10 % |
| `bed-heater "NAME"` | the heater the presets' `bed=` sets | the first with `bed` or `plate` in its name |
| `confirm cancel= delete= all-off= print= reconnect= reload= macros=` | which actions ask first | all but `macros` |
| `performance` | `full`, `normal`, `lite`, `auto` | `auto` |
| `layout "NAME" { … }` | the panels of Home and Heat for one display (below) | none |

A bad key or value is a problem: it is printed on stderr, listed on
More's This display page and by `ks-gui --check-settings`, and its
default is used; the rest of the file still applies. From the start an
amber line says how many problems the file has, with the first; close it
with its ×. A device the file
names that does not open is a problem too, and the default device is
used. Nothing in the file can keep `ks-gui`, or its stop, from starting.
Anything that names the stop is refused.

### The layout block

A `layout` block arranges Home's and Heat's panels for one display. Name
it after a size class (`"small"`, `"medium"`, `"large"`, `"strip"`) or
after the exact size in pixels, after rotation (`"1024x600"`); the exact
size wins. Without one, each size has its own arrangement.

```kdl
layout "1024x600" {
    rail "left"                  // or "bottom", or "none" (a Home button instead)
    home columns=2 {
        panel "job" tall=#true   // also takes the cell below
        panel "heaters"
        panel "tune-or-machine"
    }
    heat columns=2 {
        panel "heaters"
        panel "target"
    }
}
```

Each screen named is a grid of 1 to 4 columns, filled row by row with
its panels in order.

| screen | panels |
|---|---|
| `home` | `job` (the job, or Print a file and Preheat), `heaters`, `live-tune` (Z offset, speed, flow, fan), `machine` (position, Home all, Motors off, the macro buttons), `tune-or-machine` (the live tune while printing, else the machine) |
| `heat` | `heaters` (the list and All heaters off), `target` (the number pad of the chosen heater; without it the pad opens over the screen) |

The grid fills the content area with no line under the top bar and no
halt banner, with 8 px around and between the cells. Each panel has a
smallest cell, measured from the panel itself (its texts whole, nothing
cut). The job, the heaters, the live tune and Heat's heaters take a
compact form in a cell smaller than their full one:

| panel | smallest cell |
|---|---|
| `job` | 187 x 97 px (the full form from 358 x 306) |
| `heaters` on Home | 187 x 81 px with two heaters, 37 px more for each further one |
| `live-tune` | 161 x 100 px |
| `machine` | 218 x 168 px; 346 x 253 px with macro buttons |
| `tune-or-machine` | the larger of the two |
| `heaters` on Heat | 255 x 164 px |
| `target` | 374 x 314 px |

A panel whose cell is smaller is left out, and the problem names it,
the size of its cell, what it needs and by how much it is short.
`ks-gui --check-settings` prints these for the display it runs on, or for
`--size WxH`:

```console
$ ks-gui --check-settings --size 480x272
…
display size          480x272, drawn 480x272 (small)           --size
problem: /home/pi/.config/kiseki/gui.kdl:3: layout: panel "job" does not fit its cell at 480x272 (98 x 210 px; it needs 187 x 97, 89 px too narrow); left out (fewer columns, fewer panels, or no tall=)
```

While the line under the top bar or the halt banner shows, the content
area is smaller: Home leaves out its last panels until the rest fit
(with none left, the built-in Home shows), and Heat shows its built-in
screen unless its grid still fits. On the strip the line and the banner
take a column at the left instead.

This block, for a 480 x 272 display, puts the job, the heaters and the
live tune on Home in their compact forms; while a line shows, the job and
the heaters:

```kdl
layout "480x272" {
    rail "left"
    home columns=2 {
        panel "job"
        panel "heaters"
        panel "live-tune"
    }
}
```

Other mistakes are problems too, and something sensible is used
instead: a block for another size is not used (the problem names this
display's size, and says when the rotation turned it), an unknown or
repeated panel is left out, `columns` outside 1 to 4 leaves that screen
as it was, and a glance display takes no block. No layout block can
move, cover or resize the stop.

## Troubleshooting

| what you see | what to do |
|---|---|
| Red shows as blue (the STOP button is blue) | The panel is wired BGR: `display { channel-order "bgr" }` or `--fb-order bgr`. |
| Console text or a blinking cursor over the screen | The text console still draws on the framebuffer. The example unit takes it off; by hand, `echo 0` to the `bind` of the `/sys/class/vtconsole/vtcon*` whose `name` says "frame buffer device". |
| The screen keeps the last picture after `ks-gui` stopped | The framebuffer keeps what was drawn. The example unit clears it when `ks-gui` ends. |
| `No touch input: the stop cannot be tapped.` | No touch device was found or it was unplugged; `ks-gui` looks again every second. Check `--touch`, and that the user can read `/dev/input/eventN` (the `input` group). |
| A touch lands somewhere else | Set the touch flags as in [Touch and rotation](#touch-and-rotation). |
| The screen does not dim | No writable backlight: stderr says why. Most systems let only root write it; [`examples/60-kiseki-backlight.rules`](examples/60-kiseki-backlight.rules) gives the `video` group access. |
| `The emergency stop has no connection to ks-printer.` | The stop's connection to the daemon is down: is `ks-printer` running, and is `--socket` its socket? The display reconnects by itself. |
| A setting has no effect | `ks-gui --check-settings` lists every setting, where it came from, the file's problems and what does not fit the display. |
| The screen is drawn in the wrong size or not at all | The framebuffer's size comes from `/sys/class/graphics/fbN/`; a display left panned is refused. Check the kernel's display settings. |
