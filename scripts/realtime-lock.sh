#!/bin/sh
# nextest wrapper for the serial step (`cargo test-realtime`, profile
# `realtime` in .config/nextest.toml; docs/development.md "Checks").
#
# Runs one test process ("$@": the test binary and its arguments) while
# holding an exclusive flock on a lock file that is the same for every
# workspace and every agent of this user on this machine, so two serial
# steps started from two workspaces never run two of their tests at once.
#
# The lock is held by flock(1), which runs the test as its child with the
# lock's descriptor closed (-o): a process the test leaves behind does not
# keep the lock. It is released when the test exits or is killed. The test
# runs through scripts/test-tmpdir.sh, as in every other profile.
#
# Exit status: the test's own (a test killed by a signal shows as 128 + the
# signal number); 75 when the wait for the lock ran out (WAIT_LIMIT); 1 when
# the wrapper itself cannot work (no flock, lock file not creatable). Every
# failure of the wrapper fails the test: it never passes without running it.
set -u

LOCK="/tmp/kiseki-realtime-$(id -u).lock"
# Under the profile's 300 s kill (60 s x 5), with room after the wait for the
# longest test: kiseki-machine's `realtime`, about 15 s alone plus at most
# 60 s of tries refused for a poor clock model (CLOCK_WITHIN there).
WAIT_LIMIT=200

if [ "$#" -eq 0 ]; then
    echo "realtime-lock: no test command given" >&2
    exit 1
fi
if ! command -v flock >/dev/null 2>&1; then
    echo "realtime-lock: flock(1) not found (util-linux); the serial step needs it" >&2
    exit 1
fi
if ! true >>"$LOCK"; then
    echo "realtime-lock: cannot create or open the lock file $LOCK" >&2
    exit 1
fi

# Only for the message: whether someone holds the lock right now.
if ! flock -n "$LOCK" true; then
    echo "realtime-lock: $(date +%T) waiting for $LOCK (another serial step is running a test; up to ${WAIT_LIMIT} s)" >&2
    waited=1
else
    waited=0
fi

flock -o -w "$WAIT_LIMIT" -E 75 "$LOCK" \
    sh -c 'if [ "$1" = 1 ]; then echo "realtime-lock: $(date +%T) got the lock" >&2; fi; shift; exec "$@"' \
    realtime-lock "$waited" "$(dirname "$0")/test-tmpdir.sh" "$@"
status=$?
if [ "$status" -eq 75 ]; then
    echo "realtime-lock: gave up after ${WAIT_LIMIT} s waiting for $LOCK; the test did not run." >&2
    echo "realtime-lock: holder: fuser -v $LOCK (or lsof $LOCK)" >&2
fi
exit "$status"
