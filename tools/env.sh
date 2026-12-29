# shellcheck shell=bash
# Sourced by every script in tools/: the environment the build runs in, resolved in one place so
# the doctor checks exactly what the gate then uses.

CRAFTBRIDGE_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CRAFTBRIDGE_ROOT

# A value the build cannot do without stops every script here, naming the file to fix, so no check can
# pass having checked nothing.
craftbridge_require() {
  if [ -z "$(printf '%s' "$2" | tr -d '[:space:]')" ]; then
    echo "tools/env.sh: no $1 in ${3#"$CRAFTBRIDGE_ROOT"/}" >&2
    exit 1
  fi
}

# A script's own folder for the run, `craftbridge_remove_on_exit <folder> [<cleanup>]`, removed on every way
# out of it, and the script's verdict kept. Bash 3.2, the bash macOS ships, ends a script that meets an unset
# variable under `set -u` with the status of its EXIT trap, which a plain removal leaves 0, so the script
# would pass having stopped half-way, the gate's whole run among them. So an end with 0 is a pass only once
# the script has said so, `craftbridge_passed=1` before it ends; every other end keeps its own status: an
# `exit` with one, a failure `set -e` stops on, a signal. A script that leaves more behind than its folder
# names its own cleanup, a function of the script, which runs first, while the folder is still there. It runs
# in a subshell under `set -e`, as a command of its own: inside the test of an `if`, a `!` or a `&&`, `set -e`
# stops nothing, and a failure would count only if it were the cleanup's last command; and inside the trap,
# bash 3.2 ends a subshell that meets an unset variable with 0 unless `set -e` is on in it. So an unset
# variable or any failing command ends only the cleanup, and the folder still goes. A cleanup that fails, or a
# folder that will not go, fails the run, since it left something behind. The trap is the script's one EXIT
# trap, for one folder, so a second call, which would take the first folder's place and leave it behind, is
# refused, as is a cleanup that names no function, which would never run; either refusal still removes the
# folder it was handed.
craftbridge_remove_on_exit() {
  if [ -n "${craftbridge_run_folder:-}" ]; then
    rm -rf "$1"
    echo "$(basename "$0" .sh): craftbridge_remove_on_exit is called once a run, and $craftbridge_run_folder is this run's folder: make $1 inside it" >&2
    exit 1
  fi
  craftbridge_run_folder="$1"
  craftbridge_run_cleanup=""
  craftbridge_passed=""
  craftbridge_status=1
  craftbridge_left=0
  trap 'craftbridge_status=$?
    set +e
    if [ -n "$craftbridge_run_cleanup" ]; then
      (set -e; "$craftbridge_run_cleanup")
      craftbridge_left=$?
    fi
    rm -rf "$craftbridge_run_folder" || craftbridge_left=1
    if [ "$craftbridge_status" = 0 ] && { [ "$craftbridge_left" != 0 ] || [ "${craftbridge_passed:-}" != 1 ]; }; then craftbridge_status=1; fi
    exit "$craftbridge_status"' EXIT
  if [ -n "${2:-}" ]; then
    if ! declare -F "$2" >/dev/null; then
      echo "$(basename "$0" .sh): craftbridge_remove_on_exit names the cleanup $2, which is no function" >&2
      exit 1
    fi
    craftbridge_run_cleanup="$2"
  fi
}

# The pins come from `cargo xtask pins` (rust/xtask/src/pins.rs), which parses rust/rust-toolchain.toml
# and the version catalog with the `toml` crate, the parser rustup itself reads the toolchain file with.
# No script picks a pin out of either file by text: a text reader knows one spelling of each value, while
# rustup and Gradle accept literal strings, inline tables and multi-line arrays alike. The caller runs the
# command — the doctor when its Rust checks pass, the gate before its stages — and pipes its output in;
# every pin the command must name is required here, so no check can pass having read nothing.
craftbridge_load_pins() {
  local line
  CRAFTBRIDGE_RUST_TARGETS="" CRAFTBRIDGE_ANDROID_TARGETS=""
  while IFS= read -r line; do
    case "$line" in
      rust-target=*) CRAFTBRIDGE_RUST_TARGETS="$CRAFTBRIDGE_RUST_TARGETS ${line#rust-target=}" ;;
      android-target=*) CRAFTBRIDGE_ANDROID_TARGETS="$CRAFTBRIDGE_ANDROID_TARGETS ${line#android-target=}" ;;
      android-compileSdk=*) CRAFTBRIDGE_ANDROID_API="${line#android-compileSdk=}" ;;
      android-minSdk=*) CRAFTBRIDGE_ANDROID_MIN_SDK="${line#android-minSdk=}" ;;
      android-buildTools=*) CRAFTBRIDGE_ANDROID_BUILD_TOOLS="${line#android-buildTools=}" ;;
      jdk=*) CRAFTBRIDGE_JDK_MAJOR="${line#jdk=}" ;;
    esac
  done
  local toolchain="$CRAFTBRIDGE_ROOT/rust/rust-toolchain.toml" catalog="$CRAFTBRIDGE_ROOT/android/sdk/gradle/libs.versions.toml"
  craftbridge_require "Rust targets" "$CRAFTBRIDGE_RUST_TARGETS" "$toolchain"
  craftbridge_require "android-compileSdk" "$CRAFTBRIDGE_ANDROID_API" "$catalog"
  craftbridge_require "android-minSdk" "$CRAFTBRIDGE_ANDROID_MIN_SDK" "$catalog"
  craftbridge_require "android-buildTools" "$CRAFTBRIDGE_ANDROID_BUILD_TOOLS" "$catalog"
  craftbridge_require "jdk" "$CRAFTBRIDGE_JDK_MAJOR" "$catalog"
  export CRAFTBRIDGE_RUST_TARGETS CRAFTBRIDGE_ANDROID_TARGETS CRAFTBRIDGE_ANDROID_API CRAFTBRIDGE_ANDROID_MIN_SDK CRAFTBRIDGE_ANDROID_BUILD_TOOLS CRAFTBRIDGE_JDK_MAJOR
  craftbridge_setup_java
}

# rustup installs whatever rust/rust-toolchain.toml names and the machine lacks — the toolchain, a
# component, a target — the moment it resolves that file, for any cargo call or rustup query inside rust/,
# before the doctor has named the gap or the gate has judged anything. The doctor and the gate report on
# the machine as they find it and leave it so: a missing target is a gap with its fix, never an install.
# rustup before 1.28.1 does not know the variable and installs as it always did.
export RUSTUP_AUTO_INSTALL=0

# A command run in a folder, under the toolchain rustup resolves there: `craftbridge_in <dir> <command…>`.
# rustup reads the pin of the folder a command runs in, unless RUSTUP_TOOLCHAIN stands over it, and it
# hands the toolchain it resolved to every command it starts as that variable. The one variable the gate
# and the doctor let through names rust/'s pin (craftbridge_toolchain_status_in says why), which is no pin
# in any other folder: there it would stand over that folder's own, the gate's lint library's nightly, so a
# command run outside rust/ runs without it.
craftbridge_in() {
  local dir="$1"
  shift
  if [ "$dir" -ef "$CRAFTBRIDGE_ROOT/rust" ]; then
    (cd "$dir" && "$@")
  else
    (cd "$dir" && env -u RUSTUP_TOOLCHAIN "$@")
  fi
}
# The same run in the shape craftbridge_guarded_run needs: it ends by exec-ing its command, so the process
# whose pid the guard records becomes the command itself and the guard can end the command, not a shell
# standing in front of it. These two stand as twins rather than one calling the other on purpose: the gate's
# early-pipes reading follows a command started with a call's words through a fixed number of shells, and a
# third standing between the call and its command puts a command at that command's head that reading cannot
# name; the twins therefore change together.
craftbridge_in_exec() {
  local dir="$1"
  shift
  cd "$dir" || return 1
  if [ "$dir" -ef "$CRAFTBRIDGE_ROOT/rust" ]; then
    exec "$@"
  else
    exec env -u RUSTUP_TOOLCHAIN "$@"
  fi
}

# What toolchain rustup resolves in a folder with a pin, `craftbridge_toolchain_status_in <dir>`, which is
# where it reads `<dir>/rust-toolchain.toml`: rustup itself says the one line `cargo xtask pins` cannot,
# because a pin's file is the toolchain only when no other toolchain stands over it. `ok <toolchain>` is
# that case; the rest name what does. A `+toolchain` argument is one of those: given to cargo or rustup, it
# reaches every command run under it, the gate's included, as RUSTUP_TOOLCHAIN, which is how rustup then
# names it. One spelling of that variable is no other toolchain though: rustup hands the toolchain it
# resolved to every command it starts, so each test `cargo test` runs, and each gate such a test runs,
# inherits a RUSTUP_TOOLCHAIN naming that toolchain — the pin itself whenever rust/ chose it. A variable
# naming the very toolchain the file alone resolves to therefore passes for the pin; one naming any other
# toolchain, a `+toolchain` naming any other, and a rustup directory override all stand over the pin and are
# named back. The answer is rustup's last line, so the `info:` lines of an install by a rustup too old for
# RUSTUP_AUTO_INSTALL cannot pass for it.
craftbridge_toolchain_status_in() {
  local dir="$1" line pin file_line
  if ! command -v rustup >/dev/null 2>&1; then
    echo no-rustup
    return
  fi
  if ! line="$(craftbridge_in "$dir" rustup show active-toolchain 2>&1)"; then
    # rustup names what chose the toolchain it lacks. Only the toolchain file is the pin missing: a
    # variable or a directory override naming a toolchain this machine lacks still stands over the pin,
    # and installing what rustup then resolves would install that other toolchain, not the pin.
    line="${line##*$'\n'}"
    case "$line" in
      *"RUSTUP_TOOLCHAIN environment variable"* | *"directory override"*) echo "override $line" ;;
      *) echo missing ;;
    esac
    return
  fi
  line="${line##*$'\n'}"
  pin="$(cd "$dir" && pwd -P)/rust-toolchain.toml"
  case "$line" in
    *"(overridden by '$pin')") echo "ok ${line%% *}"; return ;;
    *"(overridden by environment variable RUSTUP_TOOLCHAIN)")
      # Take the variable off and ask rustup again: when the file then chooses exactly the toolchain the
      # variable named, the variable names the pin, and the build is the pin's build.
      if file_line="$(craftbridge_in "$dir" env -u RUSTUP_TOOLCHAIN rustup show active-toolchain 2>&1)"; then
        file_line="${file_line##*$'\n'}"
        if [ "$file_line" = "${line%% *} (overridden by '$pin')" ]; then
          echo "ok ${line%% *}"
          return
        fi
      fi
      ;;
  esac
  echo "override $line"
}

# The environment the gate refuses: every variable that switches what its Rust tools check. The list is
# one table, tools/refused-switches.tsv: it names each switch by the Cargo configuration key that sets it
# and by every variable Cargo reads it from, with the reason beside it, and the configuration check of the
# `upstream` rule reads that same table (rust/xtask/src/upstream.rs), so no second list of these switches
# stands anywhere. One line per variable set, naming it; nothing printed when nothing is refused. A broken
# table is itself refused: silence here would read as a clean environment.
craftbridge_refused_environment() {
  local table name key patterns _tree_ok why extra pattern words index
  local -a refused_patterns=() refused_whys=()
  table="$(dirname "${BASH_SOURCE[0]}")/refused-switches.tsv"
  if [ ! -r "$table" ]; then
    echo "tools/env.sh: cannot read the switch table at tools/refused-switches.tsv, so the refused environment cannot be told"
    return 0
  fi
  # The table is read once, into one pattern and its reason per entry. The tree-ok column belongs to the
  # Rust side's check; a shell read collapses empty tab-separated fields, so the table spells every field
  # and this one is read to be dropped.
  while IFS=$'\t' read -r key patterns _tree_ok why extra; do
    case "$key" in
      '' | '#'*) continue ;;
    esac
    if [ -n "$extra" ] || [ -z "$why" ]; then
      echo "tools/env.sh: a line of tools/refused-switches.tsv holds more or fewer than its four tab-separated fields, so the refused environment cannot be told"
      return 0
    fi
    # The patterns split into words with no pathname expansion: unquoted, `CARGO_PROFILE_*` would turn
    # into the name of a file in the folder the doctor runs from, and the family would pass unrefused.
    # `-` is a configuration-only line, which no variable matches.
    read -r -a words <<<"$patterns"
    for pattern in ${words[@]+"${words[@]}"}; do
      if [ "$pattern" != - ]; then
        refused_patterns+=("$pattern")
        refused_whys+=("$why")
      fi
    done
  done <"$table"
  while IFS= read -r name; do
    index=0
    while [ "$index" -lt "${#refused_patterns[@]}" ]; do
      # The glob is the point here: a pattern is how one line names a whole derived family
      # (CARGO_TARGET_<triple>_RUNNER, CARGO_PROFILE_…), so the right side must stay unquoted.
      # shellcheck disable=SC2053
      if [[ "$name" == ${refused_patterns[$index]} ]]; then
        if [ -n "${!name}" ]; then echo "$name=${!name} ${refused_whys[$index]}"; fi
        break
      fi
      index=$((index + 1))
    done
  done < <(compgen -e)
  return 0
}
# The refusal itself, for a script that builds what it checks: each refused variable on a line of its own
# under the script's name, and status 1, so `craftbridge_refuse_switches || exit 1` stops it before any
# build. The gate (tools/ci.sh), the builders of what ships (tools/build-android.sh,
# tools/build-xcframework.sh, tools/answers.sh), a test run on an Android device (craftbridge_android_test,
# below) and the iPhone's device runner (tools/ios-device-test.sh) all build this way; the doctor reports the
# same lines as gaps. Cargo reads a `RUSTFLAGS` or a profile of the shell's over the flags
# craftbridge_target_env sets and over rust/Cargo.toml, so what a builder made under one would differ from
# what the gate tested without a word. What the machine's folders make of the build is said here too, before it.
craftbridge_refuse_switches() {
  local refused name
  name="$(basename "$0" .sh)"
  refused="$(craftbridge_refused_environment)"
  if [ -z "$refused" ]; then
    craftbridge_say_unnamed_folders "$name"
    return 0
  fi
  printf '%s\n' "$refused" | sed "s/^/$name: /" >&2
  echo "$name: the gate runs the pinned toolchain as rust/Cargo.toml and rust/clippy.toml configure it: unset it and run again" >&2
  return 1
}

# Set this shell's test environment to exactly the given `TEST_RUNNER_<name>=<value>` assignments:
# every variable the calling shell exported that would reach the tests is dropped first, and only
# what the caller names is exported after. Two prefixes reach them. `xcodebuild test` hands every
# `TEST_RUNNER_<name>` of its own environment to the process it starts the tests in, under `<name>`
# with the prefix dropped; and `simctl` hands every `SIMCTL_CHILD_<name>` of its own to what it
# starts in the simulator, a boot's whole session among them, so a simulator `cargo xtask simulator`
# boots for the run gives its tests each such variable too. A variable one of the suite's own gates
# reads, left exported in the shell the gate was called from — `TEST_RUNNER_CRAFTBRIDGE_BASELINE=1`
# or `SIMCTL_CHILD_CRAFTBRIDGE_BASELINE=1`, still standing after a baseline measurement asked for by
# hand — would reach that test in every later run, and the gate's result would depend on the
# developer's shell rather than on the tree. swift_test therefore starts its suite after this,
# naming only its sandbox's home, temporary folder and Foundation's home (tools/ci.sh). What it
# drops goes from the caller's own environment too, so a stage runs it in a subshell of its own,
# and every variable without either prefix passes through untouched. A word that is no
# `TEST_RUNNER_` assignment is refused, rather than exported or dropped for a misspelling, and so is
# an inherited variable of either prefix that the shell cannot drop, which would reach the tests. The
# stage calls this on the left of an `&&`, where bash holds its `set -e` off within the function, so
# each drop and each export is checked where it runs: one that failed would otherwise pass, and the
# run would go ahead with a variable left standing or an assignment missing.
craftbridge_set_test_runner_env() {
  local assignment entry name
  # The names are read from the environment the shell hands what it starts, not from its own list of
  # variables: one whose name no shell variable may take, with a dash or a dot in it, is handed on all
  # the same, yet bash 5 leaves it out of `compgen -e` and no bash will unset it.
  while IFS= read -r -d '' entry; do
    name="${entry%%=*}"
    case "$name" in
      TEST_RUNNER_* | SIMCTL_CHILD_*) unset -v "$name" && continue ;;
      *) continue ;;
    esac
    echo "$(basename "$0" .sh): craftbridge_set_test_runner_env cannot drop the inherited $name, a name the shell will not unset, so it would reach the tests: run again without it" >&2
    return 2
  done < <(env -0)
  for assignment in "$@"; do
    case "$assignment" in
      # The case pattern has just told the value to be a `NAME=value` assignment itself, so exporting
      # that value is the export; the `${assignment?}` form is what says so to shellcheck, whose plain
      # `export "$assignment"` reading expects a bare name. A word whose own name the shell will not
      # export — one with a space or a dash where a name may hold only letters, numbers and underscores
      # — fails here and falls to the refusal beside a word without the prefix, rather than leave the
      # run one sandbox assignment short.
      TEST_RUNNER_*=*) export "${assignment?}" && continue ;;
    esac
    echo "$(basename "$0" .sh): craftbridge_set_test_runner_env takes the run's TEST_RUNNER_ assignments, and $assignment is none" >&2
    return 2
  done
}

# Refuse a gate run that would build or test under an Xcode or SwiftPM setting left in place of the tree's
# own: a scheme or a test plan a developer's Xcode left on disk, a workspace or project left beside the
# package's manifest, every file left in the package's own configuration folder, a mirror in the machine's
# own SwiftPM configuration folder, and the mirror file `SWIFTPM_MIRROR_CONFIG` names.
# Given `-scheme <name>`, xcodebuild runs the file `<name>.xcscheme` wherever Xcode keeps a project's or a
# package's schemes in preference to the scheme it generates itself: it builds and tests exactly what that
# file says, its test environment and any test plan it names among them. So a scheme left by opening the
# package in Xcode — `ios/sdk/.swiftpm`, which git ignores — or edited into a sample's project bundle, would
# make the gate answer for what the machine's Xcode left rather than for the tree: one holding
# `CRAFTBRIDGE_BASELINE=1`, with nothing exported in the shell, was shown to make swift_test run the baseline
# measurement beside every other suite. A workspace or project left beside the package's manifest does the
# same with no file in `.swiftpm`: run in the package's folder with no `-project` or `-workspace`, xcodebuild
# opens that bundle in place of the package, and runs the schemes it holds or the schemes of the packages and
# projects it names, one of another checkout among them. So does the configuration left in the package's own
# ignored `configuration` folder: `swift build` and `xcodebuild`, exactly as the stages and the runner call
# them, read a mirror or a registry written there — as the official `swift package config` writes it — when
# they resolve dependencies, and fetch the sources they build from the source a mirror there points at in
# place of the one a dependency's URL names; every file left under `ios/sdk/.swiftpm/configuration` is refused
# from here too, since nothing of the tree sits there. Both tools read mirrors from two more places: the file
# `SWIFTPM_MIRROR_CONFIG` names, and the machine's own SwiftPM configuration folder, which every package's
# resolve reads — under the home `CFFIXED_USER_HOME` names when it is set, as the tools take it, and the
# user's home otherwise. A mirror there is refused too, by the variable's name or the file's, since it fetches
# as one in the package's folder does and neither is the tree's; the rest of the machine's folder, its package
# collections among them, decides nothing the gate builds. Every caller that builds the package through a
# scheme — the Swift stages and the device runner — calls this before it builds, takes a simulator or takes
# the device's lock, naming the sample project bundles it builds through a scheme too, where both the user's
# and the shared schemes sit; the package's own places are read here, from this one spelling of its folder, so
# no caller names them again. Of the tree's places, only a file git does not track is refused, ignored or not:
# a scheme the tree commits, as a project may to fix its build and test settings for everyone, is the tree's
# own, and the gate answers for it as for any other tracked file. Nothing here deletes or edits anything: a
# developer's file stays exactly as it was found, because removing it is the developer's choice, and the
# refusal repeats until it has been made. Each refusal is one line naming the file — one of the tree's from
# the repository's root, the machine's by its own path — or the variable, and what it is, and one with the
# command that removes it, moves it aside or unsets it, quoted so that it pastes, from the root, whatever the
# name holds; the refusal is status 2.
craftbridge_refuse_leftover_xcode_and_swiftpm_settings() {
  local package=ios/sdk listing found kind reason removal quoted tail machine mirrors
  local -a leftovers=() machine_mirrors=()
  # The machine's folder as each tool keeps it: the command line's `.swiftpm/configuration`, on macOS a link
  # to the `Library` folder Xcode reads, which a machine set up before that move may still hold apart.
  machine="${CFFIXED_USER_HOME:-$HOME}"
  for mirrors in "$machine/.swiftpm/configuration/mirrors.json" "$machine/Library/org.swift.swiftpm/configuration/mirrors.json"; do
    [ -e "$mirrors" ] || continue
    [ ${#machine_mirrors[@]} -eq 0 ] || [ ! "$mirrors" -ef "${machine_mirrors[0]}" ] || continue
    machine_mirrors+=("$mirrors")
  done
  # `git ls-files --others` names every file git does not track, the ignored ones too, since it applies
  # no ignore rule unless asked to; the second listing stops at a folder git tracks nothing of
  # (`--directory`), so a workspace or project left whole beside the manifest is one entry, and the build
  # output beside it is read no further. Their answer goes through a file, where its status can be read: a
  # git that cannot answer would otherwise read as a tree with nothing left in it.
  listing="$(mktemp)" || return 2
  if ! {
    craftbridge_git -C "$CRAFTBRIDGE_ROOT" --literal-pathspecs ls-files -z --others -- "$package/.swiftpm" "$@" &&
      craftbridge_git -C "$CRAFTBRIDGE_ROOT" --literal-pathspecs ls-files -z --others --directory -- "$package"
  } >"$listing"; then
    rm -f "$listing"
    echo "$(basename "$0" .sh): craftbridge_refuse_leftover_xcode_and_swiftpm_settings cannot ask git which files the tree tracks, so it cannot tell a scheme Xcode left from one the tree commits" >&2
    return 2
  fi
  while IFS= read -r -d '' found; do
    case "$found" in
      *.xcscheme | *.xctestplan) leftovers+=("$found") ;;
      "$package"/.swiftpm/configuration/*) leftovers+=("$found") ;;
      "$package"/*.xcworkspace/ | "$package"/*.xcodeproj/)
        # Only a bundle beside the manifest is one xcodebuild opens for the package.
        case "${found#"$package"/}" in
          */*/) ;;
          *) leftovers+=("${found%/}") ;;
        esac
        ;;
    esac
  done <"$listing"
  rm -f "$listing"
  if [ ${#leftovers[@]} -eq 0 ] && [ ${#machine_mirrors[@]} -eq 0 ] && [ -z "${SWIFTPM_MIRROR_CONFIG:-}" ]; then
    return 0
  fi
  for found in ${leftovers[@]+"${leftovers[@]}"}; do
    reason="xcodebuild reads the schemes kept there in place of the ones it generates from the tree, and runs the test plans they name"
    tail="so a run would answer for what this machine's Xcode left there, not for the tree"
    removal="rm -f --"
    case "$found" in
      *.xcscheme) kind=scheme ;;
      *.xctestplan) kind="test plan" ;;
      "$package"/.swiftpm/configuration/*)
        kind="package configuration"
        reason="swift build and xcodebuild read the configuration written here when they resolve the package's dependencies, fetching what they build from the source a mirror here points at in place of the one a dependency's URL names"
        tail="so a run would answer for what this machine's swift package configuration left there, not for the tree"
        ;;
      *)
        case "$found" in *.xcworkspace) kind=workspace ;; *) kind=project ;; esac
        reason="xcodebuild opens a workspace or project beside the package's manifest in place of the package, and runs the schemes it holds or names"
        removal="rm -rf --"
        ;;
    esac
    printf -v quoted '%q' "$found"
    echo "$(basename "$0" .sh): craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the $kind $found, which git does not track: $reason, $tail" >&2
    echo "$(basename "$0" .sh):   remove it and run again: $removal $quoted" >&2
  done
  for found in ${machine_mirrors[@]+"${machine_mirrors[@]}"}; do
    printf -v quoted '%q' "$found"
    echo "$(basename "$0" .sh): craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the machine's mirrors $found: swift build and xcodebuild read the mirrors SwiftPM keeps for the whole machine when they resolve any package's dependencies, fetching what they build from the source a mirror there points at in place of the one a dependency's URL names, so a run would answer for this machine's configuration, not for the tree" >&2
    echo "$(basename "$0" .sh):   move it aside and run again: mv -- $quoted $quoted.aside" >&2
  done
  if [ -n "${SWIFTPM_MIRROR_CONFIG:-}" ]; then
    printf -v quoted '%q' "$SWIFTPM_MIRROR_CONFIG"
    echo "$(basename "$0" .sh): craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses SWIFTPM_MIRROR_CONFIG=$quoted: swift build and xcodebuild read the mirrors the file it names holds when they resolve the package's dependencies, fetching what they build from the source a mirror there points at in place of the one a dependency's URL names, so a run would answer for what this shell exports, not for the tree" >&2
    echo "$(basename "$0" .sh):   unset it and run again: unset SWIFTPM_MIRROR_CONFIG" >&2
  fi
  return 2
}

# The gate's lint library (AGENTS.md §3), which `cargo dylint` builds with the nightly its own
# rust-toolchain.toml pins and runs over the workspace, and the cargo-dylint release that runs it. The gate
# pins the release: one can change how a library is built and driven, so an upgrade is an edit here and a
# fresh gate run, never a silent surprise.
export CRAFTBRIDGE_LINT_LIBRARY="$CRAFTBRIDGE_ROOT/rust/never-crash-lints"
export CRAFTBRIDGE_DYLINT="6.4.0"
# Each worktree builds into its own rust/target: a machine-wide CARGO_TARGET_DIR would share one target
# folder between worktrees, whose gates would then reuse each other's artifacts. A machine-wide
# CARGO_BUILD_TARGET would send the host build of xtask to a <triple>/ folder, where the gate, which
# starts the binary from debug/, would not find it.
export CARGO_TARGET_DIR="$CRAFTBRIDGE_ROOT/rust/target"
unset CARGO_BUILD_TARGET
# The greps every script here runs. `cargo xtask early-pipes`, the shell stage's own rule, reads a grep's
# options from the grep's own words, which holds only while nothing else hands the grep words or decides
# where its options end: macOS's grep takes option words out of GREP_OPTIONS, so a grep quits early at a
# word no script wrote, and POSIXLY_CORRECT makes either grep read a word after the pattern as a file rather
# than as an option, so a file no script named is read instead of the pipe and its writer dies of SIGPIPE.
# Both out of the environment, from this one definition; a script that sets either is refused by that rule,
# because under it the rule cannot tell what the script's greps read.
unset GREP_OPTIONS POSIXLY_CORRECT
# The options every bash the gate starts below inherits. A shell started above this one may have exported
# SHELLOPTS, which hands this environment's own options, pipefail among them, to every bash started below —
# whose early-quit pipes then answer 141 by timing under settings no script's words carry, exactly the hand
# `cargo xtask early-pipes` refuses at an export. `export -n` keeps SHELLOPTS in this shell and takes the
# export attribute off, so nothing below is handed it; it succeeds although bash keeps the variable readonly
# and whether or not anything above exported it (measured in bash 3.2), and the rule reads the take-back as
# such, not as an export. A bash below reads its options again from its own words, as every script here.
export -n SHELLOPTS

# Every cargo command the scripts run, and never while the repository root holds a Cargo configuration.
# Cargo merges a .cargo/config.toml from every folder above the one it runs in, so one at the root would
# reach every cargo command: its `runner` would stand in for the test and rule binaries, its `[patch]` or
# `[source]` would build another copy around the pin, and the gate would pass having checked nothing,
# before the rules that refuse the folder could run. The one Cargo configuration is rust/.cargo/config.toml,
# which the rules read. rustup selects a toolchain pin from the folder a command runs in, so
# `craftbridge_cargo_in` names that folder and runs there through `craftbridge_in`: `craftbridge_cargo` runs
# in rust/, where the workspace's pin is rust/rust-toolchain.toml, while the gate's lint library runs in its
# own folder, where its own pin is the nightly it names. The guard is the one definition, whichever folder
# is chosen. The `craftbridge_cargo_exec_in` and `craftbridge_cargo_exec` forms below are the same cargo in
# the exec form craftbridge_guarded_run needs, behind this same guard.
craftbridge_cargo_in() {
  local dir="$1"
  shift
  craftbridge_refuse_root_cargo_config || return 1
  craftbridge_in "$dir" cargo "$@"
}
craftbridge_cargo() {
  craftbridge_cargo_in "$CRAFTBRIDGE_ROOT/rust" "$@"
}
craftbridge_refuse_root_cargo_config() {
  if [ -e "$CRAFTBRIDGE_ROOT/.cargo" ]; then
    echo "$(basename "$0" .sh): .cargo at the repository root: Cargo would merge it into every cargo build; the one Cargo configuration is rust/.cargo/config.toml" >&2
    return 1
  fi
}
craftbridge_cargo_exec_in() {
  local dir="$1"
  shift
  craftbridge_refuse_root_cargo_config || return 1
  craftbridge_in_exec "$dir" cargo "$@"
}
craftbridge_cargo_exec() {
  craftbridge_cargo_exec_in "$CRAFTBRIDGE_ROOT/rust" "$@"
}
# The rule checks are built with `cargo build` and their binary run by the caller, not through the
# `cargo xtask` alias or `cargo run`: a Cargo configuration can redefine an alias, and a
# `[target.<triple>].runner` replaces whatever binary `cargo run` (and `cargo test`) would start, so
# either would pass having checked nothing. `cargo build` runs no runner, and CARGO_TARGET_DIR above
# fixes where the intermediates build; the rules then report the alias or the runner. Building xtask
# compiles none of the workspace's own crates, so no build script of theirs runs before `rules` has
# judged whether it may exist. Every cargo build replaces the binary in its target folder, even one with
# nothing to rebuild, so each caller names a folder of its own for the binary, which nothing else writes;
# `build.build-dir` keeps the intermediate artifacts in the shared target folder, where every build
# finds them. xtask judges the tree it runs for by the tree its binary was built in, so a script that
# reads another tree than this checkout — tools/release.sh, the tree it stages or rehearses — names that
# tree's rust/ as the second argument and builds there. `craftbridge_xtask_build_exec` is the same build
# in the exec form craftbridge_guarded_run needs, and stands as its twin for the reason that folder's two
# twins change together for.
craftbridge_xtask_build() {
  CARGO_BUILD_BUILD_DIR="$CARGO_TARGET_DIR" craftbridge_cargo_in "${2:-$CRAFTBRIDGE_ROOT/rust}" build --package xtask --locked --quiet --target-dir "$1"
}
craftbridge_xtask_build_exec() {
  export CARGO_BUILD_BUILD_DIR="$CARGO_TARGET_DIR"
  craftbridge_cargo_exec_in "${2:-$CRAFTBRIDGE_ROOT/rust}" build --package xtask --locked --quiet --target-dir "$1"
}
# A step of the xtask that build wrote, in the exec form craftbridge_guarded_run needs:
# `craftbridge_xtask_exec <folder> <step…>` becomes the binary Cargo wrote under `debug/` of the
# `--target-dir` it was given, so the process the guard records is that xtask, named by its path and
# never by a name the shell could answer with another command.
craftbridge_xtask_exec() {
  local folder="$1"
  shift
  exec "$folder/debug/xtask" "$@"
}

# A build the script can end with itself: `craftbridge_guarded_run <command…>` arms the script against
# cancellation first — traps TERM, INT and HUP — and only then starts the command as a background job of
# the script's own, records its `$!`, and waits for the build. The backgrounding is what makes the ending
# possible: a signal arriving while the script waits on a command of its own in the foreground is taken
# in but answered only once that command ends, and a script ended from outside then dies with its trap
# never run — its cargo goes on writing into the checkout behind it, and the next run of the gate judges
# a tree left half-written. A trapped `wait` is answered at once: the answer names the one process the
# run started, the recorded `$!` — never a process group, never a listing of the machine's processes, so
# nothing this run did not start is ever signalled and a reaped number is never signalled again, the
# shell's own job list being what says, at the moment of answering, which pids are still this script's
# unreaped ones — waits for it to end, so the script never ends ahead of its build, and ends with the
# build's own status. What the answered process starts of its own stands or falls by how that tool
# answers, past what one recorded pid can name: `cargo ndk`'s per-target cargos are cargo-ndk's to end,
# and each process an xtask step starts runs in a process group of its own, which that group's own guard
# kills once xtask has gone (`guarded_output_of`, rust/craftbridge-process, which says what that kill
# reaches): this wait is for xtask alone, not for them. Arming stands before the launch because a
# background command is born with the script's answer to cancellation as the script holds it at that
# moment, and the script answers nothing before its trap has been set: a cancellation landing in the
# handoff from launch to arming would find no answer standing, end the script on its default disposition
# alone, and leave the build it started running. So a cancellation that arrives while the child has no
# number to name it by is kept instead, and the guard ends that child as soon as the recorded `$!`
# names it. The command must be one the recorded process becomes: an external command, or one of the
# `craftbridge_*_exec` functions, which end by exec-ing their command and so hand the recorded pid to
# the tool itself; the plain `craftbridge_cargo` and `craftbridge_xtask_build` run their command inside
# a shell of their own, and their `$!` is that shell: guarding one would end the shell and let the cargo
# behind it run on — which is what makes them wrong inside a guarded run, and why nothing guards them
# outside one, where no separate ending can catch them. A script that is never stopped waits, is
# answered by the build's own status, takes the traps back off, and carries on as if the run had never
# been guarded.
craftbridge_guard_end() {
  # Ends the guarded build through the one handle that names it, and ends the script by the status the
  # build ends by: the one answer both halves of a guarded run give — the trap, answering a build that
  # stood mid-run, and the guard itself, answering a cancellation kept from before the child had a
  # number. It reads the guarded run's own local through bash's dynamic scope, which reaches it from
  # wherever it is called. The recorded number gets a signal only while the shell's own job list still
  # lists it: that list holds this script's own unreaped jobs, born when the guard launched the build
  # and gone at the reap itself, so an answer landing after the guard's own wait has returned finds no
  # standing to signal and signals nothing at all — where the bare number, once reaped, is the system's
  # to hand to a process this script never started. The list names no group and no stranger: it is the
  # one mark of which recorded pid is still this run's to answer.
  case " $(jobs -p) " in
    *" $craftbridge_guard_child "*)
      kill "$craftbridge_guard_child" 2>/dev/null || :
      wait "$craftbridge_guard_child" 2>/dev/null
      ;;
    # Nothing stands to end: a cancellation that arrived after the build was already waited off ends
    # the script as one its ending terminated it, since no build of its own is left to answer with.
    *) exit 143 ;;
  esac
  exit
}
craftbridge_guarded_run() {
  local craftbridge_guard_child="" craftbridge_guard_kept="" craftbridge_guard_status=0
  trap 'if [ -z "$craftbridge_guard_child" ]; then
      craftbridge_guard_kept=1
    else
      craftbridge_guard_end
    fi' TERM INT HUP
  "$@" &
  craftbridge_guard_child=$!
  if [ -n "$craftbridge_guard_kept" ]; then
    craftbridge_guard_end
  fi
  if wait "$craftbridge_guard_child"; then craftbridge_guard_status=0; else craftbridge_guard_status=$?; fi
  trap - TERM INT HUP
  return "$craftbridge_guard_status"
}

# The one option of the native library's builders, tools/build-xcframework.sh and tools/build-android.sh:
# a bare run regenerates the committed bindings through `cargo xtask generate` before it is done, and
# `--keep-bindings` builds and leaves them as they stand. The gate passes it, since its `generated` stage
# must find a hand edit to the bindings, which a regeneration would write over before the stage looked;
# and so does tools/release.sh, since the bindings are part of the tree the release tags, which a release
# that regenerated them would be editing. `regenerate="$(craftbridge_regenerates_bindings "$@")"` answers
# yes or no, or says the builder's usage and ends 64, read the one way by both.
craftbridge_regenerates_bindings() {
  case "$*" in
    "") echo yes ;;
    --keep-bindings) echo no ;;
    *)
      echo "usage: tools/$(basename "$0") [--keep-bindings]" >&2
      return 64
      ;;
  esac
}

# The machine-local git cache of official EffectCraft, a bare clone: tools/update-upstream.sh fetches
# official main into it, and the upstream rule only reads it. Outside the repository on purpose — a
# fetch cache is not a source, and no build reads it.
export CRAFTBRIDGE_UPSTREAM_CACHE="${CRAFTBRIDGE_UPSTREAM_CACHE:-$HOME/.cache/craftbridge/upstream/effectcraft}"

# The update's one lock (rust/xtask/src/update.rs), which tools/update-upstream.sh takes before anything else
# and tools/update-put-back.sh takes when it runs alone, and the checkout's one lock: every other run that
# writes the checkout, `cargo xtask generate` or the XCFramework's build run alone, takes it with its turn to
# publish (rust/xtask/src/swap.rs), and a device run of the Swift package's tests while it builds them
# (tools/ios-device-test.sh), so it waits for an update to end, and an update for it. It is an exclusive
# flock(2) lock on the file `craftbridge-update-lock` in the checkout's git folder, taken through descriptor 9
# of the shell that calls this, which then names the file in CRAFTBRIDGE_UPDATE_LOCK. Every process the update
# starts after that, the put-back, the build of xtask, xtask, the Cargo and the gate xtask runs and whatever
# those start, inherits both. flock(2) holds a lock for the open file, which the descriptor and every copy
# fork(2) and dup(2) make of it share across execve(2), and lets it go only once the last of them is closed,
# however its holder ends: so the lock stands until the update's last process has ended, and a second update,
# or a put-back run alone, waits here, saying so, until no process a stopped update started is left to write,
# with none of them listed or signalled. A process that never ends, a daemon one of those tools leaves, keeps
# them waiting as long, so no git the update runs may start one (craftbridge_git below): every git inherits
# the lock like the rest, and a git writer of a stopped put-back holds it until it has ended, so a retry waits
# for it. A process that finds the variable naming this checkout's lock runs inside the update that holds it,
# and goes on: a second open of the file would wait for its own update. util-linux's flock(1) takes the lock
# on a descriptor where there is one, as on Linux, and BSD's lockf(1) on macOS, which ships none. Nothing that
# runs an update ever removes the lock file — its flock(2) lock sits on the file, not its name, so a removal
# would let a fresh file under the name be locked beside a running update, which no later holder can see:
# docs/updating.md states the rule.

# git as this repository's scripts run it: told on its own command line, which overrides every configuration
# file (git(1), `-c`), to start nothing of its own that outlives it. Of what git-config(1) documents, these
# leave a process running once a git command has ended: the file system monitor's daemon, which
# core.fsmonitor starts when true (git-fsmonitor--daemon(1), and the "fsmonitor" hook command when it names a
# program), and the automatic gc and maintenance some commands run after their work, which detach into the
# background by default (gc.auto, maintenance.auto; gc.autoDetach, maintenance.autoDetach). A caching
# credential helper (credential.helper, git-credential-cache(1)) is the only other process git's own
# documentation leaves behind, and no git of the update's is ever asked for a credential: the scripts' gits
# read a checkout, and the one fetch is the upstream cache's of the public official repository, with the
# cache's own configuration the only one that git reads (rust/xtask/src/upstream.rs). A hook, which git waits
# for, holds the lock only while the git that ran it runs; one that leaves a process of its own holds it for
# that process's life, as any other process the update left does. Nothing else is touched: what a repository
# keeps for its own working tree, its untracked cache among them, is the maintainer's to decide, and no switch
# here takes it away. Each process the update starts inherits its lock, so a git that left such a process
# would leave the lock held for that process's life. xtask's git carries the same switches
# (rust/xtask/src/git.rs).
craftbridge_git() {
  git -c core.fsmonitor=false -c gc.auto=0 -c maintenance.auto=false "$@"
}

# No git started from here on, by the script that calls this or by a tool it runs, starts the file system
# monitor's daemon: SwiftPM and xcodebuild read a package's checkout with a `git status` of their own, which
# takes no switch of ours and starts that daemon where core.fsmonitor is true. A script that runs under a lock
# of the machine's calls it once it holds the lock (tools/ios-device-test.sh, tools/release.sh): the daemon
# would keep the work file the run was handed (rust/xtask/src/lock_run.rs) for as long as it lives, and were
# the run cut short, the next one would wait for it. Automatic gc and maintenance stay as they are, since they
# end by themselves and are worth that wait. git takes these variables over every configuration file
# (git-config(1), GIT_CONFIG_COUNT), and a script here drops them as it starts, so its own caller's never reach
# it: CRAFTBRIDGE_NO_GIT_MONITOR, which none drops, tells each script the run starts to set them again as it
# sources this file.
craftbridge_start_no_git_monitor() {
  export CRAFTBRIDGE_NO_GIT_MONITOR=1 GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.fsmonitor GIT_CONFIG_VALUE_0=false
}
if [ -n "${CRAFTBRIDGE_NO_GIT_MONITOR:-}" ]; then craftbridge_start_no_git_monitor; fi

craftbridge_hold_update_lock() {
  local lock
  local -a now wait
  lock="$(craftbridge_git rev-parse --absolute-git-dir)/craftbridge-update-lock" || return 1
  if [ -n "${CRAFTBRIDGE_UPDATE_LOCK:-}" ] && [ "$CRAFTBRIDGE_UPDATE_LOCK" -ef "$lock" ]; then
    return 0
  fi
  exec 9>>"$lock"
  export CRAFTBRIDGE_UPDATE_LOCK="$lock"
  if command -v flock >/dev/null; then
    now=(flock -n 9) wait=(flock 9)
  else
    now=(lockf -s -t 0 9) wait=(lockf -s 9)
  fi
  "${now[@]}" && return 0
  echo "upstream: another run that writes this checkout, an update or a process it started among them, is still running: waiting for it to end"
  "${wait[@]}"
}

# Lets go of that lock before the script ends, for one whose later work writes no checkout. A process started under
# it that still runs keeps it, as it does when the script ends; so does the update a script runs inside.
craftbridge_let_go_update_lock() {
  exec 9>&-
  unset CRAFTBRIDGE_UPDATE_LOCK
}

# Where the runs that share this machine take turns: the iPhones — simulators (`cargo xtask simulator`,
# rust/xtask/src/simulator.rs) and the physical acceptance device (`cargo xtask device-lock`, held by
# tools/ios-device-test.sh, rust/xtask/src/device_lock.rs) alike, one lock file per device in the one
# folder, so the runs of one device wait behind each other and never on another's — and, since `cargo
# xtask release-lock` (rust/xtask/src/release_lock.rs, held by tools/release.sh), a repository being
# staged: one lock file per repository, which a second staging run is refused rather than waits on.
# Outside every checkout, so a run in one worktree sees the runs in another. The name says simulators
# because it is what every checkout on the machine reads, those not yet taking the other locks too, and
# a run's own folder set under it (a review's private one for its plants) would be dropped without a
# word by a new name.
export CRAFTBRIDGE_SIMULATOR_LOCKS="${CRAFTBRIDGE_SIMULATOR_LOCKS:-$HOME/.cache/craftbridge/simulators}"

# The Xcode release the iOS build is made and tested with.
export CRAFTBRIDGE_XCODE="26.6"

# The flags every build for a target is compiled with, `craftbridge_target_env <triple>`, written once for
# every run that compiles or runs one: the gate's rust_mobile stage, the builders of what ships
# (tools/build-android.sh, tools/build-xcframework.sh, tools/answers.sh) and the test runs on a device. Cargo
# reads a target's flags from one variable and joins it with nothing, so all of a target's flags are set
# here, in one value: a second place that set the variable would drop these without a word. The gate refuses
# the variable in the environment it starts in, so each run sets it itself, for the triple it names, in the
# shell that starts cargo.
#
# Every target's panics name their source from the cargo or the rustup folder, never from the home folder
# those stand in: a compiled library holds the path of each source file it can report a panic of, and what
# ships would name the user of the machine that built it (AGENTS.md §1).
# `/cargo/registry/src/…/image-0.25.10/src/…` still says the crate, its version and the file. Cargo's own
# setting for it, a profile's `trim-paths`, is not stable in the pinned release. The home folder itself is
# named `~`, for a source that stands elsewhere in it. rustc knows a folder by the spelling it is given
# and takes the last flag that fits, so each folder is given as it is set and as the system resolves it,
# and stands after every folder it lies in, which is how the C locale sorts them: a tab comes before a
# slash.
#
# A folder whose path holds a space, tab or line break is left out, and the run says so once
# (craftbridge_say_unnamed_folders): cargo splits the variable at each whitespace character, whatever
# quotes stand around it, and half a flag stops the compiler. CARGO_ENCODED_RUSTFLAGS takes a flag whole,
# but it stands for every target's variable at once and in place of each, so the host tools a script builds
# would be compiled with a phone's flags. A configuration takes one whole too, and no build here is handed
# one, by `--config` or in rust/.cargo/config.toml, since it can also replace the pinned engine
# (rust/xtask/src/upstream.rs). Such a build is the build without the flag, and holds the folder's path.
#
# The iOS device: gemm-f16 (through candle-core, from EffectCraft) assembles fp16 instructions, which rustc's
# default CPU for `aarch64-apple-ios`, the A7, lacks (`instruction requires: fullfp16`). The device code is
# built for the A12, the oldest chip iOS 17 runs on (the package's minimum, `ios/sdk/Package.swift`), which
# has them: a newer CPU lets LLVM use instructions the A12 lacks (the A13's dot products, for one), which stop
# an app with an illegal instruction on a phone the package supports, so this moves only with that minimum.
# The Simulator target defaults to a newer CPU. A target-specific flag, never `target-cpu=native`, which is
# the host's.
#
# Android: the aarch64 library carries the `fp16` target feature, Rust's name for LLVM's `fullfp16`, for the
# same assembly; rustc passes LLVM's own spelling through only as an unknown feature it warns may be unsound.
# The other target's code takes no such feature. Every Android target links with its relative relocations
# packed (RELR), which the loader reads as a bitmap in place of 24 bytes each, and packed under Android's own
# tags: those are the ones the minSdk's loader knows (API 28 and later), while the ELF standard's, which the
# linker writes unless it is told otherwise, are read from API 30, so on an API 29 phone a library linked with
# them loads with none of its pointers relocated and crashes at the first one used. `cargo xtask
# android-library` reads the packing and its tags back from each library built.
craftbridge_target_env() {
  local folder named variable flags=""
  while IFS=$'\t' read -r folder named variable; do
    # A line with no second column names a variable whose path no flag can carry: there is nothing to rename.
    [ -n "$named" ] && flags="$flags --remap-path-prefix=$folder=$named"
  done < <(craftbridge_source_folders)
  # A build for the host alone reads no pins, and no host is an Android target.
  if [ -n "${CRAFTBRIDGE_ANDROID_TARGETS:-}" ] && craftbridge_is_android_target "$1"; then
    flags="$flags -C link-arg=-Wl,--pack-dyn-relocs=relr,--use-android-relr-tags"
  fi
  case "$1" in
    aarch64-apple-ios) flags="$flags -C target-cpu=apple-a12" ;;
    aarch64-linux-android) flags="$flags -C target-feature=+fp16" ;;
  esac
  export "CARGO_TARGET_$(craftbridge_target_in_capitals "$1")_RUSTFLAGS=${flags# }"
}
# The folders a source can stand in, in the order craftbridge_target_env gives them: on each line a folder,
# what a library names it and the variable that says where it is, a tab between them. A line with no tab
# names only a variable, whose path holds a character no flag can carry: `read` would split such a line
# on its own tabs before any reader could look at it whole, so it is never written. The raw values are
# checked here, before any of them is written, because a folder's own tab or line break would cut its
# line to pieces before anything could see it.
craftbridge_source_folders() {
  local triples=(
    "$HOME" "~" HOME
    "${CARGO_HOME:-$HOME/.cargo}" /cargo CARGO_HOME
    "${RUSTUP_HOME:-$HOME/.rustup}" /rustup RUSTUP_HOME
  )
  local i folder named variable resolved
  LC_ALL=C sort -u < <(
    for ((i = 0; i < ${#triples[@]}; i += 3)); do
      folder=${triples[i]}
      named=${triples[i + 1]}
      variable=${triples[i + 2]}
      resolved="$(cd "$folder" 2>/dev/null && pwd -P || true)"
      for spelling in "$folder" "$resolved"; do
        [ -n "$spelling" ] || continue
        if craftbridge_holds_a_space "$spelling"; then printf '%s\n' "$variable"; else printf '%s\t%s\t%s\n' "$spelling" "$named" "$variable"; fi
      done
    done
  )
}
craftbridge_holds_a_space() {
  case "$1" in *[[:space:]]*) return 0 ;; *) return 1 ;; esac
}
# Says for the script `$1` which of those folders its builds leave under their own path, by the variable and
# never by the path, once for that script and every one it starts.
craftbridge_say_unnamed_folders() {
  local folder named variable unnamed=""
  [ -z "${CRAFTBRIDGE_SAID_UNNAMED:-}" ] || return 0
  while IFS=$'\t' read -r folder named variable; do
    # A line with no tab names its variable in the first column and nothing after it: the marker that
    # craftbridge_source_folders writes for a path no flag can carry.
    if [ -z "$named" ]; then
      case "$unnamed, " in *", $folder, "*) ;; *) unnamed="$unnamed, $folder" ;; esac
    fi
  done < <(craftbridge_source_folders)
  [ -n "$unnamed" ] || return 0
  echo "$1: a space in the path of ${unnamed#, }: cargo splits a compiler's flags at one, so what is built for a target may hold that path, and tools/release.sh publishes no file that holds the home folder's" >&2
  export CRAFTBRIDGE_SAID_UNNAMED=1
}
# A target as Cargo writes it in the names of the variables it reads for that target alone.
craftbridge_target_in_capitals() {
  printf '%s' "$1" | tr '[:lower:]-' '[:upper:]_'
}

# SwiftLint runs the Swift stage's built-in rules from `ios/sdk/.swiftlint.yml` (`missing_docs`). The gate
# pins the version: a release can add a rule or change what a rule reads, so an upgrade is an edit here and
# a fresh gate run, never a silent surprise. The portable zip of the release carries the binary; put it
# where PATH finds it.
export CRAFTBRIDGE_SWIFTLINT="0.65.1"
export CRAFTBRIDGE_SWIFTLINT_URL="https://github.com/realm/SwiftLint/releases/download/$CRAFTBRIDGE_SWIFTLINT/portable_swiftlint.zip"

# Android: the SDK from the usual variables, else Android Studio's default location on macOS.
if [ -z "${ANDROID_HOME:-}" ]; then
  if [ -n "${ANDROID_SDK_ROOT:-}" ]; then ANDROID_HOME="$ANDROID_SDK_ROOT"; else ANDROID_HOME="$HOME/Library/Android/sdk"; fi
fi
export ANDROID_HOME
# The NDK the doctor asks a machine to install for the library builds: the default NDK of the Android
# Gradle plugin the version catalog pins (plan/evidence/07-repository-conventions.md, Finding 14). NDK r28
# and later align native libraries to 16 KB pages, so the doctor accepts any r28 already installed.
export CRAFTBRIDGE_NDK_VERSION="28.2.13676358"
export CRAFTBRIDGE_NDK_MAJOR="${CRAFTBRIDGE_NDK_VERSION%%.*}"

# The installed NDK of the major above, the newest of them: its folder, or nothing and status 1. `-H` follows
# an ndk/ that is itself a symbolic link; the `|| true` keeps a missing ndk folder from ending a caller that
# runs under pipefail before it has printed the fix.
craftbridge_ndk_home() {
  local ndk
  ndk="$(find -H "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 -name "$CRAFTBRIDGE_NDK_MAJOR.*" 2>/dev/null | sort | tail -n 1 || true)"
  [ -n "$ndk" ] && printf '%s\n' "$ndk"
}

# Whether a Rust target runs on Android, and the toolchain file's targets that do, one per line: those the
# pins name Android targets, which `cargo xtask pins` decides by the one rule the check of a published AAR
# reads its ABIs with (rust/xtask/src/pins.rs), so no script tells an Android target by its spelling.
craftbridge_is_android_target() {
  case " $CRAFTBRIDGE_ANDROID_TARGETS " in *" $1 "*) return 0 ;; *) return 1 ;; esac
}
craftbridge_android_targets() {
  local target
  for target in $CRAFTBRIDGE_ANDROID_TARGETS; do printf '%s\n' "$target"; done
}

# What building for an Android target takes beside its flags (craftbridge_target_env, above, which this calls
# for each), written once for every run that compiles or runs one: the gate's rust_mobile stage,
# tools/build-android.sh and a test run on a device or an emulator. The NDK is the installed one of the pinned
# major; the platform level is the module's minSdk, below which the NDK's own libraries (the media and image
# reader calls) lack symbols the library links. Must run in the shell that starts cargo.
craftbridge_android_env() {
  local ndk target
  if ! ndk="$(craftbridge_ndk_home)"; then
    echo "$(basename "$0" .sh): no Android NDK r$CRAFTBRIDGE_NDK_MAJOR under $ANDROID_HOME/ndk: run tools/doctor.sh for the fix" >&2
    return 1
  fi
  if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "$(basename "$0" .sh): no cargo-ndk: run tools/doctor.sh for the fix" >&2
    return 1
  fi
  export ANDROID_NDK_HOME="$ndk" CARGO_NDK_PLATFORM="$CRAFTBRIDGE_ANDROID_MIN_SDK"
  for target in $CRAFTBRIDGE_ANDROID_TARGETS; do
    craftbridge_target_env "$target"
  done
}
# cargo-ndk, the official tool, names the NDK's compilers and archiver for a target, and only it links: the
# linker it names is cargo-ndk itself, which links with the NDK when `cargo ndk` started the build and not
# otherwise. So a run that links goes through `cargo ndk` (tools/build-android.sh, and a test run below),
# and a check that reads cargo's own messages, which `cargo ndk` would read in its place, takes what
# `cargo ndk-env` prints for each target it checks, which it uses for the compilers alone:
# `craftbridge_android_target_env <triple>`, after `craftbridge_android_env`, gives the build scripts that
# compile C for the phone the phone's compiler.
# cargo-ndk runs as a cargo command through the guarded cargo, as every other does.
craftbridge_android_target_env() {
  local exports line name value value_unreadable u U
  u="${1//-/_}"
  U="$(craftbridge_target_in_capitals "$1")"
  exports="$(craftbridge_cargo ndk-env -t "$1")" || return 1
  # The answer is imported as data, never run as commands: an `eval` of it would run whatever the tool ever
  # prints, and this script's pipes — read under `pipefail` by every script that sources it — could answer by
  # timing to a reader no reading of this file can name. Each line is read whole instead, as exactly
  # `export NAME="value"`: every name cargo-ndk names for this target is allowed, with a value holding no
  # quote, backslash or expansion, whose text is then the value the shell would have read; any other name,
  # value or line fails the import loudly rather than running or half-importing it.
  while IFS= read -r line; do
    case "$line" in
    '' | '#'*) continue ;;
    esac
    name="${line#export }"
    name="${name%%=*}"
    value="${line#"export $name=\""}"
    value="${value%\"}"
    if [ -z "$name" ] || [ "$line" != "export $name=\"$value\"" ]; then
      echo "$(basename "$0" .sh): cargo ndk-env printed a line that is no plain export: $line" >&2
      return 1
    fi
    value_unreadable=no
    case "$value" in
    *'"'* | *"'"* | *\\* | *'$'* | *'`'*) value_unreadable=yes ;;
    esac
    case "$name:$value_unreadable" in
    "AR_$u:no" | "BINDGEN_EXTRA_CLANG_ARGS_$u:no" | "CC_$u:no" | "CFLAGS_$u:no" | "CXX_$u:no" | "CXXFLAGS_$u:no" | "RANLIB_$u:no" | "CARGO_TARGET_${U}_AR:no" | "CARGO_TARGET_${U}_LINKER:no" | "CARGO_TARGET_${U}_RUNNER:no" | "CLANG_PATH:no" | "CARGO_NDK_SYSROOT_LIBS_PATH:no" | "CARGO_NDK_SYSROOT_PATH:no" | "CARGO_NDK_SYSROOT_TARGET:no") ;;
    *:yes)
      echo "$(basename "$0" .sh): cargo ndk-env gave $1 a value for $name holding quotes, a backslash or an expansion this reader cannot import: refusing to import it" >&2
      return 1
      ;;
    *)
      echo "$(basename "$0" .sh): cargo ndk-env named $name, which it has never named for $1: refusing to import it" >&2
      return 1
      ;;
    esac
    export "$name=$value"
  done <<<"$exports"
}
# A test run on a device or an emulator, `craftbridge_android_test <triple> <cargo test arguments…>`:
# cargo-ndk links each test binary with the NDK, and its runner pushes it to the device adb names
# (ANDROID_SERIAL picks one of several), runs it there and removes it. The run's status is cargo's. It
# tests what ships, so it is refused the switches the gate refuses, and it runs in a subshell: the
# Android environment it sets includes a variable the gate refuses in the shell it starts in, which must
# not stay behind in the caller's.
craftbridge_android_test() (
  target="$1"
  shift
  craftbridge_refuse_switches || exit 1
  craftbridge_android_env || exit 1
  craftbridge_cargo ndk -t "$target" test --locked "$@"
)

# Gradle runs on the catalog's JDK, the release AGP is tested with here — the `jdk` pin craftbridge_load_pins
# read. JAVA_HOME wins when it is that major; else macOS's registry, else Homebrew's keg (keg-only, so the
# registry never lists it), else the JDK Android Studio bundles.
craftbridge_java_major() {
  local majors
  # The whole output is read before its first line is taken: `head -n 1` ends the pipe at that line, sed
  # dies of SIGPIPE with the rest still to write, and under `pipefail` a candidate's major version would
  # depend on timing instead of on what `java -version` printed.
  majors="$( "$1/bin/java" -version 2>&1 | sed -n 's/.*version "\([0-9]*\).*/\1/p' )"
  printf '%s\n' "${majors%%$'\n'*}"
}
craftbridge_find_jdk() {
  local candidate
  for candidate in "${JAVA_HOME:-}" "$(/usr/libexec/java_home -v "$CRAFTBRIDGE_JDK_MAJOR" 2>/dev/null || true)" \
    "${HOMEBREW_PREFIX:-/opt/homebrew}/opt/openjdk@$CRAFTBRIDGE_JDK_MAJOR/libexec/openjdk.jdk/Contents/Home" \
    "/Applications/Android Studio.app/Contents/jbr/Contents/Home"; do
    if [ -n "$candidate" ] && [ -x "$candidate/bin/java" ] && [ "$(craftbridge_java_major "$candidate")" = "$CRAFTBRIDGE_JDK_MAJOR" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  return 1
}
craftbridge_setup_java() {
  if CRAFTBRIDGE_JDK="$(craftbridge_find_jdk)"; then export JAVA_HOME="$CRAFTBRIDGE_JDK"; fi
}

# The copy-paste detector, pinned so every machine finds the same clones.
export CRAFTBRIDGE_JSCPD="jscpd@5.4.3"

# The plan kit's dependencies, installed as plan/package-lock.json pins them: every package plan/package.json
# names stands in plan/node_modules at the version the lock records for it. The plan stage rebuilds from a
# scratch inside that folder, whose imports resolve there before anywhere else, so that copy is the one the
# rebuild runs, and a version drifted from the lock can render the views differently: they would read as
# edited by hand on one machine and pass on another. `npm ls` judges by the ranges in plan/package.json,
# which a drifted version still meets, and Node's own import takes any copy it finds further up. The doctor
# reports this prerequisite, and the plan stage asks it before rebuilding.
craftbridge_plan_dependencies() {
  (cd "$CRAFTBRIDGE_ROOT/plan" && node --input-type=module --eval '
    import fs from "node:fs";
    const read = (file) => JSON.parse(fs.readFileSync(file, "utf8"));
    const pinned = read("package-lock.json").packages;
    for (const name of Object.keys(read("package.json").dependencies || {})) {
      const manifest = "node_modules/" + name + "/package.json";
      const version = (pinned["node_modules/" + name] || {}).version;
      if (!version || !fs.existsSync(manifest) || read(manifest).version !== version) process.exit(1);
    }
  ' >/dev/null 2>&1)
}
