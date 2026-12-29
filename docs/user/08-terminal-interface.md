# 8. The terminal interface

`ks-tui` is Kiseki's full-screen front end for a terminal. It shows the
printer's state in panels, takes the same commands as the console and
has an emergency stop that works on every screen. `ks tui` starts it
against the local daemon and passes its flags on (`ks tui --no-mouse
--theme light` is `ks-tui --no-mouse --theme light`); `ks-tui --socket
SOCK` names another socket.

## The screen

The first row is the top bar: `KISEKI`, the printer's name, the state
pill (`idle`, `printing 42% · 1h 03m left`, `paused`, `HALTED`,
`connecting`, `no connection`, ...), a chip per heater, and at the right
the **STOP** chip. The second row holds the tabs:

| key | tab | what it holds |
|---|---|---|
| `1` | Dashboard | the job, the toolhead, temperatures, the console, objects, live tune, the machine |
| `2` | Tune | live tune, fans and outputs, temperatures, objects |
| `3` | Files | the printer's G-code files, macros, the job |
| `4` | Calibrate | one calibration tool at a time: heaters, eddy probe, load cell, bed mesh, input shaper ([below](#calibrating)) |
| `5` | Monitor | the daemon's monitor feed (below) |
| `6` | Console | the console log and its command line |
| `7` | Machine | the machine's devices and state, fans and outputs |

Alt with the number changes tab from anywhere, a field or the console
line included. Below the tabs come any banners (red while the machine is
halted, amber while the connection is down), the tab's panels, and on
the last row the footer: the panel's keys, one that does not work now
dimmed and struck through. Press it to see why. While a job runs, the
Toolhead panel and the calibration tools say `locked` in their title.

One panel has the focus (its border in the accent colour). The
Calibrate tab shows one tool at a time instead, and has no zoom. Tab and
Shift-Tab move it; `z` zooms the focused panel to its larger form and
Esc returns; `/` opens the console line from any tab (on the Dashboard
it is the Console panel's prompt row) and keeps it after Enter, so one
command follows another until Esc leaves the line; `?` shows every
key; `q` leaves (the printer is not touched). A panel's keys are single
letters shown in the footer. A key whose change cannot be undone
(cancel a print, restart the firmware) asks first: the question takes
`y` only, and any other key withdraws it.

The Toolhead panel, zoomed, names the active toolhead from the config
with its tool number, its heater's temperature and target, its part fan
and its extruder's steppers (`left (T2) · melt 201/210 · fan blower
50% · extruder feed`). On a live printer a toolhead's heater has the
hotend's colour wherever heaters are shown, whatever it is called; a
recording played back does not say which heater is the toolhead's, so
there it gets a series colour.

## Terminal sizes

| terminal | layout |
|---|---|
| 140 x 32 and larger | the tab's panels in three columns (the Calibrate tab: one tool over the whole tab, at every size from 80 x 24); the Dashboard is a 3 x 3 grid: Job, Toolhead and Temperatures along the top, the Console in the 2 x 2 below them (Objects under it while a print has objects), Live tune and Machine down the right |
| 100 x 28 and larger | two columns |
| 80 x 24 and larger | one panel at a time: a strip under the tabs names the tab's panels, the focused one in brackets, and Tab moves between them |
| smaller | the top bar, the banners, and the footer; a tab of panels says in their place what it needs (`The Dashboard needs at least 80 x 24 (this terminal: 60 x 20).`), and `6` shows the Console, whose log and line work at any size |
| under 20 columns | nothing is drawn; make the window wider |

The top bar keeps the state pill and the STOP chip at every width it is
drawn; under 40 columns the chip is shortened to ` STOP `. A question, a
number being typed or a calibration running is kept through any resize,
a screen too small to show it included.

## The emergency stop

Press Ctrl-\ twice within 1.5 s to send an emergency stop; another key
or a click between the two presses takes the first one back. With the
mouse on, click the STOP chip twice within 1.5 s: the first click only
arms it, the second sends
the stop at once, and each further click within 1.5 s of the one before
sends it again. A click is a press and release of the button on the
chip (moving off the chip before releasing takes it back). A key, a
paste, a click anywhere else, or a resize that moves the chip between
the two clicks takes the first one back, and so does 1.5 s passing. So
a click that only brings the terminal's window to the front never
stops the printer. The keys and the chip count apart: one Ctrl-\ and
one click send nothing.

While the stop is armed the chip itself says so, in the same cells, at
every size: ` ^\ AGAIN? ` after one Ctrl-\, `  AGAIN?   ` after one
click (`AGAIN?` in the short chip), and the top bar says `press Ctrl-\
again to stop` or `click STOP again to stop` beside it where there is
room.

Either way `ks-tui` sends the stop over a connection of its own, so a
busy screen or a command still running does not delay it, and the
Console log says which sent it (`STOP sent (Ctrl-\ twice)` or `STOP
sent (the STOP chip clicked twice)`). If the stop could not be sent, a
red banner, `Couldn't send emergency stop: printer NOT stopped`, says so
for 10 s, and the stop is never sent later: stop the printer at the
machine.

No setting changes the stop. Text pasted into a terminal that marks
pastes (almost every terminal does) is taken as text, never as keys or
clicks. In one that does not, pasted text is read as typed: two Ctrl-\
characters in it stop the machine, as two presses would, and so do two
exact mouse reports of a click on the chip. The same holds for anything
else that writes to the terminal's input (tmux `send-keys`, terminal
automation).

Ctrl-\ is never held back or swallowed by what came before it: a key or
mouse report the terminal starts and never finishes (cut short, or
pasted), half a character, or the rest of a report being thrown away.
Such a report is dropped whole after 0.1 s or 64 bytes, at once when
Ctrl-\ follows it, and the rest of it, if it still comes within 0.1 s
of being dropped, is thrown away too, so it is never typed as keys. A
marked paste that has not reached its end mark 1 s after it began, or
that is longer than 1 MiB, is ignored whole: nothing of it is inserted
or typed, the Console log says `paste too large or too slow: ignored`,
and its rest is thrown away up to its end mark (or until nothing has
come for 0.1 s). Its Enters and keys never act; a Ctrl-\ character in
that rest is a stop press, so such a paste cannot hold back the stop
for longer than 1 s. Mouse motion in that rest is dropped and does not
keep it going: a key 0.1 s after the paste's last byte is read. Esc
followed at once by a paste or a mouse report is the Esc key and then
that paste or report. A `[` or `O` typed within 0.2 s after Esc is
taken as the rest of a key cut after its Esc and thrown away with what
follows it.

Alt-], Alt-_, Alt-^, Alt-Shift-P and Alt-Shift-X are no keys: the
terminal sends them as the start of a control string (the form a
terminal's answers take), so for 0.2 s after one what follows is read
as that string, and the rest of it for at most 0.2 s more; then keys
are read again. A string's escape character always starts afresh: a
paste, a mouse report or a Ctrl-\ in any form right after Alt-] is
itself, never part of the string. Ctrl-\ as its usual single byte
stops in every case.

What is still lost: Ctrl-\ sent as an escape sequence (a terminal in
the kitty keyboard protocol or with xterm's `modifyOtherKeys`) whose
bytes a slow link cuts with a pause of more than 0.1 s (the usual
single byte Ctrl-\ sends is never lost); a key or report whose rest
comes more than 0.1 s after its previous byte, or runs on for more than
64 bytes after it was cut, and the rest of a control string that comes
more than 0.2 s after the string was dropped (such a rest is read as
typed; a paste start or a mouse report whose bytes trickle in less
than 0.1 s apart is still a paste or a report); and 8-bit control
bytes, which no terminal sends by default. In xterm with its default
Meta setting Alt-Ctrl-\ arrives as the character U+009C, not
as Ctrl-\, and does not stop.

A key with modifiers `ks-tui` has no use for does nothing: Ctrl-Up is
not Up, so it never jogs (Shift-Up and Shift-Down scroll the log,
Ctrl-Left and Ctrl-Right move by a word in a line being edited).

## The mouse

The mouse is on unless `--no-mouse` or the settings file turns it off. A
click picks a tab and focuses a panel (also by its name in the 80 x 24
strip); two clicks within 0.4 s zoom it, as `z`. In the footer, the keys
that change only the view can be clicked: Tab, `z`, Esc, `/`, `?`,
`6` on a tab too small for its panels, and Enter on the Console tab
when its line does not have the keyboard; a click on a key that acts on
the printer does nothing (press the key), and one on a dimmed key says
why it is off. The wheel scrolls the Console log, three lines a step. A
terminal that reports the mouse only in the old X10 form (no SGR
reports) gets no mouse: its reports are dropped.

A click never presses a key that acts on the printer and never answers
a question: with a question open, a click anywhere withdraws it. A
click acts on what was on the screen when it was made; if the screen
changed under the pointer before the click was read (another tab, the
focus moved), it is dropped with a note.

While the mouse is on, the terminal's own text selection needs a
modifier: Shift and drag in most terminals (xterm, GNOME Terminal,
Konsole, Windows Terminal, kitty, Alacritty, foot), Option and drag in
iTerm2 and Terminal.app; inside tmux with its mouse on, Shift selects
in the outer terminal. With `--no-mouse` the terminal keeps every click
and the wheel, and no mouse report does anything in `ks-tui`: a click
between two Ctrl-\ presses does not take the first one back either.
When `ks-tui` ends on `q`, an error, a crash, SIGTERM or SIGHUP, the
mouse, pastes and the screen are given back to the terminal; after
`kill -9` they are not, and `reset` puts the terminal right.

## Colours and characters

`ks-tui` uses the web interface's colours: dark (the default) or light
(`--theme light`), with the accent `--accent blue`, `violet`, `teal`,
`magenta` or `slate` for the focus and the active tab (never for a
state, a heater or the stop). How many colours it sends follows the
terminal:

| depth | when (`--colour auto`) | what is drawn |
|---|---|---|
| `truecolor` | `COLORTERM` is `truecolor` or `24bit` | the palette as it is |
| `256` | else `TERM` ends in `256color` | the nearest of the terminal's 240 fixed colours, text kept readable |
| `16` | any other `TERM` | the terminal's named colours |
| `none` | `NO_COLOR` is set and not empty, or `TERM=dumb` | no colour: bold, dim and reverse video; the STOP chip and the HALTED label in reverse |

`--colour` sets the depth and wins over `NO_COLOR`. Every state shown in
colour is also said in text or by a mark (`● printing`, `HALTED`, `off:
…`), so nothing depends on the colour alone. Text reads at 4.5:1 or
more against its background in both themes, in 24-bit and in 256
colours: a palette colour that would read at less where it is drawn is
darkened or lightened just enough. In 16 colours the terminal's own
palette decides; two lines of one chart that get the same named colour
are drawn with different marks (dots, bars, blocks), and the HALTED
banner's row keeps the terminal's background so that its red `HALTED`
label stands out.

`--ascii` draws plain ASCII in place of box lines, blocks, braille dots
and symbols (borders in `+-|`, bars in `#`, charts in letters, the heat
map one sample per cell), for fonts and terminals without them.

## Graphics

In a terminal that can draw pictures, three things are drawn in true
pixels instead of character cells: the bed mesh's heat map (smooth
colour, the picked point outlined), and the zoomed Temperatures chart
and the zoomed resonance plot of Input shaper (lines in pixels).
Labels, axes and numbers stay text, and the picture shows nothing the
cell form does not. Three picture protocols are used: Sixel (xterm
started with `-ti vt340`, foot, WezTerm, mlterm, Windows Terminal 1.22
and later), the kitty graphics protocol (kitty, Ghostty, WezTerm) and
iTerm2's inline images (iTerm2, WezTerm).

`--graphics` (or `graphics` in the settings file) picks:

| value | what happens |
|---|---|
| `auto` (default) | `ks-tui` asks the terminal once at start which protocol it has and uses it; inside tmux or GNU screen, and when `TERM` is unset, `dumb`, `linux` (the Linux console) or a VT100, VT220 or VT52 type, it draws cells and asks nothing |
| `on` | asks the terminal everywhere, inside tmux and screen too |
| `off` | cells only; nothing is asked |
| `sixel`, `kitty`, `iterm2` | that protocol without asking which (only the cell size is asked) |

With `NO_COLOR` or `--colour none` everything is cells. The Console log
says what was decided (`graphics: sixel (cell 10x20 px)`, or `graphics:
cells (...)` and why). The question takes no time from you: cells are
drawn until the terminal answers, at most 0.5 s; a terminal that never
answers gets cells. The terminal's answers are never read as keys and
never touch the stop. A terminal that does not understand the questions
may show a few stray characters at start (`[c`, `[16t`, `[>q` or
similar): a terminal emulator whose `TERM` says it is an xterm but that
is not, or a serial console. `--graphics off` (or `graphics "off"` in the
settings file) asks nothing.

The cell size in pixels comes from the kernel's window size when the
terminal reports it there (read again on every resize, so a font size
change is followed), else from the terminal's answer, else 10 x 20 for
a protocol forced with `sixel`, `kitty` or `iterm2`; any value outside 4
to 64 pixels a side is taken as 4 or 64. A picture never covers more
than its panel's area (a Sixel one leaves the area's last row in cells:
a terminal may scroll after a Sixel picture that ends on it). Sixel
pictures use at most as many colours as the terminal says it has (16
when it does not say), each other colour drawn as the nearest one kept.

The mesh picture is shaded between the measured points (each point a
small mark, the picked one outlined); a point with no measurement is
drawn in the fault colour and nothing is shaded across it. The zoomed
Temperatures chart's picture marks, on its left and bottom edges, the
heights of the Y labels and the two ends of the time axis; its lines
begin where its history begins (a chart shorter than its window is
empty on the left).

A picture is never drawn over the top bar, the STOP chip, a banner, the
footer, the key reference or the console line; it goes away with its
panel, a tab change, a zoom, a resize, and when `ks-tui` leaves. A stale
panel (no live state) is drawn in cells, dimmed. A changing chart's
picture is drawn again at most once a second. A picture larger than
1.5 million pixels (Sixel) or 1 MiB stays cells. Pictures are written
without waiting on the terminal: if the terminal has not taken a
frame's pictures within 0.5 s in all (a slow ssh link, a terminal that
stopped reading), `ks-tui` turns graphics off for the run, says so in
the log, and ends the picture cut short before anything else is
written. Text frames are still written as before and wait while the
terminal takes nothing; the screen then stands still. The stop never
waits for a frame: it is read and sent by its own threads on its own
connection. SIGTERM and SIGHUP end `ks-tui` within 1 s even when the
terminal takes nothing. The terminal is then put back only as far as it
takes the bytes, so after such a forced exit the mouse, pastes and the
alternate screen may stay on until `reset` is run.

tmux 3.4 and later can pass Sixel pictures through when built with
Sixel support: `--graphics sixel` uses it. The kitty and iTerm2
protocols are wrapped in tmux's passthrough, which works only with
`set -g allow-passthrough on` in tmux (ks-tui never changes tmux's
settings) and is known to misplace pictures.

## The settings file

`ks-tui` reads `$XDG_CONFIG_HOME/kiseki/tui.kdl`, or
`~/.config/kiseki/tui.kdl` when `XDG_CONFIG_HOME` is not set, or the
file `--settings FILE` names. It never writes it. No file at the
default place is not an error; a `--settings FILE` that is not there
is a problem like the ones below. Only a regular file of at most 64 KiB
is read: a directory, a FIFO, a device or a larger file is refused with
what it is (the defaults are used, and `ks-tui` starts without waiting
on it). Every entry is optional:

```kdl
theme "light"          // dark | light
accent "teal"          // blue | violet | teal | magenta | slate
colour "auto"          // auto | truecolor | 256 | 16 | none
ascii #false           // plain ASCII in place of drawing characters
mouse #true            // #false: as --no-mouse
graphics "auto"        // auto | on | off | sixel | kitty | iterm2
tab "dashboard"        // the tab shown first
monitor-window 120     // the Monitor tab's window in seconds: 10 30 60 120 300 1800
```

A flag on the command line wins over the file, and `NO_COLOR` wins over
the file's `colour`. An entry that is not known, or a value that is not
one of these, is left out: `ks-tui` still starts, uses the rest, and
says in a banner and the Console log which file, line and entry (the
first 20 problems, then how many more). `ks-tui
--check-settings` prints the settings in force, where each comes from
(flag, file, `NO_COLOR`, detected, default) and the file's problems, and
exits 1 when there are any. No entry can change the emergency stop.

## Calibrating

The Calibrate tab (`4`) shows one tool at a time over the whole tab. The
strip under the tabs names the tools: Heaters, Eddy probe, Load cell, Bed
mesh and Input shaper. Tab and Shift-Tab (or a click on a name) go from
one to the next. Eddy probe and Load cell are listed only when the config
has one. The tab opens on the tool in which something runs or is open,
else on the one you had last; after that only you change it.

Every tool goes in steps. Its first rows name the steps done and the
step you are at (`Step 2 of 5: Start`), read from the printer's state, so
a restart of `ks-tui` goes on where the printer is. `h` homes what the
step needs, in every tool; its label says which axes. Results are written
to the [saved data](03d-your-own-printers-file.md#saved-data) and are in
force at once; there is nothing to paste. A bed mesh is the exception: it
is held until it is cleared or the daemon stops.

| tool | keys |
|---|---|
| Heaters | `↑↓` heater, `p` method (Model or PID), `f` fan (Model only), `t` target and start, `g` the other PID gains, `s` the standard ones (while none are saved) |
| Eddy probe | `h` home, `e` start, `↓` `↑` nozzle down and up, `←→` size of the step, `s` set Z = 0 here, `d` end the session; with a `tap` block also `t` home Z by tap, `m` measure the sensitivity, `a` use it, `o` save the Z offset |
| Load cell | `v` read it, `h` home, `m` measure the delay |
| Bed mesh | `h` home, `l` level Z, `m` measure, arrows a point, `b` the table of points or the map, `c` clear |
| Input shaper | `←→` axis, `h` home, `k` check, `r` measure, `↑↓` shaper, `a` apply |
| all, while it runs | `x` or Ctrl-C abort |

**Heaters.** Pick the heater and the method. *Model* holds more closely,
knows the fan and notices a sensor that reads wrong; it is best for a
hotend, and starts with the heater cold and steady. With `f` you name a
fan that blows on the heater. *PID* is the control most firmware uses and
may start warm; its first swing goes a few degrees past the target, so
leave that much room below the heater's limit. After the run the tool
shows the result and the file it is saved in, also after a restart of
`ks-tui`. PID gives two sets of gains: the standard one is saved, and `g`
saves the more aggressive one in its place (it recovers sooner and
overshoots more), or the standard one again. The heater must be off for
that. If the result could not be saved, the tool says why and shows the
line for the config; `s` and `g` save the standard or the more aggressive
gains once the file can be written.

**Eddy probe.** Heat the bed to the temperature you print at, home X and
Y with `h`, and start with `e`. Put a sheet of paper under the nozzle and
lower it with `↓`, by the step picked with `←→`: 0.01, 0.05, 0.10, 0.25
or 1.00 mm. One press is one step. At 0.01 and 0.05 mm you can tap about
twice a second. After 0.25 mm the tool wants a pause of one second, so a
key held down never lowers the nozzle further than that. At the larger
steps a held key moves once; wait a second between presses. When the
paper just drags, `s` takes this height as Z = 0 and the calibration
moves run. Then `h` homes Z with the result.

For a probe with a `tap` block the tool also shows the result of the last
homing by tap, the correction, the last probed point and the tap's settings.
`t` homes Z by tap and `m` measures the sensitivity, for about two minutes.
Both press the nozzle on the bed, so clean both first. `a` saves the
sensitivity that `m` recommended, and `o` adds the live Z offset to the tap's
`adjust`, saves it and sets the live offset to 0. All four ask first, and none
works while a job prints or is paused. See
[Homing Z by tap](13a-eddy-probe.md#homing-z-by-tap).

> **Warning:** Nothing stops the nozzle at the bed while you lower it.
> Use the small steps as soon as it is close.

**Load cell.** `v` reads the load cell for 10 s without moving anything;
the last two readings stay on the screen, so you can press the nozzle up
and compare. Then home, and `m` measures the delay. The nozzle touches
the bed several times: it must be cold and clean. Z must be homed again
after it. [Load cell](13b-load-cell.md) explains the numbers.

**Bed mesh.** Home, level Z if the printer has `z-tilt` or
`quad-gantry-level` (you can skip it), and measure. `l` runs the command
of the one it has, `Z_TILT_ADJUST` or `QUAD_GANTRY_LEVEL`. The map shows
with its figures beside it.

**Input shaper.** Each axis has its own result, and `←→` changes the
axis. Put the toolhead in the middle of the bed and clear of it before
you measure. `a` applies the shaper picked.

## What the config can do

The Calibrate tab offers only what the printer's config allows. The
daemon reports it (`capabilities`) and the keys follow it: when the
config has no `bed-mesh`, or no probe to measure with, `m` (measure) is
dimmed with the daemon's reason, `l` (level Z) likewise without `z-tilt`
or `quad-gantry-level`, `e` (start) of the Eddy probe tool when the
config cannot calibrate it, and `k` (check) and `r` (measure) of Input
shaper when no accelerometer measures the axis shown (the arrows switch
the axis, so one axis can be offered and the other not). The reason is
the one the daemon would refuse with. Against a daemon that does not
report capabilities, or while its config does not load, every key is
offered as before and the daemon refuses what it cannot do.

## Stopping a calibration

The Calibrate tab (`4`) runs one long operation at a time: a heater
calibration, the eddy probe's calibration moves, homing Z by tap, measuring
the tap's sensitivity, a load cell measurement,
a bed mesh measure, Z levelling or a resonance measure. While it runs, `x`
in its tool or Ctrl-C from any tab and tool aborts it, even with help, a
field or a question open (a console line that is running keeps Ctrl-C for
itself). Changing the tool or the tab stops nothing: the strip marks the
tool with `▶`, and a line under the tabs names what runs and its abort.
An eddy probe calibration that is open and waits for you is marked `●`.
Aborting a bed mesh measure, Z levelling, a homing by tap, the tap's
sensitivity measurement or the load cell's delay measurement halts the machine, as `ks abort` does: the key's
label says so beforehand, and afterwards you recover and home again.
After a tap was stopped, the nozzle may still press on the bed: home all axes,
which lifts it first. Homing X or Y alone does not lift it, nor does a Z `hop`
of 0: then raise Z first (`FORCE_MOVE Z=2`).
One abort goes out per operation: once the daemon has answered it,
Ctrl-C and `x` say "abort sent and answered" and send nothing more, and
holding the key never aborts what runs next. An operation another
client started (the web page, `ks`) is shown while it runs; Ctrl-C asks
before aborting it, and when it stops the tool says it ended, its
result not known here.

`q` while a calibration of yours runs asks first: quitting leaves it
running on the printer, with no screen watching it. A heater
calibration keeps its heater on, a mesh measure or Z levelling keeps the
toolhead moving, a resonance measure keeps it shaking. Abort it first
with Ctrl-C, or end it later with `ks abort`.

If the connection to the daemon drops while your calibration runs, the
panel says "connection lost during …: it may still be running on the
printer". Once `ks-tui` is connected again it shows the calibration
running, or ended when the daemon runs nothing. Its abort then asks
first, since what runs may by then be another client's.

## The Monitor tab

The Monitor tab (`5`) shows the daemon's monitor feed (the stream the
web Monitor page and `ks monitor` read, [Monitor](../monitor.md)) as six
panels: Queue health (queued motion per device against the
guarantee), Toolhead speed, Segment queues (each motor's queue on one
device), Heaters, Links and clocks (round trips, clock drift, the
host's timing) and Events. `z` zooms the focused panel to a larger
chart or table. The tab only shows: no key on it sends anything to the
printer.

Its keys: Space pauses and resumes the display (data keeps arriving);
`[` and `]` narrow and widen the window, 10 s to 30 min (60 s at
first, or the settings file's `monitor-window`); Left and Right move a
cursor that reads every panel at one moment (moving it pauses); Up and
Down pick the device in Segment queues and Links and clocks; PgUp and
PgDn scroll Events.

The feed comes over the daemon's TCP port, not the Unix socket, on a
connection of its own opened the first time the tab is shown. By
default it is the `--http` address (the port the Files tab uploads to,
`127.0.0.1:8780` unless given); `--monitor-url HOST:PORT` points it
elsewhere, `--monitor-url none` turns it off. The token or password of
`--token-file` or `KISEKI_TOKEN` is sent with it; with neither, the
default password is sent, as `ks monitor` does. Either goes to the host
`--monitor-url` names in clear: the feed has no TLS, so point it at
another computer only over a network you trust, or through an SSH
tunnel. The tab strip names the feed's address, and says when a token
or password goes to another computer in clear. `ks tui --token` hands
the token to `ks-tui` in its environment, not on its command line,
where the process list would show it.

When the feed is not the printer in the top bar (`--monitor-url` names
another daemon, or the feed's printer has another name), every panel
says so first: `feed: ADDRESS: not the printer in the top bar; the stop
acts on PRINTER`. A recording played by `ks-printer replay` is said as
`a recording, not live`. The emergency stop always acts on the printer
in the top bar, never on the feed's.

The data reads live while new data came in the last 2 s. Older data is
dimmed and each panel says `STALE: no data for …` with the reason (the
daemon gone, the connection refused, the feed silent); the tab connects
again by itself, waiting 1 s, then longer, up to 30 s. A refused token
is said with what to pass, and asked again only after 30 s. A value
that cannot be right (not a number, or far out of range) is counted and
said, never drawn.

After a reconnect the tab keeps its history only when the feed's
records continue it. Otherwise (the daemon restarted, or the feed is
another run) Events says `feed reconnected: …, so the history held was
cleared`, and a pause is released. The tab holds at most about 42 MiB
of the feed, however much the feed sends.

`ks monitor` on a terminal starts `ks-tui` on this tab; `ks monitor
--plain` prints one summary line a second instead, and `--record FILE`
records the feed.

## Options

| option | does |
|---|---|
| `--socket SOCK` | the daemon's Unix socket (default `$XDG_RUNTIME_DIR/kiseki.sock`) |
| `--tab NAME` | the tab shown first |
| `--theme dark\|light`, `--accent NAME` | the colours |
| `--colour auto\|truecolor\|256\|16\|none` | how many colours |
| `--ascii` | ASCII in place of drawing characters |
| `--no-mouse` | leave the mouse to the terminal |
| `--graphics auto\|on\|off\|sixel\|kitty\|iterm2` | pictures for the mesh and the zoomed charts ("Graphics") |
| `--settings FILE`, `--check-settings` | the settings file; print the settings in force |
| `--http ADDR:PORT` | the daemon's TCP port for uploads (and the default Monitor feed) |
| `--monitor-url HOST:PORT\|none` | the Monitor feed |
| `--token-file FILE`, `--token TOKEN` | the API token or password for uploads and the feed |
