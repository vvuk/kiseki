# 5a. Backing up and restoring firmware

Through Katapult, `ks-fw` can read a board's firmware into a file and write
it back. The usual reason is Klipper: `ks-fw flash` saves it before the
first Kiseki image replaces it, so that you can return. A board without
Katapult, an RP2040 included, cannot be backed up.

## The backup before a flash

When `ks-fw flash` finds a board that does not run Kiseki, it saves the
board's firmware first. There is nothing to do. If the backup fails, the
flash is refused with nothing written.

Each backup is a pair of files, in the directory `printer/backups/` beside
`printer.kdl` (it has the config file's name):

| file | holds |
|---|---|
| `<device>-<UTC time>.bin` | the firmware |
| `<device>-<UTC time>.backup.kdl` | when and from which board it was read |

`--backup-dir DIR` puts them elsewhere, and `--no-backup` skips the backup.

## Backing up by hand

```sh
ks-fw backup --out backups/                       # every board of the config
ks-fw backup --device main --out main.bin         # one board
```

The board is restarted into Katapult, read, and started again. Nothing is
written to it. An SKR Mini E3 on USB takes an estimated 8 to 16 s.

A run for every board finds those that run Kiseki or wait in Katapult, and
is refused when the config has a board without Katapult. A board that runs
Klipper is backed up alone, and named as for a
[flash](05-flashing.md#a-board-running-klipper), with `--port` or
`--katapult-uuid`.

If the file exists, the tool asks before it replaces it. `--yes` replaces it
without asking, so give each backup you want to keep its own name.

If the read stops early, what was read is kept as `main.partial.bin`. If the
board does not come back afterwards, switch it off and on.

## Restoring a backup

```sh
ks-fw restore --dry-run                           # shows the plan
ks-fw restore                                     # each board's newest automatic backup
ks-fw restore backups/                            # every board, from that directory
ks-fw restore main.bin --device main              # one board
```

Without a file, `restore` takes the newest backup of other firmware that
`ks-fw flash` made, and skips a board that has none. It checks every file
and every board before it writes the first, and restores the board that
provides the CAN interface last.

Name either file of a pair; the other must be beside it. The tool refuses a
damaged or partial backup, and one that was read from another board. If it
cannot tell whether the board is the right one, it asks.

The board's present firmware is not saved. If a restore is interrupted,
continue as after
[an interrupted flash](05-flashing.md#an-interrupted-flash), with `restore`
in place of `flash`.

The exit statuses are those of
[`ks-fw flash`](14c-other-command-line-tools.md#ks-fw). `--help` after either
command lists its options.
