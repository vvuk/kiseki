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
