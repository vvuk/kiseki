# 8. The terminal interface

`ks-tui` is Kiseki's full-screen front end for a terminal. It shows the
printer's state and takes the same commands as the console, and
`ks tui` starts it.

The terminal interface is being redesigned, and this chapter will be
written when the new one is in place. Until then, use the
[web interface](07-web-interface.md) or the console described in
[Running Kiseki](06-running-kiseki.md).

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
