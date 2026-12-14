#!/bin/sh
# nextest setup script: NO_COLOR=1 for every test (.config/nextest.toml;
# docs/development.md "CLI messages").
echo "NO_COLOR=1" >> "$NEXTEST_ENV"
