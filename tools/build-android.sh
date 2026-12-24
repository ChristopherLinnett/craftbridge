#!/usr/bin/env bash
# Builds what the Android library ships: the one native library for each Android target of
# rust/rust-toolchain.toml, into the `jniLibs` folder of the module that packages it, and the Kotlin
# bindings it is called through.
#
#   tools/build-android.sh                  build, check how what was built is linked, regenerate the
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
# Every step of this script that starts a process is guarded, each cargo and each xtask step alike: a run
# of it that is ended ends that step's process with it and waits for it, as tools/env.sh says where the
# guard stands. A step whose answer the script reads writes it into a file of the run's folder, read once
# the step has ended: bash answers a signal that lands while it reads a substitution only once the
# substitution has ended, which is the wait the guard exists to cut short.
craftbridge_guarded_run craftbridge_xtask_build_exec "$xtask_run"
craftbridge_guarded_run craftbridge_xtask_exec "$xtask_run" pins >"$xtask_run/pins"
craftbridge_load_pins <"$xtask_run/pins"
craftbridge_android_env

# The module that packages the native library, and where its libraries go.
jni_libs="android/sdk/effects/src/main/jniLibs"
# The native library the SDK ships, as the layer table gives it (rust/xtask/src/layers.rs): the package
# cargo builds, and the file each Android build of it writes. The table is the one place that says which
# crate is the distribution library and what its file is called, the name the AAR check requires too, so
# the script names neither.
craftbridge_guarded_run craftbridge_xtask_exec "$xtask_run" sdk-library >"$xtask_run/sdk-library"
sdk_library="$(<"$xtask_run/sdk-library")"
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
# `cargo rustc` builds the one kind the AAR holds, `cdylib`, where `cargo build` would build every kind the
# crate declares: Cargo runs the link-time optimisation the release profile asks for on none of them once
# `lib` is among them, and says nothing of it.
craftbridge_guarded_run craftbridge_cargo_exec ndk "${targets[@]}" -o "../$jni_libs" rustc --release --locked -p "$package" --crate-type cdylib

# cargo-ndk copies every dynamic library the build reports, and a dependency (boa_engine) is built as one
# too, which no app loads: the distribution library is the one native library of the AAR (AGENTS.md §2).
find "$jni_libs" -name '*.so' ! -name "$library" -delete

# Every library is aligned to the 16 KB pages Android 15 maps with (V6), holds its relative relocations
# packed, and went through the release profile's link-time optimisation. The NDK's own llvm-readelf reads
# each library, and xtask judges what it printed.
# The first path find prints, taken from its whole output: `head -n 1` ends the pipe at the first line,
# find dies of SIGPIPE walking the tree it has not finished, and under `pipefail` the build would stop
# here by timing rather than by what the NDK holds.
readelf="$(find "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt" -name llvm-readelf)"
readelf="${readelf%%$'\n'*}"
libraries=()
while IFS= read -r file; do libraries+=("$file"); done < <(find "$jni_libs" -name "$library" | sort)
craftbridge_guarded_run craftbridge_xtask_exec "$xtask_run" android-library "$readelf" "${libraries[@]}"

if [ "$regenerate" = yes ]; then craftbridge_guarded_run craftbridge_xtask_exec "$xtask_run" generate; fi
craftbridge_passed=1
