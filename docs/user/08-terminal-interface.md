# 8. The terminal interface

`ks-tui` is Kiseki's full-screen front end for a terminal. It shows the
printer's state and takes the same commands as the console, and
`ks tui` starts it.

The terminal interface is being redesigned, and this chapter will be
written in full when the new one is in place. Until then, use the
[web interface](07-web-interface.md) or the console described in
[Running Kiseki](06-running-kiseki.md); the sections below describe
what is already there.

## The emergency stop

Press Ctrl-\ twice within 1.5 s to send an emergency stop. `ks-tui`
sends it over a connection of its own, so a busy screen or a command
still running does not delay it. If the stop could not be sent, a red
`STOP NOT SENT` banner says so for 10 s, and the stop is never sent
later: stop the printer at the machine.

## Stopping a calibration

The Calibrate tab (`4`) runs one long operation at a time: a bed mesh
measure, Z levelling, a resonance measure, a heater calibration or an
eddy probe sweep. While it runs, `x` in its panel or Ctrl-C from any
tab aborts it, even with help, a field or a question open (a console
line that is running keeps Ctrl-C for itself). Aborting a bed mesh
measure or Z levelling halts the machine, as `ks abort` does: the key's
label says so beforehand, and afterwards you recover and home again.
One abort goes out per operation: once the daemon has answered it,
Ctrl-C and `x` say "abort sent and answered" and send nothing more, and
holding the key never aborts what runs next. An operation another
client started (the web page, `ks`) is shown while it runs; Ctrl-C asks
before aborting it, and when it stops the panel says it ended, its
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
first); Left and Right move a cursor that reads every panel at one
moment (moving it pauses); Up and Down pick the device in Segment
queues and Links and clocks; PgUp and PgDn scroll Events.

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
cleared`, and a pause is released. The tab holds at most about 40 MiB
of the feed, however much the feed sends.

`ks monitor` on a terminal starts `ks-tui` on this tab; `ks monitor
--plain` prints one summary line a second instead, and `--record FILE`
records the feed.
