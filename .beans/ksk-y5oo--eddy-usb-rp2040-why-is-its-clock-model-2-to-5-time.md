---
# ksk-y5oo
title: 'Eddy USB (RP2040): why is its clock model 2 to 5 times worse than the SKR''s?'
status: todo
type: task
priority: normal
created_at: 2026-12-03T04:19:12Z
updated_at: 2026-12-06T18:59:37Z
---

Split from ksk-94fx (user 2026-12-02: file the investigation). Hardware, 2026-12-02, same hub: the host's clock model of the BTT Eddy USB settles near 190 us uncertainty and reaches 290 to 390 us, the SKR Mini E3 (G0B1) 75 us. The limit is now 350 us by default and per device (max-clock-uncertainty-us), which hides it but does not explain it.

Candidates, none checked:
- [ ] the clock reply waits behind an LDC1612 poll (0.5 to 2.9 ms per poll, test 213) or behind the 250 samples/s stream on the same link
- [ ] the RP2040 firmware's link task or USB endpoint service period
- [ ] host side: link threads without real-time priority (refused, OS(1)); compare with rtprio granted
- [ ] the first poll window after bring-up being longer (test 213)

Measure: round-trip times of the clock exchange per device (min, typical, max) with the probe unconfigured, configured and streaming; with and without real-time priority. Then fix the cause or set the Eddy USB's limit from what a relayed probe stop needs. Related: ksk-ggwt (relayed stop budget).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 212 (ksk-6fr5, todo)
- hwtest 214 (ksk-hk1z, completed)


## Note 2026-12-06 (ksk-23tv)

The old estimator added half the median extra round trip to every kept sample's bound, so any link with a wide round-trip spread (here possibly replies waiting behind LDC1612 polls or the sample stream, the first candidate above) got a large figure even when its fastest samples were tight; that is the ksk-23tv mechanism (Trident: figure 600-1100 µs, real error under 200 µs). ksk-23tv replaced it with a fit over the lowest-RTT samples, a measured spread term and dithered sample instants. Not closed: the Eddy USB's round trips were not measured and the figure was not re-read on hardware; hwtest 212 with the new host will show whether the 2-5x gap remains.
