#!/bin/sh
set -eu
stage=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/browser-policy.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM
mise exec -- verus --no-cheating --no-external-by-default --compile \
    -o "$stage/policy" .chrono-harness/verification/browser_policy.rs
"$stage/policy" > "$stage/cases"
mise exec node@24 -- node .chrono-harness/verification/browser_policy.mjs "$stage/cases"
