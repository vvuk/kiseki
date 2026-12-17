# 5. Flashing

`cargo fw flash` builds a device's image and writes it to the board
(`ks-fw flash` in a release package; it takes the same arguments as
`cargo fw build`):

```sh
cargo fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main --dry-run         # show the plan, touch nothing
cargo fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main
```

Without `--device` it flashes every device of the config
([Every device in one run](#every-device-in-one-run)).

The tool chooses the method from the board's bootloader and link.
`--flash-method` selects another.

| board | default method | alternatives |
|---|---|---|
| SKR Mini E3 V3.0 (USB) | Katapult over USB | debug probe |
| Octopus H723 (USB) | Katapult over USB | debug probe |
| Manta M8P V2.0 (USB) | Katapult over USB | debug probe (SWD header J24) |
| Sovol Zero main board (USB) | Katapult over USB (run, hardware tests 324, 325 and 348; Sovol's Katapult enumerates as a plain USB serial device, hardware test 323 records its USB id) | none: the board has an SWD header, but probe-rs knows the H750's flash as ending at `0x0801_FFFF` and the image starts at `0x0802_0000`, so `--flash-method probe-rs` is refused, also for an image without Katapult that ends past it (attaching the probe to read the log is not tested yet: hardware test 403) |
| EBB36 (CAN) | Katapult over CAN | |
| Eddy USB (RP2040) | the RP2040 ROM bootloader | copying a UF2 file |

STM32 boards need Katapult installed once; see
[Installing Katapult](#installing-katapult).

> **Flashing resets the board, which releases the motors. A Z axis without
> a brake drops.** Support it first.

## What a flash does

Every method follows the same steps:

1. **Lock the device.** If a running `ks-printer` or another Kiseki
   program owns the board, the flash is refused. Stop that program first.
2. **Find the board** by its `id=`, then by its `previous-id`, or on the
   port given with `--port`.
3. **Check its state.** A board that is moving is refused. A board with an
   enabled driver is refused unless you pass
   `--force-release`. Heaters are not checked: the bootloader entry
   switches them off in the firmware; flashing through a probe halts the
   chip and leaves them as they are: a heater that is on stays on,
   unregulated, while the probe writes, so turn it off first.
4. **Reset into the bootloader**, write the image and read it back. On a
   terminal, each of these stages shows a bar on stderr, for example
   `writing   [##########..........]  52%`, then `verifying [...]`.
   Katapult and the RP2040 ROM erase while they write, so there is no
   separate erase bar; flashing through a probe or by copying a UF2 file
   shows no bar.
5. **Check the result.** The flash succeeds only when the board comes back
   under its id and reports the build hash of the image just written.

The bootloader itself is never overwritten.

If the tool cannot confirm which board it is about to write, for example
because the board is already waiting in its bootloader, it asks for
confirmation. Without a terminal, name the target explicitly (`--port`,
`--usb-path`, `--katapult-uuid`, `--probe` or `--uf2-dir`) and add
`--yes`.

### Options

| flag | meaning |
|---|---|
| `--flash-method M` | `probe-rs`, `katapult` or `rp2040-rom` |
| `--port TTY` | the board's serial device, or a Katapult already waiting there |
| `--probe VID:PID[:SN]` | the debug probe, when more than one is attached |
| `--usb-path PATH` | an RP2040 already in BOOTSEL on this USB port path (such as `1-1.3`) |
| `--uf2-dir DIR` | an RP2040 boot drive that you mounted at DIR |
| `--katapult-uuid U` | a CAN board already waiting in Katapult, or running Klipper with no Klipper host running for it (12 hex digits) |
| `--can-interface IF` | the CAN interface, for a board without a printer config |
| `--force-release` | reset the board although a driver is enabled |
| `--accept-unknown-state` | flash although the board's state could not be read |
| `--dead-board` | do not expect the board to answer (blank or crashed image) |
| `--yes` | answer the confirmation |
| `--elf FILE` | flash this prebuilt image instead of building one |
| `--force-rebuild` | build even when a release package has a saved image (below) |
| `--dry-run` | print the build and flash plans; build and touch nothing |

### Exit status and interruption

| status | meaning |
|---|---|
| 0 | flashed and checked |
| 1 | failed after the board was touched; the message says what state it is in |
| 2 | refused before anything was touched |
| 3 | the board was left in its bootloader; the message gives the command to run again |

Ctrl-C stops the write cleanly and leaves the board in its bootloader.
With a debug probe, the first Ctrl-C lets the current write finish and
stops before the reset; a second one stops at once. A Ctrl-C before the
board is reset (during `probe-rs list` or the chip UID read through the
probe) stops the run there with nothing touched (exit 2), whatever
`--yes` says.

## Every device in one run

```sh
ks-fw flash --config configs/printers/ender3-skr-mini-eddy.kdl                     # release package
cargo fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --out images     # checkout
```

Without `--device`, `flash` writes every device of the config that has
firmware (devices on a simulated board or a `sim` link are skipped). It
runs in three stages and stops at the first failure:

1. **Build every image.** Each is saved, as `build` without `--device`
   saves it, right after its build: in a release package under
   `$KISEKI_DATA/firmware-builds/<release>/` (a saved image of exactly this build is used
   without building), or in `--out DIR` when given. In a checkout `--out`
   is required, and checked before anything builds. A failed build stops
   the run before any board is looked at.
2. **Check every device** before the first is written: each goes through
   every step of [What a flash does](#what-a-flash-does) up to its
   confirmation (lock, find, Identify, build hash, state, and the
   method's own checks: the debug probe and the UID read through it,
   the USB port path, on CAN the discovery and the chip id). Nothing is
   asked, reset or written. A board that is missing, owned, moving,
   energised, or in an unknown state with no terminal to ask stops the
   run here: no device is written (exit 2).
3. **Flash each device in turn**, CAN devices first (finding a CAN device
   resets the node ids of every Kiseki device on the interface, and the
   interface may be a USB board of the same config), then USB, each
   group in the config's order. Each device goes through the whole
   sequence again, its own `Continue?` and every refusal included: a
   board's state can change between its check and its write. A failure
   stops the run and names the devices written and the ones not started;
   once a device is written, a refusal of a later one exits 1, not 2.

A Ctrl-C while a check runs a tool (the debug probe's UID read) fails
that check: no device is written (exit 2). One counted during a write
stops the run before the next device is touched. A Ctrl-C while no tool
runs (between two devices, at a question) ends the process at once,
without the summary of written and not started devices; the success
line of each device already written has been printed.

`--dry-run` prints every device's build and flash plan in the flash
order (in a checkout it too needs `--out`, as the run would). A config
with exactly one device to write flashes as with `--device` (no `--out`
needed in a checkout). `debug-run` always takes one device.

Which flags apply to every device of the run:

| flag | without `--device` |
|---|---|
| `--yes` | every checked board is reset with no `Continue?`, one after another |
| `--force-release` | every board's enabled drivers are released: support the axes of all of them, the toolhead's too |
| `--accept-unknown-state` | every board whose state cannot be read is flashed |
| `--can-interface` | the interface of every CAN device |
| `--elf`, `--port`, `--probe`, `--usb-path`, `--uf2-dir`, `--katapult-uuid` | refused: each names one board; give `--device NAME` |
| `--dead-board`, `--force-firmware-change`, `--allow-link-change`, `--flash-method` | refused: each says something true of one board only; give `--device NAME` |

A check refusal that a flag of the last two rows would answer is
answered by flashing that device alone: run again with `--device NAME`
and the flag.

`--out` means two things. With one device to write it copies the ELF as
`<config>-<device>.elf`. Without `--device` and several devices it is
where every image is saved (`<board>-<device>-<hash>.elf` with its
`.key`) and flashed from.

## First flash from other firmware

`ks-fw flash` reaches a board's bootloader through its running Kiseki
image. A board that still runs other firmware (Klipper, the maker's stock
firmware) is refused that way (`main was not found on its link: Katapult
is reached through the running image`). Put such a board into its
bootloader by hand and flash it alone, naming the waiting board:

1. **Stop and disable the other firmware's services** on the printer's
   computer, so that nothing holds the serial ports or `can0` (for a
   Klipper install usually `sudo systemctl disable --now klipper
   moonraker`; `systemctl list-units --type=service` shows what else
   runs). Stop Kiseki's own service too.
2. **An STM32 board without Katapult** needs it installed first
   ([Installing Katapult](#installing-katapult)). The Sovol Zero's boards
   come with Katapult.
3. **Enter the bootloader by hand.** Katapult: a double press of reset
   if it was built with that option, a button if it has one, or what the
   old firmware offers. For a board running Klipper with Katapult
   installed, `ks-fw flash` does this step itself, on CAN and on USB
   (the next two sections). A board with no application waits
   in Katapult by itself. RP2040: hold BOOT while plugging it in.
4. **Flash each board alone**, in this order: a mainboard that is the CAN
   adapter first (its Kiseki image brings `can0`); then set up the CAN
   interface
   ([Printer configuration](03-printer-configuration.md#setting-up-the-interface-so-that-it-survives-a-reset));
   then the CAN boards.

   ```sh
   # USB, waiting in Katapult: its node from ls /dev/serial/by-id/ (or /dev/ttyACM0)
   ks-fw flash --device main --port /dev/serial/by-id/usb-katapult_<...> --yes
   # CAN, waiting in Katapult: its UUID from python3 flashtool.py -i can0 -q
   ks-fw flash --device toolhead --katapult-uuid <uuid> --yes
   # RP2040 in BOOTSEL: its USB port path, as in the RP2040 section
   ks-fw flash --device eddy --usb-path 1-1.3 --yes
   ```

   No running image tells the tool which board this is, so the name you
   give is trusted: check it. The flash succeeds only when the board
   comes back under the config's id.

After that, `ks-fw flash` alone updates every board. A CAN board whose
Katapult was built with a fixed UUID (not the one Kiseki derives from the
chip, which `ks-device --can can0 --id <id> identify` prints) is not found
after its reset into Katapult: send it there with `ks-device --can can0
--id <id> bootloader` and flash it with `--katapult-uuid`, or rebuild its
Katapult without the fixed UUID.

This way has run on the Sovol Zero: the main board over USB and the
toolhead over CAN, each entered by hand from the stock firmware
(hardware tests 324 and 348).

### A CAN board running Klipper

A CAN board that runs Klipper and has Katapult installed is moved to
Kiseki in one run: name it by its Katapult UUID, and `ks-fw flash` asks
Klipper to reboot it into Katapult (Klipper's own CAN reboot request,
the one Katapult's `flashtool.py` sends), then writes it as a board
waiting in Katapult.

1. Stop the Klipper host (`sudo systemctl disable --now klipper`) and
   **power-cycle the board**. Making sure that no Klipper host runs for
   the board is your job: rebooting it ends what it is doing (heaters
   off, motors released, a Z axis on it may drop). `ks-fw` asks a board to
   reboot only when it answers the Katapult query, and it **assumes** that
   a board a Klipper host holds (has given a node id) does not answer it.
   That is not verified yet (hardware test 419); the run's question, and
   `--yes --accept-unknown-state` without a terminal, are your
   confirmation that no Klipper host runs for it.
2. Find its UUID with a failed `ks-fw flash --device <name>` run, which
   lists every node that answers the query, Klipper's marked
   `another firmware`. The flash waits for Katapult under that same UUID
   (Katapult's own tool uses one UUID for both steps; hardware test
   419 checks it on a real board).
3. Flash it:

   ```sh
   ks-fw flash --device toolhead --katapult-uuid <uuid> --yes --accept-unknown-state
   ```

   The board's state is unknown (Klipper's cannot be read) and which
   board answers to that UUID is not checked: without both flags a
   terminal is asked once, and without a terminal the run is refused.
   Right before the request the query runs again; if the board no longer
   answers (a Klipper host took it meanwhile) nothing is sent to it.

Only the board with the UUID you give is asked; the tool never picks a
Klipper board by itself (not by the chip suffix of an id either). A
board without Katapult restarts Klipper after the request: the run fails
with nothing written. A UUID that answers as a node already waiting in
Katapult is flashed as before. Every `--katapult-uuid` run gives the
board node id 128 (CAN ids `0x200`/`0x201`); traffic on those ids during
the first query (another node uses them, perhaps one a running Klipper
host drives) refuses the run with nothing sent but the query. This only
catches a session that talks within that short window.

A Klipper USB-to-CAN bridge board (the one that provides `can0`) is not
moved this way: once it reboots, `can0` is gone, and the run fails
although the board waits in Katapult over USB. It has no serial port to
name either (it is a USB CAN adapter): put it into Katapult by hand (step
3 above) and name the Katapult port with `--port`.

### A USB board running Klipper

A USB board that runs Klipper (or other firmware with a USB serial port)
and has Katapult installed is moved to Kiseki in one run: name its serial
port, and `ks-fw flash` resets it into Katapult by the 1200-baud touch
(open the port at 1200 baud, DTR up, DTR down), then flashes it as any
Katapult board over USB: it waits for Katapult on the same USB port,
writes and reads back the image, and waits for the board to come back
under the config's id.

```sh
ks-fw flash --device main --port /dev/serial/by-id/usb-Klipper_<...> --accept-unknown-state
# without a terminal (a script), also --yes:
ks-fw flash --device main --port /dev/serial/by-id/usb-Klipper_<...> --accept-unknown-state --yes
```

* The touch is sent only to a board's own USB serial port (`cdc_acm`,
  `ttyACM*`) that answers neither Kiseki's Identify nor as Katapult: one
  named by `--port`, or one found by its Kiseki id (its USB serial
  number) whose image does not answer (a Kiseki image that hangs). A
  USB-to-UART adapter (`ttyUSB*`: FTDI, CH340, CP210x) is refused with
  nothing sent but the Identify: Katapult cannot appear behind it, and
  its DTR may reset the board behind it.
* **No other host may use the board.** Stop the Klipper host first
  (`sudo systemctl disable --now klipper`): the touch resets the board
  whatever it is doing (heaters off, motors released, a Z axis on it may
  drop). The notice before the touch says so. What is detected: a port
  another program opened exclusively (`Device or resource busy`) or
  holds a lock on (`Unable to acquire exclusive lock`) is refused with
  nothing sent. What is not: a program that opens it without either,
  and, when `ks-fw` runs as root, an exclusive open (root is let
  through it); do not run `ks-fw` under `sudo` (use the udev rule and
  the `dialout` group).
* The board's state is unknown, and which board is on that port is not
  checked (only Katapult's chip family and application start, after the
  touch and CONNECT). On a terminal you are asked once (with
  `--accept-unknown-state --yes --port`, not at all). Without a terminal
  the run needs `--accept-unknown-state` and `--port <its node> --yes`
  (the rule for every write whose identity is not checked); `--yes`
  alone does not accept the unknown state. A board found by its id
  without `--port` is asked on a terminal even with `--yes`.
* A board without Katapult (or whose firmware does not reset on the
  touch) shows no Katapult within the wait: the run fails with nothing
  written. Install Katapult first
  ([Installing Katapult](#installing-katapult)).

This has not run on hardware yet (hardware test 420).

## Katapult over USB

Used for the SKR Mini, the Octopus and the Manta. Kiseki has its own
Katapult client, so Katapult's Python tool is not needed.

The tool asks the running firmware to enter Katapult, waits for the
Katapult device to appear on the same USB port, writes and verifies the
image, and waits for the board to come back. An image of another schema
gets the same request once its unknown state is accepted (see
[A board that runs an image of another schema](#a-board-that-runs-an-image-of-another-schema));
an image too old to know the request gets the 1200-baud touch instead.

Every method ends with the come-back check: the board must answer under
its id with this host's schema, the image's build hash and the image's
**image id** (the `image id:` line of the build). A board that comes back
with another image id runs other firmware code than the image written:

```text
error: main came back with image id 0c11e4a2, not 5d03b7f1: it runs other firmware code than the image written
```

Run the flash again; no flag skips this. A board that reports no image id
for an image that has one fails the same way.

A board that comes back with the image's build hash and image id, but on
another schema than the flash tool's, is the image written: the flash
succeeds, with a notice that the tool was built from other sources than
the image (typically an older installed `ks-fw` with a newer checkout).

An image without an image id (built before the image id existed, or
linked by plain `cargo build`) is not checked this way; the flash says so
in a notice. Without an image id the other-schema case above is a
failure: the tool cannot tell the image written from other code. A
prebuilt `--elf` whose image id cannot be read is refused.

A board that is already waiting in Katapult (after a double reset, or with
no application) is written only when you name its port:

```sh
cargo fw flash --config CONFIG --device main --port /dev/serial/by-path/... --yes
```

If a flash fails partway, the board stays in Katapult with a partial
image. Run the same command again with `--port ... --yes`.

On an STM32H723 the write pauses for up to 4 s at each 128 KiB flash
sector while Katapult erases it. That is normal.

### Katapult's flash size on the H723

Kiseki assumes that Katapult was built for the chip's whole flash.
Katapult's own default for the H723 is smaller: 256 KiB, which leaves
128 KiB for the application. With such a Katapult, an image larger than
128 KiB is rejected during the write and the board is left in Katapult
without a runnable application. Rebuild Katapult with
`CONFIG_FLASH_SIZE=0x80000` and flash again.

## Katapult over CAN

Used for the EBB36. Bring the interface up first:

```sh
sudo ip link set can0 up type can bitrate 1000000
cargo fw flash --config configs/printers/trident-manta-ebb36.kdl --device tool
```

The `ip link` line lasts until the adapter leaves USB. For a printer, set
the interface up with systemd-networkd so that it comes back by itself.
That matters most for a mainboard that is the CAN adapter, since its
interface is new after every reset. See
[A mainboard as the CAN adapter](03-printer-configuration.md#setting-up-the-interface-so-that-it-survives-a-reset).

The tool finds the board by its id, asks it to reset into Katapult, waits
for the board's Katapult UUID to appear, then writes and verifies. Other
nodes on the bus are not addressed.

For a board that is already waiting in Katapult, pass
`--katapult-uuid <uuid>`. Without a printer config, give the interface and
id as a config node:
`--config-node 'link "can" interface="can0" id="<id>"'`.

### A board that runs an image of another schema

A board whose image comes from other sources than the tool (an older
image, typically) is flashed the same way. Its state cannot be read, so
the tool treats it as unknown: it asks on a terminal, and without one it
needs `--accept-unknown-state`. The board itself still refuses to reset
while a motor moves. The request to enter the bootloader never changes
between schemas, so every image since 2026-12-03 understands it.

The tool must know which Katapult node the board will become:

- An image that has the chip-id message tells the tool its Katapult UUID,
  as an image of the tool's own schema does.
- An older image does not. The tool then queries Katapult right before
  the reset (after any question), asks the board to reset, and queries
  again: the one node that is new is the board. Nodes that were waiting
  before are left alone.
  - If the image is chip-suffixed (`id="tool-1c5d" id-suffix="chip"`),
    the node's UUID must start with the suffix.
  - Otherwise nothing can check that the new node is this board (another
    board resetting at the same moment would look the same). The tool
    shows the node's UUID and asks whether it is the board; answer no if
    you do not recognise it. `--yes` and `--accept-unknown-state` do not
    answer this question, so without a terminal the flash is refused
    before anything is reset. Then reset the board yourself
    (`ks-device --can can0 --id <id> bootloader`), find its UUID with the
    Katapult query (`flashtool.py -i can0 -q`; it is the node that was
    not there before) and flash with `--katapult-uuid <its UUID> --yes`.

If no node is new, or more than one, nothing is written and the error
lists the Katapult nodes waiting on the interface. Run the flash again
with `--katapult-uuid <its UUID> --yes`, taking the UUID from that list.

```sh
cargo fw flash --config configs/machines/bigfoot.kdl --device tool --accept-unknown-state
```

### Identical boards with one image (toolchangers)

Several boards of one kind, such as the toolheads of a toolchanger, can
share one image. Give each link a *chip-suffixed id*:

```kdl
link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"
```

The image carries only the prefix (`trident-ebb36`, at most 15
characters). At start each board appends `-` and the first four hex digits
of its own Katapult CAN UUID. A board with the UUID `1c5d71fffcd7` answers
as `trident-ebb36-1c5d` and one with `7572a3173ee8` as
`trident-ebb36-7572`, from the same file. The config names the full id.

To learn a board's suffix:

* Before the first Kiseki flash, list the boards waiting in Katapult on
  the bus (`flashtool.py -i can0 -q`). The suffix is the first four hex
  digits of the UUID.
* On a board that runs Kiseki, `ks-device --can can0 --id <id>
  identify` prints `Katapult CAN UUID 1c5d71fffcd7 (chip suffix 1c5d)`.

Build the image once and flash it to each board. A board that the config
declares is flashed as usual. One that it does not declare is flashed in
board mode with the same link node:

```sh
# toolhead 1, declared in the config as trident-ebb36-7572
cargo fw flash --config configs/printers/trident-manta-ebb36.kdl --device tool

# toolhead 0, waiting in Katapult
cargo fw flash --board btt-ebb36-v1.2 \
    --config-node 'link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"' \
    --katapult-uuid 1c5d71fffcd7 --yes
```

Board mode produces the same image only if the config's device has nothing
else that changes the image, such as a `neopixel`, a `firmware { }` node
or a probe bus, a motor no stepper uses (the config's image leaves it
unused; board mode keeps every motor) or a register-bus driver module in a
socket (`driver "tmc2209"` or `"tmc5160"` on a socketed stepper). Compare
the build hash that `cargo fw plan` shows for both. Toolheads that share an image
must use the same motors with the same modules.

The flash refuses a wrong board before writing whenever it can read the
chip's ID first. The exception is a board already waiting in Katapult over
USB (`--port`), which shows no chip ID. Its suffix can be checked only
when it comes back, and if it was the wrong board the run fails with
`WRONG BOARD FLASHED`. That board then runs the image, and the board you
meant was not flashed.

## Debug probe

```sh
cargo fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main --flash-method probe-rs
```

This works for USB boards and needs [`probe-rs`](https://probe.rs).
Exactly one probe must be attached, or name it with `--probe`. Before
writing, the tool reads the chip's unique ID through the probe and
compares it with the ID the board reported over USB, so a probe wired to
another board is refused. Only the application area is written; the
bootloader stays.

To watch the firmware's log while it runs, use `debug-run` instead of
`flash`:

```sh
cargo fw debug-run --config configs/printers/ender3-skr-mini-eddy.kdl --device main
```

It makes the same checks as `flash --flash-method probe-rs` (the board's
state, the chip ID through the probe, the same flags: `--probe`, `--port`,
`--force-release`, `--accept-unknown-state`, `--dead-board`, `--yes`) and
the same write (a Ctrl-C during the write is held until the write ends;
then nothing more is done and the board is not reset), then runs `probe-rs
run`: it reads the image back, resets the board and prints the defmt log
until you stop it with Ctrl-C (the run ends normally and the board keeps
running the new image). There is no come-back check; `flash` makes one.

An image built with `--board` or from a test config has no device id, so
the tool cannot find the board by itself: name its serial device with
`--port /dev/ttyACM0`, or, for a board that does not answer, add
`--dead-board`. `debug-run` does not search a CAN link, so a CAN board (EBB36,
Sovol Zero toolhead) also needs `--dead-board`. With `--dead-board` the
board's state and identity are not known: the tool asks on the terminal
(without one: `--accept-unknown-state --probe VID:PID:SERIAL --yes`, after
supporting the axes). `debug-run` and `flash --flash-method probe-rs` are
refused on the Sovol Zero main board (H750), whose image is outside the
flash probe-rs knows for the part.

On the EBB36 and the Octopus the status LED shares a pin with the debug
port (PA13, SWDIO), so once the firmware runs the probe cannot attach.
Build with `firmware { status-pin "<free pin>" }`, or connect under reset
(`probe-rs download --connect-under-reset`).

## RP2040 ROM bootloader (BTT Eddy USB)

The RP2040 has a bootloader in ROM that cannot be overwritten. No Katapult
is involved.

**Once per computer, install the udev rule.** Without it only root can
reach the ROM bootloader's USB device (`2e8a:0003`). A checkout has it as
`docs/user/examples/60-kiseki-rp2040.rules`; a release package does not
ship it, so create the file:

```sh
sudo tee /etc/udev/rules.d/60-kiseki-rp2040.rules <<'EOF'
SUBSYSTEM=="usb", ATTRS{idVendor}=="2e8a", ATTRS{idProduct}=="0003", MODE="0660", TAG+="uaccess"
EOF
sudo udevadm control --reload-rules && sudo udevadm trigger
```

This rule grants access to the user logged in at the machine's seat (a
desktop or console session). A login over ssh has no seat: on a printer's
computer you reach by ssh, write the line with a group your user is in
instead of the tag, for example `dialout`:

```text
SUBSYSTEM=="usb", ATTRS{idVendor}=="2e8a", ATTRS{idProduct}=="0003", MODE="0660", GROUP="dialout"
```

**A board that runs Kiseki** is the usual case:

```sh
cargo fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device eddy
```

The tool asks the firmware to reboot into the ROM bootloader, writes and
verifies the image, reboots the board and waits for it to come back. An
image of another schema gets the same request once its unknown state is
accepted (`--accept-unknown-state`, or the question on a terminal).

**A blank board, or one left in BOOTSEL.** Hold BOOT while plugging the
board in. It appears as the `RPI-RP2` drive. Find its USB port path:

```sh
dirname $(grep -l 2e8a /sys/bus/usb/devices/*/idVendor)   # the last part, such as 1-1.3
```

Then name that path:

```sh
cargo fw flash --board btt-eddy-usb --config-node 'link "usb" id="eddy"' --usb-path 1-1.3 --yes
```

Whatever RP2040 is on that port is erased; the tool never picks a board in
BOOTSEL by itself. After an interrupted flash the board stays in BOOTSEL,
so run the same command again.

**A mounted drive.** `--uf2-dir /media/you/RPI-RP2` copies the UF2 file to
the drive instead. The drive disappearing at the end is normal.

**By hand.** `ks-device --serial DEV bootloader` reboots the board
into BOOTSEL. Then copy
`fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp.uf2` to the `RPI-RP2`
drive.

## Flashing a prebuilt image

A printer's computer that cannot build firmware can flash an image built
elsewhere, with `ks-fw flash --elf FILE`. It needs only the `ks-fw`
program, the `configs/` directory and the image. `scripts/deploy.sh`
copies all three (see
[Getting started](01-getting-started.md#deploying-from-a-checkout)).
To do it by hand:

```sh
# on the machine that builds
cargo fw build --config configs/printers/trident-manta-ebb36.kdl --device tool --out dist/
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.31 -p kiseki-fwbuild

# copy ks-fw, configs/ and dist/*.elf to the printer's computer; there:
./ks-fw flash --config configs/printers/trident-manta-ebb36.kdl --device tool \
    --elf dist/trident-manta-ebb36-tool.elf
```

Before anything is touched, the tool compares the image's build hash with
the one the config implies for that device, as in "Changing what a board
runs" below. An image built from a different config (other options) gets a
note and is flashed; the printer then refuses it at startup until you
flash the config's image. An image for another link kind, CPU, flash size,
bootloader or board is refused unless you give the flag named below. An
image from before the build hash was split is refused unless you give
`--force-firmware-change`. The flash then runs as described above.

## Saved images in a release package

`ks-fw` of a release package (see
[Getting started](01-getting-started.md#installing-from-a-release-package))
keeps every image it builds (`build`, `flash` and `debug-run`) in the
`firmware-builds/<YYYYMMDD>-<release id>/` directory of the [data
directory](01-getting-started.md#the-data-directory) (`$KISEKI_DATA`,
else `$XDG_DATA_HOME/kiseki`, else `~/.local/share/kiseki`), named
`<board>-<device>-<build hash>.elf` (and `.uf2` for an RP2040), with a
`.key` file beside it that records everything that went into the build:
the firmware source id (`ks-fw source-id` prints it: a digest of `fw/`,
the crates it uses and `Cargo.toml`), the board file and its bases, the
resolved options (device id and bench options included), the features
and cargo's arguments. The compiler and the computer that built the image
are recorded too, but not compared. `YYYYMMDD` is the date the release
package was built and the release id is the `id` line of its `RELEASE`
file, so the directories sort by age and a newer release starts a new
directory. Its cargo output goes to `fw-target/` in the same data
directory (unless `CARGO_TARGET_DIR` or `build.target-dir` names
another).

`ks-fw flash` and `ks-fw debug-run` first look there. When the saved image's key
is exactly this build's and the image is the one the key names, the tool
says `using saved image firmware-builds/... (built with rustc ... on ...)` and flashes it as `--elf` would,
identity check included, without running cargo (`--out DIR` copies the
saved image there). Otherwise it builds the image, saves it over the old
one and flashes it; a saved image that does not match (another device id
or `--set`, an edited board file or firmware source, a damaged file, a
key written by an older `ks-fw`) is named in a warning with the reason
and rebuilt. When the
build succeeds but saving fails (a read-only data directory), the tool
warns and flashes anyway. `--force-rebuild` always builds (and replaces
the saved image); it does not go with `--elf`. `--dry-run` says which it
would do. A checkout (`cargo fw`) saves nothing and builds every time.
`build` and `flash` without `--device` save every device's image the
same way, in `--out DIR` instead of `firmware-builds/` when given (`flash` then
builds every image, `--out` is not searched for saved ones) ([Building
firmware](04-building-firmware.md#from-a-printer-config)).

Removing a `firmware-builds/` subdirectory, or all of
`firmware-builds/`, is always safe:
the next flash builds the image again. Only the current release's
directory is ever used, so the older ones (the lower dates) can go.

Editing the package's own `fw/` sources (or the crates under `crates/`)
changes the firmware source id, so the saved images no longer match and
are rebuilt. Installing another Rust version does not: an image of the
same source and options is used as it is (`--force-rebuild` builds it
with the new compiler).

A printer whose computer has no Rust toolchain flashes saved images only.
When an image is missing (or no longer matches the config) and there is
no `cargo`, `flash` refuses before touching anything, names the device
and why its saved image does not fit, and says how to build it on
another machine (next section).

## Building on another machine

For a printer whose computer cannot build Rust (the Sovol Zero's), a
desktop with Rust builds the images and the printer keeps its config.
There are three ways to do it:

* **a remote builder** (the easiest): `ks-fw build --use-remote-builder`
  on the printer waits on the network, `ks-fw remote-builder --printer
  HOST` on the desktop builds and sends the images back; no daemon needed
  ([Over the LAN with a remote builder](#over-the-lan-with-a-remote-builder));
* **through the daemon**: with the printer's daemon running, `ks-fw build
  --printer URL` on the desktop ([Through the daemon](#through-the-daemon));
* **by hand**, one zip each way, as follows.

All three are built and tested in software only; none has run with a
real printer yet (hardware tests 400, 401 and 416).

The desktop needs a `ks-fw` of the same release: install that release
there too (`curl ... | KISEKI_VERSION=<tag> bash`, where `<tag>` is the
`id` line of `~/kiseki/RELEASE` on the printer; yes to Rust), or use a
checkout of the same commit. By hand, one file travels each way:

```sh
# 1. on the printer: what every device's image needs, in one zip (no cargo)
ks-fw build-request --config ~/printer.kdl --out req.zip

# 2. on a Linux or macOS desktop with Rust and a ks-fw of the same release
#    (a release package, or a checkout of the same commit)
ks-fw build req.zip --out images.zip

# 3. back on the printer: store the images, then flash as usual
ks-fw import images.zip
ks-fw flash --config ~/printer.kdl
```

`build-request` plans every device of the config as `build` without
`--device` does (`--device` narrows it to one; `--board-dir`,
`--include-dir`, `--set` and `--features` as for `build`), runs no cargo
and writes the request zip: each device's key and the board files its
build reads (the board file and its `based-on` bases, also ones of your
own outside `configs/`). A simulated device is skipped and listed. The
desktop never reads your printer config.

On the desktop, `ks-fw build` knows a request by what is inside the file,
not by its name. Before anything builds it checks that the request was
made by a `ks-fw` of the same firmware source (`ks-fw source-id` prints
it; another release with the same firmware sources counts as the same);
a request from another one is refused with both ids and release names.
It writes the request's board files to a directory of its own, plans
every device again and refuses a request it would plan differently. Then
it builds every device; if any build fails, no images zip is written.
Settings in a cargo configuration outside the tree (`~/.cargo/config.toml`,
a `.cargo/config.toml` in a directory above it) are named in a warning:
cargo applies them, and the images' keys cannot see them.

`ks-fw import` needs a release package (a checkout keeps no saved
images). It checks every image (made from this package's firmware
source, its files exactly the ones its key names, the ELF carrying the
build hash its key names) and prints one line per image, `stored: <name>`
or `refused: <name>: <why>`; it exits with 1 when any was refused (the
others are stored). It does not read the config: `flash` decides whether
a stored image is the config's, and when the config changed since the
request it says which line differs, like any other saved image. `flash`
then prints `using saved image firmware-builds/... (built with rustc ... on ...,
imported <time>)`.

Both zips are refused whole when anything in them is not what the format
allows (a name outside the format, a link or directory entry, an entry
larger than the limits, encryption, a damaged or cut-short file); nothing
is written from a refused zip.

### Over the LAN with a remote builder

The printer does not need its daemon running (it may need the firmware
first): `ks-fw` on the printer waits for a builder, and a machine with Rust
on the same network builds for it.

```sh
# on the printer: makes the request (no cargo), then waits
ks-fw build --use-remote-builder --config ~/printer.kdl

# on a Linux or macOS machine with Rust and a ks-fw of the same release
ks-fw remote-builder --printer printer
```

`build --use-remote-builder` makes the request as `build-request` does
(`--config`, `--device`, `--board-dir`, `--include-dir`, `--set` and
`--features` as there; no `--out`), then listens on `0.0.0.0` port 8781
(`--listen-port N`) and prints `Waiting for remote builder on ADDRESS:8781...`
with this machine's address and name and the command to run on the
builder. The port is open only while the command runs. It prints the
builder's address when it fetches the request and when it uploads, stores
the images as `ks-fw import` does (`origin remote builder ADDRESS`, which
`flash` shows), prints `stored: <name>` or `refused: <name>: <why>` per
image and exits: 0 when every image was stored, 1 when any was refused, the
zip was refused whole, or the builder reported a failed build (its message
printed). Ctrl-C stops waiting. It needs a release package (a checkout
keeps no saved images).

`remote-builder --printer HOST[:PORT]` (port 8781 when left out) asks the
printer for a request every 5 s; while nothing listens there it says once
that it is waiting. A request is built exactly as `ks-fw build req.zip`
builds it (the firmware source compared first, refused before cargo; every
device built), then the images zip is uploaded once, or, when anything
failed, the failure is sent to the printer instead, which prints it and
exits 1. A report the printer does not answer is sent again at each check
(nothing is rebuilt) until it is answered or the printer stops waiting. Then
it waits for the next request, until stopped (Ctrl-C), so one
builder serves any number of builds. Pointed at a daemon's port it stops at
once and names `ks-fw build --printer` (a daemon names no build session).

**No authentication**: anyone who can reach the printer's port while it
waits can fetch the request (the printer config's build inputs, not the
config) and send images. The images are checked as `import` checks them
and nothing is flashed by an upload. Run it on a network you trust.

The listener serves the daemon's paths with the daemon's answers (below),
so `ks-fw build --printer http://printer:8781` (no token) is a one-shot
builder for it too. Its own additions: the request answer carries a
`Kiseki-Build-Session` header; an upload that sends one back must match it
(`409` otherwise); `POST /api/firmware/failed` with that header and the
message as the body (at most 64 KiB) reports a failed build. The upload
takes a `Content-Length` body only (no chunked encoding; the failure report
needs one too) and must arrive within 60 s plus its size at 100 kB/s. An
upload whose import ran (or crashed: `500`, some images may be stored), or a
failure report, ends the session; later requests are
answered `503` until the process is gone. A builder that started a build
whose session has since ended sees its upload or report refused and goes
back to waiting.

### Through the daemon

A daemon run from a release package serves the same two zips over its
HTTP port, so a desktop can fetch the request and send the images back
without copying files by hand:

| path | what |
|---|---|
| `GET /api/firmware/request` | the request zip of the daemon's config file (its `--board-dir` and `--include-dir` passed on) |
| `PUT /api/firmware/images` | an images zip as the body (a `Content-Length` or chunked, at most 128 MiB): stored as `ks-fw import` stores it |

On the desktop one command does all of it:

```sh
read -rs KISEKI_TOKEN && export KISEKI_TOKEN    # the password or a token, not shown
ks-fw build --printer http://printer --out images.zip
```

It fetches the request, builds it exactly as `ks-fw build req.zip` does
(the firmware source compared first, refused before cargo with both ids;
every device built), and only when every device built uploads the images
zip once; then it prints the daemon's result per image (`stored: <name>`
or `refused: <name>: <why>`) and the command to run at the printer (`ks-fw
flash`). It exits with 1 when any image was refused, and uploads nothing
when a build failed. `--out FILE` keeps a copy of the zip it sent; without
it nothing is written on the desktop.

- `--printer`: `http://HOST[:PORT]` (port 8780 when left out; `http://`
  may be left out too). There is no TLS in the daemon: `https://` is
  refused; for a daemon bound to loopback only, `ssh -L
  8780:localhost:8780 printer` and `--printer http://localhost:8780`.
- `--token TOKEN|PASSWORD`: the printer config's password, or an API
  token (`ks-printer token add --config CONFIG desktop` on the printer; a
  regular token, no permission of its own). Without `--token` the
  environment variable `KISEKI_TOKEN` is used; the flag wins (an empty
  one sends nothing). Prefer `KISEKI_TOKEN`: a flag is visible to other
  users of the computer in the process list. A password
  is hashed before it is sent, as every client does
  ([Access](06-running-kiseki.md#access)). A port that needs none
  (loopback without `--require-token`) takes the command without it.
- The answers are explained: `401` (no token or password, or a wrong one,
  with how to get one), `404 unavailable` (the daemon does not run from a
  release package), `429` (another firmware request or upload is being
  served: try again), `413`, `400` (the zip refused whole, nothing stored),
  `503` (shutting down) and `504` (the daemon's `ks-fw` was stopped at its
  time limit, with what it wrote).

By hand, the same with `curl` (`$TOKEN`: a token, or the password's hash,
[Access](06-running-kiseki.md#access)):

```sh
curl -H "Authorization: Bearer $TOKEN" -o req.zip http://printer:8780/api/firmware/request
ks-fw build req.zip --out images.zip
curl -H "Authorization: Bearer $TOKEN" -T images.zip http://printer:8780/api/firmware/images
```

The daemon runs its package's own `ks-fw` for both (`build-request`, then
`import` with `--origin "daemon token NAME from ADDRESS"`), with
`KISEKI_DATA` set to the daemon's data directory (`--data`, else the
default), so every check above applies unchanged and the images land where
`ks-fw flash` with the same data directory finds them; `flash` shows that origin with the image (`daemon token (password) ...` for the password). The
paths take the same token or password as the rest of the API (on loopback without
`--require-token`, none; `--disable-web-auth` opens them like every other
path): **anyone who may use the API may store an image** in
`firmware-builds/`. Nothing
is flashed by an upload; the next `ks-fw flash` at the printer uses an
image only when its key matches the config exactly.

The upload answers `200` with `{"stored": [...], "refused": [], "tool":
{"exit": 0, "stderr": ""}}` when every image was stored, `422` with the
same shape when any was refused (the others are stored), `400` with the
tool's exit status and standard error when `ks-fw import` refused the zip
whole, `413` past 128 MiB (counted on the bytes received, whatever the
`Content-Length` said), `429` while another upload is being taken (one at a
time; a second request for the request zip, `GET` or `HEAD`, is `429` too), `504` when `ks-fw` ran longer than 60 s (it is stopped), and `404`
with code `unavailable` from a daemon that does not run from a release
package (a checkout). The upload is staged in
`state/<printer>/firmware-upload/` in the daemon's data directory and removed once `ks-fw` is done with it, and
anything left there is removed when the daemon starts. The request is made
from the config file as it is on disk now, not the config the daemon has
loaded.

## Changing what a board runs

When the board's running image answers on its link, the tool compares the
new image's build hash with the one that image reports, after asking the
board who it is and before anything else is sent:

| what differs | what happens |
|---|---|
| nothing | the flash, without a line |
| only the config hash (other options, another board-file version, cargo features) | a `note:` line, then the flash |
| the link kind (USB, CAN, UART) | refused; `--allow-link-change` flashes it after a warning. The board then answers only on the new link |
| the CPU, the flash size or boot2, the bootloader offset or the board | refused; `--force-firmware-change` flashes it after a warning (it allows a link change too) |
| the board runs an image from before this check (or from a newer tool whose hash this one cannot read) | refused: the two cannot be compared. `--force-firmware-change` flashes it after a warning |

**First flash after updating Kiseki.** Every board flashed before the
build hash was split runs an image whose hash cannot be compared, so its
first flash with this version is refused. Check that the image is for that
board (the right config, device and bootloader offset: `--dry-run` shows the
image's `word:` line), then flash it once with `--force-firmware-change`.
From then on the check runs without the flag.

The messages say what each side is, for example `the bootloader differs:
the image is for STM32G0B1 (512 KiB flash), no bootloader, USB, board
btt-skr-mini-e3-v3.0; the board runs STM32G0B1 (512 KiB flash), bootloader
at 8 KiB, USB, board btt-skr-mini-e3-v3.0`. Refusing an image for another
bootloader offset keeps you from overwriting Katapult by mistake on a board
whose running image answers.

The comparison needs a running image that answers. `--dead-board` does
not skip it: a board that answers is compared (and refused) as without
the flag. It does not happen when:

- you give `--dead-board` and the board does not answer on its link (not
  on USB, its port does not open, or it does not identify), or the tool
  does not look for it on its link at all: a CAN or UART board, or an
  image without a device id and no `--port` (the probe-rs method then
  reaches the board through the probe only, even when its image runs);
- the board is already waiting in its bootloader: Katapult over USB with
  `--port`, Katapult over CAN with `--katapult-uuid`, the RP2040 ROM with
  `--usb-path` or `--uf2-dir`.

What still checks the image there: Katapult's CONNECT reply gives the
chip family and the application start, and the tool refuses an image for
another family or another bootloader offset before writing. The RP2040 ROM
takes only RP2040 images, and the RP2040 image always starts at the
beginning of flash. A debug probe (probe-rs) checks only the chip: in the
`--dead-board` cases above nothing checks the bootloader offset, so an image built for
`bootloader "none"` written to a board with Katapult overwrites Katapult.
Check the `--dry-run` output (its `word:` line and the application start)
before such a flash.

A flash size or bootloader offset that is not in the hash's tables (none
of the repo's boards uses one) shares one "other" code with every other
such value: two images that differ only there differ only in the config
hash, so that change is a note, not a refusal.

`--allow-firmware-mismatch` is not a flashing flag; it belongs to
`ks-printer`.

The device id is not part of the build hash. Two devices with the same
board, link and options have the same hash, so the image of one passes
this check for the other. The final check then fails because the board
answers under the wrong id. Flash the right image.

## Installing Katapult

Kiseki does not include Katapult. Build it for your chip with these
settings and, on CAN, Kiseki's bit rate (1 Mbit/s by default):

| board | application start | Katapult size |
|---|---|---|
| SKR Mini E3 V3.0, EBB36 | `0x0800_2000` | 8 KiB |
| Octopus V1.1 H723, Manta M8P V2.0 | `0x0802_0000` | 128 KiB; set `CONFIG_FLASH_SIZE=0x80000` |
| Sovol Zero main board | `0x0802_0000` | 128 KiB; installed by Sovol (keep it; the Kiseki image assumes the part has 1 MiB of flash). It is probably built as an STM32H743 (the same die): Kiseki accepts a Katapult that reports `stm32h750`, `stm32h743` or `stm32h753` for this board |

Write it through the STM32's ROM bootloader. Hold BOOT, or fit the BOOT0
jumper, while powering up. The board enumerates as `0483:df11`:

```sh
dfu-util -d 0483:df11 -a 0 -s 0x08000000:leave -D katapult.bin
```

This replaces whatever bootloader was on the board, and is also the way to
recover a board when nothing else works. Kiseki cannot enter the STM32 ROM
bootloader by itself; the button or jumper is the only way in. On an
EBB36 the BOOT button works only if an option bit of the chip allows it.

To build Kiseki for a different bootloader, set it in the device node:
`bootloader "sd-card" offset=0x2000` for the vendor's SD-card bootloader,
or `bootloader "none"`.

### Using Katapult's own tool

Katapult's `scripts/flashtool.py` also works, with a raw binary (see
[Building firmware](04-building-firmware.md#where-the-image-goes)):

```sh
# USB (-if01 for an image with a CAN bridge)
ks-device --serial /dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00 bootloader
python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f kiseki.bin

# CAN
ks-device --can can0 --id <id> bootloader
python3 flashtool.py -i can0 -q                      # list waiting boards
python3 flashtool.py -i can0 -u <UUID> -f kiseki.bin
```

`bootloader` is refused while a motor is moving. It works on an image of
another schema too, with a notice naming both schema hashes (its state
is not read there: the reset releases the drivers, so support the axes).
On CAN it prints the board's Katapult UUID when the image answers the
chip-id message; for an older image, `flashtool.py -i can0 -q` lists the
waiting nodes, and the board is the one that was not there before. Other ways
into Katapult are a double press of reset (if Katapult was built with that
option and the board has a reset button) and, over USB, the 1200-baud
touch (`stty -F "$DEV" 1200`).

## What a healthy boot looks like

The board appears as a USB serial device with the id `1209:0001`, the
product name `Kiseki device` and the device id as its serial number. Its
node is `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`, and
`ks-device devices` lists it. An image with a CAN bridge (run on the
Sovol Zero's main board, hardware test 353) presents `1d50:606f`
instead. Its node ends in `-if01`, and its CAN interface also appears
(see
[A mainboard as the CAN adapter](03-printer-configuration.md#a-mainboard-as-the-can-adapter)).
Kiseki finds its boards by the manufacturer `Kiseki` and the serial
number, never by the USB id.

The status LED shows the state. The plain slow blink (1 s on / 1 s off)
means normal operation; every other pattern, the fast blink included,
means an irregular state. A "flash" is 100 ms on, with 100 ms between
flashes and 1 s dark after the last one.

| status LED | meaning |
|---|---|
| slow blink, 1 s on and 1 s off | a host is connected |
| two flashes | running, no host |
| one long and one short flash | bench image, host connected |
| fast blink, 100 ms on and off | a fault is latched; clear it with `ks-device clear-fault` |
| three flashes | the overrun guard tripped (`TickOverrun`) |
| four flashes | interrupt priorities are wrong |
| five flashes | a boot check failed (crystal, timer clock, USB supply, RAM code) |
| steady on | panic; the watchdog resets the chip about half a second later |
| frozen | hang |
| off | rebooting into the bootloader |

Three, four and five flashes are lock-outs that last until the board is
reset. A locked-out board refuses motion, heating and configuration, but
its link works, so `identify` shows the fault and `bootloader` still
works. If the pattern returns after a reset, the cause is real.

## Troubleshooting

| symptom | cause and remedy |
|---|---|
| `schema hash mismatch` or `protocol version mismatch` | The host and the firmware come from different source trees. Rebuild both and flash again. |
| `device ... must be reflashed: it runs firmware that was not built for this config` | The image's build hash is not the config's; the message says which part differs. Run the command at the end of the message. For a deliberate test, `ks-printer serve --config CONFIG --allow-firmware-mismatch` (or `run`, `exec`) turns the error into a warning. |
| `... differs: ... Give --allow-link-change` or `--force-firmware-change` | The board runs an image for another link kind, or for another CPU, flash size, bootloader or board. Check that you flash the right device; see "Changing what a board runs". |
| `... is in use by another Kiseki process (pid N, ks-printer)` | The daemon owns the board. Stop it first. |
| `Permission denied` on the Katapult or RP2040 device right after the reset | Check the udev rule and that you are in the `dialout` group. The board is waiting in its bootloader; run again with `--port ... --yes` (Katapult) or `--usb-path ... --yes` (RP2040). |
| `Device or resource busy` | Another program, often ModemManager, holds the port. |
| `Permission denied` on the serial device | Join the `dialout` group (`uucp` on some distributions). |
| timeouts right after plugging in | ModemManager is probing the port. Wait, or stop it. |
| no `/dev/ttyACM*` appears | A charge-only cable, or the image was built for another bootloader offset. |
| the board is dead after a debug probe session (LED dark, no USB) | A killed probe session left the chip halted. Run `probe-rs write b32 0xE000EDFC 0`, or power-cycle the board. |
