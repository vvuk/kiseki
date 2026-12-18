# Touchscreen front end: `ks-gui`

Status: **design; direction accepted by the user (2026-12-17); nothing
built.** Section 2 lists what the user decided. Everything else is this
document's choice (PROPOSED) or unsettled (OPEN). No decision is
waiting for the user (section 14).

Mock-ups (outside the repo, reference for layout and content, not code):
`~/proj/kiseki-docs/gui-mockups/` holds seventeen screens as `.dc.html`
files with `gen.py` and `gen3.py`, which write them, and a PNG of each
in `shots/`. They are drawn at the real pixel size of each display:
seven at 800 x 480, one at 1024 x 600, one at 1920 x 360, one at
480 x 272, two at 320 x 240, three at 240 x 320 and two at 160 x 160. The user accepted them as the layout and look.

Clean-room: designed from this repo's code and docs, the web and
terminal front ends, and Slint's published documentation and licence.
No other printer's touchscreen interface was looked at.

## 1. What it is and is not

**Is:** a third front end, `ks-gui`, for a touchscreen fixed to the
printer. It draws straight to a Linux framebuffer (`/dev/fb0`) and reads
touches from an input event device. It needs no X11 and no Wayland. It
is a client of one running `ks-printer`, with the same shell as the web
and terminal front ends: the state, the heaters and the emergency stop
on every screen, a red banner while halted, and a small set of screens
of panels. It lays itself out for displays from 160 x 160 to 1920 x 360,
with 320 x 240, 480 x 272, 800 x 480 and 1024 x 600 as the four it is
designed around. 480 x 272 is the Sovol SV06 ACE's own screen.

**Is not:** a replacement for the web interface. It has no Setup, no
layout editor, no Monitor charts and no text entry (section 7). It adds
no daemon API: what the daemon does not serve is shown as absent. A
build for a microcontroller that drives its own display is left out of
this design (section 10).

## 2. Decided by the user (2026-12-17)

| # | decision |
|---|---|
| U1 | The toolkit is Slint, under its GPL-3.0 licence. The source of `ks-gui` stays MPL-2.0, and its binaries are GPL-3.0. |
| U2 | The emergency stop takes two taps: one tap on the stop, and a second to confirm (section 8). |
| U3 | Typing is numbers only in the first version: temperatures and the other numeric values, on a number pad. |
| U4 | Settings are a `gui.kdl` file (section 9). |
| U5 | The ESP32 is left out of the design for now. |
| U6 | The session uses the `kiseki_cli` library now. A client crate is split out later, when something needs it. |
| U7 | The screens and layouts of the mock-ups, and Graphite as the theme at first start. |
| U8 | A preview back end for development. |
| U9 | Our own visual components in Slint, in the style of the mock-ups, in place of Slint's stock widget styles. |
| U10 | The stop stays armed for 3 s. |
| U11 | `ks-gui` ships in the same release package as the other binaries, with the GPL-3.0 text beside the MPL-2.0 one. |

## 3. Structure

```
ks-gui process
  touch thread   input events ──> StopTaps ──fire──> StopLine (own connection) ──estop──> daemon
       │                    └─ every other touch ──channel──┐
       │                                                      v
  main thread    Slint event loop: the screens (ui/*.slint), their models
                 ├─ platform: software renderer ──> frame ──> back end
                 └─ session (Conn: Unix socket, objects.subscribe, events)
  back ends      fbdev (/dev/fb0)   preview (HTTP, for development)   memory (tests)
```

One crate, `kiseki-gui`, with the binary `ks-gui`. Its screens are
Slint files under `ui/`, compiled by `slint-build`. Its Rust code is the
platform (section 4), the model that turns the object mirror into the
screens' properties, the session and the settings file. No other crate
depends on it, so Slint and its licence stay in this one binary.

The threads follow `ks-tui`. The touch thread recognises taps on the
stop itself and sends the stop on a connection of its own, so the stop
never waits for a frame being drawn or for a request in flight. It
learns the stop's rectangle from the layout each time the layout
changes. Our own threads and timers come from `kiseki-time`, and the
platform gives Slint its time from the same clock, so the tests run in
virtual time.

### 3.1 The session

`ks-gui` uses the client in the `kiseki_cli` library (`Conn`, the
`Transport` trait, the object mirror), as `ks-tui` does. On the
printer's own computer it connects to the Unix socket, which needs no
token.

It subscribes with `objects.subscribe` to the fields its visible screen
and its top bar need, at `min_interval_s` 0.25, and to the `event` and
`job` topics. It raises the interval to 1 s while the screen is dimmed
or on the lower performance levels (section 6.4). It never opens the
monitor feed.

A display on another computer needs a WebSocket client of `/api/ws`
with a token. No Rust client of `/api/ws` exists today. It is the same
piece a remote `ks-tui` needs, and it is not part of this design.

### 3.2 A lost connection

`ks-gui` stays up and tries again, first after 0.5 s and then doubling
to 8 s, as the web page does. Meanwhile the state pill says
`Disconnected`, the values on screen are drawn in the secondary text
colour, and every control that would send a request is disabled with
the reason. Nothing pressed meanwhile is sent later. Before the daemon
has ever answered, the screen says `Waiting for ks-printer`.

## 4. Slint

Slint is a toolkit with its own declarative language for the screens, a
software renderer that redraws only what changed, layouts, text and
touch handling. `ks-gui` uses its Rust crate with the software renderer
only, behind a *platform* of our own.

### 4.1 Licence

Slint is offered under GPL-3.0, a paid licence, or a royalty-free
licence that excludes embedded systems. `ks-gui` uses it under GPL-3.0.
The files of `kiseki-gui` stay MPL-2.0, which allows combining with
GPL code, and the `ks-gui` binary is distributed under GPL-3.0. It
ships in the same release package as the other binaries (U11), which
carries the GPL-3.0 text and says which binary it covers. Every other Kiseki binary is unaffected,
because none links Slint.

### 4.2 The platform and the back ends

Slint's shipped Linux back end draws through DRM/KMS and takes input
through libinput. `ks-gui` does not use it. It implements Slint's
`Platform` trait over `MinimalSoftwareWindow`, as a microcontroller
port does: Slint renders the changed region into a frame in memory in
the display's own pixel format, RGB565 or XRGB8888, and a back end
copies that region to the display.

| back end | how | notes |
|---|---|---|
| `fbdev` | Reads the size, depth and stride from `/sys/class/graphics/fb0/`, and writes the changed rows to `/dev/fb0` with positioned writes. | No `ioctl` and no memory map, so no `unsafe`. The kernel's framebuffer emulation covers HDMI, DSI and the small SPI panels. OPEN: taking the text console off the display through sysfs; to be confirmed on a Raspberry Pi in slice 0. |
| `preview` | Serves the current frame over HTTP with `kiseki-httpd`, and takes mouse clicks as touches. | For development on a machine with no framebuffer, and for the user guide's screenshots. Bound to loopback only. |
| `memory` | Keeps the frame. | The tests' back end. |

A DRM/KMS back end is not planned. It would be added only for a display
that has no framebuffer device.

Touch comes from a Linux input event device through the `evdev` crate
(PROPOSED), and is handed to Slint as pointer events. Single touch
only. The settings file can swap or invert the axes and give
calibration corners for a resistive panel. The backlight is set through
`/sys/class/backlight/`.

The platform owns the loop: it waits for a touch, a message from the
session or Slint's next timer, lets Slint update, and renders only when
Slint says the window needs it. Between changes the process sleeps.
Value changes from the daemon are gathered into at most four frames a
second.

### 4.3 Fonts

The font is Inter, the web interface's font, with tabular digits. It is
built into the binary, so the display needs no fonts installed. OPEN:
whether the glyphs are rasterised at run time or embedded at build time
for the software renderer. The second fixes the sizes, which the scale
setting (section 5) must then choose among. Slice 0 settles it.

### 4.4 What Slint gives and what we write

Slint gives the renderer (anti-aliased shapes, text layout, partial
redraw), the layout engine, properties that update what depends on
them, touch handling, scrolling lists that create only the visible
rows, states and animations, the scale factor and rotation, and a live
preview of a screen file while it is edited.

We write the screens in Slint's language, the platform and back ends
(about 600 lines of Rust), and the model.

We also write our own visual components (U9): button, panel, heater
row, stepper, number pad, question row, mesh grid and chart. Each is a
few dozen lines of Slint markup over rectangles, text and touch areas,
with no drawing code. They take the place of Slint's stock widgets,
which come in fixed styles after other design systems (Fluent,
Material, Cupertino, Cosmic) and do not take the web palette and the
shapes of the mock-ups. The scrolling list and the layouts are used as
they come.

## 5. The look

The palette is the web theme's, token for token: Graphite (dark) and
Paper (light), the five accents, and the fixed meanings of the fault,
warning, heater and stop colours. `ks-gui` starts in Graphite
(U7). A test keeps the table in step with
`web/src/styles/theme.css`, as `ks-tui`'s does.

Sizes are given in *units*. One unit is one pixel at scale 1. The
settings file gives either a scale or the display's diagonal, from which
the scale is chosen so that a control is at least 8 mm high. Controls
are 56 units high on the medium and larger layouts and 44 on the small
ones. Text is never smaller than 12 units.

The design uses flat fills, one-pixel borders and rounded corners. It
has no gradients, shadows or translucent layers, though Slint can draw
them, because they cost the most on a small computer. A sheet (the
number pad, a question) replaces the content area. It never floats over
it, which is also what keeps the stop uncovered.

There are no sliders. A value is changed with minus and plus buttons or
with the number pad. Neither moves under a stray touch.

## 6. Layouts and performance

### 6.1 Size classes

The layout is chosen from the display's size in units, after rotation.

| class | size in units | examples | shell |
|---|---|---|---|
| glance | under 220 on both sides | 160 x 160 | State, progress, temperatures, two buttons. The stop is the whole bottom edge. No navigation. |
| small | short side 220 to 399 | 320 x 240, 480 x 272, 240 x 320, 480 x 320 | Top bar with the state and the stop. Four screens on a side rail in landscape, the usual way round, and on a bottom bar in portrait. One panel at a time, or two side by side from 480 units wide. |
| medium | at least 640 x 400 | 800 x 480 | Top bar with the name, state, heater chips and the stop. Six screens on a left rail. Two columns. |
| large | at least 960 x 540 | 1024 x 600, 1280 x 800 | The medium shell with three columns. |
| strip | at least three times as wide as high | 1920 x 360, 1280 x 400 | Left rail, one row of panels, and the stop over the full height at the right. |

Each class is its own shell component over the same panels. Rotation
by 0, 90, 180 or 270 degrees is done by Slint's software renderer.

### 6.2 Dimming

After a time without a touch the backlight dims, and later it goes off.
While dimmed the screen is still drawn, the stop is visible and it acts.
With the backlight off, the first touch only turns it on, because the
person cannot see what they are touching. The backlight never goes off
while a job prints unless the settings say so.

### 6.3 Cost

Unmeasured. The figures that matter are the time to redraw a full
800 x 480 frame and the idle CPU share on the slowest computer we care
about, a Raspberry Pi Zero class board. Slice 0 measures both. A small
SPI panel is limited by its bus to a few full frames a second, so
partial redraw matters most there.

Memory is one frame (768 KiB at 800 x 480 in RGB565, 1.5 MiB in
XRGB8888), Slint's own state, and the object mirror of the subscribed
fields. The binary's size and the build time Slint adds are unmeasured.

### 6.4 Performance levels

| level | what changes |
|---|---|
| `full` | A 120 ms slide when a sheet opens. Chart redrawn every second. |
| `normal` | No slide. Chart every 5 s. |
| `lite` | Values at most once a second. No chart: the heater rows only. |

`auto`, the default, starts at `normal`, times its own frames, and
steps down when a full redraw takes over 50 ms. No level changes the
stop or how fast a press on it is sent.

## 7. What it does and what it leaves out

### 7.1 Screens

| screen | shows | lets you |
|---|---|---|
| **Home** | The job: file, progress, time left, the finishing time, layer and height. The heaters. While printing, the Z offset, speed, flow and part fan. When idle, the files, the temperatures, and the macros chosen in the settings. | Pause, resume, cancel. Change the Z offset by a step, and speed, flow and fan. Open the objects list and exclude one. |
| **Files** | The print files by name and size. | Print, delete. |
| **Move** | X, Y and Z with their homed marks. | Jog by 0.1, 1, 10 or 50 mm. Home all, X and Y, or Z. Motors off. Extrude and retract by 1, 5 or 10 mm. |
| **Heat** | Each heater's temperature, target and power, the sensors, and a ten-minute chart on the medium and larger layouts. | Set a target on the number pad or from a preset. One heater off. All heaters off. |
| **Calibrate** | The bed mesh as a grid of heights, the last Z levelling, the probe's state, the shaper in force, the heater models. | Section 7.2. |
| **More** | Macros. The machine: state, the fault's reason, devices and links. The last events. This display: brightness, theme, the printer's address as text and as a QR code for the web interface. | Run a macro. Recover, reconnect, reload the config. |

On the small layout the bottom bar holds Home, Move, Heat and More, and
Files and Calibrate are under More. The glance layout has Home only.

### 7.2 Calibration at the machine

These are the procedures where standing at the printer helps, so the
display offers them in full:

| procedure | how |
|---|---|
| Bed mesh | **Measure mesh** runs `BED_MESH_CALIBRATE`, with its progress from the event stream. **Clear** clears it. |
| Level Z | Runs `Z_TILT_ADJUST`. |
| Eddy probe | The guided session of five steps: home X and Y, start, lower the nozzle with Z buttons of 1, 0.1 and 0.01 mm, accept, home Z. Mock-up 4. |
| Input shaper | Check, measure one axis, and apply the result. The result is shown as its numbers, without the spectrum plot. |
| Heater model | Runs the fit for one heater with a target. The result is config text, which the display cannot enter anywhere, so it says where to read it in the web interface. |

One long operation runs at a time, with an **Abort** in its panel. An
abort that halts the machine says so on its label.

### 7.3 Left out

| left out | why |
|---|---|
| Setup: the config editor, firmware build and flash | Needs a keyboard and a large screen. |
| The Monitor charts and recordings | A diagnostic tool, and the feed is 20 records a second. |
| Typing text: the console line, macro parameters that are text | The first version types numbers only, on the number pad (U3). A macro whose required parameter is text is shown disabled with the reason. Numbers and choices work. |
| Upload and download of files | There is no source on the display. OPEN: printing from a USB stick. |
| Thumbnails, print history, file dates | The daemon serves none of them. |
| The plan view of objects | The list is enough to exclude one. A plan may come with the large layout. |
| Camera, layout editing, several printers | The web interface's job. |
| Login | The Unix socket needs none. |

### 7.4 Questions

Cancel, delete, exclude, all heaters off, reconnect, reload, abort and
the calibration starts ask first, by the rule the other two front ends
use. The pressed button's row becomes the question with its own answer
button. The answer is ignored for the first 500 ms and the question is
withdrawn after 10 s, or when its subject changes, the connection drops
or a stop is sent. A press acts once, when the finger lifts inside the
button. A held button does not repeat.

## 8. The emergency stop

The stop is on every screen of every layout, in the same place on each:
the right end of the top bar, the whole bottom edge on the glance
layout, the full height at the right on the strip. Nothing is ever drawn
over it: sheets and questions replace the content area only. A test
draws every screen at every size with every sheet open and checks that
the stop's rectangle is fully drawn and that a touch anywhere in it
reaches the stop.

The stop takes two taps (U2). A tap is a finger that goes down on the
stop and lifts inside it. A finger that slides onto it, or off it, is
no tap.

* The first tap *arms* the stop. The button turns white with red text
  and reads **TAP AGAIN** (mock-up 7). Nothing is sent.
* A second tap while armed sends one `estop` at once on the stop's own
  connection. Each further tap within the window sends another.
* The stop disarms after 3 s without a second tap (U10), and at once
  on a touch anywhere else.

The stop asks no other question and is never queued or sent again
later. With no connection, the second tap sends nothing and a red line
says "Emergency stop NOT sent. The printer was NOT stopped", until it
is closed or a later stop is sent. With the backlight off, the first
touch only turns it on and does not arm.

The taps are counted on the touch thread, so arming and sending do not
wait for the interface. No setting can remove, move or cover the stop,
or change the two taps.

After a stop the banner says what happened and offers **Recover**
(mock-up 5).

## 9. The settings file

`$XDG_CONFIG_HOME/kiseki/gui.kdl`, beside `tui.kdl`, or the file named
by `--config`. It is read at start-up through `kiseki-kdl` and never
written. An unknown or bad node is reported on the More screen and in
the log, and its default is used, so a typing error cannot keep the
interface, or the stop, off the screen.

```kdl
format-version 1

display {
    device "/dev/fb0"
    rotate 90
    diagonal-in 5.0            // or: scale 1.25
    backlight "/sys/class/backlight/rpi_backlight"
    brightness 80
    dim after-s=120 to=20
    off after-s=1800 while-printing=#false
}
touch {
    device "auto"
    swap-xy #false
}
theme "graphite" accent="blue"
performance "auto"

screens "home" "files" "move" "heat" "calibrate" "more"

home {
    panel "job"
    panel "heaters"
    panel "live-tune"
    macro "LOAD_FILAMENT" label="Load"
    macro "UNLOAD_FILAMENT" label="Unload"
}
preheat "PLA" hotend=215 bed=60
preheat "ABS" hotend=245 bed=100
jog-steps 0.1 1 10 50
confirm cancel=#true delete=#true all-off=#false
```

What it can change: the display and touch devices, the scale, the
theme, the screens on the rail and their order, the panels and macro
buttons on Home, the presets and steps, which actions ask, and the
performance level. It cannot define new panels or new screens.

### 9.1 A layout for one display (PROPOSED)

A `layout` block arranges the built-in panels for one display. Its
name is a size class (`"small"`, `"strip"`) or an exact size in pixels
(`"480x272"`), and the exact size wins.

```kdl
layout "480x272" {
    rail "left"                // or "bottom", "none"
    home columns=2 {
        panel "job"
        panel "heaters" tall=#false
        panel "live-tune"
    }
    heat columns=1 {
        panel "heaters"
    }
}
```

Each screen named in the block is a grid of the given number of
columns, filled with its panels in order. A panel that does not fit at
its smallest size is left out and reported on the More screen. Screens
the block does not name keep their built-in arrangement. The top bar
and the stop are outside every block.

The screens themselves are compiled Slint files, so the block cannot
hold markup. Slint's run-time interpreter could load screen files
written by the user. That is left out: it gives up the build-time
checks, and the grid of panels covers a display of an unusual size.

## 10. A microcontroller display

Left out of this design (U5). Slint runs on the ESP32-S3 with the same
kind of platform as section 4.2, so the screens would carry over. The
session would not: it needs the WebSocket transport and a client crate
without clap and ratatui (U6). Nothing here is built for it in advance.

## 11. Behaviour on fault, stop, host loss and restart

| event | what the display does |
|---|---|
| Fault or stop | Red banner with the reason and **Recover**. Controls that need a ready machine are disabled with the reason. |
| Daemon restarts | Section 3.2. The screen reconnects by itself. A latched stop is still shown after the restart, because the daemon keeps it. |
| `ks-gui` crashes or is stopped | The printer is unaffected: the display holds no state the printer needs. The last frame stays on the framebuffer, so the service unit clears the screen when the process ends. |
| A job is running at start-up | Home shows it. Nothing is sent at start-up. |

## 12. Testing

* **Golden images.** Each screen is drawn from the fixture state
  documents `ks-tui` already uses, at the five sizes of section 6.1, to
  the memory back end, and compared with a stored PNG.
  `KISEKI_UPDATE_SNAPSHOTS=1` rewrites them. OPEN: whether Slint's
  software renderer gives the same pixels on every machine. If it does
  not, the comparison allows a small difference. Slice 0 finds out.
* **The stop.** The test of section 8, the two-tap cases (one tap
  never sends, a touch elsewhere disarms, the window passing disarms),
  and the `ks-tui` stop tests'
  cases: sent while a request blocks, not sent while disconnected, never
  sent twice for one tap.
* **End to end.** A simulated daemon in the same process, through
  `kiseki_cli`'s `test-support`, in virtual time, driven by scripted
  touches.
* **Settings.** Every node, with its bad values and their fallbacks.
* **Hardware.** An hwtest for each back end claim: a framebuffer on a
  Raspberry Pi with an HDMI or DSI panel, and a small SPI panel.

## 13. Staged build plan

| slice | contents | rough size |
|---|---|---|
| 0 | Slint in the workspace with the software renderer only. The platform and the `memory`, `preview` and `fbdev` back ends. Our base components. Home drawn from a fixture at 800 x 480 and 320 x 240, with golden images. Frame time, idle CPU, binary size and build time measured, the first two on a Raspberry Pi. The font question of section 4.3. | 2,000 lines |
| 1 | The session, the shell and the stop with its two taps. Home with the job and heaters. Lost connection, fault banner, dimming. The medium and small layouts. Touch input. | 2,500 |
| 2 | Heat with the number pad and presets. Move. Live tune. Questions. | 2,000 |
| 3 | Files, macros, More. The settings file. | 2,000 |
| 4 | Calibrate: mesh, Z levelling, shaper, heater model, the eddy session. | 2,000 |
| 5 | The glance, large and strip layouts. The `layout` block. Rotation. Performance levels. The release package with the GPL-3.0 notice. The user guide chapter and its screenshots. | 1,500 |

All of it is in `kiseki-gui`. The gate's `host` part builds it, so
slice 0 also measures what Slint adds to a gate run.

## 14. Decisions needed from the user

None. The points marked OPEN are questions for slice 0 to answer by
measurement: the text console on the framebuffer, how the fonts are
built in, whether the renderer's pixels are the same on every machine,
and what Slint costs in frame time, binary size and build time.
