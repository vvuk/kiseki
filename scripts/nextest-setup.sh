#!/bin/sh
# nextest setup script, once before the tests of every run
# (.config/nextest.toml).
# NO_COLOR=1 for every test (docs/development.md "CLI messages").
echo "NO_COLOR=1" >> "$NEXTEST_ENV"
# The tests' temporary directories (scripts/test-tmpdir.sh) older than a day:
# their wrapper was killed, or KISEKI_KEEP_TMP kept them. No test runs that
# long. (The slash: also where the temporary directory is a symlink.)
find "${TMPDIR:-/tmp}/" -maxdepth 1 -name 'ks-t.??????' -type d -user "$(id -u)" \
    -mmin +1440 -exec rm -rf {} + 2>/dev/null
exit 0
