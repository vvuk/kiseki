# kiseki-gui: `ks-gui`

`ks-gui` is the touchscreen front end: it draws on a Linux framebuffer
(`/dev/fbN`) with no X11 or Wayland. The design is
`docs/proposals/gui-proposal.md`.

## Licence

The files of this crate are under the Mozilla Public License 2.0, as the
rest of Kiseki.

`ks-gui` is built with [Slint](https://slint.dev), which it uses under
the GNU General Public License version 3. The `ks-gui` binary is
therefore distributed under GPL-3.0. No other Kiseki crate depends on
this one or on Slint, so every other binary keeps the MPL-2.0 alone.

The font is Inter (`fonts/`), under the SIL Open Font License 1.1
(`fonts/OFL.txt`). `fonts/prepare-fonts.py` makes the three files built
into the binary from the Inter 4.1 release: the Regular, Medium and
SemiBold weights, with the tabular figures as the default digits and
only the characters the screens show.

## Running it

```text
ks-gui --fixture FILE                        # on /dev/fb0
ks-gui --fixture FILE --fb /dev/fb1
ks-gui --fixture FILE --preview 127.0.0.1:8090 [--size 320x240] [--format rgb565]
```

It draws Home from a state document (a JSON file such as
`crates/kiseki-tui/tests/fixtures/printing.json`). It does not yet
connect to the daemon. With `--preview` it serves the screen on a
loopback address: open the address in a browser, and mouse presses on
the picture are touches (sent as `POST /touch` with the header
`X-Ks-Touch: 1`; a request with another `Host` or `Origin` is refused, so
no web page can press or read the screen).

`--fb` reads the size from `/sys/class/graphics/fbN/`. A display left
panned (`pan` not `0,0`) is refused; if sysfs names no visible size the
virtual size is drawn, with a warning. A double-buffered device is drawn
at its visible size, from the first line.

## Layout of the crate

| path | contents |
|---|---|
| `ui/` | the screens in Slint's language: `palette.slint` (colours), `components.slint` (our own components), `model.slint` (what the screens show), `home.slint`, `app.slint` (the window and its shells) |
| `src/platform.rs` | the Slint platform: one software-rendered window, time from `kiseki-time`, the loop |
| `src/frame.rs` | the frame in RGB565 or XRGB8888 |
| `src/backend.rs`, `src/fbdev.rs`, `src/preview.rs` | the back ends: memory (tests), framebuffer, preview |
| `src/model.rs` | a state document turned into the screens' text |
| `src/palette.rs` | the web theme's palettes, Graphite and Paper |
| `tests/home.rs` | golden images of Home (`KISEKI_UPDATE_SNAPSHOTS=1` rewrites them) |
| `examples/measure.rs` | frame times |
