#!/bin/sh
# Runs the official TUF conformance tests against the updater's TUF client.
#
#     tests/conformance.sh PATH_TO_TUF_CONFORMANCE_CHECKOUT
#
# Needs `faketime` and an environment with the test suite installed.
set -eu
suite=$(cd "$1" && pwd)
cd "$(dirname "$0")/../../.."
cargo build --quiet --locked --package crust-updater --example conformance
client="$PWD/target/debug/examples/conformance"
cp crates/crust-updater/tests/conformance.xfails "$client.xfails"
exec pytest -q "$suite/tuf_conformance" --entrypoint "$client"
