# 13. Fluidd and Mainsail (`ks-moonraker`)

Kiseki has its own web pages, served by `ks-printer` itself
([Running Kiseki](06-running-kiseki.md)). If you would rather use a
Klipper front end, `ks-moonraker` serves a Moonraker-compatible API in
front of the daemon, so that Fluidd or Mainsail can drive the printer.

**This is new and unproven.** It has never been tried with a real Fluidd
or Mainsail, on any machine; it is tested only by driving it the way a
front end does, against the simulator. Expect gaps, and read the limits
at the end of this chapter before you rely on it.

## Running it

`ks-moonraker` is a client of a running `ks-printer`, on the same
machine. Start the daemon as usual, then:

```sh
ks-moonraker                       # serves http://127.0.0.1:7125
```

It finds the daemon on `$XDG_RUNTIME_DIR/kiseki.sock` and its HTTP port
on `127.0.0.1:8780` (the daemon listens on every address, port 8780, by
default). The options:

| option | what it does |
|---|---|
| `--listen ADDR[:PORT]` | where to serve (default `127.0.0.1:7125`; a bare IP address such as `0.0.0.0` uses port 7125) |
| `--socket PATH` | the daemon's Unix socket |
| `--daemon-http ADDR:PORT` | the daemon's TCP port, which uploads go through |
| `--daemon-token TOKEN\|PASSWORD` | the daemon's API token or password (default: the environment variable `KISEKI_TOKEN`, else the default password `kiseki`; an empty value sends none; a password is hashed before it is sent) |
| `--trusted CIDR` | a client address or range allowed to use the API (repeatable) |
| `--disable-web-auth` | no `--trusted` check and no origin check, on any address; the listen address is not changed (see below) |
| `--cors ORIGIN` | a browser origin allowed to use the API (repeatable) |
| `--static DIR` | serve a front-end build from `DIR` on the same port |
| `--data DIR` | the shim's own data directory (the front end's settings, the file metadata and previews, the print history) |

Clients on loopback are always served. To reach the printer from another
machine you must both listen off loopback and say who may connect:

```sh
ks-moonraker --listen 0.0.0.0 --trusted 192.168.1.0/24
```

Without a `--trusted` range it refuses to start on a non-loopback
address, rather than answer anyone who can reach the port. There is no
password and no API key: anything inside the trusted ranges can move the
printer, exactly as the daemon's own door works
([Safety and limits](02-safety-and-limits.md)).

`--disable-web-auth` turns both checks off: every address is served
without a `--trusted` range, and a page from any origin may use the API.
It does not change where the shim listens (still `127.0.0.1:7125`); add
`--listen 0.0.0.0` to open the port. Anyone who can reach the port, and
any page of another site opened in a browser on that network, controls
the printer. The shim prints a warning at start. Use it only on a
network where every device and browser is trusted.

**Do not put a reverse proxy in front of it.** Only the address the
connection comes from decides who is asking, and `X-Forwarded-For` is
ignored (a client can write what it likes in it), so behind nginx or
Caddy every request looks like `127.0.0.1` and is trusted, whatever
`--trusted` says. If you want a proxy, give the shim an address only the
proxy can reach and put the password in the proxy.

Because there is no password, the shim is careful about what a *web
page* can make your browser do: an endpoint that changes anything
(running G-code, starting or stopping a print, the emergency stop, a
restart) answers `POST` only, and a request a browser marks as coming
from another site is refused unless that site is in the `--cors` list.
Reads still answer an ordinary `GET`, so `curl http://127.0.0.1:7125/printer/info`
works as it always did. This is stricter than Moonraker; no front end
notices, because they all drive the printer over the WebSocket.

## Pointing a front end at it

Install Fluidd or Mainsail as their own projects describe (Kiseki ships
neither, and nothing in Kiseki is derived from them). Two ways to serve
one:

* **From the shim**: `ks-moonraker --static /path/to/fluidd`, then open
  `http://<printer-ip>:7125` (or `http://localhost:7125` on the printer
  itself). No web server to set up; the front end and the API are on the
  same port, so you need no CORS settings either.

  One exception: if you reach the printer by **name** rather than by
  address — `http://printer.local:7125` — add
  `--cors http://printer.local:7125`. The shim recognises its own page
  by the address the browser connected to, and a name it cannot know
  (the daemon's own pages allow every origin where a login is needed,
  and need `--allow-origin` for a name only on a loopback port without
  one).
* **From your own web server**: serve the front end wherever you like and
  tell `ks-moonraker` which origin it is served from, for example
  `--cors http://printer.local:8080`. In the front end, set the printer's
  address to the shim's (`printer.local:7125`).

A browser page that the shim did not serve itself, and whose origin is
not in the `--cors` list, is refused; so is a request your browser says
came from another site even when it carries no origin at all (that is
what an `<img>` tag on a stranger's page looks like). A program sends
neither, so `curl` and scripts work without any of this.
`--cors '*.example.com'` matches that domain and its subdomains, nothing
else, and `--cors '*'` turns the whole browser check off.

## What works

The dashboard, the temperature graph (the last twenty minutes are kept,
so it is not empty when the page opens), the console, the file list with
upload, download and delete, starting, pausing, resuming and cancelling a
print, the emergency stop, homing and jogging, the fan and heater
controls, and the front end's own settings (they are stored by the shim,
in its data directory).

Each file's **slicer figures and preview image** are read out of the
G-code itself: the slicer and its version, the estimated time, the layer
height and count, the object height, the filament length, weight and
type, the nozzle diameter and the first layer's temperatures. The shim
reads the first megabyte and the last 128 kB of a file when it is
uploaded (or when it first sees it), keeps what it found in its data
directory, and serves the previews from there. PrusaSlicer, SuperSlicer,
OrcaSlicer, BambuStudio and Cura are the ones tested; another slicer
gives whatever of these its comments say, and a file with no slicer
comments shows its name, size and date alone. A preview in a format the
shim cannot pass through (QOI) is skipped rather than shown wrong.

The **print history** is the shim's own: it watches the daemon's job and
records each print with its file, its times and the file's metadata, so
the history page, its totals and the per-file "last printed" are real.
A print the shim was not running for is not in it, and a print it was
stopped in the middle of is recorded as "interrupted". The entry of the print
that is running cannot be deleted from the history page until it ends.

The **printer's settings** as a front end reads them (`configfile`) are
built from what the daemon publishes: the heaters with the highest target
each accepts, the axis limits, the nozzle and filament diameter, the
fans and which heater each follows, the LEDs, the probe, the input
shapers in force, the bed mesh once one has been measured, and the
config's macros with their descriptions. The macros are also what the
front end's macro buttons and its `HELP` list are built from, together
with the handful of Klipper commands the shim translates; Kiseki's own
G-code is in [Supported G-code](08-supported-gcode.md), not in that list.

The **printer config files** are served read-only under the front end's
"configuration" page: the `.kdl` file the daemon loaded and the files it
includes, to look at and to download. **They cannot be edited from the
front end** — Kiseki has no `SAVE_CONFIG`; the daemon writes only its
saved data (calibration results, `<printer>.saved-data.kdl`), which the
page does not list. Edit the file on the printer's host and press the front
end's "restart" (which reloads the config).

**Cancelling one object of a print** works: the objects a sliced file
labels, their outlines and which of them are excluded are all reported,
and the front end's "cancel object" sends `EXCLUDE_OBJECT NAME=...`,
which becomes the daemon's own method. Klipper's "un-cancel" (`RESET=1`)
is refused — Kiseki cannot put an excluded object back.

The **bed mesh** is shown as a profile called `default`, because Kiseki
holds one mesh and keeps no named profiles. Measuring it
(`BED_MESH_CALIBRATE` or `G29`) and dropping it (`BED_MESH_CLEAR`) work;
saving, loading or removing a *profile* is refused with a message saying
so.

**Webcams**: the front end's camera settings are kept by the shim (its
list survives a restart), so the camera panel works as usual — but the
shim serves no video itself. The stream has to come from something else
on the host (a webcam streamer, or the camera's own web server), exactly
as under Moonraker; put its URL in the camera settings. The "test"
button is refused: the shim does not fetch a URL you gave it.

The **system panel** shows real figures: the CPU and its temperature,
memory, the host's uptime, per-interface traffic, the distribution and
the printer's boards (one "MCU" an electronics board).

Klipper commands that Kiseki does not have are translated: `PAUSE`,
`RESUME`, `CANCEL_PRINT`, `M112`, `RESTART`, `FIRMWARE_RESTART` and
`SDCARD_PRINT_FILE` become the daemon's own methods, and a `G28` from a
front end enables the motors first when they are released (Klipper's
does too; Kiseki's own `G28` does not). `SDCARD_RESET_FILE` and
`CLEAR_PAUSE` do nothing and answer "ok".

Two things to know about that `G28`: it energises **every** motor, not
only the axes being homed (Kiseki has no per-axis enable), and if the
home then fails the motors stay energised — Kiseki has no idle release,
so press "motors off" (or send `M84`) if you walk away.

## Limits

* **Not tried with a real front end.** Pages may be blank or wrong in
  ways no test here would catch.
* **No job queue**: that page is empty; print one file at a time.
* **No power devices and no update manager**: those panels are empty or
  missing. Nothing updates itself through the front end.
* **No video**: the camera list is kept, the stream is not served (above).
* **One flat folder of G-code**, as the daemon has: no directories, no
  move, copy or rename. Uploading again replaces a file.
* **No configuration editor**: the config files can be read and
  downloaded but not changed (above).
* **A single-colour LED cannot be set from the front end's colour
  picker**: it sends Klipper's `RED=`/`GREEN=`/`BLUE=`, and a Kiseki
  `led` takes `SET_LED LED=<name> BRIGHTNESS=<0..1>`. A `neopixel`
  strip works. Send the `BRIGHTNESS` form from the console meanwhile.
* **The force-move buttons do not work**: they send Klipper's
  `FORCE_MOVE STEPPER=/DISTANCE=/VELOCITY=`, and Kiseki's `FORCE_MOVE`
  takes `X=`/`Y=`/`Z=`/`SPEED=` (send that form from the console).
* **The move panel says "cartesian"** whatever the printer is: the daemon
  does not publish which kinematics the config chose.
* **Some figures stand still**: speed and extrusion factors read 100 %,
  filament used reads 0 (in the history too), and `M117` messages do not
  show. The daemon does not publish them yet. The layer count does show, when the
  slicer wrote it in the file.
* The emergency stop leaves the printer in what a front end calls
  "shutdown"; its "firmware restart" button clears the fault and brings
  the session up again.
