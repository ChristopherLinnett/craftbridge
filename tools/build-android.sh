#!/usr/bin/env bash
# Builds what the Android library ships: the one native library for each Android target of
# rust/rust-toolchain.toml, into the `jniLibs` folder of the module that packages it, and the Kotlin
# bindings it is called through.
#
#   tools/build-android.sh                  build, check the alignment of what was built, regenerate the
#                                           bindings
#   tools/build-android.sh --keep-bindings  build and check, leaving the committed bindings as they are
#
# The NDK, cargo-ndk and the target feature are set once in tools/env.sh, as they are for the gate's
# rust_mobile stage and for a test run on a device. The Kotlin bindings are written by `cargo xtask
# generate`, whose registered generators run the workspace's uniffi-bindgen over a host build of the same
# library, so they always describe the library built here. tools/release.sh passes --keep-bindings, for the
# reason tools/env.sh gives with the option.
set -euo pipefail
# shellcheck disable=SC2046 # one variable name per word, split on purpose
unset $(git rev-parse --local-env-vars 2>/dev/null)
# shellcheck source=tools/env.sh
source "$(dirname "$0")/env.sh"
cd "$CRAFTBRIDGE_ROOT"
# What ships is built as the gate builds: a `RUSTFLAGS` or a profile in the shell's environment, which cargo
# reads over the target feature tools/env.sh sets, would change the library without a word.
craftbridge_refuse_switches || exit 1
regenerate="$(craftbridge_regenerates_bindings "$@")" || exit 64

xtask_run="$(mktemp -d "${TMPDIR:-/tmp}/craftbridge-xtask.XXXXXX")"
craftbridge_remove_on_exit "$xtask_run"
# Every step of this script that starts a process is guarded, its cargo builds and its xtask runs
# alike: a run of it that is ended ends that step's own process with it, as tools/env.sh says where
# the guard stands.
craftbridge_guarded_run craftbridge_xtask_build_exec "$xtask_run"
# The steps below each run xtask behind the same guard, and a guarded call must write out at its head
# the command its recorded process becomes: the word `xtask` joins the search path for every command
# of this script from here, standing for the binary this build wrote — no other command stands in
# that folder — never another checkout's, and never a stale target directory's.
PATH="$xtask_run/debug:$PATH"
# A step whose answer the script reads cannot run the answer through a pipe the script is reading
# when a stop lands: bash answers a signal only once the substitution reading the pipe has run to
# its end, which is the very wait the guard exists to end. So each such step writes its answer into
# a file of this run's own folder, which the exit trap already takes away, and the script reads the
# file once the guard has waited the step off.
pins_out="$xtask_run/pins"
craftbridge_guarded_run xtask pins >"$pins_out"
craftbridge_load_pins <"$pins_out"
craftbridge_android_env

# The module that packages the native library, and where its libraries go.
jni_libs="android/sdk/effects/src/main/jniLibs"
# The native library the SDK ships, as the layer table gives it (rust/xtask/src/layers.rs): the package
# cargo builds, and the file each Android build of it writes. The table is the one place that says which
# crate is the distribution library and what its file is called, the name the AAR check requires too, so
# the script names neither.
sdk_out="$xtask_run/sdk-library"
craftbridge_guarded_run xtask sdk-library >"$sdk_out"
sdk_library="$(<"$sdk_out")"
package="" library=""
while IFS= read -r line; do
  case "$line" in
    package=*) package="${line#package=}" ;;
    android-file=*) library="${line#android-file=}" ;;
  esac
done <<<"$sdk_library"
if [ -z "$package" ] || [ -z "$library" ]; then
  echo "build-android: cargo xtask sdk-library named no package or no Android library file: $sdk_library" >&2
  exit 1
fi
targets=()
while IFS= read -r target; do targets+=(-t "$target"); done < <(craftbridge_android_targets)
if [ ${#targets[@]} -eq 0 ]; then
  echo "build-android: rust/rust-toolchain.toml names no Android target" >&2
  exit 1
fi

# The folder is the library's alone: a library of a target no longer built would be packaged anyway.
rm -rf "$jni_libs"
craftbridge_guarded_run craftbridge_cargo_exec ndk "${targets[@]}" -o "../$jni_libs" build --release --locked -p "$package"

# cargo-ndk copies every dynamic library the build reports, and a dependency (boa_engine) is built as one
# too, which no app loads: the distribution library is the one native library of the AAR (AGENTS.md §2).
find "$jni_libs" -name '*.so' ! -name "$library" -delete

# V6: every segment of every library is aligned to the 16 KB pages Android 15 maps with. The NDK's own
# llvm-readelf reads the program headers, and xtask judges what it printed.
# The first path find prints, taken from its whole output: `head -n 1` ends the pipe at the first line,
# find dies of SIGPIPE walking the tree it has not finished, and under `pipefail` the build would stop
# here by timing rather than by what the NDK holds.
readelf="$(find "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt" -name llvm-readelf)"
readelf="${readelf%%$'\n'*}"
libraries=()
while IFS= read -r file; do libraries+=("$file"); done < <(find "$jni_libs" -name "$library" | sort)
craftbridge_guarded_run xtask elf-alignment "$readelf" "${libraries[@]}"

if [ "$regenerate" = yes ]; then craftbridge_guarded_run xtask generate; fi
craftbridge_passed=1
