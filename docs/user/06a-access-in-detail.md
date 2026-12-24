# 6a. Access in detail

This page gives the exact rules for who may connect to the daemon.
[Access](06-running-kiseki.md#access) has what you need to run a printer.

## What needs a login

Every request under `/api/` and `/monitor/` needs the password or a
token: the WebSocket, uploads and the monitor's feed. Only the login
paths and the two paths for slicers, below, are open. Without a login the
daemon answers `401` to everything else: no connection, no state, and no
emergency stop. The files of the web pages hold no printer data and are
served to anyone, so that a browser can show the login form.

While the default password is in force on a port that needs a login, the
daemon warns on its standard error and in the event log, and again
whenever a reload brings the default back:

```text
the default password "kiseki" opens 0.0.0.0:8780: set your own with `machine { password "..." }` in the printer config
```

### Uploads from a slicer

A slicer that sends to OctoPrint uses two paths that need no login, on any
port the daemon listens on: `GET /api/version` and
`POST /api/files/local`. Through them anyone who can reach the port can
upload a print file, replace one that is not being printed, and start a
print. They cannot read files or the printer's state, stop a print, or
send other commands. A web page from another address is refused, unless
you allow it with `--allow-origin`.

No option of the daemon closes these paths, `--require-token` included. To
keep others from them, listen on the printer's computer only
(`--listen 127.0.0.1`). A reverse proxy in front of the daemon must then
refuse both paths, or ask for a login of its own.

## Other web pages

### On a port that needs a login

A web page from any address may connect once it has logged in: the
password or token is all that protects the printer. The browser's login
cookie is `SameSite=Strict`, so a page of another site cannot use a
login your browser already has. It can still log in by itself if it
knows the password. A malicious site opened in a browser on your network
can reach the printer through that browser, by a trick called *DNS
rebinding*, and with the default password `kiseki` it can control the
printer. Set your own password.

The cookie does not tell ports apart either. Another web service on the
printer's computer, such as `http://<printer>:8000`, counts as the same
site, and a page it serves can use the login of a browser that has one.
If the printer's computer serves web pages you do not trust, restrict
the daemon with `--allow-origin ORIGIN`, which you can repeat. Only those
origins and the printer's own addresses may connect then, login or not.

### On a loopback port without a login

Without a login, only the web origin a page needs to reach the printer
protects it: a page may connect only if it was loaded from the address
and port the browser used to reach the daemon, such as
`http://127.0.0.1:8780`. `localhost`, `127.0.0.1` and `[::1]` all count.
Any other page needs its origin named with `--allow-origin`, such as the
web interface's development server, `http://localhost:5173`. Without
this rule, any web page open in a browser on the same computer could
drive the printer through the loopback port.

For a printer on a network you do not trust, keep the daemon on its own
computer and reach it through ssh, or through a TLS reverse proxy on the
printer's computer with `--require-token`. The proxy must also protect the
[paths for slicers](#uploads-from-a-slicer), which the daemon leaves open.

## Logging in from a program

An HTTP client sends `Authorization: Bearer TOKEN` with every request, the
WebSocket handshake included. To use the password instead, send its hash as
TOKEN, as described under [The password](#the-password):

```sh
TOKEN=$(printf '%s' "kiseki-password:my own password" | sha256sum | cut -d' ' -f1)
curl -H "Authorization: Bearer $TOKEN" -T part.gcode http://printer:8780/api/files/part.gcode
```

`ks` uses the Unix socket for every command but `upload` and `monitor`.
These take `--token TOKEN|PASSWORD`, else `KISEKI_TOKEN`, else they send the
default password `kiseki`. An empty `--token ""` sends nothing.
`ks-fw build --printer` and `ks-moonraker` (`--daemon-token`) read
`KISEKI_TOKEN` as well.

## The password

A password may not be empty, may not start or end with white space, and
may not be 64 hex characters, which is the shape of a token: clients
would send it unhashed.

The password follows the config. `ks reload`, SIGHUP and the API's
`config.reload` apply a new one, and a changed or removed password closes
every connection that was opened with the old one. A reload of a config
that does not load keeps the password in force.

`password #false` turns the password off, leaving API tokens only. With
no token either, the daemon refuses to start on a network address, the
default one included:

```text
ks-printer: listen on 0.0.0.0:8780: an API token or password is required here: no API tokens in .../tokens and the password is off (`machine { password #false }`): create a token with `ks-printer token add --config CONFIG NAME`, or set a password, or listen on this machine only with --listen 127.0.0.1
```

A config that sets no password at all gets the default, even on a daemon
that has so far been used with tokens only. It accepts `kiseki` until you
set your own password or `password #false`.

The password never travels as typed. Every client (the web page, `ks`,
`ks-fw`, `ks-moonraker`) sends instead the lowercase hex of
SHA-256(`kiseki-password:` + password). That is 64 hex characters, the
shape of a token, and the daemon accepts it as one more token, named
`(password)`. A client takes what you enter as a token when it is exactly
64 hex characters, in either case, and as the password otherwise. Spaces,
tabs and line breaks around it are dropped. Other characters, Unicode
spaces included, are part of the password.

## Wrong guesses

After 10 wrong tokens or passwords in quick succession, counted together
from every address, the daemon answers each further wrong one only after
about a second, so a password cannot be guessed quickly over the network.
A right one is never slowed, and neither is a request that carries no
token or password.

While 8 wrong attempts are waiting for their answer, any further request
that carries a token or password gets `429 Too Many Requests` at once,
without being checked. That includes a right one, so a guessing attack in
progress can keep you out for a while. The Unix socket and connections
already open are not affected. After about 10 s without wrong attempts,
everything is answered at once again.

## The token file

The tokens are kept in `state/<printer>/tokens` in the
[data directory](14d-installer.md#the-data-directory), where `<printer>` is
the config file's name. The file has one `NAME TOKEN` per line. Blank lines
and lines starting with `#` are ignored. Its mode is 0600.

A name is 1 to 64 of `A-Z a-z 0-9 . _ -`, and may not look like a token.
A name that already exists is refused. A token is exactly 64 hex
characters, what `token add` prints.

The `token` commands work whether or not the daemon runs. They take a
lock, so two of them at the same moment cannot lose a token. A running
daemon reads the file again within a second of a change, and at SIGHUP.
When the file is wrong:

| the file | what happens |
|---|---|
| the group or others may access it | Refused. No token works until you run `chmod 600` on it. |
| it no longer parses, as when an editor is half-way through writing it | The tokens last read stay in force. |
| a line holds something other than a name and a token | Refused. The message names the line but never the token. |

## The browser's login

The page hashes a password before it sends it. The browser keeps the
result as a cookie and sends it with every request; the page itself never
holds it. The cookie is `HttpOnly` and `SameSite=Strict`, lasts a year,
and has the port in its name, so that two daemons on one host do not log
each other out. **Log out** forgets it in that browser only.

## Two options that change the rules

`--require-token` asks for the password or a token on a loopback port
too, for a daemon behind a reverse proxy on the same host. Pages from
every origin may then connect, as on any port that needs a login.

`--disable-web-auth` does the opposite: no request needs a login, on any
address, and pages from any origin may connect, whatever `--allow-origin`
says. Anyone who can reach the port controls the printer, and so could a
page of another site opened in a browser on the same network. With this
option the port stays on this computer, `127.0.0.1:8780`, unless you
give `--listen`; `--listen 0.0.0.0` puts the unprotected printer on the
network. The daemon prints a warning at start. Use it only on a network
where every device and every browser is trusted.

## What the log shows

The event log notes each login (`token laptop logged in from
192.168.1.30`, or `token (password) ...` for the password) and, at most
once a minute, the refused requests. It never shows a token or the
password. A token file that stops being accepted while the daemon runs is
also reported on the daemon's standard error, so `journalctl --user -u
kiseki` shows it even while every browser is logged out.
