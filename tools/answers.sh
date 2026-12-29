#!/usr/bin/env bash
# Builds the host command line that answers engine calls as the SDKs do — the conformance runner, whose
# `--answers` conformance/effects/README.md sets out — in the release profile, and prints the path of the
# binary on stdout (everything else goes to stderr). A binding's tests record what the SDKs answer with it,
# and tools/release.sh ships this build of it beside the libraries.
#
#   tools/answers.sh
#
# The binary goes to a folder of its own under rust/target, which no other build writes, so a gate building
# the runner meanwhile never replaces it under a caller; the intermediate artifacts stay in the shared build
# folder, as every build here keeps them (tools/env.sh).
set -euo pipefail
# shellcheck disable=SC2046 # one variable name per word, split on purpose
unset $(git rev-parse --local-env-vars 2>/dev/null)
# shellcheck source=tools/env.sh
source "$(dirname "$0")/env.sh"
cd "$CRAFTBRIDGE_ROOT"
# What ships is built as the gate builds it, for the reason tools/env.sh gives with the refusal.
craftbridge_refuse_switches || exit 1

# The host is named as a target, though cargo would build for it unasked: a target's flags then reach the
# binary alone, and the build scripts and macros of the build stay the ones the phones' libraries are built
# with, compiled once for all of them.
host="$(craftbridge_in "$CRAFTBRIDGE_ROOT/rust" rustc --print host-tuple)"
craftbridge_target_env "$host"
built="$CARGO_TARGET_DIR/answers"
CARGO_BUILD_BUILD_DIR="$CARGO_TARGET_DIR" craftbridge_cargo build --package craftbridge-effects-conformance \
  --release --locked --target "$host" --target-dir "$built" >&2
echo "$built/$host/release/craftbridge-effects-conformance"
craftbridge_passed=1
