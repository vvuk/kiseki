#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Prove two firmware binaries equal up to defmt ids (scripts/compare-images.sh).

Usage: compare-images-defmt.py TOOLS BASE.elf BASE.bin REV.elf REV.bin

TOOLS is the directory of llvm-nm and llvm-readobj. Prints `defmt-ids
(...)` and exits 0 only when every differing byte is explained by:

* the image id: the 4 bytes of the `IMAGE_ID` static, at its own offset
  in both images (a hash of the image, so it follows any change);
* one permutation of defmt string ids. defmt numbers its strings by
  sorting their symbols; a symbol's disambiguator is a hash of the call
  site's span (byte offsets in the compiler's source map), which moves
  when any source file before it changes size, a dependency's included.
  Strings of the same text (same package, tag, format and crate: a
  "family", e.g. one log call in a `macro_rules!` expanded per timer)
  can then permute their ids. Any id of a family decodes to the same
  text, so such a change leaves the decoded log the same. Required: each
  family has the same id set at both revisions; every changed site
  holds a family id in a 32-bit literal word or a Thumb-2 MOVW immediate
  (every other bit of the instruction unchanged), its new value an id of
  the same family; and the changes form one function that is a
  bijection on the ids it moves (no id maps two ways, every moved id is
  also a target), as a renumbering does.

Not proven: that a changed site is a defmt id load and not another
constant that equals a family id at both revisions (every other byte and
every section must still match).

Otherwise prints `DIFFERENT <why>` and exits 1.
"""

import json
import os
import subprocess
import sys


def run(tools, tool, *args):
    return subprocess.run([os.path.join(tools, tool), *args],
                          capture_output=True, text=True, check=True).stdout


def symbols(tools, elf):
    """(defmt id -> family, IMAGE_ID address)."""
    fam, image_id = {}, None
    for line in run(tools, "llvm-nm", "-n", elf).splitlines():
        parts = line.split(" ", 2)
        if len(parts) != 3:
            continue
        if parts[2].startswith("{"):
            try:
                d = json.loads(parts[2])
            except ValueError:
                continue
            d.pop("disambiguator", None)
            fam[int(parts[0], 16)] = json.dumps(d, sort_keys=True)
        elif "IMAGE_ID" in parts[2] and parts[1] in "dDrRbB":
            image_id = int(parts[0], 16)
    return fam, image_id


def bin_offset(tools, elf, vma):
    """Offset in the `objcopy -O binary` image of the byte at run address
    `vma`: its load address (a `.data` byte's is in flash) less the lowest
    load address of a segment with file contents."""
    segs = []
    for line in run(tools, "llvm-readobj", "--elf-output-style=GNU", "-l", elf).splitlines():
        f = line.split()
        if len(f) >= 6 and f[0] == "LOAD" and int(f[4], 16) > 0:
            segs.append((int(f[2], 16), int(f[3], 16), int(f[4], 16)))
    lo = min(pa for _, pa, _ in segs)
    for va, pa, size in segs:
        if va <= vma < va + size:
            return pa + (vma - va) - lo
    return None


def movw(buf, p):
    """(imm16, the other bits) of a Thumb-2 MOVW at p, else None."""
    if p < 0 or p + 4 > len(buf):
        return None
    h = int.from_bytes(buf[p:p + 2], "little")
    l = int.from_bytes(buf[p + 2:p + 4], "little")
    if h & 0xFBF0 != 0xF240:
        return None
    imm = ((h & 0xF) << 12) | (((h >> 10) & 1) << 11) | (((l >> 12) & 7) << 8) | (l & 0xFF)
    return imm, l & 0x0F00


def word(buf, p):
    return int.from_bytes(buf[p:p + 4], "little")


def main():
    tools, be, bb, re_, rb = sys.argv[1:6]
    a = open(bb, "rb").read()
    b = open(rb, "rb").read()
    if len(a) != len(b):
        return fail("size")
    fa, ia = symbols(tools, be)
    fb, ib = symbols(tools, re_)
    if ia is None or ia != ib:
        return fail("IMAGE_ID static missing or moved")
    ioff = bin_offset(tools, be, ia)
    if ioff is None or ioff != bin_offset(tools, re_, ib):
        return fail("IMAGE_ID not in the loaded image")
    # Families: same id set at both revisions.
    fams = {}
    for i, f in fa.items():
        fams.setdefault(f, [set(), set()])[0].add(i)
    for i, f in fb.items():
        fams.setdefault(f, [set(), set()])[1].add(i)
    for f, (x, y) in fams.items():
        if x != y:
            return fail(f"defmt family ids differ: {sorted(x)} vs {sorted(y)}")
    diff = [i for i in range(len(a)) if a[i] != b[i]]
    perm, sites = {}, set()

    def note(x, y):
        if fa.get(x) is None or fa.get(x) != fb.get(y) or perm.get(x, y) != y:
            return False
        perm[x] = y
        return True

    for i in diff:
        if ioff <= i < ioff + 4 or any(s <= i < s + 4 for s in sites):
            continue
        site = None
        w = i - i % 4
        if note(word(a, w), word(b, w)):
            site = w
        else:
            for p in range(i - i % 2 - 2, i + 1, 2):
                ma, mb = movw(a, p), movw(b, p)
                if ma and mb and ma[1] == mb[1] and a[p + 1] & 0xFB == b[p + 1] & 0xFB \
                        and note(ma[0], mb[0]):
                    site = p
                    break
        if site is None:
            return fail(f"byte {i:#x}: {a[i]:#04x} -> {b[i]:#04x} is no image id or defmt id")
        sites.add(site)
    # One bijection per family: injective, and closed (every moved id is
    # also a target).
    if len(set(perm.values())) != len(perm):
        return fail("two ids map to one")
    moved = {x for x, y in perm.items() if x != y}
    if {perm[x] for x in moved} != moved:
        return fail("the id changes are no permutation of their family")
    print(f"defmt-ids ({len(moved)} ids permuted, {len(sites)} sites)")
    return 0


def fail(why):
    print(f"DIFFERENT {why}")
    return 1


sys.exit(main())
