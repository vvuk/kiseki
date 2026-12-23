#!/bin/sh
# nextest wrapper for every test (.config/nextest.toml; docs/development.md
# "Checks"; the serial step's scripts/realtime-lock.sh runs its test through
# it too).
#
# Runs one test process ("$@": the test binary and its arguments) with a
# TMPDIR of its own and removes that directory when the test has ended,
# passed or failed, so tests leave nothing in the machine's /tmp. With
# KISEKI_KEEP_TMP set the directory stays and its path is printed. One left
# by a wrapper that was itself killed goes in a later run
# (scripts/nextest-setup.sh).
#
# Exit status: the test's own (a test killed by a signal shows as 128 + the
# signal number); 1 when the directory cannot be made (the test did not run).
set -u

# A short name: tests put Unix sockets in it (108 bytes for the whole path).
dir=$(mktemp -d "${TMPDIR:-/tmp}/ks-t.XXXXXX") || {
    echo "test-tmpdir: cannot make a temporary directory (no space or no inodes left? df -i ${TMPDIR:-/tmp}); the test did not run" >&2
    exit 1
}
# nextest signals the whole process group: the test gets the signal itself,
# and this shell must outlive it. A handler, unlike '', is not inherited.
trap : INT TERM HUP QUIT
TMPDIR=$dir "$@"
status=$?
if [ -n "${KISEKI_KEEP_TMP:-}" ]; then
    echo "test-tmpdir: kept $dir" >&2
else
    # The second try is for a directory a test left without permissions.
    rm -rf "$dir" 2>/dev/null || { chmod -R u+rwX "$dir"; rm -rf "$dir"; } 2>/dev/null
fi
exit "$status"
