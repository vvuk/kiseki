---
# ksk-v79r
title: 'Device identity: unique id from chip UID, in USB identifier and early identify; CAN devices addressed by id, node ids discovered at host start'
status: todo
type: feature
created_at: 2026-11-27T07:06:00Z
updated_at: 2026-11-27T07:06:00Z
---

User decision 2026-11-26. (1) Each device has a unique id derived from the chip id, with an explicit override possible when compiling the firmware. (2) This id appears in the USB identifier (serial string, so /dev/serial/by-id shows it) and is returned by an early identify command. (3) The host sends this identify to every CAN device at start. (4) CAN devices in the printer config are specified by this identifier, NOT by node id; the node-id to device-id mapping is figured out on every host start. (5) USB devices may still be given by port path (accepted). Open design points to settle in implementation: how CAN node ids are assigned/discovered on a bus before identities are known (enumeration/arbitration scheme), id format and length, and whether USB devices can also be found by id.
