# CraftBridge

CraftBridge puts EffectCraft's motion-graphics engine inside iOS and Android apps. A Swift package and a Kotlin library expose everything the EffectCraft command line does as device APIs: open and save projects, run any engine command, inspect and edit properties, preview into the app's own view, render frames and export video. The GPU compositor draws through Metal on iOS and Vulkan on Android, and the Swift and Kotlin APIs are generated from the engine's own command list.

CraftBridge is an independent SDK, based on EffectCraft by the ArtCraft team (https://github.com/storytold/effectcraft).

**Status:** before 1.0. What is published stands on the [releases page](https://github.com/ChristopherLinnett/craftbridge/releases).

## Use it from GitHub

A release is a tag `X.Y.Z` of this repository and the GitHub release on it. An app reads both with no account, no token and no second repository. The lines below name the first release, `0.1.0`: take the newest on the [releases page](https://github.com/ChristopherLinnett/craftbridge/releases). For a commit between two releases, build the SDK [from source](#from-source).

### In an Android app

In `settings.gradle.kts`, beside the two repositories the SDK's own dependencies come from:

```kotlin
dependencyResolutionManagement {
    repositories {
        google()
        mavenCentral()
        ivy("https://github.com/ChristopherLinnett/craftbridge/releases/download") {
            patternLayout { artifact("[revision]/[artifact]-[revision](-[classifier]).[ext]") }
            metadataSources { gradleMetadata() }
            content { includeGroup("io.github.christopherlinnett.craftbridge") }
        }
    }
}
```

In the app module's `build.gradle.kts`:

```kotlin
dependencies {
    implementation("io.github.christopherlinnett.craftbridge:effects:0.1.0")
}
```

`effects` brings `core`, the native library and everything else it needs at the versions it was built with. The app needs `minSdk` 29, `compileSdk` 37, the `arm64-v8a` or `x86_64` ABI and a Kotlin compiler of 2.3 or later. The one the Android Gradle plugin brings may be older; name a newer one in the root `build.gradle.kts`:

```kotlin
plugins {
    id("com.android.application") version "9.5.1" apply false
    id("org.jetbrains.kotlin.android") version "2.4.21" apply false
}
```

The app's module still applies `com.android.application` alone: from version 9 on, that plugin compiles Kotlin itself, with the compiler the root build names.

Then follow [the Android guide](docs/integration-android.md).

### In an iOS app

In Xcode, *File › Add Package Dependencies…*, the URL `https://github.com/ChristopherLinnett/craftbridge`, and both products, `CraftBridge` and `CraftBridgeEffects`, for the app's target. In a `Package.swift`:

```swift
dependencies: [
    .package(url: "https://github.com/ChristopherLinnett/craftbridge", from: "0.1.0")
],
targets: [
    .target(
        name: "MyApp",
        dependencies: [
            .product(name: "CraftBridge", package: "craftbridge"),
            .product(name: "CraftBridgeEffects", package: "craftbridge"),
        ])
]
```

The app needs iOS 17 or later and Swift 6, and its simulator a Mac with Apple silicon. A build for *Any iOS Simulator Device* also needs [one build setting](docs/integration-ios.md#what-you-need). Then follow [the iOS guide](docs/integration-ios.md).

### From source

Any commit builds on a Mac. The first build takes a while: it compiles the engine for a phone's processor and for the simulator's or the emulator's.

```bash
git clone https://github.com/ChristopherLinnett/craftbridge
cd craftbridge
git checkout <commit>                       # leave out for main as it stands
tools/doctor.sh --gate                      # names each missing tool, with the command that installs it
tools/build-android.sh --keep-bindings      # for an Android app: the native library, into the Gradle build in android/sdk
tools/build-xcframework.sh --keep-bindings  # for an iOS app: the native library, into the Swift package in ios/sdk
```

Both builds need the Rust toolchain the doctor names, the Android one the Android SDK, its NDK and `cargo-ndk`, and the iOS one Xcode. The rest of the doctor's list is what the repository's own checks use.

An app then takes the checkout itself, `android/sdk` as an included build or `ios/sdk` as a package by its path: the first section of [the Android guide](docs/integration-android.md#what-you-need) and of [the iOS guide](docs/integration-ios.md#what-you-need) has the lines.

## Layout

| Folder | What |
|---|---|
| `rust/` | The Cargo workspace: the universal core (`rust/core/`) and the EffectCraft plugin (`rust/effects/`) |
| `ios/sdk/` | The Swift package: products `CraftBridge` and `CraftBridgeEffects` |
| `android/sdk/` | The Gradle build: `io.github.christopherlinnett.craftbridge:core` and `:effects` |
| `conformance/` | The scenarios every platform runs against the EffectCraft command line |
| `tools/` | `doctor.sh` (prerequisites), `ci.sh` (the gate), `env.sh` (the build environment), `release.sh` (stages a release and prints the commands that publish it), and the scripts that build the native library, move the upstream pin, run the device tests and run the conformance oracle |
| `plan/` | The plan of record |
| `.github/` | The hosted CI workflow: the full gate, on every pull request to `main` and every push to it |

## Working on it

```bash
tools/doctor.sh          # checks every prerequisite and prints the fix for each gap
tools/ci.sh <stage>…     # the gate's stages for what a change touches: formatters, linters, tests, the rule checks
```

Hosted CI runs every stage of `tools/ci.sh` on each pull request to `main` and each push to it; locally a change runs only the stages for what it touches (`AGENTS.md` §12). The rules every change follows are in [`AGENTS.md`](AGENTS.md). The design, including the layout and the gate, is the plan of record in [`plan/`](plan/EFFECTCRAFT-PLUGIN-PORT-SCOPING.md).

## Licence

MIT OR Apache-2.0, at your option ([`LICENSE-MIT`](LICENSE-MIT), [`LICENSE-APACHE`](LICENSE-APACHE)). See [`NOTICE`](NOTICE).
