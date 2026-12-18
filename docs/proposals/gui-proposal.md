# Touchscreen front end: `ks-gui`

Status: **design; direction accepted by the user (2026-12-17); slices 0
to 4 built (section 15).** Section 2 lists what the user decided. Everything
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

The layout is chosen from the display's size in pixels, after rotation,
in this order:

| class | size in pixels | examples | shell |
|---|---|---|---|
| glance | under 220 on both sides, from 120 x 120 | 160 x 160, 160 x 128, 128 x 128 | State, time left, progress, temperatures; while idle Preheat and Home; while printing Pause and Cancel; while halted the reason and Recover. The stop is the whole bottom edge. No navigation. What does not fit is left out in a fixed order (section 15.6). Under 120 px on a side: the stop and one line. |
| strip | at least three times as wide as high, and at least 300 high | 1920 x 360, 1280 x 400 | Left rail; Home as one row of panels (the job and the heaters, and from 1600 px wide the live tune or the machine), the other screens as on the small layout; the notice and the halt banner in a column at the left; the printer's name and state above the stop, which is the full height at the right. |
| large | at least 960 x 540 | 1024 x 600, 1280 x 800 | The medium shell; Home in three columns. |
| medium | at least 640 x 400 | 800 x 480 | Top bar with the name, state, heater chips and the stop. Six screens on a left rail. Two columns. |
| small | anything else | 320 x 240, 480 x 272, 240 x 320, 480 x 320 | Top bar with the state and the stop. Four screens on a side rail in landscape, the usual way round, and on a bottom bar in portrait. One panel at a time, or two side by side from 480 px wide. |

Each class is its own shell component over the same panels. The
picture can be turned on the display by 0, 90, 180 or 270 degrees
(`display { rotate }`, `--rotate`): the screens draw it at its turned
size, the back end turns each changed rectangle into the display's frame
as it sends it, and a touch on the display is turned back into the
picture's pixels, so the stop's hit area is where it is drawn.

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
| `full` | The number pad slides in over 120 ms when it opens. |
| `normal` | No slide. |
| `lite` | No slide. The daemon's values come at most once a second (the rate used while dimmed). |

`auto`, the default, starts at `normal`, times its own frames (the
whole frame: drawing, turning and the write to the framebuffer), and
steps down to `lite` for good when three of the last five full redraws
(90 % of the pixels or more; not the first frame) each took over 50 ms.
One slow frame does nothing. No level changes the stop,
how fast a press on it is sent, what a value says, or which controls
there are. There is no chart (section 15.6), so no level draws one.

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
| Probe | The eddy probe's guided session of five steps: home X and Y, start, lower the nozzle with Z buttons of 1, 0.1 and 0.01 mm, accept, home Z. Mock-up 4. |
| Input shaper | Check, measure one axis, and apply the result. The result is shown as its numbers, without the spectrum plot. |
| Heater model | Runs the fit for one heater with a target. The result is config text, which the display cannot enter anywhere, so it says where to read it in the web interface. |

One long operation runs at a time, with an **Abort** at a place of its
own, empty while nothing runs. An abort that halts the machine says so
on its label.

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

Cancel, delete, exclude, all heaters off, reconnect, reload and the
calibration starts ask first, by the rule the other two front ends use.
Abort is one tap and never asks, as in the TUI: stopping is never
harder than starting. The pressed button's row becomes the question with its own answer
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

`$XDG_CONFIG_HOME/kiseki/gui.kdl` (else `~/.config/kiseki/gui.kdl`),
beside `tui.kdl`, or the file named by `--settings`. It is read once at
start-up through `kiseki-kdl` and never written: only a regular UTF-8
file of at most 64 KiB, read without blocking (a FIFO or a device is
refused). A missing default file is silent; a missing file named with
`--settings` is a problem. A bad key or value is a problem: it is
printed on stderr (`settings: gui.kdl:LINE: message (help)`), listed on
More's `This display` page, and its default is used; the rest of the
file applies, and nothing in the file can keep the interface, or the
stop, off the screen. A device the file names that does not open is a
problem too (printed, listed on This display), and the default is used:
`/dev/fb0` for the framebuffer, `auto` for the backlight and the touch
screen. Only a framebuffer named by `--fb`, or `/dev/fb0` itself, that
does not open ends the start: there is nothing to draw on. At most 20 problems are listed, then `and N more
problems`. `ks-gui --check-settings` prints every setting in force with
where it came from (flag, settings file, default) and the problems,
and exits 1 when there are any; it touches neither the socket nor the
display. A flag given on the command line beats the file
(`--touch-swap-xy=false` turns off the file's `swap-xy`).

The commented example `docs/user/examples/gui.kdl` has every key at its
default:

| key | values | default | limits | a bad value |
|---|---|---|---|---|
| `format-version` | integer | 1 | 1 | a problem; read as 1 |
| `display { device }` | path | `/dev/fb0` | not empty | the default |
| `display { channel-order }` | `rgb`, `bgr` | `rgb` | | the default |
| `display { backlight }` | `auto`, `none`, a directory | `auto` | not empty | the default |
| `display { brightness }` | whole % | 100 | 10 to 100 | the default |
| `display { dim after-s= to= }`, `dim #false` | s, whole % | 120 s, 20 % | 10 to 86400 s; 5 to 100 %, at most the brightness | each property its own default; `to=` above the brightness: the brightness |
| `display { off after-s= while-printing= }`, `off #false` | s, bool | 1800 s, `#false` | 60 to 86400 s | each property its own default |
| `touch { device }` | `auto`, `none`, a path | `auto` | not empty | the default |
| `touch { swap-xy invert-x invert-y }` | bool | `#false` | | the default |
| `touch { drag-px }` | px | 10 | 4 to 40 | the default |
| `theme "…" accent="…"` | `graphite`, `paper`; `blue`, `violet`, `teal`, `magenta`, `slate` | graphite, blue | | each its own default |
| `screens "…" …` | `home files move heat calibrate more` | all six in that order | | an unknown or repeated word is left out; `home` missing is added first, `more` missing last |
| `home { macro "NAME" label="…" ask= }` | a macro name (`A-Z a-z 0-9 _`, upper-cased), a label, bool | none; label: the name; ask `#false` | 4 macros; label 24 characters | the macro left out; a bad label: the name; a bad `ask=`: `#false` |
| `preheat "NAME" hotend= bed=` | name, °C | PLA 215/60, PETG 240/80, ABS 245/100 | 4 presets; name 1 to 12 characters; 0 to 9999 | the preset left out; any good preset replaces the whole default list |
| `jog-steps` | 4 lengths, mm | 0.1 1 10 50 | each above 0, at most 100, increasing | the whole default list |
| `extrude-steps` | 3 lengths, mm | 1 5 10 | the same | the whole default list |
| `tune-steps z= speed= flow= fan=` | mm, %, %, % | 0.01, 5, 1, 10 | z 0.001 to 1; the others 1 to 100 | each property its own default |
| `bed-heater "NAME"` | a heater's config name | the first heater with `bed` or `plate` in its name | | the default |
| `confirm cancel= delete= all-off= print= reconnect= reload= macros=` | bool | all `#true` but `macros` (`#false`) | | each property its own default |
| `display { rotate }` | degrees, clockwise | 0 | 0, 90, 180, 270 | the default |
| `performance` | `full`, `normal`, `lite`, `auto` | `auto` | | the default |
| `layout "NAME" { rail home heat }` | section 9.1 | none | | section 9.1 |

An unknown key, child or property is a problem with the nearest known
name; a repeated key is a problem and the first counts (`preheat`,
`macro` and `layout` repeat). `display { scale diagonal-in }` and
`home { panel }` are reported as not built yet and ignored. The flags
`--fb-order`, `--rotate` and `--performance` beat the file's values.
`channel-order "bgr"` swaps red and blue in the bytes written to the
framebuffer (and in the preview's picture), for a panel wired BGR:
neither sysfs nor the kernel's pixel format says so.
Two things cannot be set: `confirm recover=` is refused (Recover always
asks), and every key, child or property that names the emergency stop
(`stop`, `estop`, `e-stop`, `emergency-stop`, `emergency`, in any case,
`_` read as `-`) is refused: the stop always takes two taps, stays
armed 3 s and keeps its place and size.

What it can change: the display and touch devices and the touch axes,
the rotation, the backlight's brightness and its dim and off times, the
theme and accent, the performance level, the screens on the rail and
their order, the rail's place and the arrangement of Home's and Heat's
panels for one display (section 9.1), macro buttons on Home, the
presets and steps, the bed the presets set, and which actions ask. It
cannot define new panels or new screens. The whole file is read once,
at start: a change to it takes effect at the next start.

The floors keep the stop easy to see and quick to reach: the screen is
never dimmer than 10 % (5 % dimmed), and with `off while-printing=#true`
it goes dark after a minute at the soonest (its first touch then only
wakes it, so the stop takes a third tap). `drag-px` is how far a finger
may move and still tap: 10 px suits a capacitive panel; a resistive
panel or a shaky hand may need 12 to 15.

### 9.1 A layout for one display

A `layout` block arranges the built-in panels of Home and Heat for one
display. Its name is a size class (`"small"`, `"medium"`, `"large"`,
`"strip"`) or an exact size in pixels (`"480x272"`), after rotation;
when both match, the exact size wins. `layout` may repeat, once per
name; a second block of one name is a problem and the first counts.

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

| child | values | default | what it does |
|---|---|---|---|
| `rail` | `left`, `bottom`, `none` | the class's own (left; bottom on a small portrait display) | Where the screens' rail is. `none`: no rail; Home, with a Home button at the top bar's left on every other screen. |
| `home columns=N { panel … }` | 1 to 4 columns | 1 | Home as a grid of these panels. |
| `heat columns=N { panel … }` | 1 to 4 columns | 1 | Heat as a grid of these panels. |
| `panel "NAME" tall=` | a panel of that screen; bool | `tall=#false` | One cell; `tall=#true` also takes the cell under it. |

Home's panels: `job` (the job or the idle start: Print a file and
Preheat), `heaters`, `live-tune` (Z offset, speed, flow, fan), `machine`
(position, Home all, Motors off, the macro buttons) and
`tune-or-machine` (the live tune while a job runs, else the machine).
Heat's: `heaters` (the list with All heaters off) and `target` (the
number pad for the chosen heater; without it the pad opens as a sheet
over the screen). Files, Move, Calibrate and More cannot be arranged.

The panels fill the grid row by row, in order; a `tall` panel's lower
cell is skipped by the panels after it. The grid lies in the content
area with no line under the top bar and no halt banner (on the strip,
between the rail and the stop), with 8 px around and between the
cells. While the line or the banner shows (on the strip, the side
column), the area is smaller: Home leaves out its last panels, refilled
in the same columns, until the rest fit (none left: the built-in Home
meanwhile), and Heat shows its built-in screen unless its grid still
fits. A sheet (the number pad of a
tile, the presets) takes the whole grid while it is open; a question
takes its asking button's place, as on the built-in screens.

Each panel has a smallest cell, measured from the panel itself
(`tests/minima.rs`: drawn alone in a cell, in each of its states, its
layout within the cell, its texts, labels and values whole, nothing
drawn outside; the table is held to what is measured). The job, the
heaters, the live tune and Heat's heaters have a compact form, taken in
a cell smaller than their full form's:

| panel | smallest cell (px) |
|---|---|
| `job` | 187 x 97 (full form from 358 x 306) |
| `heaters` (Home) | 187 x 81 with two heaters, 37 more for each further one |
| `live-tune` | 161 x 100 |
| `machine` | 218 x 168, 346 x 253 with macro buttons |
| `tune-or-machine` | the larger of the two |
| `heaters` (Heat) | 255 x 164 |
| `target` | 374 x 314 |

A panel whose cell is smaller is left out (its cell stays empty) and is
a problem that names it, its cell and its shortfall: `layout: panel
"job" does not fit its cell at 480x272 (98 x 210 px; it needs 187 x 97,
89 px too narrow); left out`. `ks-gui --check-settings` reports these
for the framebuffer's size, or for `--size WxH`.

What is a problem, and what is used instead:

| in the block | what is used |
|---|---|
| no name, or a name that is neither a class nor `WxH` | the block is not used |
| a size that is not this display's | the block is not used; the problem says the display's size, and when the size is this display's turned, that the rotation turns it |
| any block on a glance display | not used: the glance layout has no rail or panels |
| `rail` other than the three words | the class's own rail |
| `columns` outside 1 to 4, or not a number | that screen keeps its own arrangement |
| an unknown panel, or one named twice | that panel is left out |
| a screen with no panel left | it keeps its own arrangement |
| `files`, `move`, `calibrate`, `more`, any other child | ignored |
| anything that names the stop | refused, as everywhere in the file |

A screen the block does not name keeps its built-in arrangement. The
top bar, the rail and the stop are outside every grid: the content area
keeps off the stop and inside the display by construction, and the
layout tests hold every cell of every grid to it.
No layout block, valid or not, keeps `ks-gui` from starting or changes
the stop's place, size or two taps.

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

### 15.4 Slice 3

Files, the macros, More and the settings file (section 9, as built).
Print a file and Files on Home open Files.

**Files.** The list the daemon serves in its `files` object, by name and
size (`3.4 MB`, decimal units); nothing else is shown, no times and no
thumbnails. `Not listed yet.` until the daemon has listed its directory;
entering Files asks it to list again (`files.list`). A tap on a row
chooses the file: on the medium layout the right panel shows its name,
its size, Print and Delete; on the small layouts the file takes the
screen, `‹` goes back to the list. On the small layouts Files is on
More's menu (the bottom bar keeps four entries). Print is disabled
during a job (`Not during a job.`); Delete while not connected only (the
daemon refuses to delete the file a job prints, with its reason).

Print and Delete ask by default (`confirm print= delete=`). The question
replaces the note row above the two buttons, with the answer at its
right end above the other button; `Keep` takes the asking button's
place, and both buttons are exactly half the row, so `Keep` covers the
whole of it at every size. The question is about the file chosen and
the list as it was: a new list from the daemon (a file added, gone,
resized), even with the file still in it, withdraws it, and a file gone
is no longer chosen. The answer prints or deletes exactly that file
(`job.start` with its name, `files.delete`). Choosing another file
withdraws it too, as a job started from elsewhere withdraws Print. A
file rewritten with the same name and size is not seen (the daemon
serves no time or content id of a file): the question stays and the
answer prints the file as it is now.

File names show a character that draws nothing or turns the text (a
zero-width space, a direction mark) as `<U+200B>`, in the list, the
panel and the question, so two names that look alike can be told
apart.

**Scrolling.** A finger that moves more than 10 px (`touch { drag-px }`)
from where it went down, in any direction, drags: up or down it scrolls
the list, sideways it only stops being a tap. From then on that touch
taps nothing, wherever it lifts, back on its row included. A touch taps
the row it went down on only if it never moved more than the slop and
lifted on the same row. The lift itself never scrolls: a lift reported
outside the display (a second finger, the device lost) taps nothing and
leaves the list where the finger left it. A list that changes while the
finger is down (its rows or their content) takes no tap from that touch.
Only the rows in view are handed to the screens: a scroll step costs the
same with 100 files or 10,000. A list scrolls only while it is longer
than its box, and leaving the screen puts every list back at its top.

**Macros.** More's first page: the macros the daemon lists as visible
(`macros.list`), by name, with their description; `Not listed yet.`
until it answered, `The macros could not be listed.` when the request
failed, `No macros.` only when it listed none. A tap runs one at once
(`gcode.run` with its name). With `confirm macros=#true` it asks first:
`Run NAME?` and `Run` take the line above the list, and the whole list
becomes `Keep`, so a second tap where the macro was withdraws the
question. A macro with a parameter that is required or has no default is
drawn disabled, `needs N: from the web interface or the console`: the
display has no entry for parameters yet. Macros are disabled during a
job, paused or not (`Not during a job.`: a macro may move the head or
heat), and while one runs. Like the controls on a sheet, the list takes
no tap for 500 ms after its page appears, and a touch that began before
it never runs one; the view checks both again on the loop, under the
drawn state.

The settings file's `home { macro }` buttons are on Home's machine panel
on the medium layout only, under the same rules: a name the daemon does
not list as a macro, or one that needs a parameter, is shown disabled,
with the first reason on the line above the buttons; none runs before
the daemon listed its macros (Home asks for the list) or for 500 ms
after Home appeared. A button with `ask=#true`, or every one with
`confirm macros=#true`, asks: the question takes the line above the
buttons, kept for it, and `Keep` the asking button's place.

**More.** Pages `Macros`, `Machine`, `Events` and `This display`: tabs on
the medium layout, a menu on the small ones (with Files first).
Machine: the state, the daemon's version, the config file and whether
it loaded, each device with its board and its link (`connected`, or the
reason it failed; on a short display only a count), and Reconnect
(`session.reconnect`) and Reload config (`config.reload`), both asking
by default (`confirm reconnect= reload=`) and disabled during a job.
While halted Reconnect always asks, whatever the file says: the daemon
brings the machine up anew, which clears a halt from a fault but not
the halt of a STOP (it is latched), and the question says so (`Reconnect?
It may clear the halt (not a STOP's).`). Reload's question says the
heaters and motors go off when the config changed. Events: the daemon's
last 30 events, newest first (`log.get` when the page is entered,
following its pages while it says there are more). This display: `ks-gui` and its version, and the
settings file's problems. Recover stays on the halt banner only.

**Requests.** As slice 2: one outcome each through its token; new slots
files, macro, machine, and one for each read (the files, the macros,
the events), so one read waiting never keeps another from being asked; a refusal is the
amber line with the daemon's reason (`Reload the config: not done.`).
A list that comes back unchanged redraws nothing.

**The stop.** Nothing of it changed. The new screens, pages and
questions leave it uncovered at every size tested, 160 x 160 and
1920 x 360 included; a list reaching into the guard zone takes no tap
while the guard is on, as a button there.

**Questions on small displays.** Every question, its answer and `Keep`
are shown whole at every size tested (the texts measure themselves and
the tests check none is cut): a question too long for its line uses a
short form (`Print it?`, `Heaters may go off.`), and under 220 px of
width the question takes the page's title row while its answer takes
the whole line.

**Starting.** Nothing in the settings file keeps `ks-gui`, and so its
stop, from starting: every key given a bad value starts, says its
problems on This display and stops the printer at two taps (tested for
each key).

**Redraw.** At 800 x 480: a scroll step of the file list redraws the
list's box, about 124,000 pixels (a third of the screen), in about 6 ms
in a debug build on the development machine, with 100, 2,000 or 10,000
files alike; a new list with one more file the same box; an equal list
nothing.

**Not built.** Thumbnails and times of files, the parameters of macros,
`display { rotate scale diagonal-in }`, `home { panel }`, `layout` and
`performance` (slice 5), changing the theme or brightness while running.

### 15.5 Slice 4

Calibrate (section 8, as built), on the rail on the medium layout and
on More's menu on the small ones: a list of what the printer
can be calibrated for and a page for each, side by side on the medium
layout; on the small ones the list is a menu and `‹` goes back to it.
The entries are Bed mesh, Level Z, Probe (the eddy probe, only when the
daemon's state has one), Input shaper and Heater model. The `screens`
setting removes Calibrate from the rail and from More's menu alike.

**Starting.** Every start asks first, whatever the settings file says,
with what happens in plain words: `Measure the mesh? The probe moves
over the whole bed; the new mesh is used at once.`, `Level Z? Each Z
motor moves on its own, then Z homes.`, `Shake the head along X? It
moves fast: keep clear.`, `Heat hotend to 215° and hold it there? It
ends off.` (the temperature the fit sends). The question follows
the slice 2 rules: its answer shares no pixel with a control that was
live before it, `Keep` takes exactly the asking button's place, an
answer within 500 ms of the question is ignored, it withdraws after
10 s and when what it is about changed (the result to apply, the
heater's target, the eddy step or session). Each start is disabled with
its true reason: not connected, during a job, halted, the machine not
up, another calibration running (`Measuring the bed mesh: one at a
time.`), not homed (`Home X, Y and Z first (Move).`), no mesh held, no
result to apply, a heater that is on (`Hotend is on: turn it off
first.`; the daemon itself waits for a steady cold reading), no
temperature for a fit. A refusal of the daemon is the amber line with its
reason (`Level Z: not done.` and `refused: no z-tilt in the printer
config ...`).

**Running.** The daemon's state says what runs: its queue's running
request and the eddy session. Whatever started it (this display, the
web interface, the TUI, a console), the page shows it on a status line
with the daemon's progress line (its `event` messages without the
operation's name, which the label already says: `Measuring the bed
mesh: point 7/25 X166.2 Y68.8: z=-0.0012 (samples spread 0.0001)`).
Each command is named from its own method: an operation's name (from
the progress events) labels only the `gcode.run` it came with, and is
forgotten when the running request changes. Leaving the screen,
dimming, a lost session, or a restart of `ks-gui` change nothing: the
next state shows it again. When a run ends, the page's line is its
result line: the last line of the report (`z-tilt: done after 1
round(s), spread 0.0004 mm; ...`), and on the mesh page always the
range of the mesh held, whoever measured it.

**Abort.** One tap, never asked, never waiting for anything (a busy
request, the 500 ms of a new page): stopping is never harder than
starting. It has a place of its own that is empty while nothing runs:
the status line's right end, and at 160 x 160 the title row's right
end. No control is there before it appears, so a tap aimed at a start
cannot land on it, and a press that began before it appeared does not
act when it lifts. It is offered only for what the daemon can abort and
the panel can name: a mesh, Z levelling, homing, the eddy session's
steps, a heater fit, a resonance measurement. Another client's ordinary
command (a jog, a console `G28`, Recover, a reload, a G-code command the
panel cannot name) is shown as running with no Abort; the stop is there
for it. Its label says what it does for the command running now:
`Abort (halts)` for a mesh, Z levelling, homing or the eddy start and
sweep (the daemon halts the machine, and Recover follows), `Abort` for
a heater fit or a resonance measurement (the heater goes off or the
excitation stops; the machine stays up), `End session` while the eddy
session is open (`eddy.abort`, nothing halts). The label is never cut
at any size. It sends `machine.abort`, which the daemon refuses during
a job: Cancel ends a job. When the daemon answers that nothing was
running, or that the command cannot be aborted, the amber line says so
(`Abort: not done.`).

**Bed mesh.** The mesh the daemon holds (`mesh` object), seen from
above with the back row at the top: a fixed grid of cells coloured from
lowest (blue) to highest (red) with each height in mm when the cells are
large enough (40 x 18 px), and the range under it (`Range 0.23 mm:
−0.11 to +0.12`, `; not in use` when it is not applied). The colours
span at least 0.2 mm around the mesh's middle, so a flat bed looks
flat; when the span is wider than the mesh, the line says the scale
(`Range 0.00 mm: 0.00 to 0.00; colours −0.10 to +0.10`). A height under
half a hundredth shows as `0.00`, unsigned. No 3D view.
Measure mesh (`BED_MESH_CALIBRATE`) and Clear (`BED_MESH_CLEAR`); the
daemon keeps the mesh for the session only.

**Level Z.** Level Z (`Z_TILT_ADJUST`) and the last result line. It
is offered on every printer: the daemon says nothing of Z levelling
until asked, and refuses where the config has none.

**Input shaper.** Measure X, Measure Y (`resonance.measure`), each
axis's last result (`resonance.last`: the suggested shaper and its
frequency, or the error), and Apply X, Apply Y (`resonance.apply`),
a separate asked step saying exactly what is set: `Use MZV 52.4 Hz on X
until a restart or reload? Not saved.` The daemon never saves a shaper.
Apply sets exactly what was shown. The question is about the result's
identity (axis, type, frequency); the results are read again when it is
asked, when the session comes back, and when any client's run ends, and
a different result withdraws the question and says so (`Apply X:
withdrawn.`). `resonance.apply` takes the type but not the frequency,
so the session reads the results again just before it sends the apply:
if the result changed meanwhile it sends nothing and says so (`Apply X:
not done.`, `the X measurement changed since it was shown ...`); if the
daemon still set something else, the amber line says what it set. At
160 x 160 the page has room for its four buttons only, not the result
lines.

**Heater model.** Fit hotend and Fit bed (`heater.calibrate`) at the
first preset's temperatures (215° and 60° without presets; a preset of
0 for that heater, or one above its highest target, takes the default,
held to that limit), each disabled while its heater is on. The bed is
the `bed-heater` setting's heater, as for the presets. The result shows the model and the
config text the daemon gives (`Not saved: put this in its config and
reload`); it is held until `ks-gui` stops.

**Probe.** The eddy probe's guided session of five steps, each the
daemon's state (`calibration.eddy`), never advanced by the display: 1
home X and Y,
2 start (`eddy.start`: the head moves to the calibration point, Z no
longer homed), 3 lower the nozzle to the paper with the Z keys (−1 to
+1 mm, `machine.force_move`, one at a time), then Accept (`eddy.accept`:
Z sweeps and the calibration is written to the saved-data file, the only
calibration that is), 4 the sweep (index of total), 5 home Z with the
probe. A failed sweep goes back to step 2 with the daemon's reason.
Next, Accept and the Z keys take no tap for 500 ms after a step appears.

**Requests.** A slot for the starts, one for Abort and one for reading
the resonance results: one outcome each through its token; a long call
(a mesh takes minutes) keeps no other request from going out.

**The stop.** Nothing of it changed: the pages, the grid, the eddy steps
and the questions leave it uncovered at every size tested, 160 x 160 and
1920 x 360 included, and the controls near it are guarded.

**Redraw.** At 800 x 480: a new mesh redraws the grid, about 63,000
pixels, in about 9 ms in a debug build on the development machine; a
progress line its own line, about 9,600 pixels, in about 2 ms; nothing
when idle.

**Not built.** A 3D view of the mesh, the Z height during the eddy
step 3 (the daemon's position is not homed then), the length of a
resonance measurement in its question (`resonance.check`), choosing the
heater fit's temperature, the heater fit's result after a restart, a
capability list from the daemon (which calibrations the config has).

### 15.6 Slice 5

**The glance layout** (under 220 px on both sides, from 120 x 120;
tested at 120 x 120, 128 x 128, 160 x 128, 128 x 160, 160 x 160,
200 x 120, 120 x 200, 219 x 120, 120 x 219 and 219 x 219). A status
display: the state in its colour and the time left (or the percentage
when the bar is left out), the job's percentage and bar, the first
three temperatures. While idle, Preheat (a page of the presets, two by
two, as many rows as fit, at most two) and Home (`G28`). While
printing, Pause or Resume and, where its question fits above the row
(from about 135 px high), Cancel, which asks: Keep takes Cancel's very
place, the answer (Cancel print) and its text take the state line's and
the bar's. While halted, the reason in whole lines (a tap on it, when it
is cut, opens a page with all of it) and Recover, which asks: the answer
(Clear) takes the row's left part where the word Halted was, Keep takes
Recover's place, the question's text the top line. A warning of the
line under the top bar is a row at the top in a short form (`Stop: no
connection`, `No connection; retrying`, `No touch input`, `Settings:
problems`, a refusal in full); a red line of the stop takes the whole
place above it, in full, with its ×. Every control is at least 32 px
high and wholly above the stop. Where the room runs out, what is shown
is chosen in this order, the first kept longest: the stop, a red line,
Recover and its question, the warning row (not while a question or the
presets need its place), the row of buttons, the state line, the bar,
the temperatures (`layout::GLANCE_ORDER`). Under 120 px on a side the
display shows the stop and one line (a red line, Halted, a warning or
the state) and logs a problem. No Files, Move, Heat, Calibrate or More;
the macros, Abort and every calibration are not on it (the stop halts a
calibration). The stop is the whole bottom edge, 27 % of the height and
at least 44 px; the whole display is inside its near-miss zone, so every
control is guarded. In every state at every size tested, every text is
whole and every control found by taps is at least 32 px and does what
its label says (`tests/glance.rs`).

**The large layout** (at least 960 x 540; 1024 x 600 tested). The medium
shell, with Home in three columns: the job (two fifths), the heaters,
and the live tune while a job runs, else the machine. A sheet replaces
the two right columns.

**The strip** (at least three times as wide as high and at least 300
high; 1920 x 360, 1280 x 400 and 1280 x 320 tested). The left rail; a
column of 280 px at the left of the content for the line under the top
bar and the halt banner (its answer at the top, Keep and Recover at the
bottom, far from the stop); the printer's name and state in an 80 px
card at the top right; the stop under it, 240 px wide and the rest of
the height. Home is the grid job, heaters and, from 1600 px wide, the
live tune or machine (with the macro buttons, which fit there); the job
and the heaters are always there, one over the other where they do not
fit side by side. The other screens are the small layout's, as wide as
the content.

**Without a rail** (`rail "none"`). Every screen but Home has a Home
button at the left of the top bar (the strip: in the name card). From
every screen, page, sheet, pad and question reachable by taps at every
size class and rail setting, Home is reachable by taps (`tests/reach.rs`
explores them).

**The settings file's problems on the screen.** From the start, an amber
line, the lowest of the line's warnings and closable, says how many
problems the file has and gives the first (the glance's short form:
`Settings: problems`), on every layout, so also where This display
cannot be reached (the glance, a layout without a rail).

**The layout block** (section 9.1). Parsed with the settings file, its
problems on stderr and on More's `This display` page; resolved against
the picture's size when the screens are built, for the content area
with no line and with both lines (`layout::area`, `lined_area`). Large
and strip Home are built-in arrangements of their own; a block's grid
replaces them. The panels' least cells are measured (`tests/minima.rs`);
the job, the heaters, the live tune and Heat's heaters have compact
forms for a grid's small cells. Random blocks give a grid of their own
in at least 5 % of cases at every class but the glance (about 6 % at
240 x 320, 10 % at 480 x 272, 21 % at 800 x 480). `--check-settings`
takes `--size WxH`, or reads the framebuffer's size from sysfs, and
prints what does not fit.

**Rotation.** `display { rotate }` and `--rotate`, quarter turns. The
back end is wrapped: the screens draw a picture of the turned size, and
each changed rectangle is copied, turned, into a frame of the display's
size, which the framebuffer is sent (only those rectangles, turned). A
touch is mapped in this order: the raw value clamped to the device's
range and scaled, `swap-xy`, `invert-x` and `invert-y`, to the display's
pixels, then turned into the picture's; so the touch flags describe the
panel against the display and do not change with the rotation. The
preview's clicks, on the turned frame, are turned back the same way.
A display that keeps only the rectangles it is sent ends up, after a
run of partial updates, with exactly the whole frame turned
independently (tests at 90, 180 and 270, both pixel formats).

**Performance levels** (section 6.4). `performance` and
`--performance`. `full`: the number pad's panel and sheet slide in over
120 ms (an ease-out of their content; the stop is drawn over it as
always). `lite`: the session subscribes at the dimmed interval (1 s)
while it is set. `auto` counts the frames the loop draws (their pixels
and their time on the loop's clock, from the start of drawing to the end
of the write, the turning included) and steps down when three of the
last five full redraws took over 50 ms.

**The release package.** For the Linux targets the package carries
`bin/ks-gui`; `licences/` holds `GPL-3.0.txt` (Slint's licence for
ks-gui), `Inter-OFL.txt` (the font) and `THIRD-PARTY-<program>.txt` for
each program (the crates it is built from, with their licences, from
`cargo tree` per binary; `scripts/third-party-notices.py`, which fails
when a crate of a shipped program has no licence text: the texts of
crates that ship none are kept in `scripts/licence-texts/`, taken from
their repositories at the released version); a `NOTICE` says which
program is under which licence, where its source is, and the line that
built the programs.
`docs/user/examples/ks-gui.service` is a system unit that takes the
text console off the framebuffer and clears the screen when ks-gui
ends; it is untried on hardware.

**Redraw.** Release build on the development machine (x86), median of
50 (`examples/measure.rs`, XRGB8888; RGB565 the same within 10 %):

| size | full redraw | a heater's value | a quarter turn of a whole frame |
|---|---|---|---|
| 160 x 160 | 0.05 ms | 0.02 ms, 1,000 px | 0.01 ms |
| 480 x 272 | 0.19 ms | 0.05 ms, 2,705 px | 0.04 ms |
| 800 x 480 | 0.54 ms | 0.16 ms, 41,334 px | 0.15 ms |
| 1024 x 600 | 0.70 ms | 0.15 ms, 25,161 px | 0.25 ms |
| 1920 x 360 | 0.65 ms | 0.10 ms, 21,746 px | 0.27 ms |

The strip costs about what 1024 x 600 does: 691,200 pixels a full
frame, 2.6 MiB in XRGB8888. Turning adds a copy of the changed
rectangles, under half the cost of drawing them. An idle screen, at
every level and size, wakes the loop no more than at its start. The
figures on a Raspberry Pi are hwtest 466's.

**The stop.** At every size class and its rotations (0, 90, 180, 270),
with every combination of the touch flags, the red the display is sent
is exactly the hit area the touch thread holds. Random layout blocks,
valid and not, never move, cover or resize it and never keep the
screens from being built. The screens' class and stop rectangle are
checked against the Rust ones over a few thousand sizes.

**Not built.** The heater chart (so `full` and `normal` differ only by
the slide), scale and the diagonal (`display { scale diagonal-in }`),
`home { panel }` outside a layout block, the strip's own Files, Move,
Heat, Calibrate and More, arranging any screen but Home and Heat, the
heaters panel's least height from the daemon's heater count (the table
assumes two).
