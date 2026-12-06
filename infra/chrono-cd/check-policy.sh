#!/bin/sh
set -eu
cd "$(dirname "$0")"
stage=$(mktemp -d "${TMPDIR:-/tmp}/chrono-cd-policy.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM

rustup target add --toolchain 1.95.0 wasm32-unknown-unknown
rustup run 1.95.0 rustc --edition=2021 --crate-type=cdylib --target wasm32-unknown-unknown \
    -Copt-level=s -Cpanic=abort -Cstrip=symbols policy.rs -o "$stage/policy.wasm"
case "${1:-}" in
    '') cmp "$stage/policy.wasm" policy.wasm ;;
    --write) cp "$stage/policy.wasm" policy.wasm && chmod 644 policy.wasm ;;
    *) exit 2 ;;
esac
