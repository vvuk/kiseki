# Touchscreen front end: `ks-gui`

Status: **design; direction accepted by the user (2026-12-17); slices 0
to 2 built (section 15).** Section 2 lists what the user decided. Everything
else is this document's choice (PROPOSED) or unsettled (OPEN). No
decision is waiting for the user (section 14).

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
| U12 | The font is compiled into the binary. |
| U13 | The golden images need not be identical on every machine: they are compared with a small tolerance. |
| U14 | Recover asks first, a question as in the terminal interface, and keeps the 2 s guard as well (2026-12-17). |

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
| `fbdev` | Reads the size, depth and stride from `/sys/class/graphics/fb0/`, and writes the changed rows to `/dev/fb0` with positioned writes. | No `ioctl` and no memory map, so no `unsafe`. The kernel's framebuffer emulation covers HDMI, DSI and the small SPI panels. PROPOSED, not tried: the service unit takes the text console off the display through sysfs (section 15); hwtest 460 will say whether that is enough. The visible size is the current mode's and a panned display (`pan` other than `0,0`) is refused, because a write at the first line would not show; a device whose visible size sysfs does not name is drawn at its virtual size, with a warning (the size and the pan come from sysfs only, never from an `ioctl`). |
| `preview` | Serves the current frame over HTTP with `kiseki-httpd`, and takes mouse clicks as touches. | For development on a machine with no framebuffer, and for the user guide's screenshots. Bound to loopback only. Touches arrive only as `POST /touch` with the header `X-Ks-Touch: 1`, and every request must carry the bound address (or `localhost` and its port) as `Host` and no other `Origin`: a web page open in the browser can neither press nor read the screen, by cross-site request or by DNS rebinding. |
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
built into the binary (U12), so the display needs no fonts installed.
The font files are embedded as they are and their glyphs are
rasterised at run time, so the scale setting (section 5) can choose any
size (section 15).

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
ones. Text is never smaller than 12 units. As built the small layouts
fall short of 44 where the screens are full (section 15.3 lists where).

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

The figures that matter are the time to redraw a full 800 x 480 frame
and the idle CPU share on the slowest computer we care about, a
Raspberry Pi Zero class board. Section 15 gives the development
computer's; the Pi's are a hardware test. A small
SPI panel is limited by its bus to a few full frames a second, so
partial redraw matters most there.

Memory is one frame (768 KiB at 800 x 480 in RGB565, 1.5 MiB in
XRGB8888), Slint's own state, and the object mirror of the subscribed
fields. Section 15 gives the binary's size and the build time.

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
  `KISEKI_UPDATE_SNAPSHOTS=1` rewrites them. The comparison allows a
  small difference (U13, section 15).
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

None.

## 15. As built

### 15.1 Slice 0

The crate `kiseki-gui` with the binary `ks-gui`: Slint 1.19.1 with the
software renderer only, our platform and the three back ends, the base
components, and Home drawn from a state document at 800 x 480 (the
medium shell) and 320 x 240 (the small shell). There is no session, no
stop logic and no touch device yet. `ks-gui --fixture FILE` draws on
`/dev/fb0` (`--fb` names another), and `--preview ADDR [--size WxH]
[--format rgb565|xrgb8888]` serves the screen on loopback instead.
`--theme graphite|paper` picks the palette until the settings file
exists.

**Slint without native libraries.** The features are `std`,
`compat-1-2` and `renderer-software`: no winit, Qt, linuxkms, OpenGL or
accessibility. With `std`, Slint's font lookup (fontique) wants
fontconfig. `kiseki-gui` names Slint's own crate `i-slint-common` to turn
on its `fontconfig-dlopen` feature: libfontconfig is opened at run time
when it is there and ignored when it is not, so the build needs no
fontconfig headers and the binary links only libc, libm and libgcc_s.

**The platform.** `Platform` over one `MinimalSoftwareWindow` with a
reused buffer, so Slint draws only the changed region. Slint's time is
`duration_since_start` from a `kiseki-time` clock, so the tests run in
virtual time. `Gui::run` takes the touches and tasks other threads hand
to its inbox, draws if Slint says the window changed, and then waits on
the inbox until the next touch, task or Slint timer, or 16 ms while an
animation runs. With nothing changing it never wakes. Slint keeps one
platform per process, so one process drives one display.

**Back ends.** `fbdev` reads `virtual_size`, `bits_per_pixel`, `stride`,
the current `mode` (or `modes` when it has one line) and `pan` from
`/sys/class/graphics/fbN/` and writes the changed rows with `pwrite`;
whole rows that lie back to back go in one write. A double-buffered
device (virtual size taller than the visible size) is drawn at the
visible size from its first line, which is why a `pan` other than
`0,0` is refused. When sysfs names no visible size the virtual size is
drawn and `ks-gui` warns. Sizes are bounded (16 to 4096 a side, a line
of at most 32 KiB) and the arithmetic is checked, so no sysfs value
can overflow or ask for a huge frame. `--fb` may be a symlink. sysfs does not give the channel order, so 16 bits is taken as
RGB565 and 32 as XRGB8888, and other depths are refused. `preview`
serves `/` (a page), `/frame.png` (encoded once per frame), `/seq`
and `POST /touch` (header `X-Ks-Touch: 1`) with `kiseki-httpd`, refuses
a non-loopback address, and refuses a request whose `Host` or `Origin`
is not its own. `memory` records
what was presented.

**A value that changes is drawn outside a layout.** A `Text` inside a
Slint layout makes the layout compute again when its text changes, and
the renderer then redraws every item the layout places: one changed
digit redrew 73 % of the screen. The base components therefore put
every changing value (temperatures, times, the state pill, the
percentage, the Z offset, the tiles) in a box the layout sizes without
looking at the text (`Value`, and hand-placed text in `StatePill`,
`HeaterChip`, `Percent`, `FactText`, `Stepper`). The model updates the
heater rows in place, so a new temperature does not rebuild the rows.
Every later screen must keep this rule.

**The font (U12).** Inter 4.1, Regular, Medium and SemiBold, made by
`fonts/prepare-fonts.py`: the tabular figures made the default digits
(Slint sets no OpenType features), and only Latin-1, general
punctuation, arrows and the minus sign kept. The three files are 120 KiB
in the binary. They are embedded as files (`EmbedFiles`) and rasterised
at run time, which lets the scale setting pick any size. The other way,
`EmbedForSoftwareRenderer`, stores pre-drawn glyphs for the sizes the
screens use at one scale chosen at build time; a scale setting would
then need a build per scale. The run-time cost is small: the first frame
at 800 x 480, which rasterises every glyph on it, takes about 2 ms on
the development computer.

**Pixels (U13).** On one computer the same build draws the same pixels
every run. Between computers the glyph and edge anti-aliasing can move
by a level, because the rasteriser uses floating point and the system's
libm. The golden images allow a channel difference of 8 and at most
0.01 % of the pixels beyond it.

**The text console (not tried).** Everything here is untried: there is
no display on the development computer and no service unit yet. sysfs
offers what is needed without an `ioctl`: writing `0` to
`/sys/class/vtconsole/vtconN/bind` for the console whose `name` reads
`frame buffer device` detaches the console from every framebuffer, and
`/sys/class/graphics/fbcon/cursor_blink` stops the cursor. Both need
root, so they belong in the service unit (as `ExecStartPre`), not in
`ks-gui`, which needs only write access to `/dev/fbN`. The kernel
command line (`fbcon=map:`, `vt.global_cursor_default=0`) is the other
way. Whether this is enough on a Raspberry Pi is the hardware test's
question. Until the console is off, fbcon draws into the same memory,
and because `ks-gui` writes only what changed, console text or the
cursor stays on the screen until that region changes.

**Cost.** On the development computer (x86-64, release build): a full
redraw at 800 x 480 takes 0.4 to 0.6 ms, the Z offset changed 0.05 ms
(3,300 pixels), a heater's temperature 0.2 ms (41,000 pixels: its row
and its top-bar chip, merged into one region); at 320 x 240 a full
redraw takes 0.15 ms. Start-up to the first frame is about 6 ms. The
release binary is 8.1 MiB (7.1 MiB stripped). A clean release build of
`ks-gui` compiles 255 crates in 52 s, of which the final link with LTO
is 20 s; Slint adds 348 packages to `Cargo.lock`. A Raspberry Pi's
frame times and idle CPU are the hardware test's.

### 15.2 Slice 1

`ks-gui` now follows a running daemon: the session, the shell of the
medium and small layouts with their navigation, the emergency stop with
its two taps on a thread and connection of its own, the halt banner, a
lost connection, dimming and touch input. Home is the only screen; the
rail's other entries show a panel that says the web interface has them.
Of Home's controls, Pause and Resume send their request; the others
(Cancel, Objects, Tune, the Z offset, the tiles, Print a file, Files,
Preheat, Home all, Motors off) are drawn disabled: no fill, a thin
outline and dim text. The heater rows and chips show no press. There is
no settings file (slice 3): what it will set has the defaults below and
a few command-line flags.

```text
ks-gui [--socket SOCK] [--fb DEVICE] [--touch DEVICE|auto|none]
       [--touch-swap-xy] [--touch-invert-x] [--touch-invert-y]
       [--backlight DIR|auto|none] [--theme graphite|paper]
ks-gui --preview ADDR [--size WxH] [--format rgb565|xrgb8888] ...
ks-gui --fixture FILE ...
```

`--fixture` draws a state document instead of a session; the stop still
has its own connection to the socket, and a warning on stderr says so.
With `--preview` touch and backlight default to none, and mouse presses
on the page are the touches. Nothing about the backlight keeps `ks-gui`
from starting: a backlight it cannot use means no dimming, with a
warning.

**Threads.**

| thread | does | waits on |
|---|---|---|
| screens' loop (main) | Slint, the frame, the messages of the others (`View`) | its inbox, Slint's timers |
| touch | dimming, the stop's taps, the stop's connection (`TouchCore`) | its queue, with a deadline |
| touch reader | the input device, decoded into touches for the touch thread | the device read |
| session | `Conn`, the object mirror, the screens' requests | the socket (50 ms polls) |
| backlight | writes `brightness` in sysfs | the latest level asked for |
| two connect helpers | `connect()` on the socket, for the session and for the stop | the connect |

Every touch, from the device or the preview, goes to the touch thread
first. It hands the screens the touches that are not the stop's, and
messages (armed, sent, not sent, the guard, touch input there or not);
the session hands them the state. The inbox never blocks the sender. It
keeps at most 64 touches, so a stuck loop does not collect presses to
replay later; a state document replaces the one waiting, and at most 64
of the session's messages wait, so a stuck loop does not make it grow.
The stop's messages are all kept. No thread but the loop's touches
Slint. When the touch thread ends, a panic included, it tells the
screens: the stop is then drawn grey with a red outline, `NO STOP` /
`not working`, and the line under the top bar says in red `The
emergency stop on this screen is NOT working.` (no touch reaches the
screens either, since they all pass through that thread).

**The stop.** `taps.rs` is the arming logic, pure over the instants it
is given and tested exhaustively over short touch sequences:

- a tap is a finger that goes down inside the stop and lifts inside it
  without having left it; a finger that slides onto the stop or off it
  is no tap;
- a tap while disarmed arms for 3 s from its lift and sends nothing;
- a stop is sent only by a tap whose finger went down while armed and
  lifted while still armed, within the same window: one `estop` at the
  lift. The 3 s then start again from it, so each further tap fires
  once more;
- the window is 3 s from the tap that armed or fired, whatever a finger
  does: a finger held on the stop does not keep it armed. At exactly 3 s
  the stop is disarmed (the button reads `STOP` again), and the finger
  still down then does nothing at its lift, neither fires nor arms;
- the stop disarms at once when a finger goes down anywhere else, when
  the backlight goes off, and when the touch device is lost. Every
  disarm also voids a finger then down on the stop that went down armed:
  its lift does nothing;
- a finger that went down on the stop and slid off neither fires nor
  disarms: the window keeps running;
- a second finger going down before the first lifts ends the first
  finger's gesture without a tap (single touch).

The exhaustive tests check both ways that a lift on the stop fires if
and only if its finger went down armed, stayed on the stop, saw no
disarm and lifted armed: over press, move and lift on and off the stop,
the window passing and a disarm from outside, with fingers held across
3 s; and through the whole touch thread's logic over short sequences
that include every cause of a disarm (the window, a touch elsewhere,
the backlight off by time or by the machine going idle, the device
lost), where each of them, met while the stop is shown armed, must also
disarm it in the same step. A further test takes each cause alone, 1 s
after the arming tap with a finger already down on the stop, with
dimming times short enough that the backlight goes off inside the
window: each disarms at once and the lift sends nothing.

The `estop` is written before the screens are told anything. The stop's
connection is `ks-tui`'s `StopLine` (crate `kiseki-tui`): its connect
runs on a helper thread, its socket never waits, it sends nothing later
that could not be sent at the tap, and at most four `estop`s wait for
their answer on one connection. The touch thread looks at it every
100 ms while it is down or a stop waits for its answer, else every
second.

What the screens say, on the line under the top bar (most important
first): a stop that was not sent, `Emergency stop NOT sent. The printer
was NOT stopped.` with why, in red, until it is closed with its × or a
later stop is sent (also red: a stop the daemon refused, one without an
answer in 2 s, and one answered with no machine to halt); a request the
daemon refused, in amber, closable; the stop's own connection down while
the session is up, `The emergency stop has no connection to
ks-printer.`, in amber; the session's connection lost. When the stop's
connection cannot be made at all, its taps still arm and the second one
says NOT sent with the reason.

**The guard.** Recover sits just under the stop (16 px below it on the
medium layout, 7 px on the small one), and so does the × that closes
the red line, and further taps of the stop are expected. So while the
stop is armed, and for 2 s after any touch that armed, fired or
disarmed it (a stop sent or not), Recover and that × take no touch and
are drawn disabled. The touch thread keeps the guard. The touches it
hands on and the stop's messages, the guard's included, wait for the
screens' loop in one queue and are applied in the order they were
handed, however late the loop takes them: a touch handed on while the
guard was on meets the guard. The layout is unchanged.

The stop is drawn by the window, after the shells, at a fixed place in
the top bar (132 x 52 on the medium layout, 88 x 40 on the small ones);
the shells leave that place empty, so nothing is drawn over it. The
window says where it is (`stop-x`, `stop-y`, `stop-w`, `stop-h`, layout
arithmetic of the window's size alone). The view hands that place to the
touch thread when it is made, before the touch device is opened and
before any frame is drawn, and again after a frame that moved it. Touches on the stop never reach Slint. Armed, it is white with a
red outline and reads `TAP AGAIN` (and `to stop the printer` when it is
48 units tall or more); arming or disarming redraws the stop's rectangle
only (6,864 pixels at 800 x 480).

**Dimming.** With a backlight, after 2 minutes without a touch it dims
to 20 %, after 30 minutes it goes off. While the machine is busy (a job
running or paused, or any heater with a target) it dims but never goes
off; becoming busy while it is off turns it on, dimmed. A lost session
counts as busy until a state from the daemon says otherwise: the
daemon may still be printing. Before the daemon has ever answered,
nothing is known and the screen dims and goes off as when idle. While dimmed
every touch acts, the stop's included, and brightens it. With the
backlight off the first finger only turns it on: its whole gesture, to
the lift, reaches neither the stop nor the screens. That holds only
while the backlight is known to be dark (the writer's last write was of
off, and it worked). Opening the backlight writes its brightness back:
one that cannot be written (often only root may) is not used, with a
warning; a write that fails later ends the dimming for good, and the
screen is from then on taken as lit. `--backlight auto` takes the only
directory in `/sys/class/backlight`; with none, or several (named in a
warning), there is no dimming. Without a backlight nothing dims and no
touch is taken. While dimmed or off the session follows the objects
every 1 s instead of every 0.25 s.

**The session.** It connects on a helper thread, waits for the hello,
reads `state.get` once for the daemon's clock, then `objects.list` and
`objects.subscribe` of every object, and hands the screens the state
document built from its mirror (`Model::state_doc`) after each delta. A
lost connection is tried again after 0.5 s, then 1, 2, 4 and 8 s, and
again from 0.5 s once a connection has come up. Before the daemon has
ever answered the state reads `Waiting for ks-printer`, and Home says
why the last attempt failed; after a loss it reads `Disconnected`, the
last values stay in the secondary text colour, and Pause, Resume and
Recover are disabled. A request made while there is no connection is
refused at once and never sent later. Only the `objects` topic is
followed (not `event` and `job`) and every field of every object, not
only those the visible screen shows.

**The halt banner.** While the daemon's summary is `faulted`: `Halted:`
and the reason, a line saying the heaters and motors are off and that
Recover clears the halt, and **Recover** (`machine.recover`).

**Layouts.** Medium from 640 x 400: the top bar with name, state, the
first two heaters and the stop; six screens on the left rail. Small
otherwise: the state and the stop in the top bar; Home, Move, Heat and
More on a side rail in landscape and on a bottom bar in portrait (taller
than wide).

**Touch input.** The `evdev` crate (Apache-2.0 or MIT) opens the device
and reads its axis ranges, which need an `ioctl` it makes itself; there
is no `unsafe` in `kiseki-gui`. `--touch auto` takes the first device
(by path) that says it is a direct touch screen (`INPUT_PROP_DIRECT`);
without one, the first with `BTN_TOUCH` and positions and nothing of a
touchpad (`INPUT_PROP_POINTER`, `BTN_TOOL_FINGER`, `BTN_LEFT`) or a pen
tablet (`BTN_TOOL_PEN`), since resistive panels often say nothing. A
touchpad is never taken. The device opened is named on stderr, with its
ranges. Touches come from `ABS_X`, `ABS_Y` and `BTN_TOUCH` (the pointer
that multi-touch drivers also report for the first finger), or on a
device that reports slots only from the first finger's slot, followed
until it lifts (the current slot is read when the device is opened). The
kernel sends an axis only when its value changes, per slot for the
multi-touch positions, so the decoder keeps each slot's last position;
the pointer axes' values are read when the device is opened, the slots'
are learnt from the events. A finger whose position is not known on
both axes is not reported at all: its gesture is dropped, never placed
at a guess. A
second finger going down before the first lifts ends the gesture with
a lift outside the display (no tap), and nothing counts until every
finger is up. Positions are mapped from the device's ranges onto the
display's pixels, one touch per `SYN_REPORT`: each raw value clamped to
its range, then `--touch-swap-xy` swaps the two, then `--touch-invert-x`
and `--touch-invert-y` mirror the display's axes. Events the kernel
dropped (`SYN_DROPPED`) never reach the decoder: the `evdev` crate
resynchronises and hands on the difference of the keys and of each
axis's current value. With pointer axes a lift lost in the drop comes as
`BTN_TOUCH 0`. With slots only, the crate restores the current slot
alone, so a lift lost in another slot leaves that slot taken as down
until the next `BTN_TOUCH 0` (no finger on the panel) clears every slot;
meanwhile a new finger counts as a second one, so at most a tap or two
are lost, and a stale gesture cannot fire the stop on its own: its lift
fires only on the stop and inside the 3 s window, like any other.
When the device fails, a finger that was down
lifts outside the display, the stop disarms, and the line under the top
bar says in amber `No touch input: the stop cannot be tapped.` until a
device is open again; the device is looked for every second, with
`auto` by a new search, so a panel that comes back under another
`eventN` is found. With no touch device at all (`--touch none` without
the preview) the same line stays. Calibration corners wait for the
settings file, which will also take over the three orientation flags.

**Cost.** The second tap's lift handed to the touch thread to the
`estop` line read by a daemon on a Unix socket: 0.13 to 0.15 ms on the
development computer, with no screens' loop running at all. Idle with
the stop's connection up, the touch thread wakes once a second; the
session's thread polls its socket every 50 ms (`kiseki_cli`'s tick);
the screens' loop wakes only for a message or a touch, which while a
job prints or a heater is on means up to four times a second.

**Tests.** The taps and the dimming as pure units, the taps
exhaustively; the touch thread's logic over scripted connections (two
taps, a touch elsewhere, the window, the cap, the connection lost while
armed, no connection at all, the wake touch, a finger held past the
window, the backlight off or the job ending or the device lost while a
finger is held, the guard, a backlight that cannot be written, the
`estop` written before the screens' inbox is touched, a panic on the
thread), each disarm cause alone inside the window, and exhaustively
with every disarm cause; the decoder (pointer
axes, slots, a second finger, a touch in another slot, a slot's own
position kept, a position not known dropped, a lift lost in slots-only
mode, a panic on the reader thread), the choice of
device, the orientation flags with clamping, and the reader following a
device that goes and comes back under another path (virtual time); the
inbox under a stuck loop, and its touches and the stop's messages kept
in order (a touch handed on under the guard, the guard's end and a
stuck loop, through the real loop); end to end against an in-process daemon on
the simulated Ender 3 in virtual time (Home live, two taps halting the
machine, a near miss on Recover and on the × ignored by the guard, the
banner and Recover, a stop sent while the screens' thread is blocked in
a task, a lost and regained session with the stop still working, a
lost session taken as busy, a stop
without its connection, waiting for the daemon); the stop drawn the
same and uncovered at seven sizes on every screen with every banner and
line, armed or not, the touch thread's rectangle checked against the
red drawn, and two taps that stop before the first frame; golden images
of the new states (the stop not working, no touch input, the guard);
the latency on a real socket. The device's own reading (`open`, the
ioctls) and the sysfs backlight on real hardware are untested here.

### 15.3 Slice 2

Heat, Move, the live tune and the questions. Home's controls that slice 2
makes possible are live: Cancel (with a question), Preheat, the Z
offset, the speed, flow and fan tiles, Home all and Motors off. Objects,
Print a file and Files stay disabled until their slices.

**Commands.** Every control sends one request through the session and
shows only what the daemon's state then says: nothing is drawn as done
before the daemon's state says so. A refusal is the amber line,
`<what>: not done.` and the daemon's reason. Requests fall into slots
(motion, heat, offset, factors, fan, job, recover); while one of a slot
waits for its answer, that slot's controls are drawn disabled and a tap
on them does nothing. So a jog is one move per tap with no repeat and
no queue of taps, and a second tap on Set cannot send a heater target
twice. A connection lost before an answer is shown as `it may have been
done`. Each request has exactly one outcome, and its slot is free again
after it: the answer, the daemon's refusal, a refusal on the screen
when it could not be sent (with the rest of its batch, `not sent`), or
`it may have been done` when the connection was lost before the answer.
A lost connection frees every slot on the screen at once, nothing is
asked while it is down, and a late answer to a request of an earlier
connection frees nothing. There is no time limit on a slot: a homing
may take minutes, and every way an answer can be lost ends it (choice
of the fix round of slice 2). The amber line stays until it is closed
or replaced, across a lost and regained connection. The daemon's calls: `heater.set_target`, `heater.off_all`,
`machine.jog`, `machine.home`, `machine.disable`,
`gcode_offset.adjust`, `factors.set`, `fan.set`, `job.cancel`,
`job.pause`, `job.resume`, `machine.recover`.

**Why a control is disabled.** The same rules as the web interface's
controls, from the state document and the objects: not connected; halted
(Recover first); moves, homing and motors off only while idle (`Not
during a job.`), a jog only on a homed axis; all heaters off only while
idle with nothing running (during a job the stop is the safety stop);
the part fan not settable when a rule sets it or there is none; speed
and flow only when the daemon serves them. The reason is shown in a
fixed amber line on the screen that has the control.

**The number pad (U3).** Whole numbers, at most four digits, the delete
key and Set. Limits come from the daemon, never invented: a heater's
`max_target` from its object (`no limit served` when it has none, and
the daemon checks), 1 to 1000 % for speed and flow (`factors.set`'s
range), 0 to 100 % for the fan. A value outside them is refused on the
display, `300°: above max 260°`, and not sent; a limit that is not whole
is shown cut to one decimal (`max 259.6°`), never rounded up. A preset
sends at once: on a heater the hotend or bed value of each preset (and
Off), on a factor 100, on the fan 100 and Off. A preset of more than
four digits is not put in the entry.

The pad's presets, Off and Set take no touch for 500 ms after the pad
appears or changes to another value, and a touch that began before
that never acts on them (it is checked on the loop against the clock,
as the questions' answers): a double tap on a heater row opens the pad
and the second tap lands on nothing. The same holds for the controls
that send on a sheet or page (the presets, and on the small layouts the
Tune sheet and the filament page), from when it appears. The medium
layout's Z offset, factors and filament are on no sheet and never wait. The digits and the delete key act at once: they send
nothing. After a value is set the entry is empty, on
the small layouts the pad closes; a refusal keeps the entry.

On the medium layout the pad is Heat's right column once a heater is
tapped, and on Home it replaces the heaters and Z offset column when a
tile is tapped (`‹` goes back). On the small layouts it is a sheet over
the screen and its rail or bottom bar, the stop staying where it is.

**Heat.** The heaters with temperature, target and power; tapping one
opens its pad; `All heaters off` asks first. The temperature chart is
not built.

**Move.** The X/Y cross with home X and Y in its middle, the Z column
with home Z, step sizes, the position and homing of each axis, Home all
and Motors off, and the filament part (retract, extrude, lengths, at
`JOG_E_SPEED`). The small layouts show the filament part on a page of
its own (`Filament` / `Jog`), and the homing of each axis as the colour
of its letter (green homed, amber not; the position is `–` until
homed). The step sizes go back to the first when the screen is left.

**Live tune.** On Home while printing: the Z offset stepper (0.01 mm
per tap) and the speed, flow and fan tiles, each opening the pad. On the
small layouts `Tune` opens a sheet of steppers: Z offset ±0.01 mm,
speed ±5 %, flow ±1 %, fan ±10 %, from the value the daemon serves. The
sheet has no `‹`: a tap on the rail's Home (or any entry) leaves it; its
rows are already at the 30 px floor and a back key would push them
lower.

**Preheat.** Each preset sets the toolhead's heater (else the first
hotend) and the first bed, both checked against their limits first. The
bed is a guess until the settings file names it: the first heater whose
name has `bed` or `plate` in it. A bed named otherwise is not set, and
nothing says so (the hotend's target is).

**Defaults** until the settings file (slice 3), in `defaults.rs` in the
shape `gui.kdl` will have: presets PLA 215/60, PETG 240/80, ABS 245/100;
jog steps 0.1, 1, 10, 50 mm; extrude 1, 5, 10 mm; Z offset 0.01 mm;
speed 5 %, flow 1 %, fan 10 %; Cancel, All heaters off and Recover ask.

**Questions (section 7.4).** A question shows what will happen, the
answer, and `Keep`. `Keep` covers the whole of the asking button's old
place, so a second tap there (a double tap) withdraws the question. The
answer shares no pixel with any control that was live on the screen
just before the question appeared, so a tap aimed at another control
never answers it either. Both hold at every size the binary lays out,
160 x 160 included:

- Cancel: the question and the answer (`Cancel print`) on a row of
  their own above the job row, in place of the elapsed, remaining and
  end figures (medium) or of the heater chips (small). The job row
  stays: Pause and Tune work as before, and `Keep` is in Cancel's
  place. Tune withdraws the question (its sheet takes the screen).
- All heaters off: the question and the answer (`Turn all off`) on a
  row of their own, and `Keep` the full width in the old button's place.
- Recover: the answer at the banner's left end, where only the halt's
  reason was, the question beside it (`Clear the halt?` on the small
  layouts), `Keep` in Recover's place under the stop. Under 220 px of
  width there is no room for the three side by side: Recover is
  narrower (64 px), the answer (`Clear halt`) takes the reason's whole
  place, and the question's text takes the screen's place under the
  banner, with nothing to tap there; the rail stays.

At 160 x 160 the job row and All heaters off are not on screen (that
size's own layout is still to come), so neither can be asked there.

The answer takes no touch for 500 ms after the question appears
(checked again on the loop against the clock, not only by the drawn
state). The question is withdrawn after 10 s, when its subject changes,
when the connection is lost, when a stop is sent or not sent, and when
the screen changes. The subject is compared on every state the daemon
sends: Cancel is about one job by its id (another job of the same name
withdraws it); All heaters off is withdrawn when it is no longer
possible; Recover is about the halt by its reason, since the daemon
serves no identity of a halt (K-1116): a new halt with the same reason,
seen without a state in between, keeps the question. A question is not
asked without its subject (Cancel with no job). A touch elsewhere leaves
it. Recover asks (U14, K-1105): `Clear the halt? Home again after.`.

Recover's answer lies outside the stop's guard zone and left of the
stop's column at every size from 220 px wide (the tests check it at nine
sizes, 240 x 320 to 1920 x 360). Under 220 px the stop's zone takes the
banner's whole width, and the answer is in it: at 160 x 160 it is
guarded like every control there (no touch while the guard is on), and
two taps on Recover still never answer, as at every size. The rail's
first entry is a few pixels below the answer on the small layouts;
they share no pixel.

**The guard, widened.** Slice 1 guarded Recover and the line's ×. Now
every control near the stop is guarded: a zone from a quarter of the
stop's width left of it to the display's right edge, and from the
stop's bottom down one more stop height. While the guard is on, every
button and heater row reaching into that zone takes no touch and is
drawn disabled, the question's answers included; the zone follows the
stop's place on each layout. What lies in the zone: at 800 x 480 only
Recover's `Keep` and the line's ×; on the small layouts also the heater
rows of Heat, Move's Z keys and position column and the Tune sheet's
top row, as far as each reaches under the stop at that size. Under the guard a
tap anywhere in the zone sends nothing and changes nothing on every
screen, sheet and question; without it the same taps act (the test
proves the zone holds a control at every size it checks, 800 x 480
included, where it is `Keep`).

**Touch sizes.** Section 5's 56 and 44 px are not met everywhere,
measured on the golden images. Medium: the pad's keys about 52 px and
its presets 42 px. Small: the pad's keys about 42 px, its presets 34 to
36 px, the jog keys about 37 px at 320 x 240, the step keys 34 px, and
30 px in the short side for the Tune sheet's stepper rows and the
portrait jog keys at 240 x 320, Home all and Motors off on landscape
Move, and the line's ×; the landscape pad's `‹` is 26 x 40. The
smallest is 30 px except that `‹`. Text is at least 12 px (the small
Move's axis letters included).

**Messages to the screens.** A message from the session or the stop
that arrives while a control's callback runs waits in order and is
applied right after it (or with the next message): none is dropped.
The inbox keeps every answer and the connection's latest state of each
kind past its cap.

**Redraw.** At 800 x 480: a key of the pad pressed, 4,784 pixels (the
key); released, with the value and Set enabled, 24,196 pixels in three
rectangles; a new temperature on Heat with a heater picked, 46,045
pixels (the heater's row and the top bar chip, merged); a new position
on Move, 5,928 pixels (the value).

**Tests.** Pure units for the pad's entry and limits, the questions'
timing (0, 499, 500, 9,999 and 10,000 ms, a second ask, every
withdrawal) and the disabled reasons against fixtures. End to end on
the simulated Ender 3 in virtual time: a heater target through the pad,
refused on the display above the limit and set below it, a second Set
sending nothing, a preset, All heaters off with an answer before
500 ms not taken; a jog before homing refused by the daemon and shown,
Home all, one jog per tap with taps while in flight not taken, Motors
off; the live tune while printing (Z offset, speed by the pad, flow by
its stepper, the fan, a factor out of range); Cancel asked, left alone
and withdrawn after 10 s, then answered; the stop withdrawing an open
question; Recover sending nothing until answered, a near miss on its
answer under the guard not answering it. The stop drawn the same and
uncovered at seven sizes on every screen with every banner and line
and every sheet and question; taps over the whole near-miss zone under
the guard send nothing and change nothing on Home, Move and Heat with
every sheet and question, halted, printing and idle; golden images of
Heat, the pad, Move, the tune, Preheat and the three questions at
800 x 480, 480 x 272, 320 x 240 and 240 x 320.

From the fix round: for each question at seven sizes, two taps 0.6 s
apart on every 2 px of the asking button's edges and every 8 px inside
it answer nothing, and Recover's answer is outside the zone; end to end,
two taps on Recover leave the machine halted and two on All heaters off
leave the bed on; a double tap on a 10 px grid of Heat, Home and Move at
three small sizes sends nothing on its second tap; a press begun before
the pad opened sends nothing; every withdrawal on its own (a stop sent
or not, the screen changed, another job id, the job gone, another halt
reason, the halt cleared); every slot freed after a refused batch, an
answer during a change of pace, a connection lost before the answer, a
lost connection with a late answer, and a random sequence of 40
operations over three seeds; a message during a callback applied after
it.
