#!/usr/bin/env bash
# Runs a package's cargo test binaries, or the Swift package's Swift Testing suite, on the acceptance iPhone and
# reports each binary's, or each test's, result.
#
#   tools/ios-device-test.sh <package>… [-- <test harness flags>]
#   tools/ios-device-test.sh --swift [-- <Swift Testing flags>]
#
# Each test binary is built for aarch64-apple-ios, wrapped in an app, signed, installed, launched with
# `xcrun devicectl` (started stopped and then resumed, so the system's 20-second allowance for an app's launch,
# which a test binary never completes, does not end a long run: see `launch`), its output captured, and
# uninstalled. The harness flags (a filter, `--nocapture`, `--ignored`) reach the app as launch arguments with
# no `--` before them: devicectl would pass that `--` to the app too, and the harness then reads every later
# word as a test name filter. The runner always passes `--test-threads=1`, so pass none.
#
# What the phone and the signing take comes from the environment, never from the repository:
#   CRAFTBRIDGE_DEVICE_ID              the CoreDevice identifier of the phone (`xcrun devicectl list devices`)
#   CRAFTBRIDGE_SIGNING_IDENTITY       the codesign identity (`security find-identity -v -p codesigning`)
#   CRAFTBRIDGE_PROVISIONING_PROFILE   the development profile file, which names the team and the phone
#   CRAFTBRIDGE_DEVICE_LOGS            where each launch's output is kept (default: a new folder under $TMPDIR)
#   CRAFTBRIDGE_DEVICE_TEST_LIMIT      the seconds a Swift test may run before it counts as hung (default 300)
# The tests are built as the gate builds, so a switch the gate refuses (tools/env.sh) is refused here too.
#
# Two runs on one phone take turns: a run takes the machine's lock for its device — the lock `cargo xtask
# simulator` takes per simulator, held through `cargo xtask device-lock` — before it builds anything or
# touches the phone, and a run that waits for another says so, naming the device. However a run ends —
# Ctrl-C, a kill of its id or of its terminal among them — it takes its apps off the phone before its lock
# is let go, and nothing it started is left to keep the phone busy. Two runs of the Swift mode on two phones may
# share a checkout: they take turns at its one build folder, under the checkout's own lock, and test side by side.
#
# A binary the system ends before its harness does when it runs whole (past the app's memory limit, say) is
# finished one test per launch: the tests with no result in the whole run's output each get an app launch
# of their own, and one the system kills alone is a failure. The tests tools/device-tests.tsv names are not
# run as they stand, each for its reason there; a test that reruns itself in a child process has the child
# run in a launch of its own instead. A launch that runs past its limit is ended like a killed one, so a test
# that hangs fails instead of holding the run. One whose app was never let run is made again, and stops the run
# if its app still does not run; one whose app ran and whose results could not be read stops the run at once,
# since a second launch that passed would hide what failed in the first (see `launched`).
#
# The Swift mode (`--swift`) builds the Swift package's tests for the device, as the gate's Swift builds do, and
# wraps the bundle of each of the package's test targets in the host app tools/ios-test-host.swift (compiled
# here with `swiftc`, no Xcode project), with the Swift Testing frameworks they link and `conformance/effects`,
# which `Corpus.file` reads from the app's bundle there. Each bundle links its own copy of the SDK and of the
# Rust library, and a process that loaded two could not say which copy a name reaches, so the host loads one
# bundle a launch — the one the launch names in CRAFTBRIDGE_RUNNER_BUNDLE — and the runner launches it once for
# each bundle, the way `xcodebuild test` gives each bundle its own process on the simulator, and adds the
# launches' totals up. Each launch runs its bundle's suite through Swift Testing's entry point for tools and
# keeps each test's result, in the shape of a Rust harness's, in a file of its own on the phone, named by the
# runner in CRAFTBRIDGE_RUNNER_RESULTS, which the runner copies off once the launch has ended and reads as it
# reads a Rust binary's output: on the console, where the tests, Swift Testing and the system write at the same
# time, one's line cuts another's. A launch whose bundle holds nothing the filters name runs nothing, which is no
# failure; a failure, a hang, or a launch whose host wrote no last line whole fails the run, which then names the test
# that was running, and each launch reports under its bundle's name. However a launch ends, its bundle's counts add
# up to the tests its host announced: passed, failed, left out by a condition of their own, and never ran. A test
# that never ran fails the run, whose last lines then name the last test that began. The flags are Swift Testing's
# own (`--filter`, `--skip`), and the runner always passes `--no-parallel`, as the Rust runs pass
# `--test-threads=1`: no test runs beside the one that sends the app to the background, whose trip would otherwise
# interrupt a render or an export another test has in flight. The host keeps the screen from locking, since a locked
# phone suspends an app and every test in it hangs, and it fails by name a test that runs past
# CRAFTBRIDGE_DEVICE_TEST_LIMIT, which ends the app and leaves the tests after it unrun. A test that
# needs the app in the background prints the line the runner put in its environment
# (CRAFTBRIDGE_RUNNER_BACKGROUND_REQUEST), with ` for <n> seconds` after it for a stay of its own, and the runner
# then brings a second app of its own, the host's executable under another bundle id, to the front for those
# seconds (a few, by default) and brings the host back.
#
# Exit status 0 when every binary passed, 1 when a test failed, a binary could not run or no test ran at all,
# and 2 when the run refused to start at all, before building anything or taking the device's lock, because a
# scheme, test plan or package configuration git does not track, or a workspace or project beside the
# package's manifest, stands where xcodebuild and swift build read the package's schemes and resolve, or the
# machine's own SwiftPM configuration or the shell names a mirror.
set -euo pipefail
# shellcheck disable=SC2046 # one variable name per word, split on purpose
unset $(git rev-parse --local-env-vars 2>/dev/null)
# shellcheck source=tools/env.sh
source "$(dirname "$0")/env.sh"
cd "$CRAFTBRIDGE_ROOT"
# This file and the whole argument list it came in with, kept because the run starts again under the
# device's lock below: after the cd only an absolute path names this file from wherever the restart
# stands, and after the parse below only a copy holds the arguments whole.
script="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
run_args=("$@")
# Before anything is built: a RUSTFLAGS, for one, would replace the device's CPU target set below.
craftbridge_refuse_switches || exit 1

target=aarch64-apple-ios
# Every app this runner installs has a bundle id under this prefix, and it never touches another app.
bundle_prefix=io.github.christopherlinnett.craftbridge.devtest.
excluded_tests=tools/device-tests.tsv
# The longest one launch may run, in seconds, before devicectl abandons it as a failure (its own
# `--timeout`): many times what any launch has needed, so only a test that hangs reaches it.
launch_limit=1800
# The seconds one Swift test may run before the host abandons it as hung and fails it by name: the launch limit
# above ends a run that hangs but cannot say which test did.
test_limit="${CRAFTBRIDGE_DEVICE_TEST_LIMIT:-300}"
# What a test of the Swift suite prints to ask for the app to be sent to the background: the runner tells the
# app the line, so it is defined here alone. `cover` is the bundle id of the second app that does it, which
# is on the phone for the run.
background_request="craftbridge-runner: send the app to the background"
# How long a request that names no stay keeps the app in the background.
cover_seconds=6
# Why an app asks to add to Photos, which the system shows with its prompt: the test that exports the running
# example's movie saves it there, and the owner watches it.
photos_reason="A device test saves the movie it exports to Photos, so the owner can watch it and judge its sound."
cover=""
phone_hint="If the phone is locked, unlock it; if it asks to trust this computer, trust it; then run again"

die() {
  echo "ios-device-test: $*" >&2
  exit 1
}

usage="usage: tools/ios-device-test.sh <package>… [-- <test harness flags>] | --swift [-- <Swift Testing flags>]"
swift_mode=no
packages=()
while [ "$#" -gt 0 ] && [ "$1" != -- ]; do
  if [ "$1" = --swift ]; then swift_mode=yes; else packages+=("$1"); fi
  shift
done
if [ "$#" -gt 0 ]; then shift; fi
harness_flags=("$@")
if [ "$swift_mode" = yes ]; then
  [ "${#packages[@]}" -eq 0 ] || die "$usage"
else
  [ "${#packages[@]}" -gt 0 ] || die "$usage"
fi

# Before anything is built and before the device's lock is taken: the Swift run asks `xcodebuild` for the
# package through `-scheme CraftBridge-Package`, so a scheme or test plan an Xcode session left where it
# reads the package's schemes, or a mirror or registry left in the package's own configuration folder, or a
# mirror the machine's own configuration or the shell names, which the run's resolve reads and fetches a
# dependency's sources through, would be what the run builds and runs on the phone, rather than what the
# manifest gives (tools/env.sh, which reads the package's places and the mirrors' itself).
# The runner builds no sample, so it names no project bundle, and a run of a package's cargo test binaries
# builds nothing a scheme can redirect. The run under the lock starts this file again and meets the check
# again, which then also covers a file Xcode wrote while the run waited for the lock. The refusal is status 2,
# not a test failure's 1: the run never started.
if [ "$swift_mode" = yes ]; then
  # shellcheck disable=SC2119 # the helper's arguments are the sample bundles a caller builds, and this builds none
  craftbridge_refuse_leftover_xcode_and_swiftpm_settings || exit 2
fi

for variable in CRAFTBRIDGE_DEVICE_ID CRAFTBRIDGE_SIGNING_IDENTITY CRAFTBRIDGE_PROVISIONING_PROFILE; do
  [ -n "${!variable:-}" ] || die "$variable is not set: see the header of tools/ios-device-test.sh"
done
[ -r "$CRAFTBRIDGE_PROVISIONING_PROFILE" ] || die "cannot read the profile $CRAFTBRIDGE_PROVISIONING_PROFILE"
# A limit the host could not read would leave a hung test to the launch limit, naming nothing.
[[ "$test_limit" =~ ^0*[1-9][0-9]*$ ]] || die "CRAFTBRIDGE_DEVICE_TEST_LIMIT is $test_limit, which is no whole number of seconds above 0"
for tool in jq xcrun codesign security; do
  command -v "$tool" >/dev/null 2>&1 || die "no $tool on PATH"
done
device="$CRAFTBRIDGE_DEVICE_ID"
plist_buddy=/usr/libexec/PlistBuddy

# The device this run names is one phone, and every run installs its app on it under the same bundle ids:
# two runs started at once replace each other's app mid-run, and the one that ends first uninstalls what
# the other is still testing on, so what fails is the runs and not the code. Therefore the run takes the
# machine's lock for this device here, from this one place it names it — the lock `cargo xtask simulator`
# takes per simulator, through `cargo xtask device-lock`, and nowhere a second time — and runs the rest of
# itself again under it: nothing is built and no phone is touched before the lock is held, and a run that
# waits for another says so naming the device. The lock is taken per name, so the phone is named one way
# only, as CoreDevice names it: its serial, its UDID or its name would each take another lock.
[[ "$device" =~ ^[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}$ ]] ||
  die "CRAFTBRIDGE_DEVICE_ID is $device, which is no CoreDevice identifier: name the phone as \`xcrun devicectl list devices\` does, since another name for it would take another lock"
# The run under the lock is the one `cargo xtask device-lock` started for this device: the variable it sets
# names the device and its own process id, which only its own child has for a parent, so neither a shell
# that exported the variable nor a run started inside a run passes for the run that holds the lock. This
# run stays the process its caller started, and its lock command a child of it in the background, which
# leaves that command deaf to a terminal's Ctrl-C and hang-up: a run that is interrupted, or killed by its
# id, ends here, and the lock command, seeing its caller gone, asks the run under the lock to end — which
# takes its apps off the phone — and lets the lock go once it has. The lock command is built for this run
# alone, in a folder this run removes however it ends but a kill outright.
if [ "${CRAFTBRIDGE_DEVICE_LOCK:-}" != "$device:$PPID" ]; then
  lock_run="$(mktemp -d "${TMPDIR:-/tmp}/craftbridge-device-lock.XXXXXX")"
  trap 'rm -rf "$lock_run"' EXIT
  trap 'exit 1' INT TERM HUP
  craftbridge_xtask_build "$lock_run" || die "the build of the device-lock tool failed"
  (
    trap '' HUP
    exec "$lock_run/debug/xtask" device-lock "$device" -- bash "$script" "${run_args[@]+"${run_args[@]}"}"
  ) &
  lock_status=0
  wait "$!" || lock_status=$?
  exit "$lock_status"
fi
craftbridge_start_no_git_monitor

# What a line of the table may hold, each problem on a line `<file>:<line>: <problem>`: seven fields, none
# empty since a shell read collapses an empty one, a kind the runner knows, a reason, and a child test only
# for a rerun, with its environment as NAME=value words or `-` for none. A misspelt kind would otherwise
# leave its test unrun with no word of why, and a rerun's child never launched.
table_problems() {
  awk -F'\t' '
    /^#/ || NF == 0 { next }
    {
      where = FILENAME ":" FNR ": "
      if (NF != 7) { print where NF " fields, not seven"; next }
      for (i = 1; i <= NF; i++) if ($i == "") { print where "field " i " is empty: write - where a field does not apply"; next }
      if ($4 != "host-path" && $4 != "host-tool" && $4 != "rerun") { print where "no kind " $4 ": host-path, host-tool or rerun"; next }
      if ($7 == "-") print where "no reason"
      if ($4 == "rerun" && ($3 == "*" || $5 == "-")) print where "a rerun names its test and the child test it reruns"
      if ($4 != "rerun" && ($5 != "-" || $6 != "-")) print where "only a rerun names a child test and its environment"
      if ($4 == "rerun" && $6 != "-") {
        n = split($6, words, " ")
        for (i = 1; i <= n; i++) if (words[i] !~ /^[A-Za-z_][A-Za-z0-9_]*=/) print where "the child environment " words[i] " is no NAME=value word"
      }
    }' "$excluded_tests"
}
problems="$(table_problems)"
if [ -n "$problems" ]; then
  printf '%s\n' "$problems" | sed 's/^/ios-device-test: /' >&2
  die "$excluded_tests is read only as its header says"
fi

work="$(mktemp -d "${TMPDIR:-/tmp}/craftbridge-device-work.XXXXXX")"
logs="${CRAFTBRIDGE_DEVICE_LOGS:-$(mktemp -d "${TMPDIR:-/tmp}/craftbridge-device-logs.XXXXXX")}"
mkdir -p "$logs"
# Every app this run has put on the phone, by bundle id, and the one the launches below start.
on_phone=()
installed=""
# The installed app's executable as the phone names it, from the end of its path: `<bundle folder>/<executable>`.
installed_executable=""
# What the installed app was made from, the arguments of `install_app`, and how many apps were made again from them.
installed_from=()
installed_anew=0
launch_status=0
# Whether the last launch let its app run (`resume_app`).
app_ran=no
# How many launches of the Swift host this run has made, which names each one's results file.
hosts_launched=0
# The random end of this run's own work folder's name, which no run before it had: it is in every results name
# because an install over an app keeps that app's Documents folder, so a name one run asked for may already
# stand on the phone from a run that ended before its uninstall; the host refuses to write over a name that
# stands, and a runner rereading that name would read the earlier run's lines and call them this run's.
run_results_id="${work##*.}"

# Every app still on the phone when the run ends, however it ends, is uninstalled.
uninstall() {
  local bundle
  for bundle in ${on_phone[@]+"${on_phone[@]}"}; do
    xcrun devicectl device uninstall app --device "$device" "$bundle" >"$logs/uninstall.log" 2>&1 </dev/null ||
      echo "ios-device-test: could not uninstall $bundle from the phone: see $logs/uninstall.log" >&2
  done
  on_phone=()
  installed=""
}
craftbridge_remove_on_exit "$work" uninstall
trap 'exit 1' INT TERM

# The team the profile belongs to: the profile is a signed plist, which the system's own tools read.
profile_plist="$work/profile.plist"
security cms -D -i "$CRAFTBRIDGE_PROVISIONING_PROFILE" >"$profile_plist" || die "cannot read the profile $CRAFTBRIDGE_PROVISIONING_PROFILE"
team="$("$plist_buddy" -c 'Print :TeamIdentifier:0' "$profile_plist")" || die "the profile names no team"

# The rows of the table of excluded tests for a package's test binary, as `kind<TAB>test<TAB>child<TAB>environment`.
excluded_rows() {
  awk -F'\t' -v package="$1" -v binary="$2" '!/^#/ && $1 == package && $2 == binary { print $4 "\t" $3 "\t" $5 "\t" $6 }' "$excluded_tests"
}

# The log of the launch that runs one test of an app alone: `test_log <app name> <test> <ending>`.
test_log() {
  printf '%s/%s.%s.%s' "$logs" "$1" "$(printf '%s' "$2" | tr -c 'A-Za-z0-9_' '-')" "$3"
}

# The process ids the phone lists for the installed app's executable, one a line, from the phone's own list of
# its processes, some of which it names no executable of; fails when the phone does not answer.
app_processes() {
  xcrun devicectl device info processes --device "$device" --json-output "$work/processes.json" >/dev/null 2>&1 </dev/null &&
    jq -r --arg executable "/$installed_executable" \
      '.result.runningProcesses[] | select((.executable // "") | endswith($executable)) | .processIdentifier' "$work/processes.json"
}

# Resumes the app a launch started, for as long as the launch's devicectl, `<devicectl pid>`, waits on it:
# every process the phone lists for the app and did not list `<before>` the launch is resumed (one whose resume
# fails is tried again at the next read), and the list is read every second until one is resumed and every five
# seconds after. A process listed before the launch is none of its own, and one an earlier run left there,
# stopped, would run tests nothing reads until this launch's `--terminate-existing` ended it. One a launch of
# this run left stopped may be listed only later, and is of another app (`install_anew`). Of the others neither
# the list nor devicectl, whose words on the console name the bundle alone, tells the launch's own: the phone may
# start another process of an app just after it ends, which stays listed for seconds, and which may be listed alone
# before the launch's own shows. So resuming only the one process found, or stopping at the first resume or the
# first output (devicectl writes lines of its own into the log before the app starts), would leave the app stopped
# until the launch limit. Resuming the other too harms nothing, since no launch left it stopped: it has ended, runs
# on, or is ended by `--terminate-existing`.
# Each resume's output goes to `<log>.resume`, and `app_ran` says from the first one asked for that the app may
# have run: the phone may have done what a resume that failed asked. `resume_app <devicectl pid> <log> <before>`
# fails when no process of the app could be resumed in 60 reads of the list, or the launch ended with none
# resumed.
resume_app() {
  local launcher="$1" log="$2" before="$3" reads=0 resumed="" pid pause
  while kill -0 "$launcher" 2>/dev/null; do
    if [ -z "$resumed" ] && [ "$reads" -ge 60 ]; then
      return 1
    fi
    reads=$((reads + 1))
    for pid in $(app_processes || true); do
      case " $before $resumed " in *" $pid "*) continue ;; esac
      app_ran=yes
      if xcrun devicectl device process resume --device "$device" --pid "$pid" >>"$log.resume" 2>&1 </dev/null; then
        resumed+=" $pid"
      fi
    done
    pause=1
    [ -z "$resumed" ] || pause=5
    while [ "$pause" -gt 0 ] && kill -0 "$launcher" 2>/dev/null; do
      sleep 1
      pause=$((pause - 1))
    done
  done
  [ -n "$resumed" ]
}

# Serves what a running app asks of the runner through its output, while the launch's devicectl, `<devicectl
# pid>`, waits on it: an app that needs to be in the background prints `$background_request`, and the runner
# brings the cover app to the front, which sends the app to the background, and after the seconds the request
# names (`$background_request for <n> seconds`; `$cover_seconds` when it names none) the app itself, which
# returns. Each request is served once, in the order they are printed, and the log is read every
# second until the launch ends and once more after, so a request printed last is not lost. The log still has
# the console's carriage returns, so a line is matched by its start.
# `serve_requests <devicectl pid> <log>`.
serve_requests() {
  local launcher="$1" log="$2" served=0 asked running=yes stay
  while [ "$running" = yes ]; do
    kill -0 "$launcher" 2>/dev/null || running=no
    asked="$(grep -c "^$background_request" "$log" 2>/dev/null || true)"
    while [ "$served" -lt "${asked:-0}" ]; do
      served=$((served + 1))
      stay="$(grep "^$background_request" "$log" | sed -n "${served}s/^.* for \([0-9][0-9]*\) seconds[[:space:]]*\$/\1/p")"
      echo "ios-device-test: sending the app to the background for ${stay:-$cover_seconds} seconds (request $served)" >&2
      xcrun devicectl device process launch --device "$device" "$cover" >"$log.cover" 2>&1 </dev/null ||
        echo "ios-device-test: could not bring the cover app to the front: see $log.cover" >&2
      sleep "${stay:-$cover_seconds}"
      xcrun devicectl device process launch --device "$device" "$installed" >>"$log.cover" 2>&1 </dev/null ||
        echo "ios-device-test: could not bring the app back to the front: see $log.cover" >&2
    done
    [ "$running" = no ] || sleep 1
  done
}

# Where the lines a launch's harness reports in are read from: `results_of <log>`. A Rust binary's are in its
# output; the Swift host's are in the file it keeps for them alone, copied here beside the log.
results_of() {
  if [ "$swift_mode" = yes ]; then printf '%s.results' "$1"; else printf '%s' "$1"; fi
}

# Asks the phone, through devicectl, for what it may refuse at one moment and give at the next: another run is using
# it, or its connection dropped. It is asked up to four times, ten seconds apart, and the last answer's words are
# kept in `<log>`. `ask_the_phone <log> <devicectl argument>…`.
ask_the_phone() {
  local log="$1" attempt=1
  shift
  until xcrun devicectl "$@" >"$log" 2>&1 </dev/null; do
    [ "$attempt" -lt 4 ] || return 1
    attempt=$((attempt + 1))
    sleep 10
  done
}

# Copies the results file `<name>` the Swift host kept off the phone, whatever ended the launch, to where
# `results_of <log>` reads it. None there is a launch whose results could not be read, whether its host kept none
# or the phone did not hand them over: `launched` stops the run on it. `take_results <name> <log>`.
take_results() {
  local name="$1" log="$2"
  if ask_the_phone "$log.copy" device copy from --device "$device" --domain-type appDataContainer --domain-identifier "$installed" \
    --source "Documents/$name" --destination "$log.results"; then
    rm -f "$log.copy"
  else
    echo "ios-device-test: the phone gave no results file for this launch: see $log.copy" >&2
  fi
}

# One app launch of the wrapped test binary: `launch <log> <environment word>… -- <harness argument>…`, each
# environment word NAME=value. The output, the console of the app, goes to the log.
#
# The app starts stopped, as for a debugger, and is resumed once it runs. FrontBoard ends a foreground app that
# has not finished launching 20 seconds after it started (its process-launch watchdog, 0x8BADF00D in the
# phone's crash report), and a test binary never finishes launching, since it never starts UIKit, so after a
# plain launch FrontBoard ends every run longer than that mid-test, whatever its tests do; a launch that waits
# for a debugger is not held to that allowance. The app still runs in the foreground, where it may use the GPU and
# the hardware encoders, as an app's export does.
launch() {
  local log="$1" word console server before results=""
  local -a environment=()
  shift
  while [ "$1" != -- ]; do
    word="$1"
    environment+=("DEVICECTL_CHILD_$word")
    shift
  done
  shift
  if [ "$swift_mode" = yes ]; then
    hosts_launched=$((hosts_launched + 1))
    results="results-$run_results_id-$hosts_launched.txt"
    environment+=("DEVICECTL_CHILD_CRAFTBRIDGE_RUNNER_RESULTS=$results")
  fi
  launch_status=0
  app_ran=no
  # The app's requests are read from the log from the launch's first moment, which can be before its output takes the
  # place of a log an earlier launch left under the same name: a request in that one would be served to this app.
  # Results an earlier launch left there would be read as this one's, were none copied over them.
  rm -f "$log" "$log.resume" "$log.results"
  # Without the list, a process an earlier run left could not be told from this launch's own.
  if ! before="$(app_processes | tr '\n' ' ')"; then
    launch_status=1
    echo "ios-device-test: the phone did not say which processes run on it, so the app was not launched" >"$log"
    return 0
  fi
  env ${environment[@]+"${environment[@]}"} xcrun devicectl device process launch --console --terminate-existing \
    --start-stopped --timeout "$launch_limit" --device "$device" "$installed" "$@" >"$log" 2>&1 </dev/null &
  console=$!
  serve_requests "$console" "$log" &
  server=$!
  if resume_app "$console" "$log" "$before"; then
    wait "$console" || launch_status=$?
  else
    # An app never resumed would wait, stopped, until the launch limit, so its launch ends here as a failed one;
    # the uninstall ends the app.
    kill -KILL "$console" 2>/dev/null || true
    # Without the shell's own line that it killed the job, which says nothing the log does not.
    wait "$console" 2>/dev/null || true
    launch_status=1
    {
      [ ! -f "$log.resume" ] || cat "$log.resume"
      echo "ios-device-test: no resume of the app, started stopped, succeeded"
    } >>"$log"
  fi
  rm -f "$log.resume"
  # The console has ended, so the server's last pass over the log is its last: it is waited for, never killed
  # with a request half served.
  wait "$server" || true
  # The console ends each line with a carriage return, which no line of the harness's output should keep.
  tr -d '\r' <"$log" >"$log.lf" && mv "$log.lf" "$log"
  # An app never let run kept none, and the phone that did not run it may not answer.
  [ -z "$results" ] || [ "$app_ran" = no ] || take_results "$results" "$log"
}

# Whether a launch's app got going: the list ended (`listed`), or the harness said how many tests it runs
# (`started`), which it does before it runs the first. `<check> <log>`.
# shellcheck disable=SC2329 # named to `launched` below, which runs it
listed() { [ "$launch_status" = 0 ]; }
# shellcheck disable=SC2329 # named to `launched` below, which runs it
started() { grep -Eqs '^running [0-9]+ tests?$' "$(results_of "$1")"; }

# A launch whose app was never let run (the phone slept or locked, or its connection dropped) did nothing: an app
# started stopped runs no line of its own until it is resumed. So it is made again, up to three times, and then
# stops the run, since no test after it would run either. An app that was let run may have run its tests, whatever
# the runner could read of them, and failed one: a second launch that passed would pass over that. So a launch that
# was to run tests is not made again once its app ran, and the run stops there. Listing tests runs none, so that is
# asked again either way. A launch made again is of an app of its own (`install_anew`):
# `launched <check> <what failed> <log> <environment word>… -- <harness argument>…`.
launched() {
  local check="$1" what="$2" log="$3" attempt=1 unread=""
  shift 3
  while :; do
    launch "$log" "$@"
    "$check" "$log" && return 0
    if [ "$check" = started ] && [ "$app_ran" = yes ]; then
      unread=", as far as the runner could read, though its app ran: what failed in it is not known, so it is not launched again"
      break
    fi
    [ "$attempt" -lt 3 ] || break
    attempt=$((attempt + 1))
    sleep 5
    install_anew
  done
  cat "$log" >&2
  die "$what on the phone$unread: see $log. $phone_hint"
}

# The tests a launch listed, one name a line.
listed_tests() {
  sed -n 's/^\(.*\): test$/\1/p' "$1"
}

# The system version a binary was built to run on, which an app's plist must not claim to exceed, and which
# the host app is built for so that it runs wherever the test bundle it loads does: `built_for <binary>`.
built_for() {
  local build
  # vtool's whole listing is taken before awk reads it: an awk a pipe fed could stop at its first answer,
  # vtool would die of SIGPIPE with the listing half written, and under `pipefail` the build's minimum
  # version would depend on which of the two finished first instead of on what vtool said.
  build="$(xcrun vtool -show-build "$1")" || return 1
  awk '$1 == "minos" || $1 == "version" { print $2; exit }' <<<"$build"
}

# Wrap one test binary in an app, sign it, and install it: `install_app <app name> <executable> [<folder>]`.
# The folder's contents, if one is given, are put in the app first (frameworks, plug-ins, resources), and
# every framework, library and bundle in it is signed before the app, inside out, since the app's signature
# covers theirs.
install_app() {
  local name="$1" executable="$2" payload="${3:-}" app="$work/$1.app" bundle minimum nested
  bundle="$bundle_prefix$name"
  mkdir -p "$app"
  cp "$executable" "$app/$name"
  if [ -n "$payload" ]; then
    cp -R "$payload/." "$app/"
    while IFS= read -r nested; do
      codesign --force --sign "$CRAFTBRIDGE_SIGNING_IDENTITY" "$nested" >&2 || die "cannot sign ${nested#"$app"/}"
    done < <(find "$app" -depth \( -name '*.framework' -o -name '*.dylib' -o -name '*.xctest' \))
  fi
  cp "$CRAFTBRIDGE_PROVISIONING_PROFILE" "$app/embedded.mobileprovision"
  minimum="$(built_for "$executable")"
  [ -n "$minimum" ] || die "cannot read the system version $executable was built for"
  rm -f "$app/Info.plist" "$work/entitlements.plist"
  "$plist_buddy" -c "Add :CFBundleIdentifier string $bundle" -c "Add :CFBundleExecutable string $name" \
    -c "Add :CFBundleName string $name" -c "Add :CFBundleVersion string 1" -c "Add :CFBundleShortVersionString string 1" \
    -c "Add :CFBundlePackageType string APPL" -c "Add :MinimumOSVersion string $minimum" \
    -c "Add :UIDeviceFamily array" -c "Add :UIDeviceFamily:0 integer 1" \
    -c "Add :CFBundleSupportedPlatforms array" -c "Add :CFBundleSupportedPlatforms:0 string iPhoneOS" \
    -c "Add :NSPhotoLibraryAddUsageDescription string $photos_reason" "$app/Info.plist" >/dev/null
  "$plist_buddy" -c "Add :application-identifier string $team.$bundle" -c "Add :com.apple.developer.team-identifier string $team" \
    -c "Add :get-task-allow bool true" "$work/entitlements.plist" >/dev/null
  codesign --force --sign "$CRAFTBRIDGE_SIGNING_IDENTITY" --entitlements "$work/entitlements.plist" "$app" >&2 || die "cannot sign $name"
  if ! ask_the_phone "$logs/$name.install.log" device install app --device "$device" "$app"; then
    cat "$logs/$name.install.log" >&2
    die "cannot install $name on the phone. $phone_hint"
  fi
  on_phone+=("$bundle")
  installed="$bundle"
  installed_executable="${app##*/}/$name"
  installed_from=("$@")
}

# Installs the installed app once more under a name no app of this run had, for a launch that is made again: the
# failed launch may have left its app on the phone, stopped, and the phone may list that process at any moment after,
# so no list tells it from the next launch's own but by the app it is of. Let run, it would run its tests with
# nothing to read them, and what failed in them would be lost behind a launch that passes. The uninstall that ends
# the run ends it, with every other app of the run's.
install_anew() {
  local -a from=("${installed_from[@]}")
  installed_anew=$((installed_anew + 1))
  install_app "${from[0]}.again$installed_anew" "${from[@]:1}"
  installed_from=("${from[@]}")
}

# The counts of a harness's last `test result:` line in its results, `passed failed`, or nothing when they have
# none (the app was killed before the harness finished).
result_of() {
  sed -n 's/^test result: [A-Za-z]*\. \([0-9]*\) passed; \([0-9]*\) failed;.*/\1 \2/p' "$1" | tail -n 1
}

# What a launch's harness says it ran, into `passed` and `failed`: the counts of its `test result:` line, or,
# when the app was killed before the harness finished, the tests it said it finished; fails in that case.
# `read_results <results>`.
read_results() {
  local result
  result="$(result_of "$1")"
  if [ -n "$result" ]; then
    passed="${result% *}"
    failed="${result#* }"
    return 0
  fi
  passed="$(grep -c '^test .* \.\.\. ok$' "$1" || true)"
  failed="$(grep -c '^test .* \.\.\. FAILED$' "$1" || true)"
  return 1
}

# The tests a launch's harness says failed, a line each: `failed_tests <results>`.
failed_tests() {
  grep '^test .* \.\.\. FAILED$' "$1" | sed 's/^test \(.*\) \.\.\. FAILED$/  FAILED \1/' || true
}

# What became of each test a Swift launch's host announced, from the host's results and by one rule however the launch
# ended: a test is told by its own lines, and never by the host's last one, which a host that stops at a test's time
# limit writes too, over the tests that ended by then. A test that began and has no result failed as the app ended;
# one that neither began nor has a result never ran. A failure under a name that is no test's, the host's own or a
# suite's, is outside every test, and so is an app's end before its host's that no test was running at. A test's name
# ends in its place in the source, which a suite's does not, and which tells a test that failed in place of beginning.
#
# The first line is the counts, `<passed> <failed> <left out> <never ran> <outside every test> <announced>`, of which
# the first four add up to the last; the second is the last test that began, or none; the rest are a line for each
# failure. `<host ended>`, `yes` or `no`, is whether `result_of` finds the host's last line in the results: the caller
# asks that once, for what it says of the launch and for these counts, so the two never disagree.
# `account_for <results> <host ended>`.
account_for() {
  awk -v ended="$2" '
    function told(name, how) {
      if (!(name in outcome)) names[++count] = name
      if (outcome[name] != "FAILED") outcome[name] = how
    }
    /^running [0-9]+ tests?$/ { announced = $2 }
    /^begun / {
      last = substr($0, 7)
      begun[last] = 1
      if (!(last in outcome)) told(last, "begun")
    }
    /^test .* \.\.\. (ok|FAILED|ignored)$/ {
      how = $NF
      sub(/^test /, "")
      sub(/ \.\.\. [A-Za-z]+$/, "")
      told($0, how)
    }
    END {
      for (i = 1; i <= count; i++) {
        name = names[i]
        how = outcome[name]
        if (how == "ok") passed++
        else if (how == "ignored") left_out++
        else {
          if (how == "begun") cut_short = 1
          failures = failures "  FAILED " name (how == "begun" ? ": the app ended while it ran" : "") "\n"
          if ((name in begun) || name ~ /:[0-9]+:[0-9]+$/) failed++
          else outside++
        }
      }
      if (ended != "yes" && !cut_short) outside++
      print passed + 0, failed + 0, left_out + 0, announced - passed - failed - left_out, outside + 0, announced
      print (last == "" ? "none" : last)
      printf "%s", failures
    }' "$1"
}

# The counts of a Swift run's tests in words: `counted <passed> <failed> <left out> <never ran> <outside every test>`.
counted() {
  local sums="$1 passed, $2 failed"
  [ "$3" -eq 0 ] || sums+=", $3 left out"
  [ "$4" -eq 0 ] || sums+=", $4 never ran"
  [ "$5" -eq 0 ] || sums+=", $5 failed outside every test"
  printf '%s' "$sums"
}

# Run one test binary, wrapped as the installed app: `run_binary <package> <target> <executable>`. Prints one
# line of verdict and sets `passed` and `failed` for the caller.
run_binary() {
  local package="$1" binary="$2" executable="$3" name
  local universe filtered all_selected log result rows row kind test other child environment
  local -a skips=() selected=() launches=() alone=() children=() children_env=() child_environment=()
  name="$package-${binary//_/-}"
  passed=0
  failed=0
  # The table's rows for this binary, read once and handed to each awk below whole: an awk a pipe fed
  # could stop before its input ends, which under `pipefail` makes the pipe's answer timing's.
  rows="$(excluded_rows "$package" "$binary")"
  # A binary whose every test needs the host is not installed at all.
  if awk -F'\t' '$2 == "*" { found = 1 } END { exit !found }' <<<"$rows"; then
    echo "  not run: every test of $name (the table names it whole)"
    return 0
  fi
  install_app "$name" "$executable"

  universe="$logs/$name.list.log"
  launched listed "$name did not list its tests" "$universe" -- --list --format terse
  filtered="$universe"
  if [ "${#harness_flags[@]}" -gt 0 ]; then
    filtered="$logs/$name.filtered.log"
    launched listed "$name did not list its tests" "$filtered" -- --list --format terse "${harness_flags[@]}"
  fi

  # Each excluded test must still be a test of the binary, named by exactly one of its tests, so a rename
  # cannot leave one unexcluded or another excluded with it.
  while IFS=$'\t' read -r kind test child environment; do
    [ -n "$kind" ] || continue
    [ "$(listed_tests "$universe" | grep -Fxc -- "$test" || true)" = 1 ] || die "$excluded_tests names $test, which $name does not list: see $universe"
    [ "$(listed_tests "$universe" | grep -Fc -- "$test" || true)" = 1 ] || die "$excluded_tests names $test, a name that is part of another test of $name"
    # The listing is read whole: `grep -q` stops at its first match, `sed` then dies of SIGPIPE with the
    # listing half written, and under `pipefail` the pipe answers 141 — so whether a test is left out
    # would depend on which of the two finished first. A grep without `q` reads to the end and answers
    # the same, and its output goes where no one reads it.
    if listed_tests "$filtered" | grep -Fx -- "$test" >/dev/null; then
      skips+=(--skip "$test")
      if [ "$kind" = rerun ]; then
        children+=("$child")
        # `-`: the parent starts its child with nothing added to the environment.
        if [ "$environment" = - ]; then children_env+=(""); else children_env+=("$environment"); fi
      fi
      echo "  not run: $test ($kind)"
    fi
  done <<<"$rows"

  all_selected="$(listed_tests "$filtered")"
  while IFS= read -r test; do
    [ -n "$test" ] || continue
    row="$(awk -F'\t' -v test="$test" '$2 == test' <<<"$rows")"
    [ -n "$row" ] || selected+=("$test")
  done <<<"$all_selected"

  if [ "${#selected[@]}" -gt 0 ]; then
    log="$logs/$name.log"
    launched started "$name did not start its tests" "$log" -- --test-threads=1 ${harness_flags[@]+"${harness_flags[@]}"} ${skips[@]+"${skips[@]}"}
    if ! read_results "$log"; then
      # The system ended the app before the harness did. Whatever the output shows finished keeps its
      # result; every other test, the one that was running included, is launched alone.
      echo "  the app ended before its harness did: the rest of $name runs one test per launch"
      for test in "${selected[@]}"; do
        if ! grep -Fxq -- "test $test ... ok" "$log" && ! grep -Fxq -- "test $test ... FAILED" "$log" &&
          ! grep -Fxq -- "test $test ... ignored" "$log"; then
          launches+=("$test")
        fi
      done
      for test in ${launches[@]+"${launches[@]}"}; do
        log="$(test_log "$name" "$test" log)"
        # With `--exact` the caller's filters and every `--skip` match whole names, so a filter that is the whole
        # name of another test would run that test beside this one: a selected one would be counted twice, and one
        # the table leaves out would run where it cannot. Each of those is skipped by its name, so the launch runs
        # this test alone.
        alone=(${skips[@]+"${skips[@]}"})
        for other in "${selected[@]}"; do
          [ "$other" = "$test" ] || alone+=(--skip "$other")
        done
        launched started "$name did not start $test" "$log" -- --test-threads=1 ${harness_flags[@]+"${harness_flags[@]}"} \
          ${alone[@]+"${alone[@]}"} --exact "$test"
        result="$(result_of "$log")"
        if [ -z "$result" ]; then
          echo "  FAILED $test: the app ended before its harness did, run alone (killed by the system, or past the launch limit): see $log"
          failed=$((failed + 1))
        else
          passed=$((passed + ${result% *}))
          failed=$((failed + ${result#* }))
          [ "${result#* }" = 0 ] || echo "  FAILED $test"
        fi
      done
    fi
    failed_tests "$logs/$name.log"
  fi

  for row in "${!children[@]}"; do
    child="${children[$row]}"
    log="$(test_log "$name" "$child" child.log)"
    # The words split with no pathname expansion: a value is the environment's, never a file's name.
    read -r -a child_environment <<<"${children_env[$row]}"
    launched started "$name did not start the child test $child" "$log" ${child_environment[@]+"${child_environment[@]}"} -- --test-threads=1 --exact --ignored "$child"
    result="$(result_of "$log")"
    if [ "$result" = "1 0" ]; then
      passed=$((passed + 1))
    else
      echo "  FAILED $child (the child of a test that reruns itself): see $log"
      failed=$((failed + 1))
    fi
  done
  uninstall
}

# Copies into `<folder>` every library the test bundles link through `@rpath` that the iPhone platform ships for
# tests (Swift Testing, XCTest, which the bundle links whatever its sources import, and what they link), read
# from each binary's own load commands, transitively: `test_libraries <folder> <binary>…`. The phone holds none
# of them, and the app's loader finds them in its Frameworks folder. The rest are the system's own Swift
# libraries, which the loader finds on the phone through the binaries' `/usr/lib/swift` search path and the
# SDK has a stub of; a library that is neither stops the run with its name, since the bundle would not load.
test_libraries() {
  local developer sdk destination="$1" i=0 name source seen=""
  local -a pending
  shift
  pending=("$@")
  developer="$(xcrun --sdk iphoneos --show-sdk-platform-path)/Developer"
  sdk="$(xcrun --sdk iphoneos --show-sdk-path)"
  mkdir -p "$destination"
  while [ "$i" -lt "${#pending[@]}" ]; do
    while IFS= read -r name; do
      case " $seen " in *" $name "*) continue ;; esac
      seen+=" $name"
      case "$name" in
        */*) source="$developer/Library/Frameworks/${name%%/*}"
          [ -e "$source" ] || source="$developer/Library/PrivateFrameworks/${name%%/*}" ;;
        *) source="$developer/usr/lib/$name" ;;
      esac
      if [ ! -e "$source" ]; then
        [ -e "$sdk/usr/lib/swift/${name%.dylib}.tbd" ] ||
          die "${pending[$i]##*/} links @rpath/$name, which neither $developer nor the system holds"
        continue
      fi
      cp -R "$source" "$destination/"
      pending+=("$destination/$name")
    done < <(otool -L "${pending[$i]}" | sed -n 's/^[[:space:]]*@rpath\/\([^ ]*\) (.*/\1/p')
    i=$((i + 1))
  done
}

# Run the Swift package's Swift Testing suite on the phone, as the header says: one launch of the host per test
# bundle, each naming its own bundle for the host to load. Prints the lines the host printed that name a
# failure's cause and one line of verdict per bundle, and at the end where a bundle stopped that did not run every
# test and the sums over the bundles. Ends the run with status 1 where a bundle failed or no test passed.
run_swift_suite() {
  local derived=ios/sdk/.build/device-tests products tests target xctest binary minimum payload host log results
  local host_ended account passed failed left_out never_ran outside announced last failures sums stopped="" verdict=0
  local all_passed=0 all_failed=0 all_left_out=0 all_never_ran=0 all_outside=0
  # Every run in this checkout builds the one XCFramework and into the one build folder, a run for another phone among
  # them, which this phone's lock does not hold back: it would replace the XCFramework under this run's build, or
  # remove the bundles this run built before this run has taken them. So the checkout's one lock is held from the
  # first build until the bundles are in this run's own folder. A build folder for each run would part the bundles
  # alone, and still let one run replace the XCFramework another is linking.
  craftbridge_hold_update_lock || die "cannot take the checkout's lock"
  # The package's binary target is the XCFramework nobody commits, and SwiftPM builds nothing without it.
  tools/build-xcframework.sh --keep-bindings >&2 || die "the XCFramework did not build"
  products="$derived/Build/Products/Debug-iphoneos"
  # The build folder outlives the run, and with it the bundles an earlier run built. None is there once this
  # build starts, so a bundle found after it is this build's, and a test target it made none of stops the run.
  rm -rf "$products"/*.xctest
  (cd ios/sdk && xcodebuild -scheme CraftBridge-Package -destination generic/platform=iOS -configuration Debug \
    -derivedDataPath .build/device-tests -quiet build-for-testing ARCHS=arm64 CODE_SIGNING_ALLOWED=NO) >&2 ||
    die "the build of the Swift package's tests for the device failed"
  # Every test target of the package, as SwiftPM describes it: a target the build left out is named here alone.
  tests="$(cd ios/sdk && xcrun swift package describe --type json | jq -r '.targets[] | select(.type == "test") | .name')" ||
    die "SwiftPM did not describe the package's test targets"
  [ -n "$tests" ] || die "the package has no test target"
  payload="$work/payload"
  mkdir -p "$payload/PlugIns" "$payload/conformance"
  while IFS= read -r target; do
    [ -d "$products/$target.xctest" ] || die "no test bundle $target.xctest in $products"
    cp -R "$products/$target.xctest" "$payload/PlugIns/"
  done <<<"$tests"
  craftbridge_let_go_update_lock
  cp -R conformance/effects "$payload/conformance/effects"
  for xctest in "$payload"/PlugIns/*.xctest; do
    binary="$xctest/$(basename "$xctest" .xctest)"
    test_libraries "$payload/Frameworks" "$binary"
    minimum="$(built_for "$binary")"
  done
  host="$work/host"
  xcrun --sdk iphoneos swiftc -swift-version 5 -target "arm64-apple-ios$minimum" tools/ios-test-host.swift -o "$host" \
    -Xlinker -rpath -Xlinker @executable_path/Frameworks >&2 ||
    die "cannot build tools/ios-test-host.swift"
  install_app swift-tests.cover "$host"
  cover="$installed"
  install_app swift-tests "$host" "$payload"

  while IFS= read -r target; do
    log="$logs/swift-tests.$target.log"
    launched started "swift-tests $target did not start its tests" "$log" "CRAFTBRIDGE_RUNNER_BACKGROUND_REQUEST=$background_request" \
      "CRAFTBRIDGE_RUNNER_TEST_LIMIT=$test_limit" "CRAFTBRIDGE_RUNNER_BUNDLE=$target.xctest" -- \
      --no-parallel ${harness_flags[@]+"${harness_flags[@]}"}
    results="$(results_of "$log")"
    if [ -n "$(result_of "$results")" ]; then
      host_ended=yes
    else
      host_ended=no
      echo "  $target: the app ended before its host did (killed by the system, or past the launch limit): see $log"
    fi
    account="$(account_for "$results" "$host_ended")" || die "cannot read what $target ran in $results"
    {
      read -r passed failed left_out never_ran outside announced
      IFS= read -r last
      failures="$(cat)"
    } <<<"$account"
    grep '^cases ' "$results" | sed 's/^cases \(.*\): \([0-9]*\)$/  \1: \2 cases/' || true
    grep '^the Swift run takes ' "$log" | sed 's/^/  /' || true
    grep '^failure ' "$results" | sed 's/^failure /  cause of /' || true
    [ -z "$failures" ] || printf '%s\n' "$failures"
    sums="$(counted "$passed" "$failed" "$left_out" "$never_ran" "$outside")"
    if [ "$failed" -ne 0 ] || [ "$never_ran" -ne 0 ] || [ "$outside" -ne 0 ]; then
      echo "swift-tests $target: FAILED ($sums)"
      verdict=1
    elif [ "$passed" -gt 0 ]; then
      echo "swift-tests $target: ok (${sums/, 0 failed/})"
    else
      echo "swift-tests $target: no test ran"
    fi
    [ "$never_ran" -eq 0 ] ||
      stopped+="  $target: $never_ran of its $announced tests never ran, and the last that began was $last"$'\n'
    all_passed=$((all_passed + passed))
    all_failed=$((all_failed + failed))
    all_left_out=$((all_left_out + left_out))
    all_never_ran=$((all_never_ran + never_ran))
    all_outside=$((all_outside + outside))
  done <<<"$tests"
  uninstall
  printf '%s' "$stopped"
  echo "swift-tests: $(counted "$all_passed" "$all_failed" "$all_left_out" "$all_never_ran" "$all_outside")"
  [ "$verdict" -eq 0 ] && [ "$all_passed" -gt 0 ] || exit 1
}

total_tests=0
status=0
echo "ios-device-test: the output of each launch is kept in $logs"
# The XCFramework's own build sets the device CPU target, which the gate refuses to find already set.
if [ "$swift_mode" = yes ]; then
  echo "swift-tests"
  run_swift_suite
  craftbridge_passed=1
  exit 0
fi
craftbridge_ios_target_env "$target"
for package in "${packages[@]}"; do
  build="$(craftbridge_cargo test --no-run --locked --target "$target" --package "$package" --message-format=json-render-diagnostics)" ||
    die "the build of $package for $target failed"
  binaries="$(printf '%s\n' "$build" | jq -r 'select(.reason == "compiler-artifact" and .profile.test == true and .executable != null) | "\(.target.name)\t\(.executable)"' | sort -u)"
  [ -n "$binaries" ] || die "$package builds no test binary for $target"
  while IFS=$'\t' read -r binary executable; do
    echo "$package $binary"
    run_binary "$package" "$binary" "$executable"
    total_tests=$((total_tests + passed + failed))
    if [ "$failed" -gt 0 ]; then
      echo "$package $binary: FAILED ($passed passed, $failed failed)"
      status=1
    elif [ "$passed" -gt 0 ]; then
      echo "$package $binary: ok ($passed passed)"
    else
      echo "$package $binary: no test ran"
    fi
  done <<<"$binaries"
done
[ "$total_tests" -gt 0 ] || die "no test ran on the phone"
craftbridge_passed=1
exit "$status"
