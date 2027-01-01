#!/usr/bin/env bash
# Stages a release of the SDK: the one version every artifact shares, the version's checks, and the tag.
# It stages only, and never publishes: it pushes nothing, tags nothing remotely, makes no GitHub release
# and uploads no package; publishing is the owner's alone to decide (plan §26, G2).
#
#   tools/release.sh --dry-run        rehearse the release in a throwaway clone of the tree, the tree's
#                                     changes committed there: nothing of the tree or its repository is
#                                     written (the build tools' shared caches are used as any build uses
#                                     them), and the clone goes when the run ends
#   tools/release.sh --stage          the owner's run: stage the release in the repository itself, at its
#                                     fetched main's tip, which makes the release's own commit on that one
#                                     and tags it X.Y.Z there, unpushed, and keeps what it staged — the
#                                     proof repository, every asset of the GitHub release and its notes —
#                                     in the repository's ignored release/X.Y.Z, for its owner to publish
#                                     from with the commands the run's last lines name.
#                                     A run names one of the two, so no run tags a repository it was not
#                                     told to. The run holds the machine's release lock on the repository
#                                     for its whole life: a release stages one version of one tree once,
#                                     so a second staging run of it is refused, naming the lock, not
#                                     queued — its reads would have moved by the time it could start
#   … --repo <path>                   the CraftBridge repository to stage or rehearse in place of this
#                                     checkout, so a rehearsal can stand after release tags this checkout
#                                     does not hold
#
# The one version (D-27) is the one written in `rust/Cargo.toml`: Cargo answers it for every crate of the
# workspace, and every one of them must answer the same one, since the artifacts share one native library
# and are never mixed. The same string goes to Gradle on the command line as the `craftbridge.version`
# property every publish task refuses to run without (android/sdk/build-logic), where it outranks every
# other place Gradle reads a property from, and comes back read from each published AAR's own module
# metadata. It is the tag as well. A Swift package carries its version in no file: SwiftPM takes it from
# the tag of the repository it resolves the package from, and reads the manifest at the root of that tag's
# tree, where main holds nothing of a platform (PD19). So the tag names a commit of the release's own
# (D-24): its one parent is the released commit of main, and all it adds is a root Package.swift, written
# from ios/sdk's, whose targets are the sources under ios/sdk and whose binary target is the zip on this
# repository's release. The commit stands on no branch: main and the work tree stay as they were.
#
# What a release may be is settled before anything is built. CHANGELOG.md must still hold the release's
# rows under [Unreleased] — that section is what becomes the version's — and no section for the version,
# which would say it was released once. Each row stands under a heading of its kind, written by hand
# (AGENTS.md §11), and the headings give the release its class: a row under `### Breaking changes`, a change
# that breaks what a release shipped, takes the next major version, one under `### Added` the next minor,
# and the rest a minor or a patch; a major version with no breaking change is refused too, since major is
# what breaking changes take. Only the headings named below stand there, and no row stands under none, so
# no misspelt heading hides a break. A first release is 0.1.0 and holds no `### Breaking changes`: no
# release stands before it to break. Past it a version is the next one of its class after the newest
# release, (major+1).0.0, major.(minor+1).0 or major.minor.(patch+1), and tags are exactly X.Y.Z.
#
# The steps run in the one list at the end of this script, each standing alone. The tag is the last step
# that writes, and the run's one write to the repository's history: every step before it reads the
# repository, or writes only the run's own folder and the build folders git ignores, and a run that does
# not pass removes the tag it made, so a run that fails, or is stopped, at any step leaves no tag. The
# release's artifacts stand in that list now, every one an asset of the one GitHub release: the two release
# AARs with the metadata and the POM Gradle published beside each, taken out of the proof repository the run
# already holds rather than built again; the host command line a binding's tests record the SDKs' answers
# with; the XCFramework zip with the checksum SwiftPM will verify; and the file of places, which says to
# whatever builds against the release where its Android libraries and its Swift package stand. Beside them
# stand the release's notes, which say what ships and how large each thing is, what the acceptance phones
# recorded, and the release's own rows from CHANGELOG.md, or where they stand when they are more than GitHub
# takes. The last step before the tag reads all of it, and stops the run at a file that holds an absolute
# home-folder path. Where each of them stands in the run's folder is
# named once, and the run's last lines name them in the commands that publish them. Every step takes the
# version from `version`, which one step reads once and no
# step can change, so a release runs this one script start to finish and no step moves for their coming.
#
# Which releases stand, GitHub says: the run asks it for the tags it holds, and is refused, naming the fetch
# that mends it, in a repository that lacks one of them. The run fetches nothing itself.
#
# A release's sizes are recorded in its tag, as the tag's message, which the next release reads back: the
# tag is what the owner pushes to publish the release, so the sizes travel with it and are kept nowhere else
# by hand. A release more than 10 % larger in any artifact than the newest release before it flags that
# artifact in the release's notes with both sizes (plan §9), the first release says it has no previous
# one, and a previous release whose tag records no readable sizes fails the run before anything is built,
# so before the tag.
#
# A release's own first-preview, export and memory figures are measured by the owner before G2, not by this
# script: they need the release's own build run ten times on both acceptance phones, which a release run cannot
# hold (the comment above `figures_file` says why). The owner runs the measuring tests on the commit the release
# will tag, the Swift `RealAppBaselineTests` through `tools/ios-device-test.sh --swift -- --filter
# RealAppBaselineTests`, whose line stands in `swift-tests.log` of its CRAFTBRIDGE_DEVICE_LOGS folder, and the
# Kotlin `BaselineOnDevice` on the Xiaomi through `am instrument -w -e only '^baseline: the running'`, whose line
# stands in what that prints, and adds each run's output to `release/figures/<version>.txt` with
# `cargo xtask release-figures add <file> <device id> <commit> <run output>`, which takes the run's one line out
# of it, holds it to the line `conformance/effects/baseline.toml` defines and writes it under the commit. The notes
# then set each phone's runs beside its record, only the runs made in the record's conditions, and flag a figure by
# that file's own `[comparison]` rule, which `cargo xtask release-figures judge` applies; a release with no such
# file, one whose file measured another commit, or one whose file holds no run, says in its notes that it was not
# measured, and one whose runs were made in other conditions than the record's says part of it was not compared.
set -euo pipefail
# Git exports its repository variables (GIT_DIR and the rest) to a hook and to whatever `git rebase --exec`
# or `git bisect run` starts. Every git command here must act on the repository the run was given.
# shellcheck disable=SC2046 # one variable name per word, split on purpose
unset $(git rev-parse --local-env-vars 2>/dev/null)
# shellcheck source=tools/env.sh
source "$(dirname "$0")/env.sh"
# A `--repo` path is the caller's, so it is read from the folder the run started in.
caller="$PWD"
# The script itself, named so the name outlives the moving of the next line: a staging run starts itself
# again under the lock, by this name.
script="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
cd "$CRAFTBRIDGE_ROOT"

usage() {
  echo "usage: tools/release.sh --dry-run|--stage [--repo <path>] — rehearse the release rust/Cargo.toml versions in a throwaway clone, or stage it in the repository, which tags it there (the owner's run); the script's header tells what each form does" >&2
}

# Every line the script says, in its one shape. A rehearsal says so in the shape.
say() { printf 'release%s: %s\n' "$run_kind" "$1"; }
# Each line of a text, which may be empty, said as a line of its own.
say_each() {
  local line
  while IFS= read -r line; do
    [ -z "$line" ] || say "$line"
  done <<<"$1"
}
fail() { say "$1"; exit 1; }

run_kind="" mode="" repo=""
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run | --stage)
      # A run is one of the two: a staging run that also meant to rehearse would tag what it only tried.
      [ -z "$mode" ] || {
        usage
        exit 64
      }
      mode="$1"
      ;;
    --repo)
      shift
      # A run stages or rehearses one repository, named by a path: a second name contradicts the first,
      # and an empty one would silently name this checkout, which is the repository --repo was given to
      # stand away from.
      [ $# -gt 0 ] && [ -n "$1" ] && [ -z "$repo" ] || {
        usage
        exit 64
      }
      repo="$1"
      ;;
    *)
      usage
      exit 64
      ;;
  esac
  shift
done
# A run that names neither tags nothing: a repository is tagged only when its owner asks for it.
[ -n "$mode" ] || {
  usage
  exit 64
}
# Every tool a release cannot do without, named before anything is read or written, since a release
# without one would otherwise fail only at the step that first calls it, far from its cause. The message
# names the tool and no fix: tools/doctor.sh reports none of jq, git and zip, and the swift it reaches
# only through the Xcode it checks.
for tool in jq git swift zip; do
  command -v "$tool" >/dev/null 2>&1 || fail "no $tool on PATH"
done

src="${repo:-$CRAFTBRIDGE_ROOT}"
top="$(git -C "$caller" -C "$src" rev-parse --show-toplevel 2>/dev/null)" || fail "$src is no git repository"
[ -f "$top/rust/Cargo.toml" ] || fail "$src holds no rust/Cargo.toml: it is no CraftBridge repository"
src="$top"
# A release stages one version of one tree once: two staging runs of one repository read the same newest
# release and both mean to tag the version after it, and a run that fails takes back what it reads as its
# own tag — so the second would refuse the first's version mid-flight, or undo its tag, in the one place
# either writes: the repository. So a staging run holds the machine's lock on the repository for its
# whole life, through `cargo xtask release-lock` — the machine's one lock, the same `cargo xtask
# device-lock` and `cargo xtask simulator` hold theirs through, not a second one — and takes it before
# reading or writing anything of the release. A second run is refused at its start, in words naming the
# lock, and not queued: waiting would only start it on the version, the changelog and the tip the first
# has just moved. The lock stands for the repository and not this checkout — every linked worktree of one
# shares the very tags a staging run writes — so it is named by the repository's one shared git folder,
# its path hashed because a lock file takes a name and no path. A rehearsal writes nothing to a repository
# and so takes no lock.
if [ "$mode" = --stage ]; then
  common="$(git -C "$src" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" ||
    fail "$src names no git folder of its own to lock while it is staged"
  git_common="$(cd "$common" 2>/dev/null && pwd -P)" || fail "$src's git folder $common is gone"
  lock_name="$(printf '%s' "$git_common" | git hash-object --stdin)"
  # The run under the lock is the one the lock command started this script for: the variable it set names
  # the lock and its own process, of which only the script it started has that process for a parent — so
  # neither an exported variable nor a run started inside a run passes for the holder. The command runs in
  # the background, so this run stays the caller it watches: interrupted, this run ends, and it ends the
  # run under the lock after that run's own cleanup, and lets the lock go only then.
  if [ "${CRAFTBRIDGE_RELEASE_LOCK:-}" != "$lock_name:$PPID" ]; then
    lock_bin="$(mktemp -d "${TMPDIR:-/tmp}/craftbridge-release-lock.XXXXXX")"
    # The lock tool's folder goes as this run ends, through env.sh's one exit trap: a plain removal would
    # end this run on the 0 bash 3.2 hands an unset variable's stop, and read as a staged release.
    craftbridge_remove_on_exit "$lock_bin"
    trap 'exit 1' HUP INT TERM
    craftbridge_xtask_build "$lock_bin" || fail "the build of the release-lock tool failed"
    say "staging $src under release lock $lock_name"
    (
      # A hangup belongs to the terminal ending this run, not to the run under the lock; that one is
      # ended by the command above, which asks it its own way.
      trap '' HUP
      exec "$lock_bin/debug/xtask" release-lock "$lock_name" -- bash "$script" --stage --repo "$src"
    ) &
    run_status=0
    wait "$!" || run_status=$?
    # This run's own part, starting the run under the lock, is done: it ends as that run did.
    craftbridge_passed=1
    exit "$run_status"
  fi
  craftbridge_start_no_git_monitor
fi
# The commit the release tags: what stands committed in a staging run, and the rehearsed tree's own
# commit in a rehearsal.
commit="$(git -C "$src" rev-parse -q --verify 'HEAD^{commit}')" || fail "$src has no commit to release"

# Everything a run makes stands in one folder of its own — a rehearsal's clone, the build folders and the
# proof Maven repository, the assets of the release and its notes — which ends as its
# mode promises: a rehearsal's folder goes however the run ends, since nothing a rehearsal writes stands
# to be kept, while a staging run's folder is the release it staged, and a passed staging run's moves into
# the repository's own ignored release folder, `release/<version>`, named at the end, for its owner to
# publish from — publishing is the owner's alone (plan §26, G2), so the run stages everything and
# publishes nothing. The folder the run works in stands in the temporary folder, which the system empties
# of what nobody has opened for days, so a staged release never stays there: the owner's publish may come
# days later. The tag a run makes goes with
# it when the run does not pass: a release stopped or refused after its tag is no release, and its tag
# would read as one, so the next run would refuse the version as released. A run has passed only when it
# said so, ended on 0 and left its folder as its mode promises: the pass mark and the status the exit
# trap records (tools/env.sh) are read as the trap reads them, and since the trap removes the run's
# folder after this function, the folder goes or moves here first. A pass whose folder would not go or
# move has to say its own failure, which a failing cleanup says — the trap reads it as a run that left
# something behind, and ends even a 0-status run non-zero; a run already failing has its own status to
# speak, so this function only fails for a pass that ended wrongly, and a failed run keeps no tag either.
tag_made=""
release_commit=""
staged=""
# shellcheck disable=SC2329 # tools/env.sh's exit trap calls it by the name handed to craftbridge_remove_on_exit
removing_a_failed_runs_tag() {
  if [ -z "$tag_made" ]; then
    return 0
  fi
  if [ "${craftbridge_passed:-}" = 1 ] && [ "$craftbridge_status" = 0 ] && ending_the_run_folder; then
    # The pass ended its folder as its mode promised: there is nothing left to take back.
    return 0
  fi
  removing_the_tag_if_still_ours
  # A staging run that did not end as promised keeps nothing staged, what a move left half-made included:
  # the version's release folder stood nowhere when the run began (settling_where_the_release_stands),
  # and the release lock kept every other staging run off it since. What a rehearsal leaves behind, the
  # trap's own removal of the run's folder fails over, which fails the run the same way.
  if [ "$mode" = --stage ]; then
    rm -rf "$run"
    if [ -n "${move_began:-}" ]; then
      rm -rf "$staged"
    fi
  fi
  if [ "${craftbridge_passed:-}" = 1 ] && [ "$craftbridge_status" = 0 ]; then
    # The run's last words said where its release would stand; these take them back.
    say "the release could not be moved to stand in ${staged:-$run}: nothing is kept staged and the tag ${tag_made} is taken back, so the run fails"
    return 1
  fi
  return 0
}
# shellcheck disable=SC2329 # reached through removing_a_failed_runs_tag, which its own trap-call note keeps quiet
removing_the_tag_if_still_ours() {
  # Only the tag naming the commit this run made is this run's own to take back: a tag of the same name on
  # another commit is somebody else's release and stays, and a run stopped between naming the tag
  # here and git making it has made no tag to take back.
  if [ "$(git -C "$repo" rev-parse -q --verify "refs/tags/$tag_made^{commit}")" = "$release_commit" ]; then
    git -C "$repo" tag -d "$tag_made" >/dev/null
  fi
}
# shellcheck disable=SC2329 # reached through removing_a_failed_runs_tag, which its own trap-call note keeps quiet
ending_the_run_folder() {
  # A rehearsal's folder goes with it: a folder that will not go is a run that failed, and fails its tag
  # too. A staging run's folder is its staged release, and it moves to its release folder on the pass: a
  # move that cannot be made is a release that cannot stand staged where its owner will look, so that run
  # fails too and keeps no tag, exactly as a rehearsal's stubborn folder does. A folder standing there
  # already would take the run inside it rather than be replaced, so the move is made only into nothing.
  if [ "$mode" = --dry-run ]; then
    rm -rf "$run"
  else
    rm -rf "${run:?}/$run_temporary" || return 1
    if [ -e "$staged" ]; then
      return 1
    fi
    mkdir -p "$(dirname "$staged")" || return 1
    # From here a failed move may have left part of the release in its folder, which is this run's own.
    move_began=1
    mv "$run" "$staged"
  fi
}
run="$(mktemp -d "${TMPDIR:-/tmp}/craftbridge-release.XXXXXX")"
craftbridge_remove_on_exit "$run" removing_a_failed_runs_tag

# A rehearsal works on a clone, so nothing of the tree or its repository is written. The changes are read
# with git's plumbing, which never writes the index back, as `git diff` and `git status` refresh it, and
# with renames read as the removal and the addition they are, so no old path stays in the clone. The
# clone holds what was committed and the tree may hold more, which is what a rehearsal rehearses, so the
# changes are copied in and committed there: a tag names a commit, and the commit tagged is the tree that
# was built. The clone keeps no remote, so nothing it does can reach the repository it came from.
rehearsing_in_a_clone() {
  local file
  repo="$run/repo"
  git clone -q --no-checkout -- "$src" "$repo" || fail "the rehearsal could not clone $src"
  git -C "$repo" remote remove origin
  git -C "$repo" checkout -q --detach "$commit"
  while IFS= read -r -d '' file; do
    if [ -e "$src/$file" ]; then
      mkdir -p "$repo/$(dirname "$file")"
      cp "$src/$file" "$repo/$file"
    else
      rm -f "$repo/$file"
    fi
  done < <(
    git -C "$src" diff-index --name-only --no-renames -z "$commit"
    git -C "$src" ls-files --others --exclude-standard -z
  )
  git -C "$repo" add --all
  if ! git -C "$repo" diff --cached --quiet; then
    git -C "$repo" -c user.name="release rehearsal" -c user.email="rehearsal@invalid" \
      -c commit.gpgSign=false -c core.hooksPath=/dev/null commit -q -m "The tree the release rehearses"
    commit="$(git -C "$repo" rev-parse --verify 'HEAD^{commit}')"
  fi
}
if [ "$mode" = --dry-run ]; then
  run_kind=" (dry run)"
  # The rehearsal's cargo builds into its own folder, so nothing of the tree's build folder is written.
  export CARGO_TARGET_DIR="$run/cargo-target"
  rehearsing_in_a_clone
  say "rehearsing the tree of $src in a clone, as the commit $commit"
else
  [ -z "$(git -C "$src" status --porcelain)" ] || fail "$src has changes that are not committed: a release stages the commit it tags"
  # A release stamps main, and main moves only through a merged pull request (AGENTS.md §12): a tree
  # below its tip releases less than main ships, and a tree above it stamps work no review has merged.
  # The script never fetches — a fetch is the owner's read of the repository, not the release's write —
  # so the tip it holds to is the one this repository last fetched; a stale fetch reads as a stale tip.
  origin_main="$(git -C "$src" rev-parse -q --verify 'refs/remotes/origin/main^{commit}')" ||
    fail "$src holds no fetched origin/main: a release stages main's tip, so fetch main into it first"
  [ "$commit" = "$origin_main" ] ||
    fail "$src does not stand at the tip of origin/main, which stands at $origin_main: a release stages main's tip, not $commit"
  repo="$src"
  # Each tree builds into its own rust/target (env.sh), and the tree being staged is that tree, not this
  # checkout: when --repo names another tree, building into this checkout's target leaves the other tree's
  # xtask standing in this tree's build folder, and the next gate run here would run it. Staged in its own
  # tree, the release's builds join the builds that tree's own scripts make.
  export CARGO_TARGET_DIR="$repo/rust/target"
fi
# The run's folder, the tree it stages, the commit it tags and the mode it runs in are settled now, and no
# later step can move them: the clean-up reads them all, to take back the run's own tag and to end the
# run's folder as its mode promises, so a step that pointed one elsewhere would leave the run's tag
# standing, take back another's, or leave standing a folder no run said where it stands.
readonly run repo commit mode

# Each version's three numbers, or failure: a release tag is exactly X.Y.Z, and no other spelling is a
# version — no leading zeros either, which make `08` one number that tools read two ways, and no number of
# more than 18 digits, which bash's whole numbers can neither compare nor count on from: such a tag would be
# the newest release when git lists it first and passed over when it does not, so which release came last
# would turn on the order a setting of git's lists the tags in.
X1="" X2="" X3=""
split_version() {
  if [[ $1 =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
    local part
    for part in "${BASH_REMATCH[@]:1}"; do
      case "$part" in
      0 | [1-9]*) ;;
      *) return 1 ;;
      esac
      [ "${#part}" -le 18 ] || return 1
    done
    X1="${BASH_REMATCH[1]}" X2="${BASH_REMATCH[2]}" X3="${BASH_REMATCH[3]}"
    return 0
  fi
  return 1
}

# The release the repository's tags hold as the newest, or none. Tags are exactly X.Y.Z (AGENTS.md §11);
# any other tag names no release, and the script has no history but these.
#
# The repository's tags are all of them only once GitHub's are among them. A release's tag names a commit no
# branch holds, so no plain fetch brings it, and a repository nobody asked for it in would read a published
# version as one that never was. GitHub is asked at its address, since the repository's `origin` may be another's,
# and by nobody in particular, since anybody may read it: a question for a sign-in would only hold the run.
has_release=0
newest_major="" newest_minor="" newest_patch=""
reading_the_releases() {
  local published id tag unfetched=()
  published="$(GIT_TERMINAL_PROMPT=0 git -C "$src" ls-remote --tags --refs "$repository_url.git")" ||
    fail "git could not read which releases stand at $repository_url, and a version is the next one after them: run this again where git reaches it"
  while read -r id tag; do
    tag="${tag#refs/tags/}"
    split_version "$tag" || continue
    [ "$(git -C "$src" rev-parse -q --verify "refs/tags/$tag")" = "$id" ] || unfetched+=("+refs/tags/$tag:refs/tags/$tag")
  done <<<"$published"
  [ "${#unfetched[@]}" = 0 ] ||
    fail "$src does not hold every release tag as it stands at $repository_url: run \`$(printf 'git -C %q fetch --no-tags %s' "$src" "$repository_url.git")$(printf ' %s' "${unfetched[@]}")\`, then this again"
  while IFS= read -r tag; do
    split_version "$tag" || continue
    if [ "$has_release" = 0 ] || [ "$X1" -gt "$newest_major" ] ||
      { [ "$X1" -eq "$newest_major" ] && [ "$X2" -gt "$newest_minor" ]; } ||
      { [ "$X1" -eq "$newest_major" ] && [ "$X2" -eq "$newest_minor" ] && [ "$X3" -gt "$newest_patch" ]; }; then
      newest_major="$X1" newest_minor="$X2" newest_patch="$X3" has_release=1
    fi
  done < <(git -C "$repo" tag --list)
}

version=""
reading_the_version() {
  local json versions
  json="$(craftbridge_cargo_in "$repo/rust" metadata --format-version 1 --no-deps --locked)" ||
    fail "cargo metadata could not read $repo/rust"
  versions="$(printf '%s' "$json" | jq -r '[.packages[].version] | unique | join(" ")')" ||
    fail "jq could not read what cargo metadata answered"
  [ -n "$versions" ] || fail "$repo/rust answered no package to version"
  case "$versions" in
  *" "*) fail "every artifact takes one version, but the workspace's crates answer: $versions" ;;
  esac
  version="$versions"
  split_version "$version" || fail "$version is no version: tags are exactly X.Y.Z"
  # Every later step takes the version from here, and none can change it.
  readonly version
  say "rust/Cargo.toml versions every artifact $version"
}

# A version releases once, and its tag is that record. This stands before the changelog's own checks:
# a release's rows move to the version's section, so a re-release of a tagged version says the true
# reason — the tag already exists — and not "no [Unreleased] section".
refusing_a_released_version() {
  if [ "$has_release" = 1 ] && [ "$version" = "$newest_major.$newest_minor.$newest_patch" ]; then
    fail "$version is tagged already: a version releases once"
  fi
}

# Where a staging run's release stands once it has passed: the version's own folder in the repository's
# release folder, which git ignores, so a staged release is no change to the tree and stays where its
# owner publishes from until that owner moves it. A version stages once, so a folder already standing
# there is a release staged before — published or not — and this run refuses rather than mix the two.
# Named once and fixed, since the clean-up reads it to know what a failed run must not leave behind.
release_folder="release"
# Where the run's artifacts stand, named once here for every later step and for the run's last lines. The
# run's folder is what a staging run keeps, so these names are the release's shape: the proof repository
# Gradle publishes into; every asset of the GitHub release in one flat folder, since a release's assets are
# a flat list; and the release's notes. The zip takes its name from the framework the package's manifest
# declares, so it is named once where that is read (building_the_xcframework_zip).
proof_repository="$run/maven"
assets_folder="$run/assets"
notes_file="$run/notes.md"
settling_where_the_release_stands() {
  if [ "$mode" = --stage ]; then
    staged="$repo/$release_folder/$version"
    [ ! -e "$staged" ] ||
      fail "$staged stands already: a version stages once, so publish or move that release before staging $version again"
  fi
  mkdir -p "$assets_folder" "$run/$run_temporary" || fail "the folders of the release could not be made in $run"
  readonly staged proof_repository assets_folder notes_file
}

# Where a release stands once its owner has published it (PD3): on this repository's own GitHub release of
# the version's tag, whose assets anybody downloads with no account and no token, and in the tag itself,
# which is the Swift package. Named once here, and everything that names a place is made of these: the names
# the Android files are staged under, the zip's address in the root manifest, the notes, the commands the
# run ends with, and the file of places, so what that file says and what the owner publishes cannot differ.
release_repository="ChristopherLinnett/craftbridge"
repository_url="https://github.com/$release_repository"
releases_at="$repository_url/releases/download"
# The address of a library's file below that one, as the artifact pattern of a Gradle `ivy` repository says
# it. GitHub serves a release's assets as one flat list and lists no folder, so Gradle's Maven layout, a
# folder for each part of a coordinate, cannot stand there. The file part begins with `[artifact]` and not
# `[module]`, though the two read alike here: Gradle finds the files a module's metadata names beside the
# metadata only in a pattern whose file part begins so, and refuses every other as a layout it does not know.
library_pattern="[revision]/[artifact]-[revision](-[classifier]).[ext]"
readonly release_repository repository_url releases_at library_pattern
# The asset that pattern asks for: `library_asset <module> <extension>`, of a library's file at the
# release's version. No file a release ships has a classifier.
library_asset() {
  local asked="$library_pattern"
  asked="${asked//"[revision]"/$version}"
  asked="${asked//"[artifact]"/$1}"
  asked="${asked//"[ext]"/$2}"
  asked="${asked/"(-[classifier])"/}"
  printf '%s' "${asked#"$version/"}"
}

# The assets of the release, each staged only here: `staging_an_asset <file> <name>` copies it into the flat
# folder and reads the copy back against the bytes it was taken of. GitHub renames an asset whose name holds
# more than letters, digits, dots, dashes and underscores, or that begins or ends with a dot, and nothing
# would find it under its own name, so such a name is refused; so is a second asset of one name, which would
# take the first one's place.
release_assets=()
staging_an_asset() {
  # The ranges of the pattern below are ASCII's in this locale alone.
  local LC_ALL=C
  case "$2" in
  "" | .* | *. | *[!A-Za-z0-9._-]*)
    fail "the release cannot ship an asset named \"$2\": GitHub renames one whose name is not of letters, digits, dots, dashes and underscores alone, or begins or ends with a dot"
    ;;
  esac
  [ ! -e "$assets_folder/$2" ] || fail "$2 is staged already: a second asset of one name would take the first one's place"
  cp "$1" "$assets_folder/$2" || fail "$2 could not be copied into ${assets_folder#"$run/"}"
  cmp -s "$1" "$assets_folder/$2" || fail "$2 is not the copy it was taken of"
  release_assets+=("$2")
}

# The headings the rows of [Unreleased] stand under, each spelt here once: AGENTS.md §11's own heading
# for a change that breaks what a release shipped, then Keep a Changelog's. The first two decide a
# release's class.
breaking_heading="### Breaking changes"
added_heading="### Added"
headings=("$breaking_heading" "$added_heading" "### Changed" "### Deprecated" "### Removed" "### Fixed" "### Security")

unreleased=""
# The rows (`- ` items) of [Unreleased] that stand under one of its headings, or under none for "".
rows_under() {
  # The section is handed to awk whole, as a here-string: an awk a pipe fed could stop before its input
  # ends, and under `pipefail` the writer dying of SIGPIPE would make the count answer by timing.
  awk -v heading="$1" '/^### / { under = $0; next } /^- / && under == heading { n++ } END { print n + 0 }' <<<"$unreleased"
}
changelog_rows=0 breaking_rows=0 added_rows=0
reading_the_changelog() {
  local heading name known listed=""
  [ -f "$repo/CHANGELOG.md" ] || fail "the repository has no CHANGELOG.md: every user-visible change adds a line to it"
  grep -Eq '^## \[Unreleased\][[:space:]]*$' "$repo/CHANGELOG.md" ||
    fail "CHANGELOG.md has no [Unreleased] section: a release's rows stand there, and become the version's section"
  unreleased="$(awk '/^## \[Unreleased\][[:space:]]*$/{f=1; next} f && /^## /{f=0} f' "$repo/CHANGELOG.md")"
  changelog_rows="$(printf '%s\n' "$unreleased" | grep -c '^- ' || true)"
  [ "$changelog_rows" -gt 0 ] ||
    fail "CHANGELOG.md holds no rows under [Unreleased]: the release's rows stand there, and become the version's section"
  for name in "${headings[@]}"; do
    listed="${listed:+$listed, }$name"
  done
  while IFS= read -r heading; do
    known=0
    for name in "${headings[@]}"; do
      if [ "$heading" = "$name" ]; then known=1; fi
    done
    [ "$known" = 1 ] ||
      fail "CHANGELOG.md's [Unreleased] holds the heading \"$heading\", none of those its rows stand under ($listed): a release takes its class from them"
  done < <(printf '%s\n' "$unreleased" | grep '^###' || true)
  [ "$(rows_under "")" = 0 ] ||
    fail "CHANGELOG.md holds rows under [Unreleased] that stand under no heading: each stands under the heading of its kind, which gives a release its class"
  breaking_rows="$(rows_under "$breaking_heading")"
  added_rows="$(rows_under "$added_heading")"
  # A section for the version is the release's own section: Keep a Changelog dates one ("## [0.1.0] -
  # 2026-11-01"), so anything but whitespace after the bracketed version is that date, not a different
  # heading; any spelling of the version's own section says the version was released once.
  if grep -Eq "^## \[${version//./\\.}\]([[:space:]].*)?$" "$repo/CHANGELOG.md"; then
    fail "CHANGELOG.md has a section for $version already: those rows were released once, and a version releases once"
  fi
  say "CHANGELOG.md holds the release's $changelog_rows rows under [Unreleased]: $breaking_rows under $breaking_heading, $added_rows under $added_heading"
}

checking_the_version_against_the_releases() {
  local released next_major next_minor next_patch
  if [ "$has_release" = 0 ]; then
    [ "$version" = "0.1.0" ] || fail "the first release is 0.1.0, and this is $version"
    [ "$breaking_rows" = 0 ] ||
      fail "the first release breaks no release, since none stands before it: the rows under $breaking_heading belong under the headings of their kind"
    say "$version is the first release"
    return 0
  fi
  released="$newest_major.$newest_minor.$newest_patch"
  next_major="$((newest_major + 1)).0.0"
  next_minor="$newest_major.$((newest_minor + 1)).0"
  next_patch="$newest_major.$newest_minor.$((newest_patch + 1))"
  case "$version" in
  "$next_major")
    [ "$breaking_rows" -gt 0 ] ||
      fail "$version is a major release, and CHANGELOG.md holds no row under $breaking_heading in [Unreleased]: after $released an addition is $next_minor and a fix is $next_patch"
    ;;
  "$next_minor" | "$next_patch")
    [ "$breaking_rows" = 0 ] ||
      fail "the release's rows under $breaking_heading take the major version: after $released that is $next_major, not $version"
    [ "$version" = "$next_minor" ] || [ "$added_rows" = 0 ] ||
      fail "the release's rows under $added_heading take a minor version: after $released that is $next_minor, not $version"
    ;;
  *)
    fail "$version is no version next after $released: after it come $next_major for a breaking change, $next_minor for an addition, or $next_patch for a fix"
    ;;
  esac
  say "$version stands after the release $released"
}

# The release before this one, read before anything is built: what each of its artifacts weighed, as its
# tag's message records it (recording_a_size). The owner publishes a release by pushing its tag, so the
# sizes ride along with it and no second list of them is kept. A previous release whose tag cannot answer
# sizes — a tag with no message, which `git tag --list` would answer with the commit's own, a message that is
# not a record of sizes, a line the record's rule refuses (adding_a_size) — fails the run here, since a
# release that quietly compared against nothing would flag nothing, which is what a release with no growth
# looks like.
previous_version="" previous_sizes=""
reading_the_previous_sizes() {
  local message first rest key bytes
  [ "$has_release" = 1 ] || return 0
  previous_version="$newest_major.$newest_minor.$newest_patch"
  [ "$(git -C "$repo" cat-file -t "refs/tags/$previous_version" 2>/dev/null)" = tag ] ||
    fail "the previous release $previous_version is a tag with no message, so it records no sizes: a release's sizes are the message of its tag, which the next release reads back"
  message="$(git -C "$repo" tag --list --format='%(contents)' "$previous_version")" ||
    fail "git could not read the message of the previous release's tag $previous_version"
  first="${message%%"$line_break"*}"
  [ "$first" = "$sizes_header" ] ||
    fail "the message of the previous release's tag $previous_version is no record of sizes: it begins \"$first\", not \"$sizes_header\""
  [ "$message" != "$first" ] || fail "the previous release $previous_version records no size: its message holds the header and no artifact"
  rest="${message#*"$line_break"}"
  while IFS="$field_break" read -r key bytes; do
    adding_a_size previous_sizes "the previous release $previous_version records" "$key" "$bytes"
  done <<<"$rest"
  say "the previous release $previous_version records the sizes of its artifacts: each artifact is held to growing no more than ${growth_allowance} % over them"
}

# The checks tool, built once into the run's folder and read by every step that needs a figure or a pin a
# shell cannot read by text: the pins Gradle runs on, and the per-device baseline a release's notes quote.
# It is no part of a release, so the step before the tag removes the build (removing_the_checks_build), and
# no step ever stages it.
checks_build="$run/xtask"
checks_tool=""
the_checks_are_built() {
  if [ -n "$checks_tool" ]; then
    return 0
  fi
  # Built in the tree being released, which xtask judges the tree it runs for by.
  craftbridge_xtask_build "$checks_build" "$repo/rust" ||
    fail "the checks could not build to read what the release reads through them"
  checks_tool="$checks_build/debug/xtask"
}

# The native libraries the AARs ship, built by the tree's own tools/build-android.sh before any AAR is
# made, as the XCFramework is built by the tree's own builder: the gate's and the AARs' one build, never a
# second one (plan §23). Which crate is the distribution library, which Android targets it is built for and
# where its libraries are packaged are that script's and its xtask's definitions alone, so an AAR filled
# some other way would carry bytes no gate ever compiled — and an AAR filled with nothing would ship an app
# that opens to no engine, which is why the publish is refused below rather than the folders patched here.
# --keep-bindings, as for the XCFramework below: the committed bindings are part of the tree the tag
# versions, and the AARs compile them as they stand.
building_the_android_native_libraries() {
  with_the_run_temporary bash "$repo/tools/build-android.sh" --keep-bindings ||
    fail "the Android native libraries could not be built from the tree being released"
}

# The AARs prove their own version: the publish tasks take the `craftbridge.version` property and refuse
# every publish without it, the proof repository stands inside the run's folder beside no repository
# anyone else reads, and what reaches it is read back. Gradle runs on the catalog's JDK, which the pins
# hand to JAVA_HOME.
proving_the_aar_versions() {
  local modules module published_name dir read_version pins aar_path shipped_module native_check
  the_checks_are_built
  # The pins belong to the tree being released, and xtask judges the tree it runs for by where its
  # binary was built, so the pins are read from inside that tree rather than this checkout's.
  # The read is captured whole, not streamed: a pins command that fails writes no pins, and only its
  # own exit status says so — through a process substitution the status would vanish, and env.sh would
  # report a pin missing from a file that holds it, pointing the reader at the wrong file.
  pins="$(cd "$repo" && env -u CRAFTBRIDGE_ROOT "$checks_tool" pins)" ||
    fail "the pins Gradle runs on could not be read from $repo"
  # xtask refuses a pin its files lack before it prints any, so a pins command that ends on 0 has printed
  # every pin, and lines env.sh's reader cannot read are that command's fault, which env.sh would lay on a
  # file that holds the pin. So its one reader judges the lines apart first, and the release says why.
  [ -n "$pins" ] || fail "the pins command for $repo ended on 0 and printed nothing"
  (craftbridge_load_pins <<<"$pins") >/dev/null 2>&1 ||
    fail "the pins command for $repo printed no pins the build reads, beginning: $(head -n 1 <<<"$pins")"
  craftbridge_load_pins <<<"$pins"
  (
    cd "$repo/android/sdk" &&
      ./gradlew --no-daemon --warning-mode=fail --console=plain \
        publishReleasePublicationToLocalProofRepository \
        "-Pcraftbridge.version=$version" "-Pcraftbridge.localRepo=$proof_repository"
  ) || fail "the AARs could not publish at $version"
  [ -d "$proof_repository" ] || fail "nothing reached the proof repository: no publication published"
  modules="$(find "$proof_repository" -name '*.module' -type f | sort)"
  [ -n "$modules" ] || fail "nothing reached the proof repository: no Gradle module metadata was published"
  while IFS= read -r module; do
    read_version="$(jq -r '.component.version' "$module")" || fail "jq could not read ${module#"$proof_repository/"}"
    published_name="$(basename "$module" .module)"
    dir="$(dirname "$module")"
    [ -f "$dir/$published_name.aar" ] ||
      fail "${dir#"$proof_repository/"} holds no ${published_name}.aar: the publication shipped no AAR to version"
    [ "$read_version" = "$version" ] ||
      fail "${module#"$proof_repository/"} reads version $read_version, not the release's $version"
    # The AAR that reached the proof repository is read for its own part, through the same check the
    # publish task runs: the metadata says which module published it, and the check answers what that
    # module's AAR must hold — for the module that packages the SDK's native library, that library under
    # every ABI the toolchain names. Read here as well as there, because the release answers for the AAR
    # that landed, not for the task that should have stopped it: an AAR that reached the repository
    # without its library, by a publish its check did not stand before, is this run's failure.
    aar_path="$dir/$published_name.aar"
    shipped_module="$(jq -er '.component.module' "$module")" ||
      fail "${module#"$proof_repository/"} names no module its AAR can be checked as"
    native_check="$(
      cd "$repo" && env -u CRAFTBRIDGE_ROOT "$checks_tool" aar-native-libraries "$JAVA_HOME/bin/jar" "$shipped_module" "$aar_path"
    )" || fail "${native_check##*"$line_break"}"
    say "${native_check##*"$line_break"}"
    say "the proof repository's ${module#"$proof_repository/"} reads version $read_version, with its AAR beside it"
  done <<<"$modules"
}

# One line per artifact the release's notes weigh: its name, where it stands in the run's folder, and where it
# is asked for — the coordinate for an AAR, the address its bytes are served at for any other. The notes are
# written from this one list, so nothing they say about what ships is said in two places. An asset that only
# says where another stands, an AAR's metadata and POM and the file of places, is no artifact of its own.
# bash 3.2 writes no tab inside double quotes, and no line break inside the ${x:+…} that grows a list:
# these two names are what the lists are built with and read with, this one and the lines the checks print
# for the notes, so no step spells a separator itself.
line_break=$'\n'
field_break=$'\t'
release_artifacts=""
naming_an_artifact() {
  local field
  # A field holding a separator would be read back as another field or another artifact, so a note would
  # name what no app can ask for: whatever names the artifact — a manifest, Gradle's metadata, the run's
  # folder — is refused here, for every artifact alike, rather than split when the notes read it. A field
  # of nothing is refused too: the tab that reads fields back is blank to `read`, which drops an empty
  # field and shifts the ones after it, so a path would be read as the address.
  for field in "$@"; do
    case "$field" in
    *"$field_break"* | *"$line_break"*)
      fail "the release's $1 is named with a tab or a line break in \"$field\": the list of what ships holds one artifact a line, its fields a tab apart"
      ;;
    *[![:space:]]*) ;;
    *)
      fail "the release's $1 is named with an empty field: the list of what ships holds a name, a place and an address for each artifact"
      ;;
    esac
  done
  release_artifacts="${release_artifacts:+$release_artifacts$line_break}$1$field_break$2$field_break$3"
}

# The Android libraries of the release: the AARs of the version, taken out of the proof repository the run
# already holds rather than built again, each with the metadata Gradle resolves it by and its POM. A second
# build would ship bytes the run never proved, and the release would say of one artifact what another's
# bytes were. Where an app asks for an AAR is what Gradle's own module metadata beside it says, the file the
# step before read its version from, and never a reading of the folders it stands in. Every AAR there is
# taken through these gates, so one with no metadata, a coordinate of which a part is empty or holds the
# colon that joins them, or published at another version is refused rather than carried under this
# release's name. Each file must bear the name the release's one pattern asks for (library_asset): the
# metadata names the AAR by the name it was published under, and that is the name Gradle downloads. All of
# them stand in one group, the one the file of places names.
library_group=""
staging_the_android_libraries() {
  local aars aar name metadata coordinate module extension file asked
  aars="$(find "$proof_repository" -name '*.aar' -type f | sort)"
  [ -n "$aars" ] || fail "nothing reached the proof repository: the release has no AAR to stage"
  while IFS= read -r aar; do
    name="$(basename "$aar")"
    metadata="${aar%.aar}.module"
    [ -f "$metadata" ] ||
      fail "${aar#"$proof_repository/"} stands beside no ${metadata##*/}: no metadata says where an app asks for it"
    coordinate="$(jq -er '.component | [.group, .module, .version] | select(all(type == "string" and length > 0 and (contains(":") | not))) | join(":")' "$metadata")" ||
      fail "${metadata#"$proof_repository/"} names no group, module and version to ask for $name at"
    [ "${coordinate##*:}" = "$version" ] ||
      fail "${aar#"$proof_repository/"} is published at $coordinate, not at the release's $version: a release ships the AARs at its own version and no other"
    [ "${library_group:-${coordinate%%:*}}" = "${coordinate%%:*}" ] ||
      fail "${aar#"$proof_repository/"} is published at $coordinate, not in the group $library_group: an app reads the release's libraries as one group"
    library_group="${coordinate%%:*}"
    module="${coordinate#*:}"
    module="${module%:*}"
    asked="$(library_asset "$module" aar)"
    [ "$(jq -r '[.variants[].files[]?.url] | unique | join(" ")' "$metadata")" = "$asked" ] ||
      fail "${metadata#"$proof_repository/"} names other files than $asked: an app downloads the files the metadata names, and the release ships that one"
    for extension in aar module pom; do
      file="${aar%.aar}.$extension"
      asked="$(library_asset "$module" "$extension")"
      [ -f "$file" ] || fail "${aar#"$proof_repository/"} stands beside no ${file##*/}: the release ships it with each AAR"
      [ "${file##*/}" = "$asked" ] ||
        fail "${file#"$proof_repository/"} is not named $asked, as an app asks for $coordinate"
      staging_an_asset "$file" "$asked"
    done
    naming_an_artifact "$name" "$assets_folder/$name" "$coordinate"
    say "the release's $name stands in ${assets_folder#"$run/"} with its metadata and POM: the bytes the proof repository holds, as an app asks for them at $coordinate"
  done <<<"$aars"
}

# The host command line a binding's tests record what the SDKs answer with, refusals in their kinds
# (conformance/effects/README.md), built by the tree's own tools/answers.sh: the one build of it, which a
# binding runs too, so the release ships no bytes another build made. It runs on the kind of machine it was
# built on, the one the release is staged on, so its name says that machine's target beside the version, and
# it stands beside the AARs.
staging_the_host_answers() {
  local built host name
  built="$(with_the_run_temporary bash "$repo/tools/answers.sh")" ||
    fail "the host command line could not be built from the tree being released"
  host="$(craftbridge_in "$repo/rust" rustc --print host-tuple)" ||
    fail "rustc could not name the target the host command line was built for"
  name="${built##*/}-$version-$host"
  staging_an_asset "$built" "$name"
  naming_an_artifact "$name" "$assets_folder/$name" "$releases_at/$version/$name"
  say "the release's $name stands in ${assets_folder#"$run/"}: the host command line tools/answers.sh built, for $host"
}

# The run's own temporary folder, for the tools that leave theirs behind: SwiftPM's commands, the
# builder's among them, leave temporary folders and lock files in the one they are given and remove none
# of them, so given this one, what they leave stands in the run's folder and goes with the run, a staged
# release's included (ending_the_run_folder).
run_temporary="tmp"
with_the_run_temporary() {
  TMPDIR="$run/$run_temporary" "$@"
}
swift_package() {
  with_the_run_temporary swift package "$@"
}

# The XCFramework the package's binary target stands for, zipped for the release with the checksum SwiftPM
# will verify on it. The builder is the tree's own tools/build-xcframework.sh — the gate's and the
# package's one builder, never a second build: which crate is the distribution library, which targets
# it is built for and which CPU each is built at are that script's and its xtask's definitions alone
# (plan §22), so a release that joined the framework some other way would ship bytes no gate ever
# compiled. --keep-bindings because the committed bindings are part of the tree the tag versions: a
# release that regenerated them would be editing the very tree it stages.
swift_package_folder="ios/sdk"
binary_path="" zip_name="" zip_path="" zip_url="" zip_checksum=""
building_the_xcframework_zip() {
  local binaries manifest built
  # dump-package is the official reader: the release parses no manifest text itself.
  manifest="$(swift_package dump-package --package-path "$repo/$swift_package_folder")" ||
    fail "swift package dump-package could not read $repo/$swift_package_folder"
  binaries="[$(printf '%s' "$manifest" | jq -c '.targets[] | select(.type == "binary")')]"
  # One binary target holds the release's framework: two would leave the release guessing which of
  # two the app is to download, and a source manifest already in the url form is a package released
  # before anything was built to release.
  [ "$(printf '%s' "$binaries" | jq 'length')" = 1 ] ||
    fail "$repo/$swift_package_folder declares no single binary target for the release's XCFramework: the release cannot say which bytes its checksum is taken of"
  binary_path="$(printf '%s' "$binaries" | jq -r '.[0].path // ""')"
  [ -n "$binary_path" ] ||
    fail "$repo/$swift_package_folder declares its binary target as a url: the source declares the framework the build joins, in the folder it joins it; the url and its checksum belong to the manifest a release writes (D-24)"
  with_the_run_temporary bash "$repo/tools/build-xcframework.sh" --keep-bindings ||
    fail "the XCFramework could not be built from the tree being released"
  [ -d "$repo/$swift_package_folder/$binary_path" ] ||
    fail "tools/build-xcframework.sh left no $binary_path where the package's binary target reads it"
  # Named for the framework it holds and the release it belongs to, so a download, a note and a
  # checksum can all quote one name.
  zip_name="$(basename "$binary_path" .xcframework)-$version.xcframework.zip"
  built="$run/$run_temporary/$zip_name"
  # Zipped from the folder that holds the framework, so the archive opens straight to the
  # .xcframework bundle at its root, which is the shape SwiftPM unpacks; -X keeps Mac metadata out of
  # the bytes every app will one day verify one checksum against.
  (cd "$repo/$swift_package_folder/$(dirname "$binary_path")" && zip -q -X -r "$built" "$(basename "$binary_path")") ||
    fail "the XCFramework could not be zipped into $built"
  staging_an_asset "$built" "$zip_name"
  zip_path="$assets_folder/$zip_name"
  zip_checksum="$(swift_package compute-checksum "$zip_path")" ||
    fail "the checksum of $zip_path could not be computed"
  zip_url="$releases_at/$version/$zip_name"
  # The bytes, their checksum and their one address are settled here, and no later step can move them:
  # the manifest written next can only be written of what stands here.
  readonly zip_name zip_path zip_url zip_checksum
  naming_an_artifact "$zip_name" "$zip_path" "$zip_url"
  say "the release's XCFramework is zipped as $zip_name with the checksum $zip_checksum"
}

# What the root manifest says (D-24), as SwiftPM reads a manifest: ios/sdk's own, read by `dump-package` and
# taken in whole, bar what a release must change. The targets are those a product reaches, each with its
# sources named from the repository's root; the binary target names the zip the release serves and its
# checksum in place of the folder a checkout builds the framework in; and there is no package dependency.
# So the tests, the module they share and the package that reads their corpus are left out, and an app
# fetches nothing it does not use. A target of a product that took a package, or a product of one, would need
# that dependency here: `dependencies_of` refuses it by name, for the change that brings it to say how.
# shellcheck disable=SC2016 # jq's own variables
released_manifest='
  def dependencies_of: .name as $target | .dependencies[]
    | .byName[0]? // error("the target \($target) depends on more than targets of the package by their names, which the root manifest does not write");
  . as $source
  | def reached: . as $names
      | ($names + [$source.targets[] | select(.name | IN($names[])) | dependencies_of] | unique)
      | if . == $names then . else reached end;
    ([.products[].targets[]] | unique | reached) as $shipped
  | del(.packageKind)
  | .dependencies = []
  | .targets = [.targets[] | select(.name | IN($shipped[]))
      | if .type == "binary" then del(.path) + {url: $url, checksum: $checksum}
        else .path = $folder + "/" + (.path // "Sources/" + .name) end]'
# The text of that manifest. It writes the fields ios/sdk's manifest uses and no more: the text is read back
# by the same `dump-package` and must answer what is above to the byte, so a field that manifest gains and
# this does not write stops the release instead of being lost.
# shellcheck disable=SC2016 # jq's own variables
manifest_text='
  def listed: map(tojson) | join(", ");
  "// swift-tools-version: \(.toolsVersion._version)

// Written by tools/release.sh for the release \($version) from \($folder)/Package.swift, where a change to it belongs.
// Swift Package Manager reads the manifest at the root of the tag it resolves, so it stands in the commit the tag
// names and in no other: the package is under \($folder), and main holds nothing of a platform at its root.

import PackageDescription

let package = Package(
    name: \(.name | tojson),
    platforms: [\(.platforms | map({ios: ".iOS"}[.platformName] + "(\(.version | tojson))") | join(", "))],
    products: [
\(.products | map("        .library(name: \(.name | tojson), targets: [\(.targets | listed)]),\n") | add)    ],
    targets: [
\(.targets | map(if .type == "binary"
      then "        .binaryTarget(\n            name: \(.name | tojson),\n            url: \(.url | tojson),\n            checksum: \(.checksum | tojson)),\n"
      else "        .target(\n            name: \(.name | tojson),\n            dependencies: [\([.dependencies[].byName[0]] | listed)],\n            path: \(.path | tojson)),\n"
      end) | add)    ],
    swiftLanguageModes: [\(.swiftLanguageVersions | map(".v" + .) | join(", "))]
)"'
readonly swift_package_folder released_manifest manifest_text

# What the release adds to the repository's history bears one name, the script's own fixed one, given in the
# variables git takes a name from before any setting, since the push makes it public: a `committer.name` or
# `committer.email` of the owner's outranks `user.name` and `user.email`, and a `GIT_COMMITTER_*` variable
# outranks both, so either would put the owner's own name there.
as_the_release() {
  GIT_AUTHOR_NAME="CraftBridge release" GIT_AUTHOR_EMAIL="release@invalid" \
    GIT_COMMITTER_NAME="CraftBridge release" GIT_COMMITTER_EMAIL="release@invalid" git -C "$repo" "$@"
}

# The root manifest, written beside the ios/sdk of the released commit, as an app's checkout of the tag will
# hold the two, and read there as an app's SwiftPM reads it.
root_manifest="Package.swift"
checkout="$run/$run_temporary/checkout"
writing_the_root_manifest() {
  local source released
  # The checksum is taken of the bytes again at the moment they are promised to the manifest: a zip that
  # changed since — by a hand, a step, a failing disk — fails here, rather than a package shipping a
  # checksum that stands for bytes no run ever read.
  [ "$(swift_package compute-checksum "$zip_path")" = "$zip_checksum" ] ||
    fail "$zip_path is no longer the bytes its checksum $zip_checksum was taken of: nothing is written that promises checksums no longer standing for them"
  mkdir -p "$checkout" || fail "$checkout could not be made to write the root manifest in"
  git -C "$repo" archive "$commit" -- "$swift_package_folder" | tar -x -C "$checkout" ||
    fail "the commit $commit could not be written out from its $swift_package_folder"
  source="$(swift_package dump-package --package-path "$checkout/$swift_package_folder")" ||
    fail "swift package dump-package could not read the $swift_package_folder of $commit"
  released="$(jq -S --arg folder "$swift_package_folder" --arg url "$zip_url" --arg checksum "$zip_checksum" "$released_manifest" <<<"$source")" ||
    fail "the root manifest could not be made of $swift_package_folder/Package.swift"
  jq -r --arg folder "$swift_package_folder" --arg version "$version" "$manifest_text" <<<"$released" >"$checkout/$root_manifest" ||
    fail "the root $root_manifest could not be written"
  [ "$(swift_package dump-package --package-path "$checkout" | jq -S 'del(.packageKind)')" = "$released" ] ||
    fail "the root $root_manifest does not read as $swift_package_folder/Package.swift does, bar what a release changes: that manifest says something the release does not write"
  # `describe` looks for each target's sources at the path the manifest names, where dump-package reads the text alone.
  swift_package --package-path "$checkout" describe >/dev/null ||
    fail "SwiftPM does not find the package's sources from the root $root_manifest"
  say "the root $root_manifest is written from $swift_package_folder/Package.swift: its products are $(jq -r '[.products[].name] | join(", ")' <<<"$released"), its sources those under $swift_package_folder, and its binary target $zip_url at that checksum"
}

# The release's own commit, which its tag names and an app's SwiftPM checks out (D-24): the released commit
# with one file more, the root manifest. It is made of git's plumbing, which moves no branch and touches
# neither the index nor the work tree, so the repository stands as it did but for objects no name reaches
# until the tag does.
making_the_release_commit() {
  local manifest tree
  [ -z "$(git -C "$repo" ls-tree --name-only "$commit" -- "$root_manifest")" ] ||
    fail "the commit $commit holds a $root_manifest at its root already: nothing of a platform stands there but in a release's own commit"
  manifest="$(git -C "$repo" hash-object -w --no-filters "$checkout/$root_manifest")" ||
    fail "git could not take the root $root_manifest"
  tree="$(
    {
      git -C "$repo" ls-tree "$commit"
      printf '100644 blob %s\t%s\n' "$manifest" "$root_manifest"
    } | git -C "$repo" mktree
  )" || fail "git could not add the root $root_manifest to the tree of $commit"
  release_commit="$(as_the_release commit-tree -p "$commit" -m "CraftBridge $version" \
    -m "The commit $commit with the Swift package's manifest at the root, where Swift Package Manager reads it. Written by tools/release.sh; no branch holds it." "$tree")" ||
    fail "git could not make the release's commit on $commit"
  readonly release_commit
  [ "$(git -C "$repo" rev-parse "$release_commit^@")" = "$commit" ] ||
    fail "the release's commit $release_commit is no child of $commit alone"
  [ "$(git -C "$repo" diff-tree -r --name-status "$commit" "$release_commit")" = "A$field_break$root_manifest" ] ||
    fail "the release's commit $release_commit changes more of $commit than the root $root_manifest it adds"
  say "the release's commit $release_commit adds the root $root_manifest to $commit, and stands on no branch"
}

# The file of places: what whatever builds against a release reads to find it, so nobody copies a place out
# of this script. It ships with the release, and each value in it is the one the release was staged by.
# `commit` is the commit of main that was released, which the tag's own commit has for its one parent.
places_name="craftbridge-release.json"
writing_the_places() {
  jq -n --arg version "$version" --arg commit "$commit" --arg group "$library_group" \
    --arg releases "$releases_at" --arg pattern "$library_pattern" --arg package "$repository_url" '{
      schema: 1,
      version: $version,
      commit: $commit,
      android: {group: $group, repository: $releases, layout: "github-release", pattern: $pattern},
      swift: {package: $package}
    }' >"$run/$run_temporary/$places_name" || fail "$places_name could not be written"
  staging_an_asset "$run/$run_temporary/$places_name" "$places_name"
  say "$places_name says where the release stands: its Android libraries on the release of $repository_url, its Swift package in the tag there"
}

# What a release records of its sizes, and how a growth is judged: the one definition, which the reader
# above, the notes and the tag all go through. The record is a header line, then one line an artifact, its
# name with the release's version taken out — the names of the AARs and the zip carry the version, so the
# name itself would never meet the next release's — and its bytes, a tab apart. The allowance is plan §9's.
sizes_header="CraftBridge artifact sizes in bytes: one artifact a line, its name with the release's version taken out, a tab, its size"
growth_allowance=10
# The most digits a size may have. A growth is weighed in bash's 64-bit whole numbers, which wrap past
# 9223372036854775807 with no error, and the notes print a size through awk, whose numbers hold whole
# numbers exactly only below 2^53, so a longer size would be compared, or said, as some other number;
# fifteen digits, under a petabyte, keep every product the comparison makes and every size awk prints
# inside both.
size_digits=15
artifact_key() {
  printf '%s' "${1//"$version"/VERSION}"
}
# The size a record holds for an artifact's key, or nothing: the one lookup in a record, which the refusal
# of a name twice, the comparison and the names a release no longer ships all make. It matches the key as
# the text it is, so no character of a name is read as a pattern or an escape.
size_recorded() {
  local record="$line_break$1$line_break"
  case "$record" in
  *"$line_break$2$field_break"*)
    record="${record#*"$line_break$2$field_break"}"
    printf '%s' "${record%%"$line_break"*}"
    ;;
  esac
}
# One line added to a record, the variable named first, under the record's one rule: a name, a size that is
# a whole number of bytes above zero with no more digits than a growth is weighed in, and no name twice. The
# record a release writes and the one it reads back both grow only here, so a release never writes a line
# the next one would refuse. The second argument says whose record it is, for the refusal's words.
adding_a_size() {
  local record whose key bytes current
  record="$1" whose="$2" key="$3" bytes="$4"
  case "$bytes" in
  "" | 0* | *[!0-9]*)
    fail "$whose \"$key\" at \"$bytes\" bytes: a size is a whole number of bytes above zero"
    ;;
  esac
  [ "${#bytes}" -le "$size_digits" ] ||
    fail "$whose \"$key\" at $bytes bytes: a size has at most $size_digits digits, the most a growth is weighed in"
  case "$key" in
  *[![:space:]]*) ;;
  *) fail "$whose a size with no artifact name" ;;
  esac
  current="${!record}"
  [ -z "$(size_recorded "$current" "$key")" ] || fail "$whose \"$key\" twice: each artifact has one size"
  printf -v "$record" '%s' "${current:+$current$line_break}$key$field_break$bytes"
}
# The record this release makes, written only here: one line for each artifact weighed.
sizes_now=""
recording_a_size() {
  adding_a_size sizes_now "this release, each artifact's name with its version taken out, records" "$(artifact_key "$1")" "$2"
}
# A size as the notes say it, every time they say one.
size_in_words() {
  awk -v bytes="$1" 'BEGIN { printf "%d bytes (%.1f MiB)", bytes, bytes / 1048576 }'
}
# One artifact against the same one of the previous release: a line of what it grew by when it grew more
# than the allowance, strictly, held in whole numbers so no rounding decides a release's flag, or a line
# saying the previous release has no size of it to compare. Both sizes have passed the record's rule
# (adding_a_size) by now, this one's recorded before it is compared.
growth_lines="" growth_flagged=0
comparing_with_the_previous() {
  local name before
  name="$1"
  [ -n "$previous_version" ] || return 0
  before="$(size_recorded "$previous_sizes" "$(artifact_key "$name")")"
  if [ -z "$before" ]; then
    growth_lines="${growth_lines:+$growth_lines$line_break}- \`$name\` has no size recorded in $previous_version, so it is not compared"
    return 0
  fi
  if [ "$(($2 * 100))" -gt "$((before * (100 + growth_allowance)))" ]; then
    growth_flagged=$((growth_flagged + 1))
    growth_lines="${growth_lines:+$growth_lines$line_break}- \`$name\` grew $(awk -v before="$before" -v now="$2" 'BEGIN { printf "%.1f", (now - before) * 100 / before }') % over $previous_version: $(size_in_words "$before") in $previous_version, $(size_in_words "$2") in $version"
  fi
}
# The notes' own section on growth.
growth_section() {
  local key dropped=""
  if [ -z "$previous_version" ]; then
    printf 'This is the first release: there is no previous release to compare any artifact'"'"'s size with.\n'
    return 0
  fi
  while IFS="$field_break" read -r key _; do
    [ -n "$(size_recorded "$sizes_now" "$key")" ] ||
      dropped="${dropped:+$dropped$line_break}- $previous_version recorded \`$key\`, which this release does not ship"
  done <<<"$previous_sizes"
  if [ "$growth_flagged" = 0 ]; then
    printf 'No artifact grew more than %s %% over the previous release, %s.\n' "$growth_allowance" "$previous_version"
  else
    printf 'Flagged: %s artifact(s) grew more than %s %% over the previous release, %s.\n' "$growth_flagged" "$growth_allowance" "$previous_version"
  fi
  [ -z "$growth_lines$dropped" ] || printf '\n'
  printf '%s\n' "$growth_lines${growth_lines:+${dropped:+$line_break}}$dropped"
}

# The release's own first-preview, export and memory figures (plan §9, §29). Measuring them needs the release's
# own build run on both acceptance phones, one of them reachable only wirelessly and the other behind a lock the
# machine's other runs take turns on, which no release run can hold for every release: a release run stages from
# a throwaway clone in minutes and holds the release lock, while a measurement is ten fresh installs a phone,
# minutes apart, on a phone left quiet. So the owner measures before G2, with the measuring tests the baseline
# was recorded with (`RealAppBaselineTests` and `BaselineOnDevice`, which print the run's line from
# `conformance/effects/baseline.toml` and nothing else), and adds each run's line to one file of the repository's
# ignored release folder, `release/figures/<version>.txt`, under the commit measured, through `cargo xtask
# release-figures add`; the run reads that file back through `cargo xtask release-figures judge`, which judges it
# by the baseline's own `[comparison]` rule, so this script holds neither the measuring, the file's format nor
# the rule, and only says the verdict. A release with no such file says so in its notes, as does one whose file
# measured another commit or holds no run.
figures_file=""
figures_flagged=0 figures_unjudged=0 figures_left_out=0 figures_text="" figures_said="" figure_line=""
# One figure's line, as the notes say it: what the runs' median and fastest were against the record's, and what
# the rule made of it. It sets `figure_line` and counts the flag in this shell, so a flag is never lost to a
# subshell.
saying_a_figure() {
  local id name median fastest record slowest percent verdict said
  IFS="$field_break" read -r _ id name median fastest record slowest percent verdict <<<"$1"
  case "$verdict" in
  flagged)
    figures_flagged=$((figures_flagged + 1))
    figures_said="${figures_said:+$figures_said$line_break}\`$id\`'s \`$name\` is flagged: $percent % over the record's median, $median against $record"
    said="flagged: more than $allowance % above the record's median, and the fastest run is slower than the record's slowest"
    ;;
  within) said="within the allowance, or the fastest run inside the record's range" ;;
  unheld) said="reported and never flagged on this phone (the record says why)" ;;
  uncompared)
    figures_unjudged=$((figures_unjudged + 1))
    said="reported and not compared: fewer than $allowance_runs runs in the record's conditions"
    ;;
  reported) said="reported: no release is held to it" ;;
  *) fail "the release-figures command for $repo printed a verdict no release note reads: $1" ;;
  esac
  figure_line="$(printf -- "  - \`%s\`: median %s (fastest %s) against the record's median %s (slowest %s), %s %%: %s" "$name" "$median" "$fastest" "$record" "$slowest" "$percent" "$said")"
}
# What the notes say of the release's own figures. The commit the file measured must be the one the release is
# of, or the figures are another build's.
release_figures_section() {
  local measured entry kind fields id platform runs compared figure left_out asked lines="" phones_measured=0
  figures_flagged=0 figures_unjudged=0 figures_left_out=0 figures_said=""
  # Read from the repository the run was given, never its rehearsal's clone, which holds no ignored file; the
  # version is known only once the steps before the notes have read it.
  figures_file="$src/$release_folder/figures/$version.txt"
  if [ ! -f "$figures_file" ]; then
    figures_text="This release was not measured: its own first-preview, export and memory figures were not run on the acceptance phones, so none is reported and none is flagged against the records above."
    figures_said="the release was not measured: no figures stand in ${figures_file#"$src/"}, so none is reported and none is flagged"
    return 0
  fi
  measured="$(cd "$repo" && env -u CRAFTBRIDGE_ROOT "$checks_tool" release-figures judge "$figures_file" "$commit")" ||
    fail "the figures measured for $version could not be read from $figures_file"
  [ -n "$measured" ] || fail "the release-figures command for $repo ended on 0 and printed nothing"
  while IFS= read -r entry; do
    IFS="$field_break" read -r kind fields <<<"$entry"
    case "$kind" in
    another)
      figures_said="the release was not measured: the figures in ${figures_file#"$src/"} were measured at the commit $fields, not at $commit, so none is reported and none is flagged"
      figures_text="This release was not measured: the figures offered for it were measured at the commit \`$fields\`, not at this release's commit \`$commit\`, so none is reported and none is flagged against the records above."
      return 0
      ;;
    device)
      IFS="$field_break" read -r id platform runs compared <<<"$fields"
      # A run that failed two conditions is one run left out, so the count is of the runs, not of the conditions.
      figures_left_out=$((figures_left_out + runs - compared))
      if [ "$runs" = 0 ]; then
        figures_unjudged=$((figures_unjudged + 1))
        lines="${lines:+$lines$line_break}- \`$id\` (${platform}): not measured, so none of its figures is reported or flagged"
      elif [ "$compared" = 0 ]; then
        phones_measured=$((phones_measured + 1))
        figures_unjudged=$((figures_unjudged + 1))
        lines="${lines:+$lines$line_break}- \`$id\` (${platform}): $runs fresh runs of this release, none made in the record's conditions, so none of its figures is reported or flagged"
      else
        phones_measured=$((phones_measured + 1))
        lines="${lines:+$lines$line_break}- \`$id\` (${platform}): $runs fresh runs of this release, $compared of them made in the record's conditions and compared"
      fi
      ;;
    outside)
      IFS="$field_break" read -r id figure left_out asked <<<"$fields"
      lines="$lines$line_break  - $left_out run(s) left out of the comparison: \`$figure\` did not meet the record's condition ($asked)"
      ;;
    figure)
      saying_a_figure "$entry"
      lines="$lines$line_break$figure_line"
      ;;
    *) fail "the release-figures command for $repo printed a line no release note reads: $entry" ;;
    esac
  done <<<"$measured"
  # A file of no run measured nothing, so it reads as no file does; it can only have been written by hand.
  if [ "$phones_measured" = 0 ]; then
    figures_text="This release was not measured: the file of its figures holds no run of it, so none is reported and none is flagged against the records above."
    figures_said="the release was not measured: ${figures_file#"$src/"} holds no run of it, so none is reported and none is flagged"
    return 0
  fi
  # What was not compared leads, so a release measured in part never reads as one that passed whole.
  if [ "$figures_unjudged" != 0 ]; then
    figures_text="Part of the release was not compared, so these figures are no pass: a phone that was not measured, or a figure of fewer than $allowance_runs runs made in the record's conditions, as listed below."
  elif [ "$figures_left_out" != 0 ]; then
    figures_text="Part of the release was not compared: $figures_left_out run(s) were made in other conditions than the record's and are left out, as listed below; every figure rests on at least $allowance_runs runs made in the record's conditions."
  else
    figures_text="Measured on the acceptance phones with the running example's own tests."
  fi
  if [ "$figures_flagged" != 0 ]; then
    figures_text="$figures_text Flagged: $figures_flagged figure(s) are slower than the records above allow."
  elif [ "$figures_unjudged" = 0 ] && [ "$figures_left_out" = 0 ]; then
    figures_text="$figures_text No figure is flagged against the records above."
  else
    figures_text="$figures_text No figure that was compared is flagged against the records above."
  fi
  if [ "$figures_unjudged" != 0 ]; then
    figures_said="${figures_said:+$figures_said$line_break}part of the release was not compared: a phone was not measured, or a figure rests on fewer than $allowance_runs runs made in the record's conditions"
  elif [ "$figures_left_out" != 0 ]; then
    figures_said="${figures_said:+$figures_said$line_break}part of the release was not compared: $figures_left_out run(s) were made in other conditions than the record's and are left out"
  fi
  figures_text="$figures_text$line_break${line_break}Each phone's median and fastest run of this release, beside the record's median and slowest run:$line_break${line_break}$lines"
}

# The release's notes, from one reading of what it ships: every artifact and the bytes it stands at as the
# notes are written, the record of each acceptance phone, the release's own rows from CHANGELOG.md, and the
# zip's address with the checksum SwiftPM verifies on it. Nothing is measured twice or said twice: the sizes
# are the bytes already staged, the baseline comes through the checks' one reader of that file for what
# reports it (`cargo xtask baseline`), and the rows are those the changelog step read — so the notes can say
# nothing the run did not prove, and a figure no reader can read stops the run rather than reaching a
# release. They are what the owner publishes the release with, so they say what the release is, and nothing
# of where it was staged (plan §9, §23, §29).
#
# GitHub refuses a release whose notes are longer than this many characters. The rows are what makes them long,
# and the tag's CHANGELOG.md holds them too, so notes that would pass the limit say where the rows stand
# instead of quoting them, rather than fail the owner's command when the tag is already pushed.
notes_limit=125000
writing_the_release_notes() {
  local baseline entry kind fields allowance allowance_runs records artifacts runs id platform phone system recorded line row name path asked bytes growth changed rows
  the_checks_are_built
  baseline="$(cd "$repo" && env -u CRAFTBRIDGE_ROOT "$checks_tool" baseline)" ||
    fail "the baseline the release's notes quote could not be read from $repo"
  [ -n "$baseline" ] || fail "the baseline command for $repo ended on 0 and printed nothing"
  # Each line is read by its first field, in the shell and whole: a line of a kind no note reads is refused,
  # never passed over.
  allowance="" allowance_runs="" records=""
  while IFS= read -r entry; do
    IFS="$field_break" read -r kind fields <<<"$entry"
    case "$kind" in
    allowance)
      IFS="$field_break" read -r allowance allowance_runs <<<"$fields"
      ;;
    device)
      IFS="$field_break" read -r id platform phone system recorded runs line asked <<<"$fields"
      records="${records:+$records$line_break}$(printf -- "- \`%s\` (%s) — %s, %s, %s fresh runs recorded %s\n  \`%s\`\n  a release is compared on the runs made in these conditions: %s" "$id" "$platform" "$phone" "$system" "$runs" "$recorded" "$line" "$asked")"
      ;;
    *)
      fail "the baseline command for $repo printed a line no release note reads: $entry"
      ;;
    esac
  done <<<"$baseline"
  [ -n "$allowance" ] || fail "the baseline command for $repo printed no allowance to hold a release to"
  [ -n "$records" ] || fail "the baseline command for $repo printed no device record for the notes to quote"
  artifacts=""
  while IFS="$field_break" read -r name path asked; do
    bytes="$(wc -c <"$path" | tr -d '[:space:]')" ||
      fail "$path could not be weighed for the release's notes"
    [ -n "$bytes" ] || fail "$path could not be weighed for the release's notes"
    recording_a_size "$name" "$bytes"
    comparing_with_the_previous "$name" "$bytes"
    row="$(printf -- "| \`%s\` | %s | %s |" "$name" "$(size_in_words "$bytes")" "$asked")"
    artifacts="${artifacts:+$artifacts$line_break}$row"
  done <<<"$release_artifacts"
  growth="$(growth_section)"
  release_figures_section
  {
    printf '# CraftBridge %s\n\n' "$version"
    printf "This release carries CraftBridge's Android libraries, the AARs below, each at the coordinate it is asked for and with the metadata Gradle resolves it by; the zip the Swift package's binary target downloads; and the host command line a binding's tests record the SDKs' answers with, for the target its name says. The Swift package is the tag \`%s\` itself. %s/blob/%s/README.md says what an app adds to take either, and \`%s\` says the same places to a tool.\n\n" "$version" "$repository_url" "$version" "$places_name"
    printf "Built by \`tools/release.sh\` from CraftBridge's commit \`%s\`. The tag names that commit's one child, which adds the Swift package's manifest at the root.\n\n" "$commit"
    printf 'Every artifact here reads %s.\n\n' "$version"
    printf '## What ships, and how large each is\n\n'
    printf '| Artifact | Size | Where it is asked for |\n| --- | --- | --- |\n'
    printf '%s\n' "$artifacts"
    printf '\n## Growth since the previous release\n\n'
    printf '%s\n' "$growth"
    printf "\nEach size above is recorded in the message of CraftBridge's tag \`%s\`, which the next release reads back to flag its own growth.\n" "$version"
    printf "\nThe zip is served at %s; the checksum SwiftPM verifies on it is \`%s\`.\n" "$zip_url" "$zip_checksum"
    printf '\n## What the acceptance phones recorded\n\n'
    printf "The running example as \`conformance/effects/baseline.toml\` defines it, one bullet per phone: what the phone is and ran, and its record's figures as a run on it prints them, each at the decimals the file gives it. A release is held to these records as that file says: each figure it marks \`flagged\` is flagged, on every platform its \`unheld_on\` does not name, when the median of at least %s fresh runs of the release, made in the conditions listed under the phone, is more than %s%% above the record's median and the fastest of those runs is slower than the record's slowest.\n\n" "$allowance_runs" "$allowance"
    printf '%s\n' "$records"
    printf '\n## This release'"'"'s own figures\n\n%s\n' "$figures_text"
    printf '\n## What changed\n\n'
  } >"$notes_file" || fail "$notes_file could not be written"
  changed="$unreleased" rows="quoted"
  # Weighed in bytes, of which no text holds fewer than characters.
  if [ "$(cat "$notes_file" - <<<"$changed" | wc -c)" -gt "$notes_limit" ]; then
    changed="This release has $changelog_rows changes, more than these notes can hold: they stand in its [CHANGELOG.md]($repository_url/blob/$version/CHANGELOG.md)."
    rows="pointed at, being more than a GitHub release's notes can hold"
  fi
  printf '%s\n' "$changed" >>"$notes_file" || fail "$notes_file could not be written"
  bytes="$(wc -c <"$notes_file" | tr -d '[:space:]')"
  [ "$bytes" -le "$notes_limit" ] ||
    fail "the notes of the release are $bytes bytes with none of CHANGELOG.md's rows in them: GitHub refuses a release whose notes are longer than $notes_limit characters"
  say "the notes of the release are written in ${notes_file#"$run/"}: each artifact weighed, the baseline of both phones read, and CHANGELOG.md's $changelog_rows rows $rows"
  # What the notes say of growth the run says too, in the notes' own words: a rehearsal's notes go with its
  # folder, so its own lines are all it leaves to read a flag in.
  say_each "$growth"
  # So is what it says of the release's own figures: a measured release's flags, or that it was not measured. A
  # release measured and found within says nothing here, as a release that grew nothing says nothing of growth.
  say_each "$figures_said"
}

# No file of the release names the user of the machine that built it by an absolute home-folder path (AGENTS.md
# §1): the gate holds that of the files git tracks, and nobody can take a published one back. Every file the run
# made for others is read, and what its archives pack: the assets, the proof repository, the notes and the root
# manifest the tag's commit adds. The check names each file that holds such a path, and never the path.
refusing_a_home_folder_path() {
  local found
  the_checks_are_built
  found="$(
    cd "$repo" && with_the_run_temporary env -u CRAFTBRIDGE_ROOT "$checks_tool" home-paths "$JAVA_HOME/bin/jar" "$run" \
      "${assets_folder#"$run/"}" "${proof_repository#"$run/"}" "${notes_file#"$run/"}" "${checkout#"$run/"}/$root_manifest"
  )" || {
    say_each "$found"
    fail "the release is not tagged: every file it publishes must be read and hold no absolute home-folder path"
  }
  say "$found"
}

# The checks were borrowed, not shipped: the build of them is no part of a release, so it goes from the run's
# folder before the release stands still. What a staging run keeps is the release, and no build of the
# checks — which stand there only because something had to ask the tree a question a shell cannot ask by text.
removing_the_checks_build() {
  rm -rf "$checks_build"
  checks_tool=""
}

# The tag is the release: what an app's SwiftPM resolves, and what the GitHub release stands on. It names the
# release's own commit and is read back from git.
tagging_the_release() {
  local tagged
  # Name the tag before making it, so a run stopped in the moment between the two still has a cleanup
  # that knows which tag to take back: bash hands a pending signal to the exit trap between commands,
  # and there the tag would exist while the cleanup still read none.
  tag_made="$version"
  # git refuses a tag that already stands, and a tag this run could not make is no tag of its own, even on
  # its commit: the run holds the repository's release lock whole, so a tag standing here was made beside
  # it — by a hand, or left by a run killed outright — and is no tag of this run's to take back.
  # An annotated tag, whose message is the record of this release's sizes (recording_a_size): the next
  # release reads it back, and pushing the tag publishes it with the release. It is never signed, like the
  # rehearsal's commit: the run asks nothing of the owner's configuration,
  # and a signing key would stop it for a passphrase. Its message is kept verbatim, because git's own
  # cleanup drops every line that begins with the comment character, which a setting can make any letter:
  # the record's header and the zip's name both begin with a C.
  as_the_release -c tag.gpgSign=false tag -a --cleanup=verbatim -m "$sizes_header$line_break$sizes_now" "$version" "$release_commit" || {
    tag_made=""
    fail "git could not tag $release_commit $version"
  }
  tagged="$(git -C "$repo" rev-parse -q --verify "refs/tags/$version^{commit}")" || fail "git holds no tag $version"
  [ "$tagged" = "$release_commit" ] || fail "the tag $version names $tagged, not the release's commit $release_commit"
  say "tagged $version, read back from git: the release's commit $release_commit, on $commit"
}

saying_what_was_staged() {
  say "every artifact this stage makes reads $version: the crates of rust/Cargo.toml, the AARs the proof repository holds and the release ships, the host command line, the XCFramework zip and the address the root manifest names it by, $places_name, the notes and the tag"
  if [ "$mode" = --dry-run ]; then
    say "the rehearsal wrote only its own folder, which goes now with its clone, its tag, its assets and its notes: nothing of $src was written"
  else
    say "the tag $version stands in $src, unpushed: nothing was pushed, no release was made and nothing was uploaded, which the owner decides"
    say "the release stands staged in $staged as the run ends, for its owner to publish from: its assets in ${assets_folder#"$run/"}, its notes in ${notes_file#"$run/"}, and the proof repository in ${proof_repository#"$run/"}"
  fi
}

# How the owner publishes the release, as the commands themselves, printed and never run (plan §26, G2): the
# tag first, since the GitHub release stands on it and `--verify-tag` refuses one the repository does not
# hold, then the release with every asset, which `gh` shows to nobody until the last is uploaded. Each names
# the account it acts as, since a machine's active login may be another (AGENTS.md §7). They are printed as
# they are run, without the run's own words before them.
saying_how_to_publish() {
  local folder name account
  folder="$src/$release_folder/$version"
  # shellcheck disable=SC2016 # the owner's shell runs it, not this one
  account='GH_TOKEN="$(gh auth token --user '"${release_repository%%/*}"')"'
  if [ "$mode" = --dry-run ]; then
    say "a staging run of this tree ends with the two commands that publish it, run in this order:"
  else
    say "these two commands publish it, run in this order:"
  fi
  # git reads no GH_TOKEN, and the sign-in its own helpers hold may be another account's. So this one command
  # asks gh alone, which answers with that token: an empty helper clears the ones before it
  # (gitcredentials(7)). It names the repository by address, since the checkout's `origin` may be another's.
  printf "%s git -C %q -c credential.helper= -c credential.helper='!gh auth git-credential' push %s refs/tags/%s\n" \
    "$account" "$src" "$repository_url.git" "$version"
  printf '%s gh release create %s --repo %s --verify-tag --title %q --notes-file %q' \
    "$account" "$version" "$release_repository" "CraftBridge $version" "$folder/${notes_file#"$run/"}"
  for name in "${release_assets[@]}"; do
    printf ' %q' "$folder/${assets_folder#"$run/"}/$name"
  done
  printf '\n'
}

# The release, step by step. A later stage joins this list before the tag, which stays the last write.
reading_the_releases
reading_the_version
refusing_a_released_version
settling_where_the_release_stands
reading_the_changelog
checking_the_version_against_the_releases
reading_the_previous_sizes
building_the_android_native_libraries
proving_the_aar_versions
staging_the_android_libraries
staging_the_host_answers
building_the_xcframework_zip
writing_the_root_manifest
making_the_release_commit
writing_the_places
writing_the_release_notes
refusing_a_home_folder_path
removing_the_checks_build
tagging_the_release
saying_what_was_staged
saying_how_to_publish
# The run passes here and ends here, with nothing between: bash 3.2 hands the exit trap a 0 for a
# statement that meets an unset variable, and a signal hands it the status of the command before, so a
# statement after the pass mark could fail, or be stopped, and the trap still read a pass and keep the tag.
craftbridge_passed=1
exit 0
