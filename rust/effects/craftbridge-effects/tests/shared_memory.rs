//! The one memory budget of the engines of a process. EffectCraft's memory accountant is the process's, so what
//! one engine sets there the others meet: these tests start engines one after the other, one while another
//! exports, one that fails half way through its start, and end one while another goes on, and hold after each
//! whose budget stands, what the accountant counts, and that the engine left goes on keeping what it renders.
//!
//! The tests of one file share a process, so each takes [`alone`] before it starts an engine, and no test that
//! starts one belongs in this file without it.

mod before_export;
mod scratch;
mod window;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use before_export::before_export;
use craftbridge_core::{CraftApp, GpuChoice, GpuDevice, PixelFormat};
use craftbridge_effects::EffectCraftApp;
use effectcraft_render::memory::{Accountant, Candidate, MemoryHolder};
use scratch::Scratch;
use serde_json::{Value, json};

/// The process's accountant for one test at a time.
fn alone() -> MutexGuard<'static, ()> {
    static ACCOUNTANT: Mutex<()> = Mutex::new(());
    ACCOUNTANT.lock().unwrap_or_else(PoisonError::into_inner)
}

fn budget() -> usize {
    Accountant::global().budget()
}

/// What the accountant's caches hold together.
fn held() -> usize {
    Accountant::global().total()
}

fn exec(app: &mut EffectCraftApp, command: &str, params: Value) -> Result<Value, String> {
    app.request("exec", json!({"command": command, "params": params})).map_err(|error| format!("{command}: {error}"))
}

/// Have `app` keep `gigabytes` back of the memory, and answer the budget its caches then have. A machine short of
/// memory while a test runs would halve one engine's budget and not another's, so the halving is off.
fn keep_back(app: &mut EffectCraftApp, gigabytes: u32) -> Result<usize, String> {
    exec(app, "prefs.set", json!({"values": {"memory.ramReservedGb": gigabytes, "memory.reduceCacheWhenLow": false}}))?;
    Ok(budget())
}

/// An engine that keeps `gigabytes` back, with a composition whose one layer, a filled solid, a render keeps.
fn engine(scratch: &Scratch, gigabytes: u32) -> Result<(EffectCraftApp, usize), String> {
    let app = scratch.app().map_err(|error| error.to_string())?;
    composed(app, gigabytes)
}

fn composed(mut app: EffectCraftApp, gigabytes: u32) -> Result<(EffectCraftApp, usize), String> {
    exec(&mut app, "comp.new", json!({"name": "C", "width": 64, "height": 48, "duration": 1, "frameRate": 10}))?;
    exec(&mut app, "layer.newSolid", json!({"name": "S", "color": "#336699"}))?;
    exec(&mut app, "effect.apply", json!({"comp": 1, "layers": ["S"], "effect": "fill"}))?;
    let budget = keep_back(&mut app, gigabytes)?;
    Ok((app, budget))
}

/// A call that renders nothing and changes nothing.
fn info(app: &mut EffectCraftApp) -> Result<(), String> {
    app.request("info", json!({})).map(drop).map_err(|error| format!("info: {error}"))
}

fn frame(app: &mut EffectCraftApp) -> Result<(), String> {
    app.frame(json!({"comp": 1, "time": 0}), PixelFormat::Rgba8Straight).map(drop).map_err(|error| format!("a frame: {error}"))
}

/// A cache of nothing that notes the budget the accountant holds each time it asks what the caches hold, as it
/// does for every budget it is given.
#[derive(Default)]
struct Budgets {
    seen: Mutex<Vec<usize>>,
    /// What happens the first time it notes another budget than the one beside it.
    at_another: Mutex<Option<(usize, Box<dyn FnOnce() + Send>)>>,
}

impl Budgets {
    fn noted() -> Arc<Self> {
        let budgets = Arc::new(Self::default());
        let holder: Arc<dyn MemoryHolder> = budgets.clone();
        Accountant::global().register(&holder);
        budgets
    }

    fn note(&self, now: usize) {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).push(now);
        // Taken before it happens, since it may have the caches asked again.
        let happens = self.at_another.lock().unwrap_or_else(PoisonError::into_inner).take_if(|(than, _)| *than != now);
        if let Some((_, happens)) = happens {
            happens();
        }
    }

    fn seen(&self) -> Vec<usize> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl MemoryHolder for Budgets {
    fn name(&self) -> &'static str {
        "budgets"
    }
    fn bytes(&self) -> usize {
        self.note(budget());
        0
    }
    fn oldest(&self) -> Option<Candidate> {
        None
    }
    fn drop_oldest(&self) -> usize {
        0
    }
}

#[test]
fn two_engines_are_held_to_the_budget_of_the_one_called_last_and_the_one_left_keeps_its_own() {
    let _alone = alone();
    let (first_folders, second_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    let (mut first, first_budget) = engine(&first_folders, 0).unwrap();
    frame(&mut first).unwrap();
    let first_holds = held();
    assert!(first_holds > 0, "the first engine keeps the layer it rendered");

    let (mut second, second_budget) = engine(&second_folders, 1).unwrap();
    assert_ne!(first_budget, second_budget, "each engine keeps back what its own settings say");
    frame(&mut second).unwrap();
    assert_eq!(budget(), second_budget);
    assert!(held() > first_holds, "one accountant counts what both engines keep: {} bytes, {first_holds} of them the first's", held());
    frame(&mut first).unwrap();
    assert_eq!(budget(), first_budget, "the first engine's budget stands as it renders");

    // The second is called last and shut down, so it leaves its budget behind and takes its caches with it.
    frame(&mut second).unwrap();
    drop(second);
    assert_eq!((budget(), held()), (second_budget, first_holds));
    exec(&mut first, "layer.newSolid", json!({"name": "T", "color": "#996633"})).unwrap();
    exec(&mut first, "effect.apply", json!({"comp": 1, "layers": ["T"], "effect": "fill"})).unwrap();
    frame(&mut first).unwrap();
    assert_eq!(budget(), first_budget, "the engine left has its own budget again");
    assert!(held() > first_holds, "and keeps what it renders");
}

/// Every call of an app that may render has the engine's own budget stand, whichever engine set the accountant's
/// before it.
#[test]
fn every_call_of_an_engine_has_its_own_budget_stand() {
    let _alone = alone();
    let (folders, other_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    let (mut app, own) = engine(&folders, 0).unwrap();
    let (mut other, others) = engine(&other_folders, 1).unwrap();
    let device = GpuDevice::request(GpuChoice::Preferred);
    let (mut surface, _) = window::gone(&device).unwrap();
    let movie = folders.path().join("a.png");
    let calls: [(&str, &mut dyn FnMut(&mut EffectCraftApp)); 5] = [
        ("request", &mut |app| info(app).unwrap()),
        ("request_with_progress", &mut |app| {
            let export = json!({"output": movie, "format": "png", "start": 0, "end": 0.1});
            drop(app.request_with_progress("export", export, &mut |_, _, _| true, &mut |_| Ok(())).unwrap());
        }),
        ("frame", &mut |app| frame(app).unwrap()),
        ("present", &mut |app| drop(app.present(json!({}), &mut surface).unwrap_err())),
        ("mcp", &mut |app| drop(app.mcp(r#"{"jsonrpc": "2.0", "id": 1, "method": "ping"}"#).unwrap())),
    ];
    for (name, call) in calls {
        info(&mut other).unwrap();
        assert_eq!(budget(), others, "before `{name}`");
        call(&mut app);
        assert_eq!(budget(), own, "`{name}`");
    }
}

/// The accountant is given an engine's settings again after another engine's call, though their budgets are the same: the
/// limits on the memory of the process, which it is given with them and does not tell, may differ all the same. An
/// engine that calls again and again finds its own standing, and asks nothing of the accountant.
#[test]
fn an_engine_has_its_settings_stand_again_after_one_of_the_same_budget() {
    let _alone = alone();
    let (first_folders, second_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    let ((mut first, budget), (mut second, same)) = (engine(&first_folders, 1).unwrap(), engine(&second_folders, 1).unwrap());
    assert_eq!(budget, same);
    let budgets = Budgets::noted();
    let given = |engine: &mut EffectCraftApp| {
        let before = budgets.seen().len();
        info(engine).unwrap();
        budgets.seen().len() > before
    };
    let calls = [given(&mut first), given(&mut first), given(&mut second), given(&mut second), given(&mut first)];
    assert_eq!(calls, [true, false, true, false, true], "the calls that gave the accountant their engine's settings");
}

/// An engine that starts while another renders moves the accountant from the budget that stood to its own and to
/// none between them, so the caches of the one rendering are never held to a budget that is no engine's.
#[test]
fn an_engine_that_starts_sets_no_budget_but_its_own() {
    let _alone = alone();
    let (first_folders, second_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    let (_first, first_budget) = engine(&first_folders, 1).unwrap();
    let budgets = Budgets::noted();
    let _second = second_folders.app().unwrap();
    let second_budget = budget();
    let seen = budgets.seen();
    assert!(seen.contains(&second_budget), "the accountant took the second engine's budget: {seen:?}");
    assert!(seen.iter().all(|seen| [first_budget, second_budget].contains(seen)), "{seen:?}, of {first_budget} and {second_budget}");
}

/// A call that begins just as another engine that starts puts its settings in the accountant has its own engine's stand.
#[test]
fn a_call_that_begins_as_another_engine_starts_has_its_own_settings_stand() {
    let _alone = alone();
    let (first_folders, second_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    // Nothing kept back, which no engine starts with, so the second's budget is another on every device.
    let (mut first, first_budget) = engine(&first_folders, 0).unwrap();
    info(&mut first).unwrap();
    let (answers, answered) = std::sync::mpsc::channel();
    let call = move || {
        let (ends, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            info(&mut first).unwrap();
            // The engine goes with the answer, so that it ends in this test and not beside the next.
            let _ = answers.send((budget(), first));
            let _ = ends.send(());
        });
        // The start goes on once the call has ended, or is seen to wait for it.
        let _ = ended.recv_timeout(std::time::Duration::from_millis(300));
    };
    let budgets = Budgets::noted();
    *budgets.at_another.lock().unwrap() = Some((first_budget, Box::new(call)));
    let _second = second_folders.app().unwrap();
    assert!(budgets.at_another.lock().unwrap().is_none(), "the second engine started with the first one's budget, so no call began as it did");
    let (stood, _first) = answered.recv_timeout(std::time::Duration::from_secs(60)).expect("the call is answered");
    assert_eq!(stood, first_budget, "the budget as the first engine's call was answered");
}

#[test]
fn an_engine_that_starts_and_ends_while_another_exports_leaves_the_export_and_the_budget_to_it() {
    let _alone = alone();
    let (first_folders, second_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    let started = Arc::new(AtomicU32::new(0));
    let start_another = {
        let started = started.clone();
        let folders = second_folders.folders.clone();
        move || {
            let app = EffectCraftApp::new(&folders).map_err(|error| error.to_string());
            let (mut second, _) = app.and_then(|app| composed(app, 1)).unwrap();
            frame(&mut second).unwrap();
            started.fetch_add(1, Ordering::SeqCst);
        }
    };
    let app =
        EffectCraftApp::wrapping(&first_folders.folders, |exporter| before_export(exporter, move |_| start_another()), |expressions| expressions).unwrap();
    let (mut first, first_budget) = composed(app, 0).unwrap();
    let out = first_folders.path().join("a.png");
    let export = json!({"output": out, "format": "png", "start": 0, "end": 0.3});
    first.request_with_progress("export", export, &mut |_, _, _| true, &mut |_| Ok(())).expect("the export goes on");
    assert_eq!(started.load(Ordering::SeqCst), 1, "a second engine started inside the export");
    assert_ne!(budget(), first_budget, "it left its own budget behind");
    frame(&mut first).unwrap();
    assert_eq!(budget(), first_budget);
    assert!(held() > 0, "the first engine keeps what it renders");
}

#[test]
fn a_start_that_fails_half_way_leaves_the_engine_that_runs_its_caches_and_its_budget() {
    let _alone = alone();
    let (first_folders, failing_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    let (mut first, first_budget) = engine(&first_folders, 1).unwrap();
    frame(&mut first).unwrap();
    let first_holds = held();
    let failed =
        catch_unwind(AssertUnwindSafe(|| EffectCraftApp::wrapping(&failing_folders.folders, |_| panic!("the start fails"), |expressions| expressions)));
    assert!(failed.is_err(), "the start failed once its session was built");
    assert_eq!(held(), first_holds, "nothing of it is left in the accountant, and the first engine's caches keep what they held");
    frame(&mut first).unwrap();
    assert_eq!((budget(), held()), (first_budget, first_holds), "the engine left has its own budget, and its layer from its cache");
}

/// Memory in use that leaves the caches none of the budget, whichever engine's it is, as an export's room does
/// where its frame lacks all they hold.
struct AllOfIt;

impl MemoryHolder for AllOfIt {
    fn name(&self) -> &'static str {
        "all of it"
    }
    fn bytes(&self) -> usize {
        budget()
    }
    fn oldest(&self) -> Option<Candidate> {
        None
    }
    fn drop_oldest(&self) -> usize {
        0
    }
}

#[test]
fn an_exports_room_is_made_by_both_engines_caches_and_the_other_engine_goes_on_rendering() {
    let _alone = alone();
    let (first_folders, second_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    let (mut first, _) = engine(&first_folders, 0).unwrap();
    frame(&mut first).unwrap();
    let first_holds = held();
    let (mut second, _) = engine(&second_folders, 1).unwrap();
    frame(&mut second).unwrap();
    assert!(first_holds > 0 && held() > first_holds, "both engines keep the layers they rendered");
    let room: Arc<dyn MemoryHolder> = Arc::new(AllOfIt);
    Accountant::global().register(&room);
    Accountant::global().balance();
    assert_eq!(held(), budget(), "neither engine's caches hold anything beside the room");
    frame(&mut second).expect("an engine whose caches may keep nothing renders");
    // An insert balances at most so often, so what is kept is read after a balance of the test's own.
    Accountant::global().balance();
    assert_eq!(held(), budget(), "and they keep nothing of it, whatever budget its call has standing");
    drop(room);
    frame(&mut second).unwrap();
    assert!(held() > 0, "with the room gone the caches keep what is rendered");
}

/// Two engines rendering at once keep the rule every call goes by: it stands its own engine's
/// budget, so calls take turns with the accountant, and a call that runs while another engine's call
/// begins runs the rest of its way under the other's number. Nothing is refused for it and nothing fails;
/// a budget only bounds what the caches hold, and what a turn cut, the engine caches back.
#[test]
fn two_engines_rendering_at_once_stand_their_budget_in_turn() {
    let _alone = alone();
    let (first_folders, second_folders) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    let midway = Arc::new(Mutex::new((0usize, 0usize)));
    let start_another = {
        let folders = second_folders.folders.clone();
        let midway = midway.clone();
        move || {
            let (mut second, own) = composed(EffectCraftApp::new(&folders).map_err(|error| error.to_string()).unwrap(), 1).unwrap();
            frame(&mut second).unwrap();
            *midway.lock().unwrap_or_else(PoisonError::into_inner) = (own, budget());
        }
    };
    let app =
        EffectCraftApp::wrapping(&first_folders.folders, |exporter| before_export(exporter, move |_| start_another()), |expressions| expressions).unwrap();
    let (mut first, first_budget) = composed(app, 0).unwrap();
    frame(&mut first).unwrap();
    let first_holds = held();
    let out = first_folders.path().join("a.png");
    first
        .request_with_progress("export", json!({"output": out, "format": "png", "start": 0, "end": 0.3}), &mut |_, _, _| true, &mut |_| Ok(()))
        .expect("the export runs to its end");
    let (second_budget, stood_midway) = *midway.lock().unwrap_or_else(PoisonError::into_inner);
    assert_ne!(second_budget, first_budget, "the two engines keep back different figures");
    assert_eq!(stood_midway, second_budget, "the second engine's call, begun inside the first's export, stood its own budget mid-way through it");
    frame(&mut first).unwrap();
    assert_eq!(budget(), first_budget, "the first engine's next call has its own budget back");
    assert!(held() > 0, "and it keeps, or fetches back, what it renders: {first_holds} bytes were held before");
}
