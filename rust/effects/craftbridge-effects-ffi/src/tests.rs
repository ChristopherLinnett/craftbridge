//! [`start_effects_engine`] as an app's first launch meets it, in a scratch container.
//!
//! The acceptance runs the whole exported call: the journal a killed export left and its partial
//! files are written first, the call starts the engine over them, and what it deleted, left and
//! cleared is what the returned handle reports.

use super::*;
use serde_json::json;
use std::fs;
use std::path::Path;

/// The folders an app names on its first launch with its sandbox at `container`: working folders
/// inside it, none created yet — spelled here as Swift and Kotlin hold them, in text.
fn folders(container: &Path) -> Folders {
    let under = |name: &str| container.join(name).display().to_string();
    Folders {
        container: container.display().to_string(),
        config: under("config"),
        cache: under("cache"),
        models: under("models"),
        staged: under("staged"),
        fonts: Vec::new(),
        bundle: None,
        plugins: None,
    }
}

/// The system killed an export mid-write: the journal it left lists what it was writing, the partial
/// files are on disk, and a file the export never touched sits beside them. The engine this call
/// starts deletes the partial files and clears the journal before answering, leaves the other file,
/// and says all of it through `recovery`; and the handle serves EffectCraft's own `info`.
#[test]
fn a_start_after_a_killed_export_deletes_its_partial_files_and_reports_it() {
    let scratch = tempfile::tempdir().expect("a scratch container");
    let container = scratch.path();
    let core_folders = craftbridge_core::folders::Folders::from(folders(container));
    core_folders.prepare().expect("the scratch folders prepare");
    fs::write(container.join("card.mp4"), b"half a movie").expect("the half-written output");
    fs::write(container.join("earlier.mp4"), b"a finished movie").expect("a file no export was writing");
    let journal = core_folders.config.join(craftbridge_core::JOURNAL_FILE);
    fs::write(&journal, json!({ "outputs": [{ "path": "card.mp4" }] }).to_string()).expect("the journal a kill left");

    let engine = start_effects_engine(folders(container), GpuChoice::CpuOnly).expect("the engine starts");

    let report = engine.recovery().expect("every path is Unicode");
    // A start resolves each entry inside the container as it stands now, and reports the paths it
    // resolved: the same file, named through the scratch folder the system symlinks on macOS.
    let resolved = container.canonicalize().expect("the container resolves");
    assert_eq!(report.removed, [resolved.join("card.mp4").display().to_string()], "{report:?}");
    assert!(!container.join("card.mp4").exists(), "a partial file survived the start");
    assert!(container.join("earlier.mp4").exists(), "a file the journal never listed was deleted");
    assert!(!journal.exists(), "the journal was not cleared");
    assert!(report.untouched.is_empty() && report.failed.is_empty(), "{report:?}");
    assert!(report.refused.is_empty() && report.journal.is_empty(), "{report:?}");

    // The handle is the EffectCraft engine, not a bare core one: `info` answers from the plugin's
    // method table, with the engine version the plugin reports.
    let answer = pollster::block_on(engine.request("info".to_string(), "{}".to_string())).expect("info answers");
    let version =
        serde_json::from_str::<serde_json::Value>(&answer).expect("the answer is JSON").get("version").and_then(serde_json::Value::as_str).map(str::to_owned);
    assert!(version.is_some_and(|version| !version.is_empty()), "info answered no version: {answer}");

    pollster::block_on(engine.shut_down()).expect("stopping the engine answers");
}

/// A previous engine of the app was killed mid-write: its temporary files sit in the engine's
/// folders, where no journal could list them, the config folder's beside the journal itself. The
/// engine this call starts takes them back before answering, while the journal's step on the same
/// start path finds nothing of its own to take, and leaves a file of another name and a temporary
/// outside the engine's folders where they were.
#[test]
fn a_start_takes_back_the_temporaries_a_killed_write_left_beside_the_journal_s_files() {
    let scratch = tempfile::tempdir().expect("a scratch container");
    let container = scratch.path();
    let core_folders = craftbridge_core::folders::Folders::from(folders(container));
    core_folders.prepare().expect("the scratch folders prepare");
    // The writer of a killed write has ended: a process started and reaped here, so none has its id.
    let mut ended = std::process::Command::new("true").spawn().expect("a process starts");
    let previous = ended.id();
    ended.wait().expect("the process ends and is reaped");
    let temporary = |folder: &Path, number: u64| folder.join(format!(".effectcraft-{previous}-{number}.tmp"));
    let working = core_folders.working().map(|(_, folder)| folder);
    for (number, folder) in (0_u64..).zip(working) {
        fs::write(temporary(folder, number), b"half a write").expect("a temporary a killed write left in an engine folder");
    }
    let outside = temporary(container, u64::MAX);
    fs::write(&outside, b"a leftover beside the folders").expect("a temporary outside the engine's folders");
    fs::write(core_folders.cache.join("settings.json"), b"a finished file").expect("a file of another name");
    fs::write(core_folders.config.join("last-project.ecproj"), b"a finished project").expect("a finished file config keeps");
    fs::write(core_folders.config.join(craftbridge_core::JOURNAL_FILE), json!({ "outputs": [] }).to_string())
        .expect("a journal with nothing of its own to take");

    let engine = start_effects_engine(folders(container), GpuChoice::CpuOnly).expect("the engine starts");

    let report = engine.recovery().expect("every path is Unicode");
    assert!(report.removed.is_empty() && report.journal.is_empty(), "the journal had nothing of its own to take: {report:?}");
    for folder in working {
        assert!(
            !folder.read_dir().expect("the folder reads").filter_map(Result::ok).any(|entry| entry.file_name().to_string_lossy().starts_with(".effectcraft-")),
            "a temporary of a process that has ended survived the start in {:?}",
            folder.display()
        );
    }
    assert!(outside.exists(), "the start swept the container root, which no engine folder is");
    assert!(
        core_folders.cache.join("settings.json").exists() && core_folders.config.join("last-project.ecproj").exists(),
        "the start deleted a file of another name"
    );

    pollster::block_on(engine.shut_down()).expect("stopping the engine answers");
}

/// A container that is not there yet is made, not refused: an app names its folders on its very
/// first launch, before anything of the engine's exists.
#[test]
fn a_first_launch_starts_in_folders_that_are_not_there_yet() {
    let scratch = tempfile::tempdir().expect("a scratch parent");
    let container = scratch.path().join("Data/Library/Application Support");
    let engine = start_effects_engine(folders(&container), GpuChoice::CpuOnly).expect("the engine starts in folders it had to make");
    let report = engine.recovery().expect("every path is Unicode");
    assert!(report.removed.is_empty() && report.journal.is_empty(), "nothing was to deal with: {report:?}");
    assert!(container.join("config").is_dir(), "the config folder the start promises was not made");
}

/// The constructor hands the build to the core's start rather than building the app itself, so
/// EffectCraft's code runs only once the core has checked the processor. That check comes before
/// the core makes the folders (the core's own tests pin that order), so an app built from folders
/// the start has made was built after it; a constructor that built the app first, and handed the core
/// an app already built, would run EffectCraft's code on a processor below the floor, and on a first
/// launch would build it from folders not made yet.
#[test]
fn the_app_is_built_inside_the_core_s_start_after_its_processor_check() {
    let scratch = tempfile::tempdir().expect("a scratch parent");
    let container = scratch.path().join("first launch");
    let made = std::cell::Cell::new(None);
    let engine = start(folders(&container), GpuChoice::CpuOnly, |folders| {
        made.set(Some(folders.config.is_dir()));
        craftbridge_effects::EffectCraftApp::new(folders)
    })
    .expect("the engine starts");
    pollster::block_on(engine.shut_down()).expect("stopping the engine answers");
    assert_eq!(made.get(), Some(true), "the app was built before the core's start made its folders, so before it checked the processor");
}

/// Building the app runs the Craft app's own code on the caller's thread, before the engine thread
/// that guards every call exists: a panic there is the start's `Internal`, the error the call
/// declares, so it reaches the app as a `CraftError` and not as the binding's own panic error.
#[test]
fn a_panic_while_the_app_is_built_is_the_start_s_internal_error() {
    let scratch = tempfile::tempdir().expect("a scratch container");
    let started = start(folders(scratch.path()), GpuChoice::CpuOnly, |_| -> craftbridge_core::Result<craftbridge_effects::EffectCraftApp> {
        panic!("the session would not build")
    });
    assert_eq!(started.err(), Some(CraftError::internal("the session would not build")));
}

/// What `info.gpu` answers through the exported call once a start with `gpu` is over, asked again while the
/// GPU is starting.
fn gpu_of_a_start_with(gpu: GpuChoice) -> String {
    let scratch = tempfile::tempdir().expect("a scratch container");
    let engine = start_effects_engine(folders(scratch.path()), gpu).expect("the engine starts");
    let named = || {
        let answer = pollster::block_on(engine.request("info".to_string(), "{}".to_string())).expect("info answers");
        let info = serde_json::from_str::<serde_json::Value>(&answer).expect("the answer is JSON");
        info.get("gpu").and_then(serde_json::Value::as_str).map(str::to_owned).expect("info carries a `gpu` string")
    };
    let mut gpu = named();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while gpu == craftbridge_core::GPU_STARTING && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        gpu = named();
    }
    pollster::block_on(engine.shut_down()).expect("stopping the engine answers");
    gpu
}

/// The app's `Preferred` choice reaches the engine: on a desktop the device attaches and `info.gpu`
/// names it as the core names the device it asked for. A start that ignored the choice would answer
/// the CPU note instead.
#[test]
fn a_preferred_start_attaches_the_machine_s_device() {
    let gpu = craftbridge_core::GpuDevice::request(GpuChoice::Preferred);
    assert!(gpu.parts().is_some(), "a desktop must answer a device for this test to mean anything: {}", gpu.summary());
    assert_eq!(gpu_of_a_start_with(GpuChoice::Preferred), gpu.summary());
}

/// The app's `CpuOnly` choice reaches the engine: nothing attaches and `info.gpu` is the reason the
/// core gives for the CPU.
#[test]
fn a_cpu_only_start_answers_the_cpu_note() {
    let cpu = craftbridge_core::GpuDevice::request(GpuChoice::CpuOnly);
    assert_eq!(gpu_of_a_start_with(GpuChoice::CpuOnly), cpu.summary());
}

/// An app that purges its caches wants the memory, so what they held is not to wait for more buffers of its size, as it
/// does after an edit that empties them. The tests beside this one close engines and free large buffers, and either has all
/// that waits given back, so the buffers are looked at in a process of their own.
#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
#[test]
fn a_purge_of_the_caches_gives_back_the_freed_buffers_that_wait() {
    craftbridge_process::rerun("tests::child_that_empties_the_caches", &[], "a purge left freed buffers waiting, or an edit gave them back").unwrap();
}

/// A freed buffer that waits is at its address still, where no other can be, and once it went back the next few smaller
/// ones find the room it left.
#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
#[test]
#[ignore = "run by a_purge_of_the_caches_gives_back_the_freed_buffers_that_wait, in a process where nothing else gives back what waits"]
fn child_that_empties_the_caches() {
    use serde_json::Value;

    const SIZE: usize = 48 << 20;
    let scratch = tempfile::tempdir().expect("a scratch container");
    let engine = start_effects_engine(folders(scratch.path()), GpuChoice::CpuOnly).expect("the engine starts");
    let request = |method: &str, params: Value| pollster::block_on(engine.request(method.to_string(), params.to_string()));
    let step = |command: &str, params: Value| json!({ "command": command, "params": params });
    for (command, params) in [
        ("comp.new", json!({ "name": "Main", "width": 1920, "height": 1080, "duration": 1.0, "frameRate": 10 })),
        ("layer.newSolid", json!({ "comp": "Main", "name": "A", "color": "#ff8040", "width": 1920, "height": 1080 })),
        ("effect.apply", json!({ "comp": "Main", "layers": ["A"], "effect": "ec.blur.gaussian" })),
        ("prop.set", json!({ "comp": "Main", "layer": "A", "path": "effects/#1/blurriness", "value": 20.0 })),
    ] {
        request("exec", step(command, params)).expect(command);
    }
    pollster::block_on(engine.frame(json!({ "comp": "Main", "time": 0.0 }).to_string(), craftbridge_core_ffi::PixelFormat::Bgra8Premultiplied))
        .expect("the frame renders");

    let address = |buffer: &Vec<u8>| buffer.as_ptr().addr();
    let freed = || address(&std::hint::black_box(Vec::with_capacity(SIZE)));
    // The first of these fill the gaps there are, so that the next find the room of a buffer that goes back.
    let smaller = |count| std::iter::repeat_with(|| std::hint::black_box(Vec::<u8>::with_capacity(4 << 20))).take(count);
    let mut small: Vec<_> = smaller(128).collect();

    // The picture the caches hold is freed as the purge runs, so its room is there only if what waits goes back after that.
    let purge = || step("edit.purge", json!({ "what": "memory" }));
    request("exec", purge()).expect("the caches are purged");
    let highest = small.iter().map(address).max();
    small.extend(smaller(10));
    assert!(small.iter().rev().take(10).any(|buffer| Some(address(buffer)) < highest), "the picture the caches held still waits");

    let mut found = |waits| {
        small.extend(smaller(10));
        small.iter().any(|buffer| (waits..waits + SIZE).contains(&address(buffer)))
    };

    let call = |tool: &str, arguments: Value| {
        let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } });
        pollster::block_on(engine.mcp(line.to_string())).map(Option::unwrap_or_default)
    };
    // Every way an app has a command run. Two of them fail, once the command has run.
    let failing = step("no.such.command", json!({}));
    let ways: [(&str, &dyn Fn(Value) -> Result<String, CraftError>); 6] = [
        ("a command", &|step| request("exec", step)),
        ("a batch", &|one| request("exec", step("engine.batch", json!({ "steps": [one] })))),
        ("a run that fails after it", &|step| request("run", json!({ "steps": [step, failing] }))),
        ("a replay that fails after it", &|step| request("replay", json!({ "script": format!("{step}\n{failing}") }))),
        ("a tool call", &|step| call("execute_command", step)),
        ("a tool call of a list", &|step| call("command_batch", json!({ "steps": [step] }))),
    ];
    for (count, (way, sent)) in ways.into_iter().enumerate() {
        // The first of its size makes it known, and the second waits.
        freed();
        let waits = freed();
        let _ = sent(step("prefs.set", json!({ "key": "general.switchesAffectNestedComps", "value": count % 2 == 0 })));
        assert!(!found(waits), "an edit that empties the caches gave the freed buffer back, sent as {way}");
        let _ = sent(purge());
        assert!(found(waits), "a purge sent as {way} left the freed buffer waiting");
    }
    pollster::block_on(engine.shut_down()).expect("stopping the engine answers");
}

/// What the phone says it has left for the app.
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
fn left() -> u64 {
    craftbridge_core::available_memory().expect("a phone reports its figure")
}

/// Large buffers that grow from one to the next, each written and freed, leave an app the memory it had. An iPhone's own
/// allocator would keep the last 16 of these, which are 1,016 MiB.
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
#[test]
fn a_phone_has_large_buffers_back_as_they_are_freed() {
    let before = left();
    (32..72).for_each(|mib| drop(std::hint::black_box(vec![1_u8; mib << 20])));
    let after = left();
    eprintln!("{before} bytes were available before the buffers, and {after} are after them");
    assert!(before.saturating_sub(after) < 192 << 20, "{before} bytes were available, and {after} are");
}

/// A 4K export finds the memory that the one right before it was let in on, and so has as many threads: they go by what the
/// phone has left once the freed memory that waits is given back. With iOS's own allocator a sequence left 490 to 960 MiB
/// missing, and one frame takes 540.
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
#[test]
fn a_phone_has_the_memory_of_a_4k_export_back_as_it_ends() {
    let scratch = tempfile::tempdir().expect("a scratch container");
    let folders = craftbridge_core::folders::Folders::from(folders(scratch.path()));
    let engine = craftbridge_core::Engine::start_in_with(&folders, craftbridge_effects::EffectCraftApp::new, GpuChoice::CpuOnly).expect("the engine starts");
    for (command, params) in [
        ("comp.new", json!({ "name": "Main", "width": 3840, "height": 2160, "duration": 2.0, "frameRate": 10 })),
        ("layer.newSolid", json!({ "comp": "Main", "name": "A", "color": "#ff8040", "width": 3840, "height": 2160 })),
        ("prop.addKey", json!({ "comp": "Main", "layer": "A", "path": "transform/rotation", "time": 0.0, "value": 0.0 })),
        ("prop.addKey", json!({ "comp": "Main", "layer": "A", "path": "transform/rotation", "time": 2.0, "value": 90.0 })),
    ] {
        engine.request("exec", json!({ "command": command, "params": params })).expect(command);
    }
    let sequence = json!({ "comp": "Main", "output": scratch.path().join("a_[####].png"), "format": "png" });
    let found = || {
        craftbridge_core::give_back_freed_memory();
        left()
    };
    let before = found();
    let after = [(); 3].map(|()| {
        engine.request_with_progress("export", sequence.clone(), |_, _, _| {}, &craftbridge_core::CancelToken::new()).expect("the export ends");
        found()
    });
    eprintln!("{before} bytes were available before the first export, and {after:?} right after each");
    assert!(after.iter().all(|&after| before.saturating_sub(after) < 192 << 20), "{before} bytes were available, and {after:?} are");
    engine.close().expect("the engine closes");
}
