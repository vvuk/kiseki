# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Make the fonts ks-gui builds in from the Inter release.

    python3 prepare-fonts.py <Inter-4.1/extras/ttf> <out-dir>

Needs fontTools. Takes Inter Regular, Medium and SemiBold (the weights
400, 500 and 600 the screens use) and for each:

* makes the tabular figures the default ones: the digits' cmap entries
  point at the glyphs of the `tnum` feature, so a value that changes
  does not move its neighbours (Slint sets no OpenType features);
* keeps only the characters the screens can show: ASCII, Latin-1,
  general punctuation, arrows and the minus sign;
* drops the hinting (the renderer does not use it).

The result is still Inter under the SIL Open Font License 1.1 (Inter
declares no reserved font name); OFL.txt beside the fonts is its text.
"""

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

WEIGHTS = ["Regular", "Medium", "SemiBold"]
UNICODES = (
    list(range(0x20, 0x7F))
    + list(range(0xA0, 0x100))
    + list(range(0x2010, 0x2028))
    + list(range(0x2030, 0x203B))
    + list(range(0x2190, 0x2196))
    + [0x2212, 0x2026, 0x2713, 0x2715]
)


def tabular_digits(font: TTFont) -> None:
    gsub = font["GSUB"].table
    lookups = set()
    for rec in gsub.FeatureList.FeatureRecord:
        if rec.FeatureTag == "tnum":
            lookups.update(rec.Feature.LookupListIndex)
    mapping = {}
    for i in sorted(lookups):
        lookup = gsub.LookupList.Lookup[i]
        for st in lookup.SubTable:
            if st.LookupType == 7:
                st = st.ExtSubTable
            if hasattr(st, "mapping"):
                mapping.update(st.mapping)
    changed = 0
    for table in font["cmap"].tables:
        for cp in range(0x30, 0x3A):
            g = table.cmap.get(cp)
            if g in mapping:
                table.cmap[cp] = mapping[g]
                changed += 1
    if changed == 0:
        raise SystemExit("no tnum substitution found for the digits")


def main() -> None:
    src, out = Path(sys.argv[1]), Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    for w in WEIGHTS:
        font = TTFont(src / f"Inter-{w}.ttf")
        tabular_digits(font)
        opts = subset.Options()
        opts.layout_features = ["kern", "liga", "calt", "ccmp", "locl", "mark", "mkmk"]
        opts.hinting = False
        opts.name_IDs = ["*"]
        opts.notdef_outline = True
        sub = subset.Subsetter(opts)
        sub.populate(unicodes=UNICODES)
        sub.subset(font)
        font.save(out / f"Inter-{w}.ttf")


if __name__ == "__main__":
    main()
