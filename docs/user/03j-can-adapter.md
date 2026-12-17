# 3j. A mainboard as the CAN adapter

This page describes `bridge`, the setting that lets a mainboard on USB
carry the printer's CAN bus to the host, and the set-up of the CAN
interface on the host that goes with it. It applies to a printer with a
toolhead board on CAN and no separate USB CAN adapter. Read
[Devices and links](03e-devices-and-links.md) first.

## What the bridge does

A toolhead board on CAN needs a CAN interface on the host. That can be a
USB CAN adapter, such as a candleLight, or the mainboard itself: a
mainboard on USB can carry the toolhead's CAN bus to the host, so that no
separate adapter is needed. The board then appears twice on USB, once as
the Kiseki device and once as a CAN interface that Linux names `can0`,
the same kind of interface a candleLight gives.

This works on STM32H723 and STM32H750 mainboards whose board file has a
CAN link: the BTT Manta M8P V2.0, the BTT Octopus V1.1 with the H723, and
the Sovol Zero's main board. It has been used on the Sovol Zero. It has
not yet been tested on the Manta or the Octopus; keep a USB CAN adapter
at hand when you first try it there.

From `configs/printers/sovol-zero.kdl`:

```kdl
device "main" board="sovol-zero-main" {
    link "usb" id="zero-main"
    bridge "can" interface="can0"
}
device "toolhead" board="sovol-zero-toolhead" {
    link "can" interface="can0" id="zero-toolhead" bitrate=1000000
}
```

`bridge "can"` names the board's CAN link, whose pins and transceiver
the board file gives. `interface=` is the host's name for the bridged
bus, the same name the devices behind it give in their own
`interface=`. The bridge has no `bitrate=`: the operating system sets the
bus rate, as the next section shows. The toolhead's `bitrate=` and its
firmware must use that same rate.

A bridge is accepted when:

* the bridging device is on its USB link;
* its board has a CAN link of that name, on pins other than the USB
  pins;
* the chip is an STM32H7;
* no other bridge has the same interface name.

`ks-fw build --device main` builds the bridge into the image, and
`ks-fw plan` shows it as `can-bridge "can"`.

When the printer starts, the host opens `main` first and waits up to 5 s
for `can0` to come up. It accepts `can0` only when it is `main`'s own
bridge: a candleLight or another board that happens to be called `can0`
is refused, and the error names what was found. When `can0` does not
come up and `main` is the reason, the error says so: for example, `main`
runs an image without the bridge, does not answer, or is locked out by
its boot check.

`ks-device devices` lists the bridges it finds:

```text
CAN bridges: 1 interface(s)
  can0  up    bridge of id zero-main
```

## Setting up the interface so that it survives a reset

A new `can0` appears each time the mainboard connects to USB again: at a
reset, after a flash, when it enters Katapult, and at a USB hub reset.
Each new interface starts down, with no bit rate and a transmit queue of
10 frames. A one-off `ip link set can0 up type can bitrate 1000000` is
therefore lost at the next reset. Let systemd-networkd set the interface
up instead; it applies the settings every time the interface appears.
Create two files:

```ini
# /etc/systemd/network/10-kiseki-can.link
[Match]
Property=ID_VENDOR=Kiseki
Type=can

[Link]
TransmitQueueLength=128
```

```ini
# /etc/systemd/network/80-kiseki-can.network
[Match]
Name=can0

[CAN]
BitRate=1M

[Link]
RequiredForOnline=no
```

Then run `sudo systemctl enable --now systemd-networkd`. After a reset
of the board, `ip -details link show can0` shows `UP`, `bitrate 1000000`
and `qlen 128` without any step by hand.

> **Note:** this setup, and the variants under
> [Bridge details](#bridge-details), have not yet been tested on a
> printer: neither the udev properties the `.link` file matches nor a
> boot without a carrier. If the `.link` file does not take effect, match
> on `Driver=gs_usb` instead of `Property=`; that form matches a
> candleLight too.

**While the interface is gone**, because the mainboard reset or its cable
was pulled, the toolhead's link is lost. The machine faults with
"device `toolhead` link lost", as it does when a candleLight is unplugged,
and the toolhead's own host-loss timeout stops it and turns its heaters
off. To recover, restart the machine with `ks reconnect` or from the web
page; the restart waits for the new `can0` as above. The daemon never
changes the interface itself, because it has no rights to administer the
network.

## Bridge details

**The start-up check.** At every start the host:

1. opens the bridging device, `main`, first;
2. waits up to 5 s for `can0` to exist and be up;
3. checks that `can0` belongs to `main`, by the USB device's strings in
   sysfs: the manufacturer must be `Kiseki` and the serial number
   `main`'s id;
4. runs CAN discovery, as with any adapter.

**The board on USB.** A bridge image's Kiseki serial port is
`/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if01`, not `-if00`,
because the CAN interface is USB interface 0. The host, `ks-device` and
the flash tool find either name by the device id. A bridge image presents
the USB id `1d50:606f`, which Linux's `gs_usb` driver knows, so no udev
rule is needed to bind the driver. Every other Kiseki image presents
`1209:0001`. Kiseki never identifies its boards by these ids, only by the
strings.

**What the two files do**, from the systemd 259 manual pages
`systemd.link(5)`, `systemd.network(5)` and
`systemd-networkd-wait-online.service(8)`:

* udev applies a `.link` file when the device is added. The first
  matching file in lexical order wins, and the manual recommends a name
  prefix below 70. `Property=` matches udev properties, and
  `TransmitQueueLength=` sets the queue length.
* The `.network` file sets the bit rate with `[CAN] BitRate=`. With no
  `ActivationPolicy=`, networkd brings the link up. Leave `RestartSec=`
  unset: the bridge recovers from bus-off by itself.
* `RequiredForOnline=no` keeps `can0` from holding up the boot. Without
  it, networkd counts a CAN interface as required for "online", and a
  `can0` without a carrier, as when the toolhead is off, would hold back
  `network-online.target` until the wait for it times out. With it,
  networkd still brings `can0` up, and the wait ignores it. Kiseki waits
  for `can0` itself at every start.

**Without networkd**, a udev rule on the same match can run
`ip link set <if> txqueuelen 128 type can bitrate 1000000 up`, or
ifupdown's `allow-hotplug` can do the same.

**Two CAN interfaces**, such as a bridge and a candleLight, or two
bridges: give each a name of its own in its `.link` file, with `Name=`
beside the match, and use that name in `interface=`. For example, match
`Property=ID_SERIAL_SHORT=trident-manta` and set `Name=canmanta`. The
manual warns against names the kernel hands out itself, such as `can1`.
An interface name has at most 15 characters.

```ini
# /etc/systemd/network/05-canmanta.link
[Match]
Property=ID_VENDOR=Kiseki ID_SERIAL_SHORT=trident-manta
Type=can

[Link]
Name=canmanta
TransmitQueueLength=128
```

Only the first matching `.link` file applies. The files for single
boards must sort before a general one such as `10-kiseki-can.link`, as
`05-canmanta.link` does, or the general one must go, since
`Property=ID_VENDOR=Kiseki` matches every Kiseki bridge. Each file needs
its own `TransmitQueueLength=128`. The `.network` file must match the new
names, as `Name=canmanta canlight`, or there must be one `.network` file
per name; otherwise the renamed interface never gets its bit rate and
stays down.
