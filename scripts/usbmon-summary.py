#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Summarise a usbmon text capture (ksk-g0ot, docs/usb-traffic-proposal.md).

Input: the text API of usbmon (`/sys/kernel/debug/usb/usbmon/<bus>u` or
`<bus>t`), one URB event per line:

    <tag> <ts_us> <S|C|E> <Xd:bus:dev:ep> <status | s setup...> <len> [<=|<|>] [data words]

Per phase (between the marks of --marks, else the whole file) and per
endpoint: completions per second, bytes per second, completed lengths
(histogram, zero-length packets), errors, gaps between completions and
the densest 10 ms. Then how often two or more full-speed devices complete
a transfer in the same 1 ms frame, and the timeline before the first
error (a negative status other than the usual submit/unlink ones, or a
CLEAR_TT_BUFFER request to the hub). With --cdc DEV the Kiseki frames on
that device's bulk endpoints are COBS-decoded (as far as usbmon captured
them, 32 bytes by default) and counted by message key; with --gs DEV the
gs_usb host frames are counted by CAN id.

--marks: lines `<usbmon_ts> <label>` (take the timestamp from the last
line of the capture when the phase starts, see the proposal's procedure).
--ftrace: a `trace_pipe` capture of the function tracer; counted per
function and phase (phases from `tracing_mark_write: PHASE <label>`).

Standard library only. Read-only: writes nothing but stdout.
"""

import argparse
import collections
import re
import sys

# Status values that are not transfer errors: -115 EINPROGRESS (submit),
# -2 ENOENT / -104 ECONNRESET (unlinked by the driver, e.g. port close).
BENIGN = {0, -115, -2, -104}
CLEAR_TT_BUFFER = 0x08
LEN_BUCKETS = [(0, 0), (1, 8), (9, 16), (17, 32), (33, 63), (64, 64), (65, 1 << 30)]


class Ev:
    __slots__ = ("ts", "kind", "xfer", "dir", "dev", "ep", "status", "length", "data", "setup")


def parse_line(line):
    t = line.split()
    if len(t) < 6:
        return None
    e = Ev()
    try:
        e.ts = int(t[1])
    except ValueError:
        return None
    e.kind = t[2]
    if e.kind not in ("S", "C", "E"):
        return None
    addr = t[3].split(":")
    if len(addr) < 3 or len(addr[0]) != 2:
        return None
    e.xfer, e.dir = addr[0][0], addr[0][1]
    e.dev, e.ep = int(addr[-2]), int(addr[-1])
    i = 4
    e.setup = None
    if t[i] == "s":
        e.setup = tuple(int(x, 16) for x in t[i + 1 : i + 6])
        e.status = -115
        i += 6
    else:
        try:
            e.status = int(t[i].split(":")[0])
        except ValueError:
            return None
        i += 1
    try:
        e.length = int(t[i])
    except (ValueError, IndexError):
        e.length = 0
    i += 1
    e.data = b""
    if i < len(t) and t[i] == "=":
        try:
            e.data = bytes.fromhex("".join(t[i + 1 :]))
        except ValueError:
            e.data = b""
    return e


def cobs_first_message(data):
    """Bytes of the first COBS frame in `data` (decoded as far as present)."""
    i = 0
    while i < len(data) and data[i] == 0:
        i += 1
    out = bytearray()
    while i < len(data):
        code = data[i]
        if code == 0:
            break
        block = data[i + 1 : i + code]
        out += block
        i += code
        if i < len(data) and data[i] != 0 and code < 0xFF:
            out.append(0)
    return bytes(out)


def kiseki_key(data):
    m = cobs_first_message(data)
    return f"{m[1]:02x}" if len(m) >= 2 else "?"


def gs_can_id(data):
    # struct gs_host_frame: echo_id u32, can_id u32 (little-endian), ...
    if len(data) < 8:
        return "?"
    return f"{int.from_bytes(data[4:8], 'little') & 0x1FFFFFFF:03x}"


def bucket(n):
    for lo, hi in LEN_BUCKETS:
        if lo <= n <= hi:
            return f"{lo}" if lo == hi else (f"{lo}-{hi}" if hi < 1 << 30 else f">{lo - 1}")
    return "?"


def pct(xs, p):
    if not xs:
        return float("nan")
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(p / 100 * len(xs)))]


def is_error(e, hub):
    if e.kind == "E":
        return True
    if e.kind == "C" and e.status not in BENIGN:
        return True
    return e.kind == "S" and e.dev == hub and e.setup is not None and e.setup[1] == CLEAR_TT_BUFFER


def load_marks(path, t0, t1):
    """Marks as unwrapped timestamps: each raw 32-bit mark is moved by whole
    wraps into the capture's span [t0, t1] (or as close to it as it gets)."""
    marks = [(t0, "start")]
    if path:
        for line in open(path):
            p = line.split(None, 1)
            if len(p) == 2:
                raw = int(p[0]) & 0xFFFFFFFF
                cands = [raw + k * (1 << 32) for k in range(0, t1 // (1 << 32) + 2)]
                t = min(cands, key=lambda c: 0 if t0 <= c <= t1 else min(abs(c - t0), abs(c - t1)))
                marks.append((t, p[1].strip()))
    marks.sort()
    return marks


def ep_name(e, names):
    d = names.get(e.dev, f"dev{e.dev}")
    return f"{d} {e.xfer}{e.dir} ep{e.ep}"


def summarise(evs, a, names, label, t_from, t_to):
    dur = max(1e-6, (t_to - t_from) / 1e6)
    comp = [e for e in evs if e.kind == "C" and t_from <= e.ts < t_to]
    print(f"\n== phase `{label}`: {dur:.2f} s, {len(comp)} completions")
    by_ep = collections.defaultdict(list)
    for e in comp:
        by_ep[(e.dev, e.xfer, e.dir, e.ep)].append(e)
    for k in sorted(by_ep):
        es = by_ep[k]
        n = len(es)
        b = sum(e.length for e in es)
        hist = collections.Counter(bucket(e.length) for e in es)
        errs = collections.Counter(e.status for e in es if e.status not in BENIGN)
        gaps = [(y.ts - x.ts) / 1000 for x, y in zip(es, es[1:])]
        # densest 10 ms: completions within any 10 ms window
        dense, j = 0, 0
        for i in range(n):
            while es[i].ts - es[j].ts >= 10_000:
                j += 1
            dense = max(dense, i - j + 1)
        print(
            f"  {ep_name(es[0], names):<22} {n / dur:8.1f}/s {b / dur:9.0f} B/s"
            f"  len {dict(sorted(hist.items()))}"
            f"  gap ms p10/p50/p90 {pct(gaps, 10):.2f}/{pct(gaps, 50):.2f}/{pct(gaps, 90):.2f}"
            f"  max in 10 ms {dense}" + (f"  ERRORS {dict(errs)}" if errs else "")
        )
        if a.cdc is not None and k[0] == a.cdc and k[1] == "B":
            keys = collections.Counter(kiseki_key(e.data) for e in es)
            if k[2] == "i" and keys:
                print(f"      IN message keys: {dict(keys.most_common(12))}")
        if a.gs is not None and k[0] == a.gs and k[1] == "B" and k[2] == "i":
            ids = collections.Counter(gs_can_id(e.data) for e in es)
            print(f"      CAN ids (gs_usb IN): {dict(ids.most_common(12))}")
    # OUT data is in the submit event.
    subs = [e for e in evs if e.kind == "S" and t_from <= e.ts < t_to and e.dir == "o" and e.xfer == "B"]
    if a.cdc is not None:
        keys = collections.Counter(kiseki_key(e.data) for e in subs if e.dev == a.cdc)
        if keys:
            sizes = collections.Counter(bucket(e.length) for e in subs if e.dev == a.cdc)
            print(f"  {names.get(a.cdc, 'cdc')} OUT writes: keys {dict(keys.most_common(12))} sizes {dict(sorted(sizes.items()))}")
    if a.gs is not None:
        ids = collections.Counter(gs_can_id(e.data) for e in subs if e.dev == a.gs)
        if ids:
            print(f"  {names.get(a.gs, 'gs')} OUT CAN ids: {dict(ids.most_common(12))}")
    # Concurrency: 1 ms frames with completions on two or more FS devices.
    frames = collections.defaultdict(set)
    per_frame = collections.Counter()
    for e in comp:
        if e.dev != a.hub and e.dev != 1:
            f = e.ts // 1000
            frames[f].add(e.dev)
            per_frame[f] += 1
    total = max(1, int(dur * 1000))
    multi = sum(1 for s in frames.values() if len(s) >= 2)
    busiest = max(per_frame.values(), default=0)
    print(
        f"  1 ms frames: {len(frames) / total * 100:.1f} % with FS traffic, "
        f"{multi / total * 100:.2f} % with two or more devices, max {busiest} completions in one frame"
    )


def first_error_timeline(evs, a, names):
    first = next((e for e in evs if is_error(e, a.hub)), None)
    if first is None:
        print("\n== no transfer error and no CLEAR_TT_BUFFER in the capture")
        return
    lo = first.ts - a.window * 1000
    print(f"\n== first error at ts {first.ts}: {ep_name(first, names)} {first.kind} status {first.status}"
          f"{' CLEAR_TT_BUFFER wValue %04x' % first.setup[2] if first.setup else ''}")
    print(f"   the {a.window} ms before it and 50 ms after (ms relative, event, endpoint, status, length, key/id):")
    for e in evs:
        if lo <= e.ts <= first.ts + 50_000:
            extra = ""
            if e.setup:
                extra = f" setup {' '.join('%x' % s for s in e.setup)}"
            elif a.cdc is not None and e.dev == a.cdc and e.xfer == "B" and e.data:
                extra = f" key {kiseki_key(e.data)}"
            elif a.gs is not None and e.dev == a.gs and e.xfer == "B" and e.data:
                extra = f" can {gs_can_id(e.data)}"
            flag = "  <<<" if is_error(e, a.hub) else ""
            print(f"   {(e.ts - first.ts) / 1000:9.3f} {e.kind} {ep_name(e, names):<22} {e.status:5d} {e.length:4d}{extra}{flag}")
    errs = collections.Counter((ep_name(e, names), e.status) for e in evs if is_error(e, a.hub) and not e.setup)
    tts = collections.Counter(f"{e.setup[2]:04x}" for e in evs if is_error(e, a.hub) and e.setup)
    print(f"   all errors: {dict(errs)}; CLEAR_TT_BUFFER requests by wValue: {dict(tts)}")


FT = re.compile(r"\s(\d+\.\d+):\s+(\S+?):?\s+(.*)$")


def ftrace_summary(path):
    counts = collections.defaultdict(collections.Counter)
    span = {}
    phase = "start"
    first_err = None
    for line in open(path, errors="replace"):
        m = FT.search(line)
        if not m:
            continue
        ts, fn, rest = float(m.group(1)), m.group(2), m.group(3)
        if fn == "tracing_mark_write":
            mm = re.search(r"PHASE\s+(.*)", rest)
            if mm:
                phase = mm.group(1).strip()
            continue
        fn = fn.split("<-")[0]
        counts[phase][fn] += 1
        lo, hi = span.get(phase, (ts, ts))
        span[phase] = (min(lo, ts), max(hi, ts))
        if first_err is None and fn in ("dwc2_hc_xacterr_intr", "usb_hub_clear_tt_buffer"):
            first_err = (ts, fn, phase)
    print("\n== ftrace (calls per second by phase)")
    for ph, c in counts.items():
        lo, hi = span[ph]
        dur = max(1e-3, hi - lo)
        print(f"  {ph} ({dur:.1f} s): " + ", ".join(f"{k} {v / dur:.0f}/s" for k, v in c.most_common()))
    if first_err:
        print(f"  first {first_err[1]} at {first_err[0]:.6f} (phase {first_err[2]})")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("usbmon", help="usbmon text capture")
    ap.add_argument("--marks", help="phase marks: `<usbmon_ts> <label>` per line")
    ap.add_argument("--ftrace", help="trace_pipe capture of the function tracer")
    ap.add_argument("--names", default="", help="device names, e.g. 5=manta,3=can,4=jlink,2=hub")
    ap.add_argument("--hub", type=int, default=2, help="the hub's device address (default 2)")
    ap.add_argument("--cdc", type=int, help="device address of the Kiseki CDC-ACM board")
    ap.add_argument("--gs", type=int, help="device address of the gs_usb CAN adapter")
    ap.add_argument("--window", type=int, default=300, help="ms of timeline before the first error")
    a = ap.parse_args()
    names = {}
    for kv in filter(None, a.names.split(",")):
        k, v = kv.split("=", 1)
        names[int(k)] = v
    evs = [e for e in map(parse_line, open(a.usbmon, errors="replace")) if e is not None]
    if not evs:
        sys.exit("no usbmon events parsed")
    # The text API's timestamp is 32-bit microseconds: undo wraps.
    off, prev = 0, evs[0].ts
    for e in evs:
        if e.ts + off < prev - (1 << 31):
            off += 1 << 32
        e.ts += off
        prev = e.ts
    marks = load_marks(a.marks, evs[0].ts, evs[-1].ts)
    ends = [m[0] for m in marks[1:]] + [evs[-1].ts + 1]
    for (t, label), end in zip(marks, ends):
        if end > t:
            summarise(evs, a, names, label, t, end)
    first_error_timeline(evs, a, names)
    if a.ftrace:
        ftrace_summary(a.ftrace)


if __name__ == "__main__":
    main()
