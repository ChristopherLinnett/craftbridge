#!/usr/bin/env bash
# The one way the EffectCraft pin moves, and the whole upstream update after it (AGENTS.md §7, plan §24).
#
#   tools/update-upstream.sh <rev>
#
# <rev> is the id of a commit on official storytold/effectcraft main, in full or abbreviated. The script
# hands it to `cargo xtask upstream update` (rust/xtask/src/update.rs). Its steps 1 and 2, in
# rust/xtask/src/upstream.rs, fetch official main into the machine's read-only cache of the official
# repository when the cache does not reach <rev> yet, refuse a <rev> that is a branch, a tag or any name
# that moves, or a commit official main does not reach, then write the EffectCraft and FilmCraft pins,
# the [patch] tables, [profile.dev] and [profile.release] of rust/Cargo.toml from that revision's own manifest — copied,
# never retyped, the profiles without the comments that name a profile the update does not copy or a file this
# repository does not hold — seed rust/Cargo.lock from that revision's own lock, and let Cargo resolve CraftBridge's
# own crates on top (D-21). A pin that moves names the commit in full, however <rev> spells it; one that names
# it already keeps its spelling. FilmCraft is pinned to the revision EffectCraft itself names (plan §24),
# never to one of CraftBridge's choosing.
#
# Steps 3 to 7 follow in the same run (rust/xtask/src/update.rs), each named by what a person does with
# its result: 3, the adaptations of tools/adaptations.toml whose upstream items the revision change
# touched, listed with their diffs to be rechecked, each touched span with the lines it may lie at now,
# for the person to confirm, or why none can be proposed, and each item its file no longer holds with the
# files the change added that may hold it; the listed lines that only moved, with the lines they moved
# to, and the list's retired entries apart from the live ones, each with the upstream commit that
# replaced it; 4, the API surface and the facades regenerated and diffed against the surface the tree
# held; 5, the gate, each stage in turn in one run of
#   tools/ci.sh doctor rules rust_fmt rust_clippy rust_test conformance rust_mobile rust_deny generated plan_views guide_samples swift_format swift_build swift_lint android android_samples shell duplicates
# — every stage but those that need a device or a Linux runner, its conformance stage comparing the new
# revision's command line with the corpus; hosted CI runs the rest on the update's pull request, each
# left out for a reason rust/xtask/src/update.rs gives; 6, the record appended to
# docs/upstream-updates.md, whose gate line names each stage as failed, with no verdict or passed, and how
# tools/ci.sh ended where it did not exit 0, or that no verdict was recorded, and whose recheck lines the
# person completes; 7, run whatever step 5 said, every version of
# android/sdk/gradle/libs.versions.toml and of the Gradle wrapper
# that has a newer release, for a change of its own. A run on the revision the tree already holds stops
# after step 2: it fetches only what the cache lacks, and looks up no release. Its last line names what
# steps 1 and 2 wrote back, a generated table edited by hand among them, and says that nothing changed
# only when they wrote no byte.
#
# Exit codes: 0 for an update that stands, up to date, clean or with adaptations to recheck; 2 for a
# breaking API change, which makes the next release a major version; 1 for a failed gate, which the
# run's output names, and for a step that could not finish; 64 for a misused script. The update starts only
# where rust/Cargo.toml, rust/Cargo.lock and every generator's folder stand byte for byte as a checkout of
# HEAD writes them, and refuses, naming each that does not. A step from 1 to 4 that cannot finish puts them back as that commit holds them
# and names what it put back, so the tree holds the old pin again and a run on the same revision takes the
# revision afresh; from the gate on, the tree keeps the new pin. The update owns the checkout until it ends:
# the script takes the checkout's one lock before anything else, and every process it starts, the gate's
# included, inherits it and never takes it again, holding it with it until the last of them has ended; every
# other run that writes the checkout, a second update, a put-back run alone, `cargo xtask generate` or the
# XCFramework's build run alone, and a device run of the Swift package's tests while it builds them, waits for
# all of them, saying so (tools/env.sh, rust/xtask/src/swap.rs).
# Every file the update writes is replaced whole, written beside it and renamed over it, so a stop leaves
# the file as it stood or as written, never cut short. A run stopped in steps 1 to 4, by a signal or a crash, is put
# back before this script builds anything (tools/update-put-back.sh), since it may have left a manifest
# Cargo cannot read.
#
# Running the script again on the revision the tree already holds changes nothing byte for byte in a tree
# the script wrote; where it does write, its last line names what it wrote back. On a machine without the
# cache, that run is how the cache gets the pin. The `upstream`
# rule refuses a hand-written [patch] entry, a pin that is no official revision, and a registry, fork,
# path or other-commit copy of a pinned crate, together with any Cargo configuration that Cargo reads for
# a build in rust/ — the repository's own, one in a folder above the checkout, the cargo home's, a file
# those include, or the environment the gate runs in — carrying a [patch], a [source] replacement or
# paths of its own, so the script's output is the only form the gate accepts.
#
# Order matters when a pin gains or loses crates: run this script first, then let a crate manifest say
# `effectcraft-engine.workspace = true`. The workspace must parse for the script to build its own writer,
# so a manifest may never reference a pin before the script has written it.
#
# The cache is a bare clone outside the repository, a fetch cache and not a checkout: nothing builds from
# it and nothing edits it, and its git reads no machine or user git configuration, so no URL rewrite
# there can fill it from anywhere but the official repository. tools/env.sh gives it a path; a machine
# may aim CRAFTBRIDGE_UPSTREAM_CACHE elsewhere, at a bare clone of the official repository.
set -euo pipefail
# Git exports its repository variables to a hook and to what `git rebase --exec` starts; git commands
# here must act on the cache they are given, wherever the script was started from.
# shellcheck disable=SC2046 # one variable name per word, split on purpose
unset $(git rev-parse --local-env-vars 2>/dev/null)
# shellcheck source=tools/env.sh
source "$(dirname "$0")/env.sh"
cd "$CRAFTBRIDGE_ROOT"

if [ "$#" -ne 1 ]; then
  echo "usage: tools/update-upstream.sh <effectcraft-rev> — the id of the official storytold/effectcraft commit to build against" >&2
  exit 64
fi

# The checkout's one lock, before anything reads the tree: held by this script and everything it starts, so
# every other writer of the checkout waits until the update has ended.
craftbridge_hold_update_lock
# What a run stopped in steps 1 to 4 wrote goes back first, with git alone, under that lock.
tools/update-put-back.sh

# The writer of the tables builds from the workspace's own lock, `--locked`, so the build itself never
# rewrites the lock and a rerun on the same revision changes nothing; the pin itself then runs the resolve.
# It is built into a folder of this run only, as the gate builds it: a concurrent build would replace the
# shared binary this script is starting (tools/env.sh).
xtask_run="$(mktemp -d "${TMPDIR:-/tmp}/craftbridge-upstream.XXXXXX")"
craftbridge_remove_on_exit "$xtask_run"
# A writer that does not build is a step that could not finish, never Cargo's own exit code.
craftbridge_xtask_build "$xtask_run" || exit 1
"$xtask_run/debug/xtask" upstream update "$1"
craftbridge_passed=1
