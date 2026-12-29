# kiseki-gui: `ks-gui`

`ks-gui` is the touchscreen front end: it draws on a Linux framebuffer
(`/dev/fbN`) with no X11 or Wayland. How to use it is in the user guide,
chapter 17.

It leaves out what needs a keyboard or a large screen: Setup, the
Monitor's charts, typing text, uploads and layout editing. The web
interface has them.

## Licence

The files of this crate are under the Mozilla Public License 2.0, as the
rest of Kiseki.

`ks-gui` is built with [Slint](https://slint.dev), which it uses under
the GNU General Public License version 3. The `ks-gui` binary is
therefore distributed under GPL-3.0. No other Kiseki crate depends on
this one or on Slint, so every other binary keeps the MPL-2.0 alone.

The font is Inter (`fonts/`), under the SIL Open Font License 1.1
(`fonts/OFL.txt`). `LICENSE-GPL-3.0` is the licence's text; the release
package carries it, the font's licence, the third-party notices of each
program and a `NOTICE` (`scripts/build-release-package.sh`). `fonts/prepare-fonts.py` makes the three files built
into the binary from the Inter 4.1 release: the Regular, Medium and
SemiBold weights, with the tabular figures as the default digits and
only the characters the screens show.

## Running it

```text
ks-gui                                       # the daemon on its socket, on /dev/fb0
ks-gui --socket SOCK --fb /dev/fb1 --touch /dev/input/event2 --backlight /sys/class/backlight/NAME
ks-gui --touch-swap-xy --touch-invert-x      # a panel turned against the display
ks-gui --rotate 90                           # the picture turned clockwise; touches with it
ks-gui --fb-order bgr                        # a panel wired BGR (red shows blue)
ks-gui --performance lite                    # full, normal, lite or auto (the default)
ks-gui --preview 127.0.0.1:8090 [--size 320x240] [--format rgb565]
ks-gui --fixture FILE [--preview ...]        # a state document instead of the daemon
ks-gui --settings FILE                       # another settings file
ks-gui --check-settings [--size 480x272]     # the settings in force, the file's problems, what does not fit
```

It connects to `ks-printer` on its Unix socket (`$XDG_RUNTIME_DIR/kiseki.sock`
unless `--socket`) and keeps trying while the daemon is not there. The
touch screen and the backlight are found by themselves; `none` turns
either off. `--touch auto` takes a device that says it is a direct touch
screen, else one with nothing of a touchpad or pen tablet about it, and
never a touchpad; it names the device it opened on stderr, and looks
again every second while there is none, so a panel unplugged and
plugged back is found under its new name. While there is no touch input
the screen says `No touch input: the stop cannot be tapped.`. If touches
land mirrored or turned, `--touch-swap-xy`, `--touch-invert-x` and
`--touch-invert-y` correct it (swap first, then mirror); check that a
tap at each edge of the drawn STOP button arms it. `--backlight auto`
takes the only backlight in `/sys/class/backlight`; with several, or one
this user cannot write, there is no dimming (a warning says why), and
`ks-gui` still starts. `--fixture` draws a state document (such as
`crates/kiseki-tui/tests/fixtures/printing.json`) instead of following
the daemon; the stop stays live on the socket, and a warning says so.

The layout follows the display's size after rotation: under 220 px on
both sides a status display (glance) with the stop along the whole
bottom edge (from 120 x 120; what does not fit is left out in a fixed
order, `layout::GLANCE_ORDER`; smaller, the stop and one line); at least
three times as wide as high (and 300 high) the strip, with the stop over
the full height at the right; at least 960 x
540 the large layout (Home in three columns); at least 640 x 400 the
medium; anything else the small. `--rotate` turns the picture by a
quarter turn or two (the back end turns each frame; touches are turned
back after `--touch-swap-xy` and the inverts, which describe the panel
against the display). `--performance full` slides the number pad in;
`lite` takes the daemon's values once a second; `auto` starts `normal`
and steps down to `lite` when three of the last five full redraws took
over 50 ms each (the whole frame, the write included). With `rail
"none"` every screen but Home has a Home button in the top bar.

With `--preview` it serves the screen on a loopback address: open the
address in a browser, and mouse presses on the picture are touches (sent
as `POST /touch` with the header `X-Ks-Touch: 1`; a request with another
`Host` or `Origin` is refused, so no web page can press or read the
screen). The preview has no touch device and no backlight unless named.

`--fb-order bgr` (or `display { channel-order "bgr" }`) swaps red and
blue as the rows are converted for the framebuffer; the preview shows the
swapped picture.

`--fb` reads the size from `/sys/class/graphics/fbN/`. A display left
panned (`pan` not `0,0`) is refused; if sysfs names no visible size the
virtual size is drawn, with a warning. A double-buffered device is drawn
at its visible size, from the first line.

The emergency stop is the red button at the right of the top bar: one
tap arms it (`TAP AGAIN`), a second that goes down and lifts within 3 s
stops the printer; a finger held on it past the 3 s does nothing. It
has its own thread and connection to the daemon. Right after a touch of
the stop, and while it is armed, every control near it (Recover and its
question's Keep, the close button of the line under the top bar, and on
the small layouts the heater rows, Move's Z keys and the Tune sheet's
top row reaching that corner) takes no touch for 2 s (drawn disabled), so a
slightly low further tap cannot clear a halt or start anything.

Heat sets a heater's target on a number pad (whole numbers; a value
above the heater's limit is refused on the screen with the limit), or
from a preset; Move jogs one step per tap, homes and turns the motors
off; while printing, Home's Z offset, speed, flow and fan tiles tune the
print (`Tune` on the small layouts). Cancel, All heaters off and Recover
ask first: `Keep` takes the asking button's place and the answer is
where no control was, so neither a double tap nor a tap aimed at a
neighbouring button answers; the answer takes no touch for
half a second and the question goes away after 10 s. The pad's presets
and Set, and the controls that send on a sheet, take no touch for half a
second after it opens. Each control shows only what the daemon then
reports, and a refusal is the amber line with the daemon's reason;
controls the daemon would refuse are disabled with the reason above
them. Files lists the daemon's G-code files by name and size; a tap
chooses one, and Print and Delete ask first. A list scrolls under a
finger: a touch that moves more than 10 px from where it went down, in
any direction, drags and never taps. More has the macros (a tap runs
one, or asks first when the settings say so; a macro that needs a
parameter is run from the web interface or the console; none during a
job), the machine (versions, the config file, the devices, Reconnect and
Reload config, both asking; Reconnect always while halted),
the last events and this display's version and settings problems.
Calibrate (on More's menu on the small layouts) shows one tool at a
time: heaters (the model or PID, the target, the run, the result, and a
PID result's other gains), the eddy probe's session and, with a `tap`
block, its tap (home Z, save the Z offset, the sensitivity), the load cell
(read, home, measure the delay, home Z), Level Z, the bed mesh (a grid
of heights seen from above) and the input shaper (one axis at a time:
measure, then apply). The steps follow the daemon's state, and a
heater's result is the daemon's (`heater.last`), so a run started
elsewhere shows it too. A page is listed only while the daemon's
`capabilities` object allows it (the mesh, Level Z with either
levelling, the eddy probe's
session, the input shaper by axis); a missing object or a `null` field
leaves it listed. The load cell's page is listed when the printer has a
load cell probe. A command sent from here and refused because the nozzle
may rest on the bed (`ApiError::nozzle_on_bed` in `kiseki-api`, the one
place that knows the words; the daemon has no such refusal now) makes
the pages that home or probe offer to lift Z first, and Home on the
other screens go there. Every start that moves or heats asks first and
says so; reading the load cell does neither and does not ask. A step's
text too long for its display is shown in a shorter form, never cut.
Abort is one tap and never asks, at a place of its own that is empty
while nothing runs. A calibration started elsewhere is shown with its
Abort; another client's ordinary command is shown without one. Apply
sets exactly the result shown.

The settings file `$XDG_CONFIG_HOME/kiseki/gui.kdl` (or `--settings
FILE`) sets the display and touch devices and axes, the backlight's
brightness and dim and off times, the theme and accent, the screens on
the rail, the rotation, the performance level, a `layout` block per
display (the rail's place, Home's and Heat's panels in a grid), macro
buttons on Home, the presets and steps, the bed heater and which
actions ask; the commented example
`docs/user/examples/gui.kdl` lists every key at its default. A bad key
is a warning (on stderr and on More's `This display`), its default is
used, and `ks-gui` still starts, with its stop: a device the file names
that does not open is a warning too, and the default device is used.
A flag given beats the file. Nothing in it can change the stop, and
Recover always asks. The screen dims after 2 minutes and goes off after
30, never while a job runs or a heater has a target, nor while the
connection to the daemon is lost after it had answered. With the screen
off the first touch only wakes it. The settings file changes these times.

## Rules for the screens

**The stop is never covered.** Sheets, questions and lists never take the
stop's place, and the window draws the stop after everything else.
Its two taps are counted on the touch thread, so neither the screens nor
the session can delay them.

**A value that changes is drawn outside a layout.** When a `Text` inside
a Slint layout changes, the layout is computed again, and the renderer
redraws every item in it: one digit can redraw most of the screen. Every
changing value therefore sits in a box that the layout sizes without
looking at the text (`Value` and its relatives in `components.slint`).

**No `unsafe` and no `ioctl` for the display.** The framebuffer's size,
depth and stride come from sysfs, and the changed rows go out with
positioned writes. That covers HDMI, DSI and the small SPI panels through
the kernel's framebuffer emulation, so there is no DRM/KMS back end.

**The preview cannot be driven by a web page.** It listens on loopback
only, takes a touch only as a `POST` with its own header, and refuses a
foreign `Host` or `Origin`.

## Layout of the crate

| path | contents |
|---|---|
| `ui/` | the screens in Slint's language: `palette.slint` (colours), `components.slint` (our own components), `model.slint` (what the screens show), `home.slint`, `heat.slint`, `move.slint`, `pad.slint` (the number pad), `lists.slint` (a scrolled list), `files.slint`, `more.slint`, `calibrate.slint`, `glance.slint` (the glance layout), `app.slint` (the window and its shells) |
| `src/platform.rs` | the Slint platform: one software-rendered window, time from `kiseki-time`, the loop |
| `src/frame.rs` | the frame in RGB565 or XRGB8888 |
| `src/backend.rs`, `src/fbdev.rs`, `src/preview.rs` | the back ends: memory (tests), framebuffer, preview |
| `src/model.rs` | a state document turned into the screens' text |
| `src/session.rs` | the session thread: the connection, the object mirror, the requests, reconnecting |
| `src/touch.rs` | the touch thread: every touch first, the stop's taps and its own connection, dimming |
| `src/taps.rs`, `src/dim.rs` | the stop's two taps and the dimming, pure |
| `src/evdev_in.rs`, `src/backlight.rs` | the touch device (`evdev`) and the backlight (sysfs) |
| `src/msg.rs`, `src/view.rs` | what the threads tell the screens, applied on the loop's thread |
| `src/palette.rs` | the web theme's palettes, Graphite and Paper, and its accents |
| `src/scroll.rs` | a list's scrolling and what is a tap, pure |
| `src/settings.rs` | the settings file `gui.kdl`, read and checked |
| `src/layout.rs` | the size classes, the stop's place, the `layout` block resolved for a display, pure |
| `src/rotate.rs` | rotation: the picture turned onto the display's frame, touches turned back |
| `src/perf.rs` | the performance levels and `auto`'s step down, pure |
| `src/start.rs` | starting from the settings: the devices (the file's falling back to the defaults), the screens, the touch thread and reader |
| `src/pad.rs`, `src/ask.rs` | the number pad's entry and limits, the questions' timing, pure |
| `src/controls.rs` | why each control is disabled, from the state |
| `src/calib.rs` | Calibrate from the state, pure: what runs and how it aborts, the eddy step, why each start is disabled (the shaper per axis by its capability), the mesh's cells |
| `src/view_cal.rs` | Calibrate on the loop's thread (a part of `view.rs`): its questions, requests and pages |
| `src/view_steps.rs` | the stepped pages (heaters, load cell, input shaper): the step shown, its text and its buttons |
| `src/cal_text.rs` | the calibrations' results in words, in full and short, pure |
| `src/defaults.rs` | the settings' choices and their defaults |
| `tests/home.rs`, `tests/screens.rs` | golden images (`KISEKI_UPDATE_SNAPSHOTS=1` rewrites them), redraw sizes |
| `tests/stop.rs` | the stop never covered, at every size, screen, sheet and question; the touch thread's rectangle against the red drawn; the guard over the near-miss zone |
| `tests/lists.rs` | Files and the macros through scripted touches: taps, drags and sideways swipes, a lift outside, a list changed under a finger, the questions' subjects and withdrawals, the lists' slots, Home's macro buttons, a long list's cost |
| `tests/questions.rs` | every question's geometry at every size: a double tap lands on Keep, the answer where no control was; Calibrate's Abort where no control was |
| `tests/fit.rs` | every question, its answer and Keep shown whole at every size; Calibrate's Abort labels and the input shaper's results |
| `tests/startup.rs` | every settings key with a bad value: `ks-gui` starts, says so, and its stop works |
| `tests/settings.rs` | the settings file: every key, bad values, the stop refused, the bounded read, fuzzing |
| `tests/calibrate.rs`, `tests/common/cal.rs` | Calibrate against fixtures: golden images, every start asked, the 500 ms after a page or step, every step of the heaters, the load cell, the input shaper and the eddy probe, a calibration from elsewhere, the reasons, withdrawals, redraw sizes |
| `tests/e2e.rs` | end to end against a simulated daemon (the Ender 3; the Trident for Level Z, a CoreXY with an accelerometer for the input shaper, the SV06 ACE for the load cell), in virtual time |
| `tests/rotate.rs` | each size class at each rotation: the red sent to the display is the touch hit area, for every combination of the touch flags |
| `tests/layout.rs` | random layout blocks never move or cover the stop; the screens and `src/layout.rs` agree on the stop at every size |
| `tests/perf.rs` | the performance levels through the loop, `auto` with injected frame times, no idle wake-ups |
| `examples/measure.rs` | frame times, and the cost of turning a frame |
