//! The workspace's bindgen, run in library mode on the distribution library an app links, writes the
//! core's and the plug-in's Swift and Kotlin with every exported type and call, under names both
//! languages can hold.
//!
//! The gate compiles the generated Swift in the Swift package (`CraftBridgeFFI`) and the generated Kotlin
//! in the Android build (`:core`, `:effects`), which shows they compile, not that they declare every
//! export, so this reads what the generator wrote for the declarations it must hold, line by line as
//! UniFFI writes them, with runs of spaces read as one.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The name of the distribution library's library target, as Cargo reads it: the one workspace crate this
/// crate's manifest takes by its path as a dev-dependency, which xtask's tests hold to the library the
/// layer table gives the SDK. Cargo builds every kind a dependency's library declares, so the test's folder
/// also holds the dynamic library of each crate that one links; only the manifest says which to read.
fn library_name() -> Result<String, String> {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let ran = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--no-deps", "--offline", "--manifest-path", manifest])
        .output()
        .map_err(|error| format!("cargo metadata does not start: {error}"))?;
    if !ran.status.success() {
        return Err(format!("cargo metadata failed: {}", String::from_utf8_lossy(&ran.stderr)));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&ran.stdout).map_err(|error| format!("cargo metadata printed no JSON: {error}"))?;
    let text = |value: &serde_json::Value, key: &str| value.get(key).and_then(serde_json::Value::as_str).map(str::to_string);
    let list = |value: &serde_json::Value, key: &str| value.get(key).and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    let packages = list(&metadata, "packages");
    let package = |name: &str| packages.iter().find(|package| text(package, "name").as_deref() == Some(name));
    let bindgen = package(env!("CARGO_PKG_NAME")).ok_or("cargo metadata lists no bindgen")?;
    let taken: Vec<String> = list(bindgen, "dependencies")
        .iter()
        .filter(|dependency| text(dependency, "kind").as_deref() == Some("dev") && text(dependency, "path").is_some())
        .filter_map(|dependency| text(dependency, "name"))
        .collect();
    let [library] = taken.as_slice() else {
        return Err(format!("{manifest} takes {taken:?} by path as dev-dependencies, where it takes the one library the SDK ships"));
    };
    let targets = package(library).map(|package| list(package, "targets")).unwrap_or_default();
    targets
        .iter()
        .find(|target| list(target, "kind").iter().any(|kind| kind.as_str() == Some("cdylib")))
        .and_then(|target| text(target, "name"))
        .ok_or_else(|| format!("{library} builds no cdylib"))
}

/// The distribution library cargo built for this test. A dev-dependency's library is built into the
/// folder the test's own executable is built in, under the name the platform gives a dynamic library.
fn distribution_library() -> Result<PathBuf, String> {
    let test = std::env::current_exe().map_err(|error| format!("the test cannot find its own path: {error}"))?;
    let folder = test.parent().ok_or_else(|| format!("{} sits in no folder", test.display()))?;
    let library = folder.join(format!("{}{}{}", std::env::consts::DLL_PREFIX, library_name()?, std::env::consts::DLL_SUFFIX));
    if library.is_file() { Ok(library) } else { Err(format!("no distribution library at {}", library.display())) }
}

/// The line of a package's Kotlin that names the native library it loads: the one the bindings were
/// generated from, which library mode names.
fn loads() -> Result<String, String> {
    Ok(format!("return \"{}\"", library_name()?))
}

/// Run the workspace's bindgen for `language` into `out`, as the generators of `cargo xtask generate`
/// run it.
fn generate(language: &str, out: &Path) -> Result<(), String> {
    let ran = Command::new(env!("CARGO_BIN_EXE_uniffi-bindgen"))
        .args(["generate", "--no-format", "--library"])
        .arg(distribution_library()?)
        .args(["--language", language, "--out-dir"])
        .arg(out)
        .output()
        .map_err(|error| format!("the bindgen does not start: {error}"))?;
    if ran.status.success() { Ok(()) } else { Err(format!("the bindgen failed for {language}: {}", String::from_utf8_lossy(&ran.stderr))) }
}

/// The file's lines, trimmed, with each run of spaces read as one.
fn lines(file: &Path) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(file).map_err(|error| format!("{} was not written: {error}", file.display()))?;
    Ok(text.lines().map(|line| line.split_whitespace().collect::<Vec<_>>().join(" ")).collect())
}

/// The lines of `expected` that `file` lacks.
fn missing<'a>(file: &[String], expected: &[&'a str]) -> Vec<&'a str> {
    expected.iter().copied().filter(|line| !file.iter().any(|have| have == line)).collect()
}

/// The text of each `CraftError` variant that carries one, in the order UniFFI writes them.
const TEXT_VARIANTS: [&str; 8] = ["InvalidParams", "CommandFailed", "NotFound", "Unsupported", "Io", "Gpu", "Internal", "Busy"];

#[test]
fn the_core_s_kotlin_holds_every_export_and_no_name_kotlin_owns() {
    let out = tempfile::tempdir().expect("a scratch folder");
    generate("kotlin", out.path()).unwrap();
    // The package path comes from the core's uniffi.toml, and the file at all from its scaffolding
    // being linked into the distribution library: without it library mode finds no core to write.
    let kotlin = lines(&out.path().join("io/github/christopherlinnett/craftbridge/ffi/core/craftbridge_core_ffi.kt")).unwrap();
    let loads = loads().unwrap();
    let expected = [
        "package io.github.christopherlinnett.craftbridge.ffi.core",
        // The one native library, named by the library the bindings are generated from.
        loads.as_str(),
        "public interface EngineInterface {",
        "suspend fun `request`(`method`: kotlin.String, `params`: kotlin.String): kotlin.String",
        "suspend fun `requestWithProgress`(`method`: kotlin.String, `params`: kotlin.String, `listener`: ProgressListener, `cancel`: CancelToken): kotlin.String",
        "suspend fun `frame`(`params`: kotlin.String, `format`: PixelFormat): FrameBytes",
        "suspend fun `mcp`(`line`: kotlin.String): kotlin.String?",
        "suspend fun `suspendGpu`()",
        "fun `retireGpu`()",
        "suspend fun `resumeGpu`(): kotlin.String?",
        "suspend fun `present`(`params`: kotlin.String)",
        "suspend fun `detachPreview`()",
        // Both platforms' attaches, in every build's bindings: Kotlin binds every call it names as the
        // library loads, so the names must be the ones every platform's library exports (plan §20).
        "suspend fun `attachWindow`(`id`: kotlin.Long)",
        "suspend fun `attachMetalLayer`(`engine`: Engine, `layer`: kotlin.ULong) {",
        "suspend fun `shutDown`()",
        "fun `recovery`(): Recovery",
        "public interface CancelTokenInterface {",
        "fun `cancel`()",
        "fun `isCancelled`(): kotlin.Boolean",
        "public interface ProgressListener {",
        "fun `progress`(`done`: kotlin.ULong, `total`: kotlin.ULong, `secondsLeft`: kotlin.Double?)",
        "data class Folders (",
        // One field of the record, to show a working folder the app fills in crosses into Kotlin.
        "var `staged`: kotlin.String",
        "data class FrameBytes (",
        "data class Recovery (",
        "var `removed`: List<kotlin.String>",
        "var `refused`: List<RecoveryNote>",
        "data class RecoveryNote (",
        "var `reason`: kotlin.String",
        // The device's codec list, which the SDK reads from `MediaCodecList` and hands over before it
        // starts an engine: the record, one field of it, and the call.
        "data class CodecInfo (",
        "var `hardwareAccelerated`: kotlin.Boolean",
        "*/ fun `setDeviceCodecs`(`codecs`: List<CodecInfo>)",
        "var `data`: kotlin.ByteArray",
        "enum class GpuChoice {",
        "enum class PixelFormat {",
        "sealed class CraftException: kotlin.Exception() {",
        // The words an error shows its user, read from the core's own `Display`, written on the line its
        // documentation's comment ends on.
        "*/ fun `craftErrorMessage`(`error`: CraftException): kotlin.String {",
    ];
    assert_eq!(missing(&kotlin, &expected), Vec::<&str>::new(), "the Kotlin bindings lack these");
    // Every generated object is an `AutoCloseable` whose own `close()` frees its handle, and every
    // generated exception overrides `kotlin.Exception.message`: an exported method `close`, or a
    // variant field `message`, collides with them and the bindings do not compile. UniFFI writes every
    // exported name in backticks and its own members without, so these lines are only ever exports.
    for owned in ["fun `close`(", "val `message`:"] {
        assert!(!kotlin.iter().any(|line| line.contains(owned)), "an export takes a name Kotlin's own `{owned}` holds");
    }
    // Android Lint refuses `java.lang.ref.Cleaner` (API 33) under the minSdk of 29; the core's `uniffi.toml`
    // turns the bindings' use of it off, and JNA's own cleaner stands in on every level.
    assert!(!kotlin.iter().any(|line| line.contains("java.lang.ref.Cleaner")), "the bindings reach for a class the minSdk lacks");
    assert!(kotlin.iter().any(|line| line.contains("com.sun.jna.internal.Cleaner.getCleaner()")), "the bindings clean up through JNA's cleaner");
    let details = kotlin.iter().filter(|line| line.as_str() == "val `detail`: kotlin.String" || line.as_str() == "val `detail`: kotlin.String,").count();
    assert_eq!(details, TEXT_VARIANTS.len(), "every variant with text carries it as `detail`");
}

#[test]
fn the_core_s_swift_holds_every_export_in_files_named_for_its_crate() {
    let out = tempfile::tempdir().expect("a scratch folder");
    generate("swift", out.path()).unwrap();
    // Named for the crate, so the plugin's own Swift, generated into the same folder, never overwrites
    // them.
    for file in ["craftbridge_core_ffiFFI.h", "craftbridge_core_ffiFFI.modulemap"] {
        assert!(out.path().join(file).is_file(), "{file} was not written");
    }
    let swift = lines(&out.path().join("craftbridge_core_ffi.swift")).unwrap();
    let mut expected = vec![
        "public protocol EngineProtocol: AnyObject, Sendable {",
        "func request(method: String, params: String) async throws -> String",
        "func requestWithProgress(method: String, params: String, listener: ProgressListener, cancel: CancelToken) async throws -> String",
        "func frame(params: String, format: PixelFormat) async throws -> FrameBytes",
        "func mcp(line: String) async throws -> String?",
        "func suspendGpu() async throws",
        "func retireGpu()",
        "func resumeGpu() async throws -> String?",
        "func present(params: String) async throws",
        "func detachPreview() async throws",
        "func attachWindow(id: Int64) async throws",
        "func shutDown() async throws",
        "func recovery() throws -> Recovery",
        "public protocol CancelTokenProtocol: AnyObject, Sendable {",
        "func cancel()",
        "func isCancelled() -> Bool",
        "public protocol ProgressListener: AnyObject, Sendable {",
        "func progress(done: UInt64, total: UInt64, secondsLeft: Double?)",
        "public struct Folders: Equatable, Hashable {",
        // One field of the record, to show a working folder the app fills in crosses into Swift.
        "public var staged: String",
        "public struct FrameBytes: Equatable, Hashable {",
        "public struct Recovery: Equatable, Hashable {",
        "public var removed: [String]",
        "public var refused: [RecoveryNote]",
        "public struct RecoveryNote: Equatable, Hashable {",
        "public var reason: String",
        "public struct CodecInfo: Equatable, Hashable {",
        "public var hardwareAccelerated: Bool",
        "public func setDeviceCodecs(codecs: [CodecInfo]) {try! rustCall() {",
        "public var data: Data",
        "public enum GpuChoice: Equatable, Hashable {",
        // The iOS attach of plan §20 is a top-level call taking the engine, as the plan names it.
        "public func attachMetalLayer(engine: Engine, layer: UInt64)async throws {",
        "public enum PixelFormat: Equatable, Hashable {",
        // UniFFI writes the error's `public` on a line of its own. It declares no `LocalizedError`, which
        // `CraftBridge` declares with the core's words (`uniffi.toml` says why).
        "enum CraftError: Swift.Error, Equatable, Hashable {",
        "public func craftErrorMessage(error: CraftError) -> String {",
        "case CommandFailed(command: String, detail: String, step: UInt32?",
    ];
    let single: Vec<String> =
        TEXT_VARIANTS.iter().filter(|variant| **variant != "CommandFailed").map(|variant| format!("case {variant}(detail: String")).collect();
    expected.extend(single.iter().map(String::as_str));
    assert_eq!(missing(&swift, &expected), Vec::<&str>::new(), "the Swift bindings lack these");
}

#[test]
fn the_plugin_s_kotlin_holds_its_constructor_over_the_core_s_types() {
    let out = tempfile::tempdir().expect("a scratch folder");
    generate("kotlin", out.path()).expect("the library generates Kotlin");
    // The package comes from the plugin's `-ffi` crate's own `uniffi.toml`; the file at all, from its
    // scaffolding being in the library beside the core's.
    let kotlin =
        lines(&out.path().join("io/github/christopherlinnett/craftbridge/ffi/effects/craftbridge_effects_ffi.kt")).expect("the plugin's Kotlin was written");
    let loads = loads().expect("the library is named");
    let expected = [
        "package io.github.christopherlinnett.craftbridge.ffi.effects",
        // The plugin's package loads the one native library too, the same name the core's loads.
        loads.as_str(),
        // The constructor, named as Kotlin holds it, throwing the core's error, answering the core's handle.
        "@Throws(CraftException::class) fun `startEffectsEngine`(`folders`: Folders, `gpu`: GpuChoice): Engine {",
        // The types it crosses in are the core's package's, not a second copy: one package per crate,
        // the one answer to which package owns `Engine`, `Folders` and the error.
        "import io.github.christopherlinnett.craftbridge.ffi.core.CraftException",
        "import io.github.christopherlinnett.craftbridge.ffi.core.Engine",
        "import io.github.christopherlinnett.craftbridge.ffi.core.Folders",
        "import io.github.christopherlinnett.craftbridge.ffi.core.GpuChoice",
    ];
    assert_eq!(missing(&kotlin, &expected), Vec::<&str>::new(), "the plugin's Kotlin bindings lack these");
    // The plugin defines no type of its own: everything the core owns it takes by import, so no
    // package holds two answers to which file declares them.
    for owned in ["open class Engine", "data class Folders", "enum class GpuChoice", "sealed class CraftException"] {
        assert!(!kotlin.iter().any(|line| line.contains(owned)), "the plugin's package redefines `{owned}` the core owns");
    }
}

#[test]
fn the_plugin_s_swift_holds_its_constructor_in_files_named_for_its_crate() {
    let out = tempfile::tempdir().expect("a scratch folder");
    generate("swift", out.path()).expect("the library generates Swift");
    // Named for the plugin's `-ffi` crate, not for the library that links it, so these sit beside the
    // core's of the same kinds without overwriting them, as the core's test checks its own.
    for file in ["craftbridge_effects_ffiFFI.h", "craftbridge_effects_ffiFFI.modulemap"] {
        assert!(out.path().join(file).is_file(), "{file} was not written");
    }
    let swift = lines(&out.path().join("craftbridge_effects_ffi.swift")).expect("the plugin's Swift was written");
    let expected = [
        // The constructor, as Swift holds it: the core's `Folders` and `GpuChoice` in, the core's `Engine` out,
        // throwing — so `start_effects_engine` stands in the Swift of the one native library as it
        // does in the Kotlin. The line reads as UniFFI writes it, runs of spaces read as one.
        "public func startEffectsEngine(folders: Folders, gpu: GpuChoice)throws -> Engine {",
    ];
    assert_eq!(missing(&swift, &expected), Vec::<&str>::new(), "the plugin's Swift bindings lack these");
}
