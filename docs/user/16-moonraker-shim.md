# 16. Fluidd and Mainsail

Kiseki has its own web interface, served by `ks-printer` itself
([The web interface](07-web-interface.md)). If you would rather use one
of the web front ends written for Klipper, Fluidd or Mainsail,
`ks-moonraker` lets you. It serves a Moonraker-compatible API in front of
the Kiseki daemon, and translates each request into the daemon's own.

`ks-moonraker` has not yet been tried with a real Fluidd or Mainsail. It
answers the requests these front ends are known to send, but pages may
be blank or wrong in ways that only a real browser session will show. If
you need a web interface you can rely on, use Kiseki's own. If you try
`ks-moonraker`, read [Limits](#limits) first.

## Running it

`ks-moonraker` runs on the same machine as `ks-printer`, as a client of
the running daemon. Start the daemon as usual, then:

```sh
ks-moonraker                       # serves http://127.0.0.1:7125
```

| option | effect |
|---|---|
| `--listen ADDR[:PORT]` | Where to serve. Default `127.0.0.1:7125`. A bare address such as `0.0.0.0` uses port 7125. |
| `--socket PATH` | The daemon's Unix socket. Default `$XDG_RUNTIME_DIR/kiseki.sock`; required when `XDG_RUNTIME_DIR` is not set. |
| `--daemon-http ADDR:PORT` | The daemon's HTTP port, which uploads go through. Default `127.0.0.1:8780`. |
| `--daemon-token TOKEN\|PASSWORD` | The daemon's API token or password. Default: the environment variable `KISEKI_TOKEN`, else the default password `kiseki`. An empty value sends none. A password is hashed before it is sent. |
| `--trusted CIDR` | A client address or range allowed to use the API, such as `192.168.1.0/24`. Repeatable. |
| `--cors ORIGIN` | A browser origin allowed to use the API. Repeatable. |
| `--disable-web-auth` | Turn off both the `--trusted` check and the origin check; see below. |
| `--static DIR` | Serve a front-end build from `DIR` on the same port. |
| `--data DIR` | `ks-moonraker`'s own data: the front end's settings, file details and previews, print history and camera list. Default `$XDG_DATA_HOME/kiseki-moonraker/<printer>`. |

A usage error exits with 64.

## Who may connect

`ks-moonraker` has no password and no API key of its own. Two checks
decide who may use it: where a request comes from, and, for a request
from a browser, which page sent it.

**The address.** A client on the same machine (loopback) is always
served. To reach the printer from another machine, you must both listen
off loopback and say who may connect:

```sh
ks-moonraker --listen 0.0.0.0 --trusted 192.168.1.0/24
```

Without a `--trusted` range, `ks-moonraker` refuses to start on an
address that is not loopback. A client outside the trusted ranges gets
HTTP 401. Anything inside them can move the printer without a login:
unlike the daemon's own port, `ks-moonraker` asks for no password or
token ([Access](06-running-kiseki.md#access)).

**The page.** A web page from another site, open in a browser on your
network, could otherwise send requests to the printer. So `ks-moonraker`
refuses a request that the browser marks as coming from a page it did
not serve itself, unless that page's origin is in the `--cors` list. It
also refuses a request the browser marks as coming from another site
even when it carries no origin, which is what an `<img>` tag on a
stranger's page looks like. And every endpoint that changes something
(running G-code, starting or stopping a print, the emergency stop, a
restart) answers only `POST`.

Programs such as `curl` send no origin and no site mark, and reads still
answer an ordinary `GET`, so `curl http://127.0.0.1:7125/printer/info`
and scripts work without any of this. The front ends drive the printer
over a WebSocket and are not affected by the `POST` rule.

In `--cors`, `'*.example.com'` matches that domain and its subdomains,
and `'*'` turns the origin check off.

**Turning the checks off.** `--disable-web-auth` serves every address
without a `--trusted` range, and lets a page from any origin use the API.
It does not change where `ks-moonraker` listens; add `--listen 0.0.0.0`
to open the port. `ks-moonraker` prints a warning at start.

> **Warning:** with `--disable-web-auth`, anyone who can reach the port,
> and any page of any site opened in a browser on that network, controls
> the printer. Use it only on a network where every device and every
> browser is trusted.

**Reverse proxies.** Do not put a reverse proxy such as nginx or Caddy in
front of `ks-moonraker`. Only the address the connection comes from
decides who is asking. `X-Forwarded-For` is ignored, because a client can
write anything in it. Behind a proxy every request therefore seems to
come from `127.0.0.1`, and is trusted whatever `--trusted` says. If you
want a proxy, have `ks-moonraker` listen on an address that only the
proxy can reach, and put a password in the proxy.

## Serving a front end

Install Fluidd or Mainsail as their own projects describe. Kiseki ships
neither, and nothing in Kiseki is derived from them. There are two ways
to serve one.

**From `ks-moonraker`.** Run `ks-moonraker --static /path/to/fluidd` and
open `http://<printer-ip>:7125`, or `http://localhost:7125` on the
printer itself. The front end and the API are then on the same port, so
there is no web server to set up and no `--cors` to give.

There is one exception. If you reach the printer by a name, such as
`http://printer.local:7125`, add `--cors http://printer.local:7125`.
`ks-moonraker` recognises its own page by the address the browser
connected to, and cannot know a name. The daemon's own pages do not
have this problem where they need a login, since they then accept every
origin; a daemon on loopback without a login needs `--allow-origin` for
a name, for the same reason.

**From your own web server.** Serve the front end wherever you like, and
tell `ks-moonraker` the origin it is served from, for example
`--cors http://printer.local:8080`. In the front end, set the printer's
address to that of `ks-moonraker`, such as `printer.local:7125`.

## What works

These parts of the front ends are served:

* the dashboard and the console;
* the temperature graph, which keeps the last twenty minutes so that it
  is not empty when the page opens;
* the file list, with upload, download and delete;
* starting, pausing, resuming and cancelling a print;
* the emergency stop;
* homing, jogging, and the fan and heater controls;
* the front end's own settings, which `ks-moonraker` stores in its data
  directory.

**File details and previews.** Each file's slicer figures and preview
image are read from the G-code itself: the slicer and its version, the
estimated time, the layer height and count, the object height, the
filament length, weight and type, the nozzle diameter and the first
layer's temperatures. `ks-moonraker` reads the first megabyte and the
last 128 KiB of a file when it is uploaded, or when it first sees it,
and keeps what it found in its data directory.

Files from PrusaSlicer, SuperSlicer, OrcaSlicer, BambuStudio and Cura
are understood. Another slicer's file gives whatever of these its
comments say, and a file with no slicer comments shows only its name,
size and date. A preview in a format that would need decoding (QOI) is
skipped.

**Print history.** `ks-moonraker` keeps its own history. It watches the
daemon's prints and records each with its file, its times and the
file's details, so the history page, its totals and each file's "last
printed" are filled in. A print that ran while `ks-moonraker` was not
running is missing, and one it was stopped in the middle of is recorded
as `interrupted`. The entry of the running print cannot be deleted until
the print ends.

**The printer's settings**, as a front end reads them, are built from
what the daemon publishes: the heaters and the highest target each
accepts, the axis limits, the nozzle and filament diameters, the fans
and the heater each follows, the LEDs, the probe, the input shapers in
force, the bed mesh once one has been measured, and the config's macros
with their descriptions. The front end's macro buttons and its `HELP`
list show those macros and the translated commands below. Kiseki's own
G-code is not in that list; it is in
[Supported G-code](11-supported-gcode.md).

**The configuration page** shows the `.kdl` file the daemon loaded and
the files it includes, to read and download. They cannot be edited
there: Kiseki has no `SAVE_CONFIG`, and the daemon writes only its saved
calibration results (`<printer>.saved-data.kdl`), which the page does
not list. Edit the config on the printer's host and press the front
end's restart button, which reloads the config.

**Excluding an object** works. The objects a sliced file labels, their
outlines and which of them are excluded are all reported, and the front
end's "cancel object" excludes one. Klipper's `RESET=` and `CURRENT=`
forms are refused, because Kiseki cannot put an excluded object back
and needs the object named
([Supported G-code](11-supported-gcode.md#object-labels-and-excluding-an-object)).

**The bed mesh** is shown as one profile called `default`, because
Kiseki holds one mesh and keeps no named profiles. Measuring it
(`BED_MESH_CALIBRATE` or `G29`) and dropping it (`BED_MESH_CLEAR`) work.
`BED_MESH_PROFILE LOAD=default` is accepted and does nothing. Saving,
removing or loading any other profile is refused with a message that
says so.

**Cameras.** The front end's camera list is kept and survives a
restart, but `ks-moonraker` serves no video itself. The stream must come
from something else on the host, such as a webcam streamer or the
camera's own web server; put its URL in the camera settings. The camera
test button is refused, because `ks-moonraker` does not fetch URLs that
a client gives it.

**The system panel** shows the host's CPU and its temperature, memory,
uptime, network traffic per interface and Linux distribution, and the
printer's boards, each as one "MCU".

### Translated commands

The front ends send some Klipper commands that are not G-code in Kiseki.
`ks-moonraker` turns them into the daemon's own calls. Every other line
goes to the daemon as Kiseki G-code.

| command | what happens |
|---|---|
| `PAUSE`, `RESUME`, `CANCEL_PRINT` | pauses, resumes or cancels the print |
| `SDCARD_PRINT_FILE FILENAME=<file>` | starts printing the file |
| `M112` | the emergency stop |
| `RESTART` | reloads the printer config |
| `FIRMWARE_RESTART` | clears a fault and brings the session up again |
| `EXCLUDE_OBJECT NAME=<name>` | excludes the object |
| `SDCARD_RESET_FILE`, `CLEAR_PAUSE` | nothing; answered `ok` |
| `G28` | enables the motors first if they are released, then homes |

Kiseki's `G28` itself turns released motors on before it homes, so the
shim's own enable is redundant, and the daemon's rule applies to every
front end alike. Homing energises
every motor, not only the axes being homed, because Kiseki has no
per-axis enable. And if the homing then fails, the motors stay
energised, because Kiseki does not release idle motors.
Press the front end's "motors off", or send `M84`, before you walk away.

## Limits

* **No job queue.** The queue page is empty. Print one file at a time.
* **No power devices and no update manager.** Those panels are empty or
  missing. Nothing updates itself through the front end.
* **No video.** The camera list is kept; the stream must come from
  elsewhere.
* **One flat folder of G-code**, as in the daemon: no directories, and
  no move, copy or rename. Uploading a file again replaces it.
* **No configuration editor.** The config files can be read and
  downloaded, not changed.
* **The colour picker cannot set a single-colour LED.** It sends `RED=`,
  `GREEN=` and `BLUE=`, and a Kiseki `led` takes only
  `SET_LED LED=<name> BRIGHTNESS=<0..1>`. Send that from the console. A
  `neopixel` strip works.
* **The force-move buttons do not work.** They send Klipper's
  `FORCE_MOVE STEPPER=... DISTANCE=... VELOCITY=...`. Kiseki's
  `FORCE_MOVE` takes `X=`, `Y=`, `Z=` and `SPEED=`; send that form from
  the console.
* **The move panel says "cartesian"** whatever the printer is, because
  the daemon does not publish which kinematics the config uses.
* **Some figures stand still.** Filament used reads 0, in the history
  too, and `M117` messages are not shown, because the daemon does not
  publish them. The layer count does show when the slicer wrote it in
  the file.
* **After an emergency stop** the front end shows the printer as
  "shutdown". Its "firmware restart" button clears the fault and brings
  the session up again.

## Reference

For developers of front ends and scripts. Each endpoint answers over
HTTP at its path, and over the WebSocket under the matching JSON-RPC
method name.

| area | endpoints |
|---|---|
| server | `/server/info`, `/server/config`, `/server/restart` (answered, does nothing), `/server/temperature_store`, `/server/gcode_store`, `/server/connection/identify`, `/server/websocket/id` |
| files | under `/server/files/`: `list`, `roots`, `metadata`, `metascan`, `thumbnails`, `directory`, `move`, `copy`, `zip`, `delete_file`, `upload`; and `/server/files/<root>/<name>` to download |
| database | `/server/database/list`, `/server/database/item` |
| history | under `/server/history/`: `list`, `job`, `totals`, `reset_totals` |
| cameras | under `/server/webcams/`: `list`, `item`, `test` (refused) |
| answered empty | `/server/job_queue/status`, `/server/announcements/list`, `feeds`, `update`, `dismiss`, `/machine/update/status`, `/machine/device_power/devices` |
| machine | `/machine/system_info`, `/machine/proc_stats`, `/access/info` |
| printer | under `/printer/`: `info`, `emergency_stop`, `restart`, `firmware_restart`, `objects/list`, `objects/query`, `objects/subscribe`, `query_endstops/status`, `gcode/script`, `gcode/help`, `print/start`, `print/pause`, `print/resume`, `print/cancel` |

The directory, move, copy and zip endpoints exist so that a front end
comes up; the G-code store stays one flat folder.

| printer object | built from |
|---|---|
| `webhooks`, `print_stats`, `virtual_sdcard`, `display_status`, `idle_timeout` | the daemon's state and the running print |
| `toolhead`, `gcode_move`, `motion_report` | the toolhead, the motion limits, the G-code offset, the speed and flow factors |
| `extruder`, `extruder<n>` | a toolhead's heater, whatever it is called: `extruder` for the toolhead with the lowest tool number (tool 0, or a single toolhead with another `tool=`), `extruder<n>` for tool `n` of the others |
| `heater_bed`, `heater_generic <name>` | the heater named `bed`, and any other heater (a heater named `hotend` that no toolhead names too) |
| `heaters` | the lists of heaters and sensors |
| `temperature_sensor <name>` | a `temperature-sensor` |
| `fan` | the active toolhead's `part-fan`, whatever it is called |
| `heater_fan <name>`, `controller_fan <name>`, `fan_generic <name>` | a fan tied to a heater or the cooling rule, a fan tied to the motors, any other fan |
| `led <name>`, `neopixel <name>` | an `led` or a `neopixel` |
| `mcu`, `mcu <name>` | the printer's boards |
| `probe` | the probe |
| `bed_mesh` | the bed mesh, as the profile `default` |
| `exclude_object` | the print's labelled objects |
| `configfile` | the printer's settings, described above |
| `gcode` | the macros and translated commands, for the help list |
| `system_stats` | the host's load, CPU time and memory |
