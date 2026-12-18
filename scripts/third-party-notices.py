#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Write the third-party licence notices of programs (scripts/build-release-package.sh).

Usage: third-party-notices.py TRIPLE OUTDIR BIN...

Run from the workspace root. For each BIN (a binary of a workspace
package, such as ks-gui), writes OUTDIR/THIRD-PARTY-<BIN>.txt: every
crate the binary is built from that does not come from this repository
(from crates.io), with its version, the licence expression of its
Cargo.toml, and the text of the licence files in the crate's source
directory (LICENSE*, LICENCE*, COPYING*, NOTICE*, UNLICENSE*, and the
files of a LICENSES/ directory). A crate whose source has no licence
file takes its texts from scripts/licence-texts/<name>-<version>/ (kept
from the crate's own repository; that directory's README.md says where
each came from). A crate with neither is an error: the script writes
nothing more and exits 1, naming it. A text already given for an
earlier crate of the same file is named, not repeated.

The crates are what `cargo tree -e normal --target TRIPLE` shows under
the binary's package (normal dependencies only: no build or dev
dependencies, and nothing only another platform uses), with the packages
of every BIN selected together, so features unify as in the one
`cargo build -p ... -p ...` that builds them all. Proc-macro crates are
listed too, although they run only at build time. The crates' details
come from `cargo metadata`. Sorted by name and version, so one lock file
gives the same files.
"""

import json
import os
import re
import subprocess
import sys

# Top-level names (lower case) that are licence files, and directories
# whose files are.
FILE_PREFIXES = ("license", "licence", "copying", "notice", "unlicense")
DIRS = ("licenses", "licences")
# The texts of crates that publish none (relative to the workspace root).
OVERRIDES = os.path.join("scripts", "licence-texts")


def override_files(pkg):
    """The kept licence texts of a package: (name, path), or none."""
    d = os.path.join(OVERRIDES, f"{pkg['name']}-{pkg['version']}")
    if not os.path.isdir(d):
        return []
    return [(f, os.path.join(d, f)) for f in sorted(os.listdir(d))
            if os.path.isfile(os.path.join(d, f))]


def licence_files(pkg):
    """The licence files of a package: (name relative to its directory, path)."""
    root = os.path.dirname(pkg["manifest_path"])
    found = {}
    try:
        entries = sorted(os.listdir(root))
    except OSError:
        entries = []
    for e in entries:
        p = os.path.join(root, e)
        low = e.lower()
        if os.path.isfile(p) and low.startswith(FILE_PREFIXES):
            found[e] = p
        elif os.path.isdir(p) and low in DIRS:
            for f in sorted(os.listdir(p)):
                q = os.path.join(p, f)
                if os.path.isfile(q):
                    found[e + "/" + f] = q
    lf = pkg.get("license_file")
    if lf:
        p = os.path.normpath(os.path.join(root, lf))
        if os.path.isfile(p):
            rel = os.path.relpath(p, root)
            if rel not in found and p not in found.values():
                found[rel] = p
    return sorted(found.items())


def read_text(path):
    with open(path, "rb") as f:
        data = f.read()
    text = data.decode("utf-8", errors="replace").replace("\r\n", "\n")
    return text.rstrip() + "\n"


def cargo(*args):
    r = subprocess.run(["cargo", *args], stdout=subprocess.PIPE, check=False)
    if r.returncode != 0:
        sys.exit(f"third-party-notices: cargo {args[0]} failed")
    return r.stdout.decode("utf-8")


def trees(triple, roots):
    """{root package name: {(name, version)}} of the normal dependency trees."""
    args = ["tree", "--locked", "-e", "normal", "--target", triple]
    for r in roots:
        args += ["-p", r]
    # --no-dedupe: cargo tree otherwise lists a crate under the first root
    # only.
    args += ["--no-dedupe", "--prefix", "depth", "--format", "{p}"]
    out, cur = {}, None
    for line in cargo(*args).splitlines():
        m = re.match(r"(\d+)(\S+) v(\S+)", line)
        if not m:
            continue
        if m.group(1) == "0":
            cur = out.setdefault(m.group(2), set())
        cur.add((m.group(2), m.group(3)))
    return out


def bin_package(meta, members, name):
    for p in meta["packages"]:
        if p["id"] not in members:
            continue
        for t in p["targets"]:
            if t["name"] == name and "bin" in t["kind"]:
                return p
    return None


def write_notices(meta, tree, triple, outdir, binary, missing):
    """Write OUTDIR/THIRD-PARTY-BINARY.txt; add to `missing` each crate
    with no licence text. Returns the number of third-party crates."""
    by_nv = {}
    for p in meta["packages"]:
        by_nv.setdefault((p["name"], p["version"]), []).append(p)
    found = []
    for nv in tree:
        if nv not in by_nv:
            sys.exit(f"third-party-notices: cargo tree names {nv[0]} {nv[1]}, cargo metadata does not")
        found += by_nv[nv]
    own = sorted({p["name"] for p in found if p["source"] is None})
    third = sorted(
        (p for p in found if p["source"] is not None),
        key=lambda p: (p["name"], p["version"], p["source"]),
    )

    out = []
    title = f"Third-party software in {binary}"
    out += [title, "=" * len(title), ""]
    out += [
        f"{binary}, built for {triple}, is built from the Kiseki crates",
        "named below, which are under the MPL-2.0 (the file LICENSE), and",
        f"from the {len(third)} third-party crates listed after them, each",
        "under the licence expression (SPDX) its own Cargo.toml names. The",
        "text of each crate's licence files follows the list.",
        "",
        "Kiseki crates: " + ", ".join(own),
        "",
        "Third-party crates:",
        "",
    ]
    width = max((len(f"{p['name']} {p['version']}") for p in third), default=0)
    for p in third:
        nv = f"{p['name']} {p['version']}"
        out.append(f"  {nv:<{width}}  {p['license'] or 'no licence named'}")
    out.append("")

    given = {}  # text -> "crate version file" where it was first given
    for p in third:
        nv = f"{p['name']} {p['version']}"
        out += ["", "-" * 72, nv, "-" * 72]
        src = p["source"]
        if not src.startswith("registry+https://github.com/rust-lang/crates.io-index"):
            out.append(f"Source: {src}")
        out.append(f"Licence: {p['license'] or 'none named in its Cargo.toml'}")
        files = licence_files(p)
        if not files:
            files = override_files(p)
            if files:
                out.append("The crate ships no licence file; these texts are from its")
                out.append("repository at the version's commit.")
        if not files:
            missing.append(nv)
            continue
        for rel, path in files:
            text = read_text(path)
            if text in given:
                out.append(f"{rel}: the same text as {given[text]}.")
                continue
            given[text] = f"{nv} {rel}"
            out += ["", f"=== {rel} ===", "", text.rstrip("\n"), ""]

    path = os.path.join(outdir, f"THIRD-PARTY-{binary}.txt")
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out).rstrip("\n") + "\n")
    return len(third)


def main():
    if len(sys.argv) < 4:
        sys.exit(__doc__.split("\n\n")[1])
    triple, outdir, bins = sys.argv[1], sys.argv[2], sys.argv[3:]
    meta = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                            "--filter-platform", triple))
    members = set(meta["workspace_members"])
    roots = {}
    for b in bins:
        p = bin_package(meta, members, b)
        if p is None:
            sys.exit(f"third-party-notices: no workspace package has a binary {b}")
        roots[b] = p["name"]
    found = trees(triple, sorted(set(roots.values())))
    os.makedirs(outdir, exist_ok=True)
    missing = []
    for b in bins:
        tree = found.get(roots[b])
        if not tree:
            sys.exit(f"third-party-notices: cargo tree showed no tree for {roots[b]}")
        n = write_notices(meta, tree, triple, outdir, b, missing)
        print(f"{b}: {n} third-party crates")
    if missing:
        sys.exit("third-party-notices: no licence text for "
                 + ", ".join(sorted(set(missing)))
                 + f": add the texts from the crate's repository in {OVERRIDES}/<name>-<version>/")


if __name__ == "__main__":
    main()
