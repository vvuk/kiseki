# 7. The web interface

`ks-printer` serves a web interface on its TCP port. It shows the printer's
state and controls, charts of its telemetry and the guided calibrations, in
any browser. This chapter describes the screen, the emergency stop, the
three tabs Kiseki ships, how to arrange your own, the interface on a phone,
and Setup, the page that edits the config files. It assumes a running daemon
([Running Kiseki](06-running-kiseki.md#the-service)).

The pictures show a simulated Ender 3. Some are in the light colour
scheme and some in the dark one, to show both; the page follows your
system's choice unless you pick one
([Settings and keys](#settings-and-keys)).

## Opening it

The daemon listens on port 8780 of every address of the printer's
computer. Open `http://<printer>:8780/` in a browser on any computer on
the network, or `http://127.0.0.1:8780/` on the printer's computer
itself. If you started the daemon with `--listen`, use that address
instead.

In a source checkout, build the pages once before the daemon can serve them
([`docs/development.md`](../development.md#building-from-source)).

The page first shows a login form with one field: enter the printer's
password, `kiseki` until you set your own, or an API token, and choose
**Connect**. The browser keeps the login as a cookie, and **Log out** in
the top bar forgets it. A daemon started with `--listen 127.0.0.1`
needs no login. Setting the password and making tokens are described in
[Access](06-running-kiseki.md#access).

The page reconnects by itself when the daemon restarts or the network
drops.

## The screen

![The Dashboard of a simulated Ender 3 during a print: the top bar with the state, the hotend and bed chips and the red emergency stop; the tab rail on the left; the Job, Temperatures, Live tune, Toolhead, Objects and Console panels.](images/web-dashboard.png)

*The Dashboard during a print.*

Every tab has the same frame. **The top bar** shows, from the left:

* the printer's name, from its config;
* the *state pill*: the printer's state in words and colour, with the
  percentage and time left while a job prints, and the reason after a
  fault. Without a job it is `Idle`, or `Busy` while a command runs. Click
  it for the Machine panel's actions;
* a chip for each heater, `now / target`. Click one to set its target;
* the devices whose link works;
* **Edit layout**; **Setup**, which opens the config editor
  ([Setup](#setup-the-config-editor)); the colour-scheme button, labelled **Auto**,
  **Paper** or **Graphite**, which opens the settings menu; and
  **Log out** when you are logged in;
* the **EMERGENCY STOP**.

The pill shows the printer only while the page has a live connection.
Otherwise it says why: `Connecting`, `Disconnected`, `Updating` (just
after a reconnect, before the state has arrived), `State unknown`,
`Not logged in` or `Not connected`.

**The tabs** are on the left; a setting moves them to the top. Each tab
has its own address, so a bookmark opens it: `#/dashboard` (the first
tab), `#/monitor` and `#/calibrate`.

**Banners** appear under the top bar when something needs your
attention: a lost connection, a fault with its reason (and a **Recover**
button), errors in the config (with **Fix in Setup**), and requests that
failed. A failed
request is reported in one of three words:

| word | meaning |
|---|---|
| Refused | The daemon answered with an error, shown in the banner. |
| No answer | The request was sent, then the connection was lost. It may or may not have reached the printer. |
| Not sent | There was no connection, and nothing was sent. |

The page never sends a failed request again by itself.

## The emergency stop

The red **EMERGENCY STOP** at the right of the top bar sends the
emergency stop described in
[Faults and the emergency stop](06-running-kiseki.md#faults-and-the-emergency-stop).
Every heater is turned off and every device halted at once. The motors
stay enabled, holding their position, until the config's
`faulted-release-timeout`. The stop is latched, and only **Recover** (in
the fault banner or the Machine panel) or `ks recover` clears it. Homing
is lost.

The stop never asks a question. Each click sends one stop request, and
so does each Enter or Space while the stop has the keyboard focus. No
menu, box or dragged panel ever covers it, so the first click always
reaches it.

**When the page has no connection** the stop stays clickable, but a
click cannot reach the printer. Nothing is sent, neither then nor later
when the connection is back. A red line under the top bar says
"Couldn't send emergency stop: printer NOT stopped.", and stays until you
close it or a later stop is sent. Press the stop again once the page is
connected, or stop the printer at the machine: its power switch, or
`ks estop` on the printer's computer.

The stop is disabled in two cases only: while the page shows the login form,
when its tooltip says "Connect to use the emergency stop", and while it
shows a recording, where there is no printer to stop. A lost connection
never disables it.

**On a touch screen** the stop acts when your finger lifts off it. It
also acts on a tap that stops a scrolling page. Other buttons spend such
a tap on the scroll, so a first tap on **Pause** during a scroll may do
nothing. A finger that rests on the stop, or slides onto it, sends
nothing. Every tap is one stop request.

The Calibrate tab has no stop button of its own: the one in the top bar
is always there.

## The Dashboard

The Dashboard is a grid of panels, each a small window on one part of
the printer. You can move, resize, add and remove them
([Arranging the layout](#arranging-the-layout)). The shipped Dashboard
has these nine:

| panel | shows | lets you |
|---|---|---|
| **Job** | The file, its progress, elapsed and remaining time, the clock time it finishes, layer, height, speed and flow, and the excluded objects. Without a job, the last one. | Pause, Resume, Cancel. Without a job, **Upload & Print…** uploads a G-code file and prints it once it is uploaded. It is not printed if, during the upload, the printer stops being idle, the connection drops or you press the emergency stop on that page. |
| **Temperatures** | Each heater's temperature, power and target, and the sensors. A hotend, bed or chamber heater has its colour, as the config declares the heater, whatever it is called. | Set a target, turn a heater off, apply a preheat preset (PLA, PETG and ABS to start with; their hotend target goes to each toolhead's heater), All off. |
| **Live tune** | The Z offset, the speed and flow factors, the part fan. | Move the Z offset down or up by 0.01, 0.05, 0.10 or 0.25 mm a click; set speed, flow and the part fan. |
| **Toolhead** | The active toolhead by its name and tool number, with its heater's temperature, its part fan and its extruder's steppers; X, Y and Z, each marked when homed. | Jog, home, extrude and retract. An axis the config gives no homing has its Home button disabled. |
| **Objects** | The running job's labelled objects on a plan of the bed. | Exclude an object from the print. |
| **Console** | Every client's console lines and the event log, in one list. | Send a console line. Up recalls the last 50 lines typed in this browser, Tab completes a command's or a macro's name; Esc leaves the line. In the panel's header, the funnel chooses what is shown (commands, events and their levels) and the eraser empties the panel, not the shared console. |
| **Files** | The print files, with the running one marked. | Print, download, delete, upload (with the button, or by dropping a file on the panel). |
| **Macros** | A button for each macro that is not hidden. | Run a macro. One with parameters opens a short form in place of the list first; **Close** or Escape goes back. |
| **Machine** | The session with the devices, a fault's reason, the devices and their links, the homed axes. | Recover, Reconnect, Reload config; under **More**, Abort, Clear queue and Skip dwell. |

Most panels have a **Basic** and an **Advanced** view, switched in the
panel's header. The advanced view adds what is needed less often: the
temperature chart's scales and the fans in Temperatures, pressure advance
and speed limits in Live tune, homing one axis and the endstops in
Toolhead, the device counters in Machine, and so on.

The panel library has more: **Fans and outputs**, **Events**, **Bed
mesh**, **Input shaper**, **Camera** ([A camera](#a-camera)), the Monitor tab's
charts and **Calibration**. **Bed mesh** draws the mesh as a height map
seen from above, blue below 0 and orange above; hover or tap a point for
its height. Its **Measure mesh** button runs `BED_MESH_CALIBRATE`, and
**Level Z** runs `Z_TILT_ADJUST`, or `QUAD_GANTRY_LEVEL` if the config has
a `quad-gantry-level` section. Both ask first and need X, Y and Z homed. A
button the printer config rules out (no `bed-mesh` section, neither
`z-tilt` nor `quad-gantry-level`, or no probe to measure with) is disabled
and shows the reason.
**Input shaper** shows the shaper in force on each axis and the last
resonance measurement; an axis no accelerometer measures says so.

### Moving the toolhead

**Jog** moves one axis by the chosen step, 0.1, 1, 10 or 50 mm, at
20 mm/s. It works in machine coordinates: the G-code offset does not
apply, and the console's `G90` or `G91` is left as it was. Only a homed
axis moves, and only inside the configured limits; a jog that would
leave them is refused and nothing moves. The jog buttons take no further
click until the running jog has ended.

To stop a jog part way, press the emergency stop, or **Abort** in the
Machine panel. Both fault the machine, and you must recover afterwards,
so prefer small steps to stopping a long one.

**Extrude** and **Retract** move the filament by 1, 5 or 10 mm at
2 mm/s, and only when the hotend is hot enough.

### Heaters and fans

Type a target and press Enter or **Set**, or press **Off**. A target
above the heater's `max-target` is refused.

**All off** sets every heater's target to 0. It works only while the
printer is idle: no job printing or paused, nothing running (homing,
probing, a mesh, a heater calibration, a console command), no eddy
calibration open, and no fault. Otherwise it is disabled and its tooltip
says why. It is a convenience, not a safety stop: in an emergency, use
the emergency stop.

During a print, a heater or fan change takes effect at once, as the
console's `SET_HEATER_TEMPERATURE` and `SET_FAN_SPEED` do. A hotend
target below the extrusion minimum is refused while printing; pause
first.

A fan driven by a `with-motors` or `cool` rule shows its rule instead of
a slider. On a touch screen every slider is locked against a stray
touch: tap the lock beside it to use it. It locks again 5 s after you
let go.

The chart in the Temperatures panel draws each heater's temperature as a
solid line and its target as a dashed one. The fans are fainter, behind
the temperatures, from 0 to 100%; the advanced view has their scale on
the right. Point at the chart to read every temperature and fan speed at
that moment; a heater that is on shows its target too, as `230.5 /
260.0°`. In the advanced view, click a name below the chart to hide or
show it; the fans' sliders are under it.

### Excluding an object

While a job with labelled objects runs or is paused, the Objects panel
draws each object's outline on a plan of the bed, with a list beside it.
The object being printed is filled orange; excluded ones are dashed and
crossed out. Small objects on a large bed are shown zoomed in, and the
**Zoom** box switches to the whole bed.

Click an object on the plan or in the list, or Tab to it and press
Enter. Then click it again on the plan, or press **Confirm** in the
list; the X keeps it. The printer skips that object for the rest of the
print. A refusal appears in the panel with its reason.

### What is enabled when

Which controls are enabled follows the printer's state. A disabled
control says why, in its tooltip or in a line in its panel. While a job or
a command runs there is no such line: hover the control, or, during a job,
the lock in the title bar of Toolhead and Bed mesh.

| control | idle | printing or paused | faulted, or after a stop | not ready (no device, config error, connecting) |
|---|---|---|---|---|
| jog, home, print | yes | no | no | no |
| heater target, fan | yes | yes | no | no |
| all heaters off | when nothing runs | no | no | no |
| macros | yes | yes, unless the job refuses it during a print | no | no |
| emergency stop | yes | yes | yes | yes |

Until the page has the printer's current state, just after a reconnect
for example, the controls that act on it are disabled with "State not
live". The emergency stop is not.

### Questions before acting

Some actions need a second press: Cancel, deleting or replacing a file,
Exclude, All off, Reconnect, Reload config, Abort and Clear queue. The
first press highlights the button and turns it into **Confirm**, with an
X beside it to cancel. The second press acts. Hold the pointer over
**Confirm** to read what it will do.

**Confirm** does nothing for the first half second, so a double click
never confirms by accident. Left alone, the button goes back after 10 s,
and at once if what it acts on changes, for example when the job ends.

Each confirmation can be switched off in the settings menu, under **All
settings…**. The emergency stop never asks.

## The Monitor tab

![The Monitor tab in the dark scheme: the health strip with speed, queued motion and link figures, the queue health chart, the toolhead trace, the segment queues and the step rate of each motor.](images/web-monitor.png)

*Part of the Monitor tab during a print.*

The Monitor tab charts the daemon's telemetry: how much motion is queued
on each device, the toolhead's path, the motors, temperatures, links and
clocks, and the daemon's own cost. [The monitor](../monitor.md) explains
each chart.

Every chart on the tab shares one time view. Drag across a chart to zoom
them all. The keys `1` to `4` choose the time window, space pauses, `-`
zooms out and Esc returns to live. A panel with no data says why, for
example that telemetry is off or that you are not logged in.

The daemon feeds the tab itself, on its own port and with the same login
as the rest of the page:

* Telemetry is on by default; `--no-telemetry` turns it off, and the tab
  then says "Telemetry is off on this daemon".
* The daemon keeps a history in memory, 32 MB unless
  `--telemetry-history-mb N` (4 to 1024) says otherwise. That holds the
  last 5 minutes in full, and before that per-second minima and maxima,
  about an hour's worth on a Trident. The history is lost when the
  daemon restarts.
* At most 8 browser pages with monitor panels are served at once.
* A failure in the monitor's own code does not stop a print. The daemon
  logs "monitor failed: ...; telemetry off until the daemon restarts;
  printing is not affected", and the charts stay off until it restarts.

`ks-printer replay FILE` shows a recorded telemetry stream in the same pages
([The monitor](10-ks-tool.md#the-monitor)). The page then opens on the
Monitor tab, the pill says `Recording`, and the emergency stop is disabled,
since no printer is connected.

## The Calibrate tab

![The Calibrate tab with its tools as tabs: Heaters, Eddy probe, Bed mesh and Input shaper. The eddy probe's calibration is at step 2 of 5, ready to start on an idle printer.](images/web-calibrate.png)

*The Calibrate tab at the eddy probe, with the printer idle and X and Y
homed.*

The Calibrate tab shows one tool at a time, each as a short sequence of
steps. Only the tools your printer has the hardware for are listed:

| tool | what it does | address |
|---|---|---|
| **Heaters** | measures a heater, so that it holds its temperature well | `#/calibrate?section=heaters` |
| **Eddy probe** | calibrates an eddy probe, so that Z can home on it | `#/calibrate?section=eddy-probe` |
| **Load cell** | reads the load cell and measures its delay | `#/calibrate?section=load-cell` |
| **Bed mesh** | levels Z and measures the bed's shape | `#/calibrate?section=bed-mesh` |
| **Input shaper** | measures an axis's resonance and suggests a shaper | `#/calibrate?section=input-shaper` |

The tab opens at the tool that is running something, or else at the one
you used last. Switching tools stops nothing. When something runs in a
tool you are not looking at, its tab carries a dot, and a line at the top
names it, with **Show** and a button that stops it.

Some of these runs cannot be stopped without halting the printer: a bed
mesh, **Level Z**, the load cell's delay, and the eddy probe's calibration
moves and taps. Their button says **Stop (halts the printer)**. Afterwards,
press **Recover** and home again. If a tap was stopped, the nozzle may
still press on the bed: home all axes, which lifts it first. Homing X or Y
alone does not lift it, nor does a Z `hop` of 0: then raise Z first
(`FORCE_MOVE Z=2`). The other stops end
the run and leave the printer ready.

What moves or heats the printer needs a second press, on **Confirm**.
Homing, the buttons that raise Z and the eddy probe's steps at the bed do
not. When a press brings up the next step, clicks in it do nothing for
half a second, so that a double click
cannot start it.

A calibration belongs to the daemon, not to the page. Closing or
reloading the page, or losing the connection, does not stop it. The page
takes the step from the printer, so after a reload, or in another
browser, you are at the same step.

Every result is saved in the printer's
[saved data](03d-your-own-printers-file.md#saved-data) and used at once:
there is nothing to paste and nothing to reload. The bed mesh is the
exception: it is lost when the printer restarts. If a result cannot be
saved, the page says why and shows it as config text with a **Copy**
button.

### Heaters

1. **Choose the heater and the method.** *Model* holds more closely,
   knows the fan and notices a sensor that reads wrong. It is best for a
   hotend, and the heater must be cold. *PID* is the control most firmware
   uses, and may start warm.
2. **Set the target**: the temperature you print at. PID goes a few
   degrees past it on its first swing. For the model you can also name a
   fan that blows on the heater. The list has only the fans you set by
   hand.
3. **Calibrate.** Press it, then **Confirm**; the page shows each phase. It takes
   several minutes. **Stop** turns the heater off, without a fault.
4. **Result**: the figures and the file they are saved in. PID finds two
   sets of gains: the standard ones, which are saved, and more aggressive
   ones, which recover sooner from a change and overshoot more. Each has a
   button that saves it, and the one in use says so. The heater must be
   off for it.

[Heaters](11-calibration.md#heaters) explains the methods and the
figures.

### Eddy probe

Heat the bed and home X and Y, put the coil over the bed (**Move to
centre** does it on most printers; it needs a second press, and the page
says how high the nozzle is, if Z is homed), start, and lower the nozzle with the
Z buttons until a sheet of paper just drags. After you confirm, the
calibration moves run. Then press **Home Z**. See
[Calibrating the eddy probe](13a-eddy-probe.md#calibrating-the-eddy-probe).

For a probe with a `tap` block, a section **Tap** follows the steps. It shows
the result of the last homing by tap, whether a correction is in force, the
last probed point, and the tap's settings. Each of its buttons asks for a
second press.

| button | what it does |
|---|---|
| **Home Z by tap…** | homes Z by touching the bed with the nozzle |
| **Measure sensitivity…** | touches the bed for about two minutes and recommends a value; nothing is saved |
| **Use … Hz…** | saves the recommended value; shown once there is one |
| **Save Z offset…** | adds the live Z offset to the tap's `adjust`, saves it and sets the live offset to 0 |

The first two press the nozzle on the bed, so clean both first. **Stop (halts
the printer)** ends them. None of the four can be used while a job prints or is
paused. See [Homing Z by tap](13a-eddy-probe.md#homing-z-by-tap).

### Load cell

1. **Check the reading.** The page reads the load cell for 10 s; nothing
   moves. Read again while you push the nozzle up gently, to see the
   direction. You can skip this step. If readings failed, the page stays
   here: check the wiring and the config, then read again.
2. **Home all axes**, with a cold, clean nozzle and a clean bed.
3. **Measure the delay.** Press it, then **Confirm**: the nozzle touches the bed
   several times.
4. **Home Z again**, since the delay changed.

[Load cells](13b-load-cell.md#checking-it-and-choosing-the-threshold)
says how to judge the reading.

### Bed mesh

Home all axes, level Z if the config has a `z-tilt` or
`quad-gantry-level` section (you can skip it), and measure. While a mesh
is held, the page shows its map, with **Measure again**, **Level Z** and
**Clear mesh**. See [Z tilt and bed
mesh](11-calibration.md#z-tilt-and-bed-mesh) and [Quad gantry
level](11-calibration.md#quad-gantry-level).

### Input shaper

One axis at a time: choose **X** or **Y** at the top. Each button also
says how far that axis is.

1. **Home** the axis.
2. **Get ready and check.** Move the toolhead to the center and raise it
   well clear of the bed, with the two buttons at the top of the step.
   **Move to Center** needs a second press and moves those of X and Y that
   are homed.
   **Raise Z by 10 mm** raises Z once per press, and needs Z homed. Beside
   each button the page says where the axes are now. **Check** asks the
   daemon what the measurement would do; nothing moves. Under **Range and
   strength** you can set another frequency range than the config's
   `resonance-test`, wider or narrower, from 5 to 150 Hz, and a strength:
   how hard it shakes. The glide is a slow travel back and forth under the
   shaking, about 20 mm to each side of where the axis starts, which keeps
   friction from holding the head; a glide distance of 0 turns it off. A
   glide less than 8 times as fast as the shaking gives a result from which
   no shaper is recommended, with the run to do instead. The acceleration
   limit can only be lowered, never raised above the config's (without a
   `max-accel` there, the printer's). Write numbers with digits and a
   decimal point.
3. **Measure.** The page says how long the axis will shake, how hard and how
   far, and needs a second press to start. A check is good for 60 s, and is dropped
   sooner when anything moves or changes. Check again then. If the daemon's
   figures for the run differ from the ones announced, a red box says how.
   **Stop the measurement** ends the shaking within about 1.5 s, without a
   fault and without a result.
4. **Result**: the resonance, the suggested shaper, and a plot of the
   response before and after each shaper. **Apply** uses the shaper from
   then on and saves it. It is refused during a print. **All shapers and the figures**
   has the other shapers, each with its own **Apply**. When the page says
   that the shape is not ideal, the figures are estimates (`probably under
   8 %`, `<8 %` in the table): you can apply the shaper, then check it with a
   test print. When it says that the
   resonance frequency is not clear, no shaper is recommended, and the
   message says what to do next. You can still apply one from the table and
   check it with a test print.

If the latest run of an axis gave no result, the page says why and shows
the result of an earlier run if there is one. Nothing is suggested from that
one, but you can still apply a shaper from its table.
After a config reload or a reconnect the measurement is cleared: measure
again. [Measuring resonances](13e-accelerometer.md#measuring-resonances)
describes the procedure and how to read the result.

## Arranging the layout

![The Dashboard in Edit layout: the edit bar with columns, rows, gap, undo, redo, Panels, Tab, File, Cancel and Save; the panels with their close buttons; the panel library open on the right.](images/web-edit-layout.png)

*Edit layout, with the panel library open.*

Every tab is a grid of panels that you can arrange. **Edit layout** in
the top bar (or the key `e`) opens the edit bar. Then:

* drag a panel by its header to move it, or by its edges to resize it;
* click **Panels** for the library, and click a panel there to add it,
  or drag it onto the grid;
* click the cross on a panel to remove it;
* set the grid's **Columns**, **Rows** and **Gap**;
* step back and forth with **Undo** and **Redo**, or `Ctrl+Z` and
  `Ctrl+Shift+Z`.

**Save** keeps the changes, and **Cancel** asks before dropping them.
One edit session covers every tab: you may switch tabs while editing,
and **Save** stores them all.

**Your own tabs.** **New tab**, at the end of the tabs, asks for a name,
an icon and a starting grid, then opens the new tab in Edit layout,
ready for panels. While editing, the **Tab** menu renames, duplicates,
moves, hides or deletes a tab. The shipped Dashboard, Monitor and
Calibrate tabs can be hidden but not deleted, and **Restore the shipped
layout** in the same menu puts one back as it was.

**Layout files.** Layouts are kept in this browser only. **File** in the
edit bar exports this tab or every tab to a file, and imports one. Before
an import changes anything, it shows which tabs it adds and which it
replaces. Export a file to move your layout to another browser, or to
keep a copy.

### Settings and keys

The settings menu opens from the colour-scheme button left of the stop.
The button is labelled with the scheme in use: **Auto** when the page
follows the system, **Paper** for light, **Graphite** for dark. On a
screen narrower than 1280 px it shows only a sun or moon icon. The menu
switches the colour scheme and puts the tabs on the left or along the
top. **All settings…** in it opens the rest:

* **Appearance**: the colour scheme, an accent colour (blue, violet,
  teal, magenta or slate), comfortable or compact spacing, and reduced
  motion. The heater colours, the state colours and the red stop never
  change, and the stop keeps its place and size;
* the confirmations before acting, each on or off;
* the slider lock on touch screens;
* the tabs on the left or along the top;
* the layout's import and export, and clearing the console's history.

Press `?` for the keyboard shortcuts: `g` then a digit goes to that tab,
`e` opens Edit layout, `,` the settings, `/` the console line, and `d`
switches between light and dark. No key acts on the printer: there is
no key for stop, pause, cancel, home or the heaters. `/` only moves your
typing into the console line, and what you type there goes to the
printer when you press Enter, like any console line. The shortcuts do
nothing while you type in a field, and the settings can turn them off.

## On a phone

![The Dashboard on a phone: the printer's name, the state and STOP at the top, the heater chips below, the Job and Temperatures panels in one column, and the tab bar at the bottom.](images/web-phone.png)

*The Dashboard on a phone.*

Below 900 px wide, the page rearranges itself for a small screen:

* the tabs become a bar at the bottom: the first four, then **More**;
* each tab is one column of its panels, top to bottom in the order they
  stand on a wide screen;
* the top bar keeps the printer's name, its state (tap it for the
  machine) and **STOP**, with the heaters on a second row (tap one to
  set a target);
* boxes that open from the top bar slide up from the bottom, and never
  cover the bar or the stop;
* tap a panel's title to fold it to its header.

It is made hard to act by accident. Every button that acts on the
printer is at least 44 px high, sliders stay locked until you tap their
lock, no swipe acts on the printer, and pulling the page down does not
reload it.

In Edit layout a phone moves panels up and down the column, and adds or
removes them. Columns, rows and sizes are arranged on a wider screen.

## A camera

Kiseki does not serve a camera, but the **Camera** panel shows one from
your network. Add it in Edit layout (**Panels**, group Machine) and tap
**Set the camera's address**. It takes:

* a stream, such as mjpg-streamer's
  `http://192.168.1.20:8080/?action=stream`;
* a snapshot, such as `.../?action=snapshot`, fetched again every 2 s by
  default;
* a video file the browser can play.

The panel's options rotate, mirror or flip the picture, fit it or fill
the panel, add a label, and set how long without a new picture counts
as stalled. A snapshot or video shows the time of its last picture, and
"Stalled" when none has come for that long; a snapshot camera that stops
answering is tried again until it answers. A stream cannot report its
pictures, so if one freezes, press **Retry**. Nothing is fetched while
the panel is folded or off screen.

Only `http:` and `https:` addresses work, and a page opened over https
cannot show an http camera; the panel says so.

**Your login and the camera.** The cookie your browser keeps for the
printer's login never goes to a camera unless you allow it. The panel
loads every camera without cookies, which works only if the camera
allows other pages to show it, with an `Access-Control-Allow-Origin`
header. If it does not, the panel says so and offers to load it the
plain way. A plain load sends the login cookie to a camera on the
printer's own address, and also to one that redirects there, which the
page cannot know beforehand: allow it only for a camera you trust. That
choice is kept in this browser and never in a layout file, and an
exported layout leaves out a user name and password written in the
camera's address.

## Setup: the config editor

**Setup**, at `http://<printer>:8780/setup/`, edits the printer's config
files in the browser: the printer config, the files it includes, and
your own board files. It uses the same login and colour scheme as the
printer page; **Printer page** at its top right goes back. The page
says it at the top: **it writes your config files**. Nothing changes on
the printer until you save, and a saved file is only used once you
apply it.

Setup also defines a printer from nothing. `ks-printer serve` with an
empty config file, or with none at all (it then takes
`~/.config/kiseki/printer.kdl` and creates it on the first save), comes
up without driving anything and serves the page; the first config you
save and apply brings the printer up. With `--sim` the printer you
define runs on the simulator.

The daemon listens on every address of the host (`0.0.0.0:8780`) also
when it has no config yet, and the password is `kiseki` until you set
one: anyone on your network can then open Setup and write the config of
a machine that drives heaters and motors. The page says so at its top
and on Home (**Default password in force**). Set a password
(`machine { password "…" }`) or make a token
([Access](06-running-kiseki.md#access)), or start it with
`--listen 127.0.0.1` until you have.

The printer config is the file `--config` names, or
`~/.config/kiseki/printer.kdl`. When it is a symbolic link, Setup
writes the file the link points to, wherever that is. When the file
`--config` names is not there, Home says so in red with its path: check
the path before you start a new printer, which is saved at exactly that
path. A config inside a directory Kiseki ships is opened read only:
below the release package, or in `printers/` of an `--include-dir`
that holds the config's directory (the repository's `configs/printers/`
with `--include-dir configs`). The message names the directory and the
option it came from.

### Home

**Home** shows the state of the config: none yet, empty, with errors
(each with its file and line) or loaded. Below it are the files:

* **Printer config**, `printer.kdl` in the config directory, and the
  files it includes;
* **Templates**, the printer configs Kiseki ships (read only). **Use**
  starts a new printer from one, either as a copy or as a short file that
  includes the template and adds your changes;
* **Boards**, the board files Kiseki ships and your own. **New board** makes
  one of yours in `boards/` beside the config: a copy of a shipped board, a
  file *based on* a shipped board (`based-on "<id>"`, naming only what
  differs; the shipped board is found where boards are looked for, and the
  editor's summary line names the file each base came from), or a blank file
  for a chip from the list of chips Kiseki builds firmware for (any other
  name can be typed, but no image is built for it). A new board cannot have
  the id of a shipped board: a board of the same id would replace the
  shipped one, which the page cannot write yet, so it asks for an id of your
  own. A blank board starts with the board's name and its chip; the first
  check then names what is still missing: the vendor and revision, the flash
  size, the bootloader and a link. The bootloader is how the board ships:
  `bootloader "<kind>" offset=` when one (Katapult, the vendor's) stays at
  the start of flash and the image goes after it, `bootloader "none"` when
  the image starts at the flash start, which overwrites any bootloader there
  when written by a debug probe. Only an RP2040 starts with
  `bootloader "none"`: its bootloader is in ROM. A board id is lower case
  letters, digits, `-` and `.`.

With no printer defined, the page offers to start one: built from its
main board, from a template, or from a `.kdl` file you import. A new
file opens in the editor as a draft and is written only when you save
it.

**Building a new printer** asks three things: the main board (from the
board files), how the host reaches it (the board's links: USB by its
device id, `ks-device devices` lists the ids; a serial path; CAN by
interface and device id; or simulated, for a daemon run with `--sim`),
and the kinematics (cartesian, CoreXY, or later). The device is named
`main` unless you change it; sockets are then written `main:X`. The
draft has the device and the kinematics with speed limits of 300 mm/s
and 3000 mm/s²; the Components view's checklist shows the rest. A board
file that does not load on its own (an abstract base such as
`btt-octopus-v1.1`, whose message names the MCU variants to pick
instead) cannot be built on.

### Components: the printer builder

A printer config opens in **Components**, the editor's first view
(**Tree** and **Raw KDL** are the same draft, below).

* **The components** are the config's top-level nodes as cards, in
  groups: Machine (`machine`, the devices), Motion (kinematics,
  steppers, axes, the extruder), Thermal (heaters, sensors, fans),
  Probing, Buses and extras, Macros and plugins, and File (the format
  line, includes, removes). Each says in one line what it is (a
  stepper's socket, travel and current; an axis's limits, endstop and
  homing direction) and carries the error or warning the check found on
  it. A component from a file the config includes is marked **from**
  that file; one of yours that changes an included one, **over** it.
  Nothing in the file is left out: a node without a guided page opens in
  the tree.
* **The values Setup puts in are generic.** A new heater, stepper or
  axis gets values Setup cannot know for your machine: the thermistor
  type, `max-temp` and `max-target` (no higher than the shipped
  configs' first-run values, 275/220 °C for a hotend and 120/70 °C for
  a bed), the motor's travel per turn and current, the axis travel, the
  endstop wiring and the homing end. Each such line ends in
  `// SETUP CHECK: …`, and the checklist keeps a **Check the values
  Setup guessed for …** item for each component until you press **I
  checked these values**, which takes out those comments only: your own
  comments, and the `// VERIFY` notes of the shipped configs, stay.
* **Before it can print** lists what a minimal printer still lacks, from the
  config and the check: the format line; a device with its board and a
  complete link (a USB link needs `id=` or `path=`, a UART link `path=`, a
  CAN link `interface=` and `id=`); kinematics with its speed limits; a
  stepper for each of its roles (x, y, z, or a, b, z for CoreXY), each on a
  board socket with its travel, and every stepper on a role; axes x, y and z
  with their limits; homing on an endstop for each axis; then, to print, a
  toolhead with an extruder (its stepper) and a heater, and that hotend
  heater with its sensor. A bed heater and the toolhead's part-cooling fan
  (`part-fan`) are optional. An item with an error turns red with the
  message. Each open item has a button that adds what it needs (on free
  sockets of the board) or opens the component to fix. A stepper whose
  driver the board puts on an SPI bus gets that bus declared
  (`spi-bus "drivers" from="main:..."`) and named on its driver; the Z axis
  gets its own speed limits (10 mm/s, 100 mm/s²), as a leadscrew cannot
  follow the kinematics' 300 mm/s. When the board has no free socket left (a
  toolhead board not added yet) the new stepper or heater is written without
  it and the checklist asks for it. The check stays the judge of whether the
  config loads; the list is the minimum for a print.
* **Add component** lists what may be added, the usual parts first
  (device, stepper, axis, extruder, hotend and bed heater, fan, sensor,
  probe, probing, bed mesh, Z tilt), then everything else the format
  has; type to search. A new component is placed on a free socket of
  the board where it needs one, and its page opens.

**A component's page** has the form of the node and of each of its parts (a
device's link, an axis's endstop and homing, a heater's sensor type and
control), with buttons to add the parts it may have. A socket field shows
the sockets of the device's board as tiles, by kind (stepper sockets, heater
outputs, thermistors, fan outputs; for an endstop the inputs, then the
header pins), the current one highlighted and those used elsewhere in the
config marked with their user; a field naming another component (the
steppers of a kinematics role, the heater of a fan or of the extruder)
offers the names in the config; a device's board offers the board files.
Settings the format knows only to refuse them, and saved data a calibration
writes (an eddy probe's `calibration`), are not offered; a setting required
only with some kinds or settings says so in its placeholder, and its help
says when. Beside the form are the component's KDL and what the board file
states about the sockets it uses (connector, driver and its address, sense
resistor, DIAG pin, pull-up): change those in the board file. The tree's
form has the same pickers. The **docs** link opens the part of Kiseki's
config documentation the component is described in, shipped with the page.

A component defined by an included file is not edited there: **Copy here
to change** puts it into your file (which then overrides the included
one), **Remove here** writes `remove <type> "<name>"`.

### The editor

![Setup's editor on a wide screen: the tree of the printer config on the left with error marks, the selected stepper's form in the middle with an unknown socket marked on its motor field, and the raw KDL on the right.](images/setup-editor.png)

*The editor on a wide screen.*

A file opens in three views of one draft:

* **the tree**, the file's nodes. A red or amber dot marks a node with
  an error or warning, also on a folded parent. The arrow keys move,
  Left and Right fold, Enter selects;
* **the form** of the selected node: a field for each argument,
  property and setting the node takes, with its unit, default and help.
  A change is written when you leave the field or press Enter. Empty
  removes an optional setting. A setting of several numbers
  (`xy-position 117.5 117.5`) is one field; entries the format does not
  know are shown as raw KDL. **Add child** lists what may go inside the
  node, **Duplicate**, the arrows and **Remove** act on it;
* **the raw KDL**, the text itself, with the same marks.

On a wide screen all three are side by side; narrower, **Tree** and
**Raw KDL** switch between the tree with its form and the text; on a
phone the form follows the tree. Changes from the tree and the form are
made by the daemon, which keeps your comments and layout.

Every change is checked by the daemon a moment after you stop typing.
The toolbar counts the errors and warnings, the list under the editor
gives each one with its line (choose one to go there), and the tree, the
form fields and the text are marked. **Loads** means the file would load
as it is.

While the text does not parse (an unclosed brace, a stray quote) the
tree and the form are turned off and say why, with a button to the
place in the raw view. Fix the text and they come back.

### Board files

A board file's editor has a line under the toolbar with its chip, the
firmware build target of that chip, the board hash (the one `ks-device
board check` prints, from which an image's build hash is made; shown
once the file loads) and whether it is valid.

The `mcu` node's form offers the chips Kiseki builds firmware for, and
above its fields says what follows from the chip, read only: the Rust
target, firmware crate and chip feature of the build, the build profile
for its flash size, whether it can be the host's USB-to-CAN bridge or run
USB and CAN at once, and from the last check the flash size, the
bootloader with the image's start and the links. It also says what
Kiseki's chip tables know of the pins and what they do not, and which
timers the firmware keeps for itself on that chip. Kiseki does not check
the board's pin names or `flash-kib` against the chip's package or flash
size: after changing the chip, check them in its datasheet.

Every pin field has a picker over the chip's pins. Each tile names the
pin, its functions from the chip tables (timer channels, an RP2040's
PWM slice), the header pins wired to it and who else uses it on this
board, with the names the board check uses (`X.step`, ``link `usb` dp``,
`HE0`). Free pins come first; pins already used are folded under **Used
on this board**. A PWM output with `pwm=` or a neopixel with `timer=`
lists the pins with that channel first and marks the others. A channel
the firmware does not drive for that use (on the STM32G0B1 TIM2 is the
device tick, TIM4 the time driver, TIM16 the CAN entropy source; LEDs
only from TIM1, TIM16 or TIM17) is marked "not driven by the firmware"
and never listed first; the check warns about it, as the firmware build
refuses it. The picker only advises: any pin can be chosen or typed, and
the daemon's check decides. A pin used twice is its error, naming both
users; a sharing the board really has is declared with `jumper` or
`shared`.

While the draft does not load, the users come from the file's own text
and the picker says so. For a file `based-on` another board it adds the
base's users from the last check that loaded, marked "last check"; with
none yet it calls no pin free.

What the tables know depends on the chip. For an RP2040 they list every
pin (`GPIO0` to `GPIO29`, `USB_DP`, `USB_DM`) with its PWM slice
channel. For the STM32 chips they hold the timer channels of the pins
shipped boards use (STM32G0B1, STM32H723) or none; which pins the
package has, ADC inputs and the pins of the UART, SPI, I2C, CAN and USB
peripherals are not in them, so the picker lists the pins the board
names and those with known functions, and the field takes any
`P<port><n>` name Kiseki accepts (ports A to K, pins 0 to 15), whether or
not the chip has it. Check those against the chip's datasheet. For a chip
of a known family that Kiseki builds no firmware for (another package),
the tables listed are those of the family's die.

### Saving

* **Save** writes the file. A file with errors is written only after
  you confirm. The previous text is kept as a backup.
* **Save and apply** writes it and has the printer load it. If a job is
  running, the page first asks: applying ends the session and stops the
  job. A file with errors is saved but not applied.

Until the printer loads it, a saved file is not in use: the pill in the
header then says **Saved, not applied** (also when the file was changed
in a terminal), and its tooltip what still runs. When the config loads
but the printer does not come up (no device, a fault), a banner under
the header gives the daemon's reason, as `stepper ... needs 120000
microsteps/s, the device emits at most 119566`.
* **Revert** drops the draft and reads the file again.
* **Backups** lists the earlier versions, shows how each differs from
  the draft, and loads one into the draft.

If the file changed on the printer since you opened it, saving shows
both texts and asks: write yours over it, load theirs, or cancel.

The draft is kept in the browser tab until it is saved, also over a
reload. Leaving the file or the page with unsaved changes asks first.
Templates and shipped boards open read only; make a copy to change one.

### Firmware

The **Firmware** tab lists each device of the config file as it is on
disk, with its board and chip, the flash method `ks-fw` chooses for it,
and the build the config needs: the build hash and the firmware options
the config derives (**Manual instructions** lists them all, with where
each comes from). Two columns say how the device stands:

* **runs**: **matches** when the device reported this build when it was
  last brought up; **other build** when it reported another one, with the
  hash it runs. That is a board the daemon refused to bring up because
  its image was not built for the config; a config file changed since it
  was applied; or a board brought up anyway because the daemon was
  started with `--allow-firmware-mismatch`, where applying the config
  changes nothing and only a flash does. **not known** when the last
  bring-up did not reach the device, or none ran: a board refused once
  and then not found again is not known. A simulated device reports the build its config
  needs, so it always matches, unless the daemon was started with
  `--sim-firmware-mismatch` for it.
* **image**: **saved** when an image for this build is in the release's
  saved images (`firmware-builds/`), with when it was imported. `ks-fw
  flash` still compares the image's full key before it uses it. A
  checkout keeps no saved images, and the column stays empty. In a
  deploy it is **deployed** when the deploy's `fw/` has an image named
  for the device, else **not found**.

The header says whether the daemon has a `ks-fw` to run and whether this
computer looks able to build firmware: `cargo` on the daemon's `PATH` and
the firmware sources present. **Download build request (zip)** and **Upload
images (zip)** are the zips of
[Building on another machine](04a-building-on-another-machine.md#through-the-daemon):
the request holds what every device's image needs, and an images zip is
checked and stored by `ks-fw import`, which says per image whether it was
stored or refused, and why. Both need a `ks-fw` the daemon can run: the one
beside it in a release package, or one named with
`ks-printer serve --fw-tool PATH`. A `ks-fw` from a checkout makes the
request but refuses to store images, since a checkout keeps none. In a
deploy both buttons are off: it has no firmware source, so build in the
checkout and deploy again.

**Flash** flashes the device from the page, where the daemon can do it
unattended: Katapult over USB or CAN, and the RP2040 ROM bootloader.
[Flashing from the Setup page](05-flashing.md#flashing-from-the-setup-page)
describes the steps, the outcomes, and when the daemon refuses. The button
is disabled for a device that must be flashed by hand; its tooltip and
**Manual instructions** say why.

**Manual instructions** shows, for each method the board has, what it needs and the
command to run at the printer's computer, with the config file and the
search directories filled in. Stop the daemon before you run it, and start
it again afterwards.
