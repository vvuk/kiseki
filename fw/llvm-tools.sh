# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Sourced by the image guards (fw/check-tick-code.sh,
# fw/check-stack-frames.sh, fw/check-boot-stack.sh, fw/check-h7-ram.sh,
# fw/check-rp-ram.sh):
# `llvm_tool NAME` prints the path of an LLVM
# tool. Order: the tool on PATH, then the Rust toolchain's own copy
# (`rustup component add llvm-tools`: `<sysroot>/lib/rustlib/<host>/bin`,
# not on PATH by default). The caller's variables (OBJDUMP, NM, READOBJ)
# still win where the guard reads them. Fails when neither has it.
llvm_tool() {
    if command -v "$1" >/dev/null 2>&1; then
        command -v "$1"
        return
    fi
    _sysroot=$(cd "$(dirname "$0")" && rustc --print sysroot 2>/dev/null) || _sysroot=
    for _t in "$_sysroot"/lib/rustlib/*/bin/"$1"; do
        if [ -x "$_t" ]; then
            echo "$_t"
            return
        fi
    done
    echo "$1 not found on PATH or in the Rust toolchain (rustup component add llvm-tools)" >&2
    return 1
}
