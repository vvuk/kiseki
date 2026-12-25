# 5. Flashing

This chapter explains how to write a firmware image to a board: what to
prepare, the first flash of a board, later updates, and what to do when a
flash fails. `ks-fw flash` builds the image itself, as
[Building firmware](04-building-firmware.md) describes.

| to | read |
|---|---|
| update a board that runs Kiseki | [Updating your boards](#updating-your-boards) |
| do that in the browser | [Flashing from the Setup page](#flashing-from-the-setup-page) |
| put Kiseki on a board for the first time | [Before the first flash](#before-the-first-flash), then [First flash from other firmware](#first-flash-from-other-firmware) |
| save or put back a board's old firmware | [Backing up and restoring firmware](05a-backing-up-firmware.md) |
| build on another computer | [Building on another machine](04a-building-on-another-machine.md) |

## What a flash does

A board's flash memory holds two programs. The *bootloader* sits at the
start and runs first after every reset. The *application*, the Kiseki image,
follows it. To *flash* a board is to replace the application: the bootloader
receives the new image from the host and writes it.

On STM32 boards the bootloader is *Katapult*, which you install once. It
speaks over USB, CAN or a UART, whichever the board uses. The RP2040 has a
bootloader in its ROM. A *debug probe* writes the flash without any
bootloader.

`ks-fw flash` finds the board, checks that the image is meant for it, resets
it into its bootloader, writes the image and reads it back. The flash
succeeds only when the board comes back under its device id and reports the
image just written. The tool asks once before the reset; `--yes` answers for
you.

The reset turns the board's heaters off. A board whose motors are moving is
refused, and so is one with an enabled stepper driver, unless you give
`--force-release`.

> **Note:** A bootloader that you do not know may drive pins to states you
> do not expect, which can for example turn on a heater. Be present while
> you flash your printer.

## Updating your boards

Stop the daemon, which owns the boards, then flash and start it again:

```sh
systemctl --user stop kiseki
ks-fw flash --dry-run             # shows the plan, touches nothing
ks-fw flash                       # every board of the printer config
systemctl --user start kiseki
```

`ks-fw flash --device main` flashes one board. `--config FILE` names a
printer config other than `~/.config/kiseki/printer.kdl`.

Without `--device`, the tool first builds every image and checks every
board. If anything is wrong, it stops there with nothing written. Then it
flashes the CAN boards, the other boards, and last the mainboard that
provides the CAN interface. It stops at the first failure and lists the
boards it did not reach. It skips an RP2040 board on CAN, which you
[flash by hand](#an-rp2040-board-on-can), and says so at the end.

Options that say something about one board, such as `--port`, need
`--device`. [`ks-fw`](14c-other-command-line-tools.md#ks-fw) lists every
option and the exit statuses.

## Flashing from the Setup page

In the web interface, open **Setup** and its **Firmware** tab. It lists each
board, and whether it runs the firmware its config needs.

1. Press **Flash** in the board's row. A window opens and shows the plan;
   nothing is touched yet.
2. Press **Flash** in the window.

The daemon ends the printer session, flashes the board and connects again.
The window shows the tool's output and the outcome. Closing it, or the page,
does not stop the flash. While the flash runs, and after one that left
something to do, a link at the top of the tab opens the window again.

The button is disabled for a board the daemon cannot flash
by itself: one behind a debug probe, or one whose image is neither saved nor
can be built here. **Manual instructions** then gives the reason and the
command to run instead. The first flash of a board is also done by hand.

The daemon refuses to flash while a print runs or is paused, and while a
heater has a target, is above 50 °C or has no reading.

| outcome | the board | what to do |
|---|---|---|
| **flashed** | runs the new image | nothing |
| **refused**, nothing touched | runs what it ran before | read the reason in the log |
| **refused**, nothing written | has its old image, and may wait in its bootloader | switch it off and on |
| **left in its bootloader** | may hold a partial image | [flash it by hand](#an-interrupted-flash) |
| **failed**, **stopped at its time limit**, **ended (outcome not known)** | is in an unknown state | [flash it by hand](#an-interrupted-flash), unless the log says that nothing was written |

A flash can be cancelled only until the tool starts, and it is stopped after
20 minutes. Stopping or restarting the service interrupts it.

## Before the first flash

### Access to the boards

Your user must be in the group that may open serial devices: `dialout`, or
`uucp` on some distributions. Log in again afterwards.

```sh
sudo usermod -aG dialout $USER
```

The RP2040's bootloader is a plain USB device and needs a udev rule, once
per computer:

```sh
sudo tee /etc/udev/rules.d/60-kiseki-rp2040.rules <<'EOF'
SUBSYSTEM=="usb", ATTRS{idVendor}=="2e8a", ATTRS{idProduct}=="0003", MODE="0660", GROUP="dialout"
EOF
sudo udevadm control --reload-rules && sudo udevadm trigger
```

Write your own group in it if that is not `dialout`.

### Installing Katapult

Kiseki does not include Katapult. Build it for your board's chip, with the
board's link and these settings:

| board | application start | also set |
|---|---|---|
| SKR Mini E3 V3.0, EBB36 | `0x0800_2000` (8 KiB) | on CAN, the bit rate: 1 Mbit/s unless your config says otherwise |
| Octopus V1.1 H723, Manta M8P V2.0 | `0x0802_0000` (128 KiB) | `CONFIG_FLASH_SIZE=0x80000`; the default leaves too little room for the image |
| Sovol Zero, both boards | as Sovol built it | nothing: keep the Katapult that is installed |

Turn on Katapult's double-reset entry as well: with it, two quick presses of
reset start Katapult, which the steps below use.

For another board, the `bootloader` line of its board file gives the
application start.

Write it through the STM32's ROM bootloader. Hold the BOOT button, or fit
the BOOT0 jumper, while you power the board up. It appears on USB as
`0483:df11`:

```sh
dfu-util -d 0483:df11 -a 0 -s 0x08000000:leave -D katapult.bin
```

This replaces the bootloader that was on the board. It is also the way to
recover a board when nothing else works. On an EBB36 the BOOT button works
only if an option bit of the chip allows it.

To keep the maker's SD-card bootloader or use none, set
`bootloader "sd-card" offset=0x2000` or `bootloader "none"` in the device
node. `ks-fw` cannot flash through an SD card: build the image and
[copy it yourself](04-building-firmware.md#where-the-image-goes).

## Choosing a method

`ks-fw` chooses the method from the board's bootloader and link.
`--flash-method` selects another.

| board | method | alternative |
|---|---|---|
| SKR Mini E3 V3.0, Octopus V1.1 H723, Manta M8P V2.0 | Katapult over USB | debug probe |
| Sovol Zero main board | Katapult over USB | none |
| EBB36, Sovol Zero toolhead | Katapult over CAN | none |
| Sovol SV06 ACE main board | Katapult over a UART | none |
| Eddy USB, SKR Pico V1.0, Mellow Fly SHT36 V3 on USB | RP2040 ROM bootloader | copying a UF2 file |
| Mellow Fly SHT36 V3 on CAN | none | copying a UF2 file, over USB |

## First flash from other firmware

The first flash is different because the board cannot yet be asked to enter
its bootloader the way Kiseki's firmware can. First stop the other
firmware's services, which hold the ports:

```sh
sudo systemctl disable --now klipper moonraker
```

Switch a board on CAN off and on after you stop Klipper. Until then it does
not answer the tool.

If the board runs Klipper and has Katapult, go on with
[A board running Klipper](#a-board-running-klipper). For any other board:

1. Start the bootloader by hand. For Katapult, press reset twice quickly.
   For an RP2040, hold BOOT while you plug the board in. A board without an
   application waits in Katapult by itself.
2. Flash the board, naming where it waits:

   | the board waits | find it with | command |
   |---|---|---|
   | in Katapult on USB | `ls /dev/serial/by-id/` | `ks-fw flash --device main --port /dev/serial/by-id/usb-katapult_<...>` |
   | in Katapult on CAN | `ks-fw flash --device toolhead`, which fails and lists the waiting boards | `ks-fw flash --device toolhead --katapult-uuid <uuid>` |
   | in Katapult on a UART | the port in your config | `ks-fw flash --device main` |
   | as an RP2040 in its bootloader | [its USB port path](#rp2040-rom-bootloader) | `ks-fw flash --device eddy --usb-path 1-1.3` |

No running image tells the tool which board this is, so check the name you
give.

If the mainboard is the CAN adapter, flash it first. Then
[set up the CAN interface](03j-can-adapter.md#setting-up-the-interface-so-that-it-survives-a-reset)
and flash the toolhead.

From then on, `ks-fw flash` alone [updates your boards](#updating-your-boards).

### A board running Klipper

A board that runs Klipper and has Katapult moves to Kiseki in one command.
The tool asks Klipper to restart the board into Katapult, saves the Klipper
firmware to a
[backup](05a-backing-up-firmware.md#the-backup-before-a-flash), and writes
the image.

| the board is on | command |
|---|---|
| USB | `ks-fw flash --device main --port /dev/serial/by-id/usb-Klipper_<...>` |
| CAN | `ks-fw flash --device toolhead --katapult-uuid <uuid>` |
| a UART | `ks-fw flash --device main`, with `--klipper-baud BAUD` if Klipper runs at another rate than your config's `link` |

The UUID is the `canbus_uuid` in `printer.cfg`. The tool asks once before it
restarts the board. In a script, add `--yes --accept-unknown-state`.

If the board does not have Katapult after all, the run fails with nothing
written. Switch the board off and on, and it runs Klipper again.
[Install Katapult](#installing-katapult) first.

A Klipper board that is itself the CAN adapter cannot be moved this way.
Start Katapult by hand and flash it over USB as above.

## Katapult over USB

```sh
ks-fw flash --device main
```

On an STM32H723 the write pauses for up to 4 s at each 128 KiB while
Katapult erases. That is normal.

A board already waiting in Katapult is written only when you name its port
with `--port`.

## Katapult over CAN

```sh
ks-fw flash --device toolhead
```

The CAN interface must be up, at the bit rate that both your config and the
board's Katapult use. See
[Setting up the interface](03j-can-adapter.md#setting-up-the-interface-so-that-it-survives-a-reset).

Katapult names each board by a *Katapult UUID*, twelve hex digits made from
the chip's unique ID. When the tool cannot tell which waiting board is
yours, it writes nothing and lists the UUIDs. Run it again with
`--katapult-uuid <uuid>`.

### Several boards with one image

Boards of one kind can share an image. Give each link a *chip-suffixed id*:

```kdl
link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip"
```

The image holds only the prefix, `trident-ebb36`, of at most 15 characters.
Each board adds `-` and the first four digits of its own Katapult UUID. The
boards must use the same motors, driver modules and firmware options.

## Katapult over a UART

```sh
ks-fw flash --device main
```

The port is the one in the config's `link "uart" path=`. Katapult's own rate
is on the `bootloader` line of the board file, and may differ from the
link's. A waiting Katapult is found by itself.

### Changing the link's rate

After you change `link "uart" baud=`, the board still runs at the old rate
and is not found. Enter Katapult at the old rate, then flash:

```sh
ks-device --serial /dev/ttyS1 --baud 250000 bootloader
ks-fw flash --device main
```

## RP2040 ROM bootloader

```sh
ks-fw flash --device eddy
```

To flash a blank board, or one left in its bootloader, hold the BOOT button
while you plug it in. On the SKR Pico, fit the jumper JP1 instead, and take
it off once the board has started its bootloader. The board appears as a USB
drive named `RPI-RP2`. Find its USB port path and name it:

```sh
dirname $(grep -l 2e8a /sys/bus/usb/devices/*/idVendor)   # the last part, such as 1-1.3
ks-fw flash --device eddy --usb-path 1-1.3
```

`--uf2-dir /media/you/RPI-RP2` copies the image to the mounted drive
instead.

On USB power alone, the SKR Pico needs the jumper JP3. Its stepper drivers
answer only with the motor supply on.

### An RP2040 board on CAN

An RP2040 board on CAN, such as the Mellow Fly SHT36 V3, cannot be flashed
over the bus. Copy the image over USB:

1. Run `ks-fw build --device NAME`. The `uf2:` line names the file.
2. Switch the printer off, and disconnect the board from its power and the
   CAN cable.
3. Hold BOOT while you plug the board's USB port into a computer. A drive
   appears.
4. Copy the `.uf2` file to the drive. The board restarts by itself.
5. Unplug USB and connect the board again.

On the SHT36 V3, the jumpers between the chip and the CAN and RS232 ports
must be set to CAN.

## Debug probe

A debug probe on the board's SWD header writes the flash without a
bootloader. It needs [`probe-rs`](https://probe.rs) and a board on USB.

```sh
ks-fw flash --device main --flash-method probe-rs
```

> **Warning:** A probe halts the chip and leaves its outputs as they are.
> Turn the heaters off first: one that is on stays on, unregulated, while
> the probe writes.

Only the application is written; a bootloader stays. For a board that does
not answer, add `--dead-board`. The tool then cannot check the bootloader
offset, and an image built for `bootloader "none"` overwrites Katapult. With
several probes attached, name one with `--probe VID:PID[:SERIAL]`.

`ks-fw debug-run` takes the same options, writes the image and prints the
firmware's log until you press Ctrl-C. It also works on CAN and UART boards,
with `--dead-board`.

On the EBB36 and the Octopus the status LED uses a pin of the debug port, so
the probe cannot attach while the firmware runs. Build with
`firmware { status-pin "<free pin>" }`, or connect under reset.

A probe cannot write the Sovol Zero main board, whose image lies beyond the
flash that `probe-rs` knows for its chip.

## Changing what a board runs

Before anything is written, the tool compares the new image with the one the
board runs:

| what differs | what happens |
|---|---|
| only options, such as the config or the version of the board file | a note, then the flash |
| the link: USB, CAN or UART | refused; `--allow-link-change` flashes it. The board then answers only on the new link. |
| the chip, flash size, bootloader or board | refused; `--force-firmware-change` flashes it |
| the running image is too old to compare | refused; check the image's `word:` line in `--dry-run`, then use `--force-firmware-change` once |

A board that does not answer, or waits in its bootloader, cannot be
compared. Katapult still refuses an image for another chip family or
bootloader offset.

If the board runs an older image whose state the tool cannot read, it asks
before it goes on. In a script, add `--accept-unknown-state`.

## Flashing a prebuilt image

`--elf` flashes an image that was built elsewhere:

```sh
ks-fw flash --device toolhead --elf trident-manta-ebb36-tool.elf
```

The image is compared with what the config needs, by the rules of the
section above. If it was built from another config, it is flashed with a
note, but the printer refuses to start with it. On a UART such an image is
refused, because it may run at another rate. `--force-firmware-change`
flashes it; use it only when you know that the image runs at your link's
rate.

`ks-fw` in a tree made by `scripts/deploy.sh` finds that tree's images by
itself and asks before it uses one.

## What a healthy boot looks like

`ks-device devices` lists every board that runs Kiseki. On USB, a board also
appears as `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`, or
`-if01` for a mainboard that is the CAN adapter.

The status LED shows the board's state. A slow blink means that all is well.

| status LED | meaning |
|---|---|
| slow blink, 1 s on and 1 s off | a host is connected |
| two flashes | running, no host |
| one long and one short flash | a bench image, host connected |
| fast blink | a fault is latched; `ks recover` clears it |
| three flashes | the motion tick overran |
| four flashes | the interrupt priorities are wrong |
| five flashes | a boot check failed: crystal, timer clock, USB supply or RAM code |
| steady on | a panic; the watchdog resets the chip after about half a second |
| frozen | a hang |
| off | rebooting into the bootloader |

After three, four or five flashes the board refuses to move or heat until it
is reset. If the pattern comes back after a reset, the cause is real;
`ks-device identify` names the fault.

## Troubleshooting

### An interrupted flash

If a flash stops part way, the board normally waits in its bootloader with a
partial image. Do not switch it off: Katapult may start the partial image.
Stop the daemon if it runs, then run the flash again and name the waiting
board, as the error message says:

| board | add |
|---|---|
| Katapult on USB | `--port /dev/serial/by-id/usb-katapult_<...>` |
| Katapult on CAN | `--katapult-uuid <uuid>` |
| Katapult on a UART | nothing: it is found (`--port <path> --yes` answers the question) |
| RP2040 | `--usb-path <path>` |

If the board no longer waits in Katapult, press reset twice quickly. For an
RP2040, hold BOOT while you plug it in. If neither works, install Katapult
again.

### Messages

| symptom | cause and remedy |
|---|---|
| `Permission denied` | Missing [access to the boards](#access-to-the-boards). If it comes after the reset, the board waits in its bootloader; continue as after [an interrupted flash](#an-interrupted-flash). |
| `Device or resource busy`, or timeouts right after plugging in | Another program has the port, often ModemManager. Wait a few seconds, or stop it. |
| `... is in use by another Kiseki process` | The daemon owns the board. Stop it. |
| `another process holds the port`, `a Klipper host (or another program) holds ...` | Stop that program. Do not run `ks-fw` with `sudo`, which hides this check. |
| `... was not found on its link` | The board runs [other firmware](#first-flash-from-other-firmware), or its image hangs: switch it off and on. |
| `reports MCU ...: another board on this port?` | The port belongs to another board than the one you named. |
| `answers neither Katapult's CONNECT, nor ...` (UART) | The board runs at [another rate](#changing-the-links-rate), or runs other firmware. |
| `Katapult did not answer ... within 10 s` (UART) | The board file names another rate than the board's Katapult was built for. Nothing was written: switch the board off and on. |
| `motor ... is enabled and holding` right after the daemon crashed | On a UART the board notices after 5 s that the host is gone. Wait, then try again. |
| a CAN board is not found after its reset | Its Katapult was built with a fixed UUID. Name it with `--katapult-uuid`, or rebuild Katapult without one. |
| an H723 board stays in Katapult after a large image | Its Katapult was built for less flash. [Install it](#installing-katapult) with `CONFIG_FLASH_SIZE=0x80000`. |
| `... came back with image id ..., not ...` | The board runs other code than the image written. Flash it again. |
| `WRONG BOARD FLASHED` | The board on the port you named was not the one you meant. Flash both with their own images. |
| `device ... must be reflashed: it runs firmware that was not built for this config` | Seen when the printer starts: the config changed something that is built into the image. Run the command in the message. |
| `schema hash mismatch`, `protocol version mismatch` | The host programs and the firmware come from different releases. Flash the board. |
| no `/dev/ttyACM*` appears | A charge-only cable, or an image built for another bootloader offset. |
| after a debug probe session the LED is dark and there is no USB | The chip was left halted. Switch the board off and on. |
