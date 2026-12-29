# 17a. Sovol Zero

This page takes a Sovol Zero from its stock Klipper setup to Kiseki. Read
[Safety and limits](14a-safety-and-limits.md) first.

The Zero has two boards. The main board is on USB, and it is also the CAN
adapter through which the printer's computer reaches the toolhead board.
That decides the order of the steps:

* The toolhead enters its bootloader first, while the main board still
  carries the CAN bus. When the main board enters its own bootloader, the
  bus is gone.
* The main board is flashed first. Its Kiseki firmware brings the bus back,
  and the toolhead is then flashed over it.

## What you need

* The Katapult bootloader on both boards.
* Katapult's `flashtool.py` on the printer's computer. The commands below
  use a copy of Katapult's source in `~/katapult`. Sovol's image has none,
  but it has an older copy of the tool with the same options:
  `~/printer_data/build/flash_can.py`. Either works for step 4.
* A shell on the printer's computer, for example over `ssh`. All commands
  on this page run there.
* A copy of your `printer.cfg`, for the values that you carry over.

## 1. Install Kiseki and write the config

[Install Kiseki](01-getting-started.md#installing) on the printer's
computer. Answer yes to installing the service, no to enabling it, and yes
to installing Rust, unless another computer will build the firmware. Klipper
keeps working until step 3. Building the firmware on the Sovol Zero takes 10-15
minutes.

Kiseki comes with a config for the Zero. Include it in
`~/.config/kiseki/printer.kdl`:

```kdl
format-version 1
include "printers/sovol-zero.kdl"
```

Then check it:

```sh
ks-printer check
```

## 2. Build the firmware

Build both images now, so that the boards do not wait in their bootloaders
while the computer compiles:

```sh
ks-fw build
```

The Zero's own computer is slow at this: it will succeed, but will take 10
to 15 minutes. A desktop can [build it using the remote-builder
functionality](04a-building-on-another-machine.md).

## 3. Stop Klipper

Stop Klipper and disable the service so it doesn't restart:

```sh
sudo systemctl disable --now klipper moonraker
```

Leave the printer switched on until both boards are flashed. A board that
loses power leaves its bootloader and starts its old firmware again.

## 4. Start the bootloaders

Tell both boards to reboot into the bootloader. First, find the UUIDs
of the two boards in the Klipper config:

```sh
grep -rnE '^\[mcu|^canbus_uuid' ~/printer_data/config/
```

The one after `[mcu]` is the main board's. The one after the other
`[mcu ...]` line is the toolhead's.

Note: If any of the commands below result in errors about not being able to load
Python modules, replace `python3` with `~/klippy-env/bin/python3`.

**Put the toolhead into the bootloader first:**

```sh
python3 ~/katapult/scripts/flashtool.py -i can0 -u <toolhead-uuid> -r
```

Ask which boards wait in Katapult:

```sh
python3 ~/katapult/scripts/flashtool.py -i can0 -q
```

The toolhead is the line that ends in `Application: Katapult`. Write down
the UUID in that line, which step 6 needs. It can differ from the one in
`printer.cfg`. If there is no such line, stop here and repeat the first
command.

**Then the main board:**

```sh
python3 ~/katapult/scripts/flashtool.py -i can0 -u <main-uuid> -r
```

`can0` disappears, and the main board comes back as a USB serial port:

```sh
ls /dev/serial/by-id/usb-katapult_*
```

## 5. Flash the main board

Give the port that the last command printed:

```sh
ks-fw flash --device main --port /dev/serial/by-id/usb-katapult_<...>
```

The tool asks once before it starts. It saves the board's Klipper firmware
to a [backup](05a-backing-up-firmware.md#the-backup-before-a-flash) and then
writes Kiseki's.

The main board now runs Kiseki, and `can0` is back. Check it:

```sh
ip -details link show can0
```

The output must show `UP` and `bitrate 1000000`. If it does not,
[set up the CAN interface](03j-can-adapter.md#setting-up-the-interface-so-that-it-survives-a-reset)
and check again before you go on.

## 6. Flash the toolhead

The toolhead still waits in its bootloader. Give the UUID that you wrote
down in step 4:

```sh
ks-fw flash --device toolhead --katapult-uuid <katapult-uuid>
```

This also saves a backup first. Afterwards both boards run Kiseki, and
`ks-device devices` lists them as `zero-main` and `zero-toolhead`.

Compare the toolhead's own Katapult UUID with the one you wrote down:

```sh
ks-device --can can0 --id zero-toolhead identify
```

If the `Katapult CAN UUID` it prints is the same, go on. If it is different,
read [A toolhead with a fixed UUID](#a-toolhead-with-a-fixed-uuid) before
you update or restore the toolhead.

## 7. Start Kiseki

```sh
systemctl --user enable --now kiseki
sudo loginctl enable-linger $USER
```

Open `http://<printer-address>:8780/` and go through
[Check the hardware](02-setting-up-your-printer.md#6-check-the-hardware)
before you print. On the Zero, also do the following:

* [Calibrate the eddy probe](13a-eddy-probe.md#calibrating-the-eddy-probe)
  before you home Z for the first time. Klipper's calibration does not carry
  over.
* Check the extruder's direction and its
  [`rotation-distance`](03f-motion.md#steppers) with a measured length of
  filament.
* Set up [input shaping](03f-motion.md#input-shaping). The shipped config
  has none. [Calibration values](02a-migrating-from-klipper.md#calibration-values)
  says what you can take from `printer.cfg`.
* Add a [`bed-mesh`](03h-probes-and-bed-levelling.md#bed-mesh) if you want
  one. The shipped config has none.

The shipped config does not use the printer's display and knob, its RGB
lights, or its filament and door sensors.

From now on, `ks-fw flash` alone
[updates both boards](05-flashing.md#updating-your-boards), unless the
toolhead has a fixed UUID.

## A toolhead with a fixed UUID

Katapult can be built with a fixed UUID instead of one made from the chip's
unique ID. `ks-fw` then cannot find the toolhead by itself after a restart
into Katapult. Either install a Katapult without a fixed UUID on the
toolhead, or name the board each time. With the Kiseki service stopped:

```sh
ks-fw flash --device main
ks-device --can can0 --id zero-toolhead bootloader
ks-fw flash --device toolhead --katapult-uuid <katapult-uuid>
```

## If something goes wrong

| what you see | what to do |
|---|---|
| `flashtool.py` cannot reach a board in step 4 | Check that Klipper is stopped and that `ip link show can0` shows the interface up. Then switch the printer off and on and repeat step 4. |
| no `usb-katapult_...` port after step 4 | Switch the printer off and on. Both boards start Klipper's firmware again. Repeat step 4. |
| the toolhead does not answer in step 6 | List the waiting boards with `flashtool.py -i can0 -q`. If the toolhead is not there, it has restarted into Klipper's firmware: send it to Katapult again with its UUID from `printer.cfg`, as in step 4. This works through the main board's Kiseki firmware too. |
| a flash stops part way | Leave the printer on, and run the same command again with `--no-backup`. The backup from the first try holds the stock firmware; a second one would hold the partial image, and a restore would take it. |

[Troubleshooting](05-flashing.md#troubleshooting) lists the messages of
`ks-fw`.

## Going back to the stock firmware

The backups from steps 5 and 6 hold the stock firmware of both boards.
[Going back to Klipper](02a-migrating-from-klipper.md#going-back-to-klipper)
restores them and starts Klipper again. Two things are different on the
Zero:

* `ks-fw restore` writes the toolhead first and then the main board. For the
  main board it can end with `no USB serial device other than Katapult
  appeared`, although the firmware was written: the stock firmware is a CAN
  adapter and has no serial port. If `ip link show can0` shows the interface
  again, the restore worked.
* A toolhead with a [fixed UUID](#a-toolhead-with-a-fixed-uuid) is refused.
  Restore the boards one at a time, the toolhead first. The backups are in
  `~/.config/kiseki/printer/backups/`:

  ```sh
  ks-device --can can0 --id zero-toolhead bootloader
  ks-fw restore <toolhead-backup>.bin --device toolhead --katapult-uuid <katapult-uuid>
  ks-fw restore <main-backup>.bin --device main
  ```
