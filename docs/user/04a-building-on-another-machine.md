# 4a. Building on another machine

A printer's computer that is too small to build firmware gets its images
from a desktop. The printer keeps its config, the desktop builds, and the
images come back to the printer, where you [flash](05-flashing.md) them as
usual.

The desktop runs Linux or macOS and needs the same Kiseki release as the
printer, installed with Rust. The release's tag is the `id` line of
`~/kiseki/RELEASE` on the printer:

```sh
curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | KISEKI_VERSION=<tag> KISEKI_RUST=yes bash
```

There are three ways to carry the images:

| way | use it when |
|---|---|
| [a remote builder](#a-remote-builder) | both computers are on one network |
| [the web interface or the daemon](#through-the-daemon) | the daemon runs, and you want a login on it |
| [by hand](#by-hand) | the computers cannot reach each other |

The printer checks every image it receives, prints `stored:` or `refused:`
with the reason for each, and flashes nothing by itself.

## A remote builder

Run these in either order:

```sh
ks-fw build --use-remote-builder                # on the printer
ks-fw remote-builder --printer <printer-host>   # on the desktop
```

The printer waits on port 8781 and prints the exact command for the desktop.
When the images have arrived, it stores them and exits. The desktop keeps
waiting for more builds until you press Ctrl-C.

There is no login, so use this only on a network you trust. Anyone who can
reach the port while the printer waits can read what the build needs, which
does not include your config, and send images.

`--listen-port N` on the printer, and `--printer HOST:PORT` on the desktop,
choose another port.

## Through the daemon

With the printer's daemon running, one command on the desktop does
everything:

```sh
read -rs KISEKI_TOKEN && export KISEKI_TOKEN    # the password or a token, not shown
ks-fw build --printer http://<printer-host>
```

The port is 8780 unless you add another. If the daemon listens only on its
own computer, forward the port with `ssh -L 8780:localhost:8780
<printer-host>` and give `--printer http://localhost:8780`.

In the web interface, the **Firmware** tab of
[Setup](07-web-interface.md#firmware) has the same two steps as buttons.
**Download build request (zip)** saves a file, which you build on the
desktop with `ks-fw build req.zip --out images.zip`. **Upload images (zip)**
sends the result back.

Both need a daemon run from a release package.

## By hand

```sh
ks-fw build-request --out req.zip               # on the printer
ks-fw build req.zip --out images.zip            # on the desktop
ks-fw import images.zip                         # on the printer
```

`--device NAME` limits the request to one board.

## When it is refused

| message about | cause and remedy |
|---|---|
| another firmware source | The two computers have different releases. Install the printer's release on the desktop. |
| an image that was refused | The images were built for another release. Make a new request. |
| `401` | The password or token is missing or wrong ([Access](06-running-kiseki.md#access)). |
| an image that does not match, when you flash | The config changed after the request. Make a new one. |
