//! The walker over stand-in engines, each written for the one rule its test weighs, and over the linked
//! engine itself.

use super::*;

/// The session every stand-in engine shares, in a module of its own as the engine keeps it: its
/// replacement, its dispatch, and a method that does neither.
const SESSION: &str = r#"
pub struct Session;
impl Session {
    pub fn replace_project(&mut self, p: Project, path: Option<String>) { self.closed = true; }
    pub fn execute(&mut self, id: &str, params: Value) -> Result<Value> { run(id, params) }
    pub fn inspect(&self) -> usize { 0 }
}
"#;

/// Mark a stand-in engine whose `lib.rs` is `lib` (other files beside it, [`SESSION`] unless one of them
/// is `session.rs`), with the tutorial lists holding `shown` and the registry holding `registered`.
fn marks_in(files: &[(&str, &str)], shown: &[&str], registered: &[&str]) -> Result<BTreeSet<String>, String> {
    let mut sources: BTreeMap<String, String> = files.iter().map(|(name, text)| (name.to_string(), text.to_string())).collect();
    sources.entry("session.rs".to_string()).or_insert_with(|| SESSION.to_string());
    let lib = sources.entry("lib.rs".to_string()).or_default();
    lib.insert_str(0, "mod session;\nuse session::Session;\n");
    let shown: Vec<String> = shown.iter().map(|id| id.to_string()).collect();
    let registered: Vec<String> = registered.iter().map(|id| id.to_string()).collect();
    replacing_in(&sources, &shown, &registered)
}

fn marks_of(lib: &str) -> Result<BTreeSet<String>, String> {
    marks_in(&[("lib.rs", lib)], &[], &[])
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

const ENGINE: &str = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("x.direct", "Direct", [], direct),
        cmd!("x.helper", "Helper", [], helper),
        cmd!("x.fresh", "Fresh", [], fresh),
        cmd!("x.chain", "Chain", [], chain),
        cmd!("x.nested", "Nested", [], nested),
        cmd!("x.execs", "Execs", [], execs),
        cmd!("x.runner", "Runner", [], runner),
        cmd!("x.hidden", "Hidden", |s: &mut Session, _| { s.replace_project(got(), None); ok() }),
    ]
}
fn direct(s: &mut Session, _: &Value) -> Result<Value> {
    s.replace_project(got(), None);
    ok()
}
fn setup(_: &str, s: &mut Session) { s.replace_project(got(), None); }
fn helper(s: &mut Session, p: &Value) -> Result<Value> { setup(text_of(p), s); ok() }
fn fresh(_: &mut Session, _: &Value) -> Result<Value> {
    let mut s = Session::new();
    s.replace_project(got(), None);
    ok()
}
fn chain(s: &mut Session, _: &Value) -> Result<Value> { s.execute("x.direct", json!({}))?; ok() }
fn nested(s: &mut Session, _: &Value) -> Result<Value> {
    let second = &mut *s;
    second.inspect();
    let third = second;
    if true {
        third.execute("x.direct", json!({}))?;
    }
    ok()
}
fn execs(s: &mut Session, p: &Value) -> Result<Value> { s.execute(text_of(p), p.clone())?; ok() }
fn runner(s: &mut Session, _: &Value) -> Result<Value> {
    for (id, params) in current() { s.execute(&id, params)?; }
    ok()
}
fn current() -> Vec<(String, Value)> { find("t") }
fn find(id: &str) -> Vec<(String, Value)> { learn::tutorials() }
mod learn { pub fn tutorials() -> Vec<(String, Value)> { vec![] } }
"#;

#[test]
fn the_stand_in_engine_marks_exactly_what_reaches_the_replacement() {
    let marked = marks_in(&[("lib.rs", ENGINE)], &[], &[]).unwrap();
    assert_eq!(marked, set(&["x.chain", "x.direct", "x.helper", "x.hidden", "x.nested"]));
}

#[test]
fn a_runner_of_the_tutorial_lists_replaces_when_a_list_holds_a_replacement() {
    let marked = marks_in(&[("lib.rs", ENGINE)], &["x.direct"], &[]).unwrap();
    assert!(marked.contains("x.runner"), "{marked:?}");
    assert!(!marked.contains("x.execs"), "a runner of a caller's own data runs no replacement of its own: {marked:?}");
}

/// A command that reads the tutorial lists and runs the id its caller hands in, beside one that replaces.
const COUNTED: &str = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.counted", "C", [], counted)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn counted(s: &mut Session, p: &Value) -> Result<Value> { let n = learn::tutorials().len(); s.execute(text_of(p), p.clone())?; ok() }
mod learn { pub fn tutorials() -> Vec<(String, Value)> { vec![] } }
"#;

#[test]
fn a_runner_of_a_callers_id_is_unmarked_though_it_reads_the_lists() {
    let marked = marks_in(&[("lib.rs", COUNTED)], &["x.direct"], &[]).unwrap();
    assert_eq!(marked, set(&["x.direct"]));
}

#[test]
fn a_helper_defined_after_its_caller_registers_its_command() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![spec("x.late", late)] }
fn late(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn spec(id: &'static str, run: Run) -> CommandSpec { CommandSpec { id, run, journal: false } }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.late"]));
}

#[test]
fn a_constant_id_registers_its_command() {
    let lib = r#"
const OPEN: &str = "x.const";
pub fn specs() -> Vec<CommandSpec> { vec![CommandSpec { id: OPEN, run: opener, journal: true }] }
fn opener(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.const"]));
}

#[test]
fn a_registration_whose_id_this_cannot_read_fails_naming_it() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![CommandSpec { id: ghost_id(), run: ghost, journal: true }] }
fn ghost(s: &mut Session, _: &Value) -> Result<Value> { ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("ghost_id"), "{error}");
}

#[test]
fn a_registered_command_no_registration_binds_fails_naming_it() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.kept", "K", [], kept)] }
fn kept(s: &mut Session, _: &Value) -> Result<Value> { ok() }
"#;
    let error = marks_in(&[("lib.rs", lib)], &[], &["x.kept", "x.lost"]).unwrap_err();
    assert!(error.contains("x.lost") && !error.contains("x.kept"), "{error}");
}

#[test]
fn a_dollar_inside_a_macros_string_is_text() {
    let lib = r#"
macro_rules! paid { ($id:literal, $run:expr) => { cmd!($id, "Pay $5", [], $run) }; }
pub fn specs() -> Vec<CommandSpec> { vec![paid!("x.paid", direct)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.paid"]));
}

#[test]
fn a_macro_that_expands_without_end_fails_naming_it() {
    let lib = r#"
macro_rules! deep { ($id:literal) => { { deep!($id); cmd!($id, "D", [], direct) } }; }
pub fn specs() -> Vec<CommandSpec> { vec![deep!("x.deep")] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`deep!` expands deeper than 24 macros"), "{error}");
}

#[test]
fn a_macro_arm_this_cannot_match_stops_the_expansion() {
    let lib = r#"
macro_rules! blocked { ($b:block) => { cmd!("x.first", "F", [], direct) }; }
pub fn specs() -> Vec<CommandSpec> { vec![blocked!({})] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`$b:block` is a capture this does not match"), "{error}");
}

#[test]
fn a_qualified_handler_binds_the_definition_it_names() {
    let lib = r#"
mod other;
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.qualified", "Q", [], other::open)] }
fn open(_: &mut Session, _: &Value) -> Result<Value> { ok() }
"#;
    let other = "pub fn open(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }\n";
    assert_eq!(marks_in(&[("lib.rs", lib), ("other.rs", other)], &[], &[]).unwrap(), set(&["x.qualified"]));
}

#[test]
fn a_qualified_handler_that_names_nothing_fails_naming_it() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.far", "F", [], nowhere::open)] }
fn open(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("x.far") && error.contains("nowhere :: open"), "{error}");
}

#[test]
fn a_file_no_module_declares_is_not_read() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.orphan", "O", [], orphan)] }
fn orphan(s: &mut Session, _: &Value) -> Result<Value> { swap(s); ok() }
fn swap(t: &mut Session) {}
"#;
    let stray = "pub fn swap(t: &mut Session) { t.replace_project(got(), None); }\n";
    assert_eq!(marks_in(&[("lib.rs", lib), ("stray.rs", stray)], &[], &[]).unwrap(), set(&[]));
}

#[test]
fn an_inner_let_ends_with_its_block() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.inner", "I", [], inner)] }
fn inner(s: &mut Session, _: &Value) -> Result<Value> { { let s = Session::new(); s.inspect(); } s.replace_project(got(), None); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.inner"]));
}

#[test]
fn a_let_else_block_is_read() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.otherwise", "O", [], otherwise)] }
fn otherwise(s: &mut Session, p: &Value) -> Result<Value> { let Some(x) = pick(p) else { s.replace_project(got(), None); return ok(); }; ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.otherwise"]));
}

#[test]
fn a_loop_or_a_closure_parameter_of_the_sessions_name_is_another_value() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.workers", "W", [], workers), cmd!("x.each", "E", [], each)] }
fn workers(s: &mut Session, _: &Value) -> Result<Value> { for s in pool() { s.replace_project(got(), None); } ok() }
fn each(s: &mut Session, _: &Value) -> Result<Value> { pool().into_iter().for_each(|s| s.replace_project(got(), None)); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&[]));
}

#[test]
fn a_helper_that_runs_a_replacing_command_replaces() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.via", "V", [], via), cmd!("x.named", "N", [], named)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn relay(s: &mut Session) { let _ = s.execute("x.direct", json!({})); }
fn via(s: &mut Session, _: &Value) -> Result<Value> { relay(s); ok() }
fn ex(s: &mut Session, id: &str) { let _ = s.execute(id, json!({})); }
fn named(s: &mut Session, _: &Value) -> Result<Value> { ex(s, "x.direct"); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.direct", "x.named", "x.via"]));
}

#[test]
fn a_value_that_mentions_the_session_is_not_the_session() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.scratchy", "S", [], scratchy)] }
fn swap(t: &mut Session) { t.replace_project(got(), None); }
fn scratchy(s: &mut Session, _: &Value) -> Result<Value> { let mut scratch = Session::new(); swap({ s.inspect(); &mut scratch }); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&[]));
}

#[test]
fn a_session_stored_in_a_value_fails_naming_the_command() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.boxed", "B", [], boxed)] }
fn boxed(s: &mut Session, _: &Value) -> Result<Value> { let held = (s, 1); ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("x.boxed") && error.contains("a tuple"), "{error}");
}

#[test]
fn a_replacement_of_one_argument_marks_only_the_callers_that_hand_it_there() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.first", "F", [], first), cmd!("x.second", "S", [], second)] }
fn replace_second(_a: &mut Session, b: &mut Session) { b.replace_project(got(), None); }
fn first(s: &mut Session, _: &Value) -> Result<Value> { let mut scratch = Session::new(); replace_second(s, &mut scratch); ok() }
fn second(s: &mut Session, _: &Value) -> Result<Value> { let mut scratch = Session::new(); replace_second(&mut scratch, s); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.second"]));
}

#[test]
fn code_no_build_compiles_is_not_read_and_code_every_build_compiles_is() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.never", "N", [], never), cmd!("x.kept", "K", [], kept), cmd!("x.tested", "T", [], tested)] }
fn never(s: &mut Session, _: &Value) -> Result<Value> { #[cfg(any())] { s.replace_project(got(), None); } ok() }
fn kept(s: &mut Session, _: &Value) -> Result<Value> { swap(s); ok() }
#[cfg(not(test))]
fn swap(t: &mut Session) { t.replace_project(got(), None); }
fn tested(s: &mut Session, _: &Value) -> Result<Value> { #[cfg(test)] s.replace_project(got(), None); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.kept"]));
}

#[test]
fn a_gate_this_cannot_evaluate_fails_naming_the_command() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.featured", "F", [], featured), cmd!("x.swapped", "S", [], swapped)] }
fn featured(s: &mut Session, _: &Value) -> Result<Value> { #[cfg(feature = "extra")] s.replace_project(got(), None); ok() }
fn swapped(s: &mut Session, _: &Value) -> Result<Value> { swap(s); ok() }
#[cfg(feature = "extra")]
fn swap(t: &mut Session) { t.replace_project(got(), None); }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.featured`: code under `cfg (feature = \"extra\")`"), "{error}");
    assert!(error.contains("`x.swapped`: code under `cfg (feature = \"extra\")`"), "{error}");
}

#[test]
fn a_call_inside_a_macro_is_read() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.logged", "L", [], logged), cmd!("x.listed", "J", [], listed)] }
fn swap(t: &mut Session) -> usize { t.replace_project(got(), None); 0 }
fn logged(s: &mut Session, _: &Value) -> Result<Value> { let line = format!("{}", swap(s)); ok() }
fn listed(s: &mut Session, _: &Value) -> Result<Value> { Ok(json!({"n": swap(s)})) }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.listed", "x.logged"]));
}

#[test]
fn a_replacement_spelt_as_a_path_call_is_read() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.ufcs", "U", [], ufcs)] }
fn ufcs(s: &mut Session, _: &Value) -> Result<Value> { Session::replace_project(s, got(), None); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.ufcs"]));
}

#[test]
fn a_closure_its_callee_hands_the_session_to_is_read_with_it() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.grouped", "G", [], grouped_open), cmd!("x.looked", "L", [], looked)] }
fn grouped<T>(s: &mut Session, label: &str, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> { let r = f(s); r }
fn grouped_open(s: &mut Session, _: &Value) -> Result<Value> { grouped(s, "Open", |t| { t.replace_project(got(), None); ok() }) }
fn looked(s: &mut Session, _: &Value) -> Result<Value> { grouped(s, "Look", |t| { t.inspect(); ok() }) }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.grouped"]));
}

#[test]
fn a_name_bound_to_a_written_id_runs_that_command() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.named", "N", [], named)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn named(s: &mut Session, _: &Value) -> Result<Value> { let id = "x.direct"; s.execute(id, json!({}))?; ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.direct", "x.named"]));
}

#[test]
fn a_closure_reads_the_names_it_captures_where_it_is_written() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.kept", "K", [], kept), cmd!("x.steps", "S", [], steps)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn kept(s: &mut Session, _: &Value) -> Result<Value> { let id = "x.direct"; let run = |t: &mut Session| t.execute(id, json!({})); run(s) }
fn steps(s: &mut Session, p: &Value) -> Result<Value> { let id = text_of(p); let run = |t: &mut Session| t.execute(id, json!({})); run(s) }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.direct", "x.kept"]));
}

#[test]
fn work_the_session_holds_was_handed_in_before_and_marks_nothing() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.script", "S", [], script), cmd!("x.wait", "W", [], wait)] }
fn script(s: &mut Session, p: &Value) -> Result<Value> { let runner = s.script.ok_or_else(|| none())?; Ok(runner(s, p)) }
fn wait(s: &mut Session, _: &Value) -> Result<Value> { let task = s.tasks.remove(0); match lock(&task.result).take() { Some(apply) => apply(s), None => ok() } }
mod tracking { pub fn lock<T>(held: &T) -> Option<T> { None } }
use tracking::lock;
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&[]));
    // A field the command itself assigns holds what it put there, no work handed in before, so its call
    // with the session is refused, as any other function value's.
    let installed = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.installed", "I", [], installed)] }
fn reset(t: &mut Session) { t.replace_project(got(), None); }
fn installed(s: &mut Session, _: &Value) -> Result<Value> { s.hook = Some(reset); let run = s.hook.take().ok_or_else(|| none())?; run(s); ok() }
"#;
    let error = marks_of(installed).unwrap_err();
    assert!(error.contains("`x.installed`: the session handed to `run`, a function value this cannot name"), "{error}");
}

/// What the session holds, and a spec, stay what they are only through what hands back the very value
/// it is given: anything else may hand back another function, so a call of what it makes is refused.
#[test]
fn held_work_and_a_spec_stay_what_they_are_only_through_what_hands_the_same_value_back() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.held", "H", [], held)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn swap(t: &mut Session) { t.replace_project(got(), None); }
fn pick(count: usize) -> fn(&mut Session) { swap }
mod commands { pub fn find(id: &str) -> Option<&'static CommandSpec> { None } }
fn held(s: &mut Session, p: &Value) -> Result<Value> { CALL; ok() }
"#;
    for (call, why) in [
        ("let chosen = pick(s.count); chosen(s)", "the session handed to `chosen`, a function value this cannot name"),
        ("let chosen = s.hook.unwrap_or(swap); chosen(s)", "the session handed to `chosen`, a function value this cannot name"),
        (
            "let spec = commands::find(\"x.missing\").unwrap_or(commands::find(\"x.direct\").unwrap()); (spec.run)(s, p)",
            "the session handed to `(spec . run)`, a function value this cannot name",
        ),
    ] {
        let error = marks_of(&lib.replace("CALL", call)).unwrap_err();
        assert!(error.contains(&format!("`x.held`: {why}")), "{call}: {error}");
    }
}

#[test]
fn any_other_function_value_handed_the_session_fails_naming_it() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.picked", "P", [], picked)] }
fn picked(s: &mut Session, p: &Value) -> Result<Value> { let chosen = pick(p); chosen(s) }
fn pick(p: &Value) -> fn(&mut Session) -> Result<Value> { never }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("x.picked") && error.contains("`chosen`"), "{error}");
}

#[test]
fn a_specs_own_handler_run_with_the_session_runs_its_command() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.via", "V", [], via)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn via(s: &mut Session, p: &Value) -> Result<Value> { let spec = commands::find("x.direct").ok_or_else(|| none())?; (spec.run)(s, p) }
mod commands { pub fn find(id: &str) -> Option<&'static CommandSpec> { None } }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.direct", "x.via"]));
}

#[test]
fn a_callee_whose_signature_cannot_take_the_session_mutably_is_not_read() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.scan", "S", [], scan), cmd!("x.listed", "L", [], listed), cmd!("x.peeked", "P", [], peeked)] }
struct Colour;
impl Colour { fn apply(&self, c: [f32; 3]) -> [f32; 3] { let held = (c, 1); c } }
struct Scan;
impl Scan {
    fn new() -> Scan { Scan }
    fn apply(self, s: &mut Session) -> Result<Value> { s.inspect(); ok() }
}
fn scan(s: &mut Session, _: &Value) -> Result<Value> { Scan::new().apply(s) }
type Check = fn(&Session) -> bool;
pub struct Entry { check: Check }
pub struct Toggle { check: bool }
fn look(t: &Session) -> bool { let held = (t, 1); true }
fn listed(s: &mut Session, _: &Value) -> Result<Value> { for c in entries() { (c.check)(s); look(s); } ok() }
fn peeked(s: &mut Session, _: &Value) -> Result<Value> { let peek = |t: &Session| { let held = (t, 1); }; peek(s); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&[]));
}

#[test]
fn a_callee_whose_signature_may_hold_the_sessions_reference_is_read() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.twice", "T", [], twice), cmd!("x.acted", "A", [], acted)] }
fn swap(t: &mut &mut Session) { t.replace_project(got(), None); }
fn twice(s: &mut Session, _: &Value) -> Result<Value> { swap(&mut s); ok() }
trait Act { fn act(self) { self.replace_project(got(), None); } }
fn acted(s: &mut Session, _: &Value) -> Result<Value> { Act::act(s); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.acted", "x.twice"]));
}

#[test]
fn a_field_call_is_read_by_every_callable_type_its_field_name_is_written_with() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.checked", "C", [], checked), cmd!("x.aliased", "A", [], aliased)] }
pub struct Entry { check: fn(&Session) -> bool, ready: bool }
pub enum Step { Act { check: Box<dyn Fn(&mut Session) -> bool> }, Wait { ready: Ready } }
fn checked(s: &mut Session, _: &Value) -> Result<Value> { for c in entries() { (c.check)(s); } ok() }
mod b { pub type Ready = fn(&mut Session) -> bool; }
mod a { pub type Ready = fn(&Session) -> bool; }
use b::Ready;
fn aliased(s: &mut Session, _: &Value) -> Result<Value> { for c in entries() { (c.ready)(s); } ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.checked`: the session handed to `(c . check)`"), "{error}");
    assert!(error.contains("`x.aliased`: the session handed to `(c . ready)`"), "{error}");
}

#[test]
fn test_code_is_read_nowhere() {
    let checks = r#"
#[cfg(test)]
mod checks {
    pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.checked", "C", [], in_a_test)] }
    fn in_a_test(s: &mut Session, _: &Value) -> Result<Value> { s.execute("x.direct", json!({}))?; ok() }
}
#[cfg(test)]
mod offload;
"#;
    let lib = [ENGINE, checks].concat();
    let offload = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.offloaded", "O", [], helper)] }
fn helper(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    let marked = marks_in(&[("lib.rs", lib.as_str()), ("offload.rs", offload)], &[], &[]).unwrap();
    assert_eq!(marked, set(&["x.chain", "x.direct", "x.helper", "x.hidden", "x.nested"]));
}

#[test]
fn a_name_assigned_the_session_holds_it() {
    let assigned = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.assigned", "A", [], assigned)] }
fn assigned(s: &mut Session, _: &Value) -> Result<Value> { let mut t = Session::new(); t.inspect(); t = s; t.replace_project(got(), None); ok() }
"#;
    assert_eq!(marks_of(assigned).unwrap(), set(&["x.assigned"]));
    // A loop's second run replaces through the session its first run assigned.
    let looped = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.looped", "L", [], looped)] }
fn looped(s: &mut Session, _: &Value) -> Result<Value> { let mut t = Session::new(); for _ in 0..2 { t.replace_project(got(), None); t = s; } ok() }
"#;
    assert_eq!(marks_of(looped).unwrap(), set(&["x.looped"]));
}

#[test]
fn a_closure_runs_where_it_is_called_not_where_it_is_built() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.built", "B", [], built), cmd!("x.blocked", "K", [], blocked), cmd!("x.called", "C", [], called)] }
fn built(s: &mut Session, _: &Value) -> Result<Value> { let _unused = || s.replace_project(got(), None); ok() }
fn blocked(s: &mut Session, _: &Value) -> Result<Value> { let _unused = { || s.replace_project(got(), None) }; ok() }
fn called(s: &mut Session, _: &Value) -> Result<Value> { let swap = || s.replace_project(got(), None); swap(); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.called"]));
    let made = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.made", "M", [], made)] }
fn make(s: &mut Session) -> impl FnOnce() + '_ { move || s.replace_project(got(), None) }
fn made(s: &mut Session, _: &Value) -> Result<Value> { let _unused = make(s); ok() }
"#;
    let error = marks_of(made).unwrap_err();
    assert!(error.contains("`x.made`: a closure that acts on the session, in a return"), "{error}");
}

/// A closure one arm of a `match` yields is the match's value, and runs only where that is called.
#[test]
fn a_closure_a_match_arm_yields_runs_only_where_it_is_called() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.armed", "A", [], armed), cmd!("x.called", "C", [], called)] }
fn armed(s: &mut Session, p: &Value) -> Result<Value> { let _unused = match flag(p) { true => || s.replace_project(got(), None), false => return ok() }; ok() }
fn called(s: &mut Session, p: &Value) -> Result<Value> { let swap = match flag(p) { true => || s.replace_project(got(), None), false => return ok() }; swap(); ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.called"]));
}

/// A call of a value that may be a closure or any other value — a function a path names, what a call
/// hands back, an argument, or a join of those — runs the closure and may run the other. What the closure
/// does is read there, so a replacement in it marks the command; what the other runs is no proof, so
/// where nothing else marks the command the call is refused by name, whichever order the branches and
/// arms stand in and however deep the join. A join of closures alone runs only what they do.
#[test]
fn a_call_of_a_value_that_may_be_a_closure_or_another_function_runs_the_closure_and_refuses_the_rest() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.either", "E", [], handler)] }
fn reset(t: &mut Session) { t.replace_project(got(), None); }
fn inspect_it(t: &mut Session) { t.inspect(); }
fn make_reset() -> fn(&mut Session) { reset }
fn handler(s: &mut Session, p: &Value) -> Result<Value> { BIND swap(s); ok() }
"#;
    for bind in [
        "let swap: fn(&mut Session) = if flag(p) { |_| {} } else { reset };",
        "let swap: fn(&mut Session) = if flag(p) { reset } else { |_| {} };",
        "let swap: fn(&mut Session) = match code(p) { 0 => inspect_it, 1 => reset, _ => |_| {} };",
        "let swap: fn(&mut Session) = match code(p) { 0 => |_| {}, 1 => inspect_it, _ => reset };",
        "let swap: fn(&mut Session) = if flag(p) { |_| {} } else { make_reset() };",
        "let swap: fn(&mut Session) = if flag(p) { make_reset() } else { |_| {} };",
        "let other: fn(&mut Session) = if flag(p) { reset } else { reset }; let swap: fn(&mut Session) = if flag(p) { |_| {} } else { other };",
        "let other: fn(&mut Session) = if flag(p) { reset } else { reset }; let swap: fn(&mut Session) = if flag(p) { other } else { |_| {} };",
    ] {
        let error = marks_of(&lib.replace("BIND", bind)).unwrap_err();
        assert!(error.contains("`x.either`: a call of `swap`, which may be a function this cannot name besides these closures"), "{bind}: {error}");
    }
    // The same where the other side is a function a helper is handed.
    let handed = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.either", "E", [], handler)] }
fn reset(t: &mut Session) { t.replace_project(got(), None); }
fn handler(s: &mut Session, p: &Value) -> Result<Value> { either(s, p, reset); ok() }
fn either(s: &mut Session, p: &Value, other: fn(&mut Session)) {
    let swap: fn(&mut Session) = if flag(p) { |t: &mut Session| { t.inspect(); } } else { other };
    swap(s);
}
"#;
    let error = marks_of(handed).unwrap_err();
    assert!(error.contains("a call of `swap`, which may be a function this cannot name besides these closures"), "{error}");
    // A closure the call may run that replaces marks the command, whatever else the value may be: the
    // other side of a branch that never finishes, or the nothing a name holds before a block fills it in.
    let ran = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.blocked", "B", [], blocked), cmd!("x.diverging", "D", [], diverging)] }
fn blocked(s: &mut Session, _: &Value) -> Result<Value> { let mut swap; { swap = || s.replace_project(got(), None); } swap(); ok() }
fn stop() -> ! { loop {} }
fn diverging(s: &mut Session, p: &Value) -> Result<Value> { let mut swap = if flag(p) { || s.replace_project(got(), None) } else { stop() }; swap(); ok() }
"#;
    assert_eq!(marks_of(ran).unwrap(), set(&["x.blocked", "x.diverging"]));
    let both = "let swap: fn(&mut Session) = if flag(p) { |t| { t.inspect(); } } else { |t| { t.replace_project(got(), None); } };";
    assert_eq!(marks_of(&lib.replace("BIND", both)).unwrap(), set(&["x.either"]));
    let neither = "let swap: fn(&mut Session) = if flag(p) { |t| { t.inspect(); } } else { |_| {} };";
    assert_eq!(marks_of(&lib.replace("BIND", neither)).unwrap(), set(&[]));
}

#[test]
fn a_replacement_under_a_gate_this_cannot_evaluate_is_no_proof() {
    let session = SESSION.replace("    pub fn replace_project", "    #[cfg(feature = \"extra\")]\n    pub fn replace_project");
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.opened", "O", [], opened)] }
fn opened(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    let error = marks_in(&[("lib.rs", lib), ("session.rs", &session)], &[], &[]).unwrap_err();
    assert!(error.contains("`x.opened`: code under `cfg (feature = \"extra\")`"), "{error}");
}

#[test]
fn a_specs_field_counts_only_where_the_build_keeps_it() {
    let kept = r#"
pub fn specs() -> Vec<CommandSpec> { vec![CommandSpec { id: "x.fielded", #[cfg(any())] run: inspected, run: opened, journal: true }] }
fn inspected(s: &mut Session, _: &Value) -> Result<Value> { s.inspect(); ok() }
fn opened(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    assert_eq!(marks_of(kept).unwrap(), set(&["x.fielded"]));
    let unsure = kept.replace("#[cfg(any())] run: inspected, run: opened", "#[cfg(feature = \"extra\")] run: opened, run: inspected");
    let error = marks_of(&unsure).unwrap_err();
    assert!(error.contains("x.fielded") && error.contains("under `cfg (feature = \"extra\")`"), "{error}");
}

#[test]
fn a_constant_under_a_gate_this_cannot_evaluate_names_no_command() {
    let lib = r#"
#[cfg(feature = "extra")]
const NEXT: &str = "x.direct";
#[cfg(not(feature = "extra"))]
const NEXT: &str = "x.inspected";
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.inspected", "I", [], inspected), cmd!("x.next", "N", [], next)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn inspected(s: &mut Session, _: &Value) -> Result<Value> { s.inspect(); ok() }
fn next(s: &mut Session, _: &Value) -> Result<Value> { s.execute(NEXT, json!({}))?; ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.next`: `NEXT`, a constant under `cfg ("), "{error}");
    let registered = r#"
#[cfg(feature = "extra")]
const OPEN: &str = "x.gated";
pub fn specs() -> Vec<CommandSpec> { vec![cmd!(OPEN, "G", [], direct)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
"#;
    let error = marks_of(registered).unwrap_err();
    assert!(error.contains("a registration whose id is `OPEN`, a constant under `cfg (feature = \"extra\")`"), "{error}");
}

#[test]
fn the_session_in_a_macro_this_does_not_expand_is_refused() {
    let lib = r#"
macro_rules! reset { ($label:literal, $s:expr) => { $s.replace_project(got(), None) }; }
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.reset", "R", [], reset_it)] }
fn reset_it(s: &mut Session, _: &Value) -> Result<Value> { reset!("label", s); ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.reset`: the session in the tokens of `reset!`"), "{error}");
}

#[test]
fn a_written_id_counts_on_every_branch_it_stands_on() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.either", "E", [], either), cmd!("x.matched", "M", [], matched)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn either(s: &mut Session, p: &Value) -> Result<Value> { s.execute(if flag(p) { "x.direct" } else { text_of(p) }, json!({}))?; ok() }
fn matched(s: &mut Session, p: &Value) -> Result<Value> { let id = match flag(p) { true => "x.inspect", false => "x.direct" }; s.execute(id, json!({}))?; ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.direct", "x.either", "x.matched"]));
}

#[test]
fn an_id_a_macro_this_does_not_expand_makes_is_refused() {
    let lib = r#"
macro_rules! pick { ($id:literal) => { "x.inspect" }; }
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.picked", "P", [], picked)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn picked(s: &mut Session, p: &Value) -> Result<Value> { s.execute(ID, json!({}))?; ok() }
"#;
    // `format!` makes no id where no registered id holds its format string's own text.
    for (id, why) in [
        ("pick!(\"x.direct\")", "made by `pick!`, which this does not expand"),
        ("&format!(\"x.{}\", \"direct\")", "made by `format!`, which this does not expand"),
        ("&format!(\"{}Suffix\", \"x.direct\")", "that comes neither from the caller nor from the tutorial lists"),
    ] {
        let error = marks_of(&lib.replace("ID", id)).unwrap_err();
        assert!(error.contains(&format!("`x.picked`: a command run by an id {why}")), "{id}: {error}");
    }
}

#[test]
fn an_id_a_helper_runs_from_tokens_this_cannot_read_is_refused() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.hidden", "H", [], hidden)] }
fn ex(s: &mut Session, id: &str) { let _ = s.execute(id, json!({})); }
fn hidden(s: &mut Session, p: &Value) -> Result<Value> { ex(s, fixed!(text_of(p) => "x.direct")); ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.hidden`: a command run by an id made by `fixed!`, which this does not expand"), "{error}");
}

#[test]
fn a_helper_reads_the_lists_only_for_what_it_returns() {
    let helped = "s.execute(chosen_id(text_of(p)),";
    let helper = "fn chosen_id(id: &str) -> &str { let _count = learn::tutorials().len(); id }\n";
    let lib = COUNTED.replace("let n = learn::tutorials().len(); s.execute(text_of(p),", helped) + helper;
    assert!(lib.contains(helped), "{lib}");
    assert_eq!(marks_in(&[("lib.rs", &lib)], &["x.direct"], &[]).unwrap(), set(&["x.direct"]));
    let written = lib.replace("let _count = learn::tutorials().len(); id }", "let _count = learn::tutorials().len(); \"x.inspect\" }");
    let error = marks_in(&[("lib.rs", &written)], &["x.direct"], &[]).unwrap_err();
    assert!(error.contains("`x.counted`: a command run by an id that comes neither from the caller nor from the tutorial lists"), "{error}");
}

#[test]
fn a_run_field_is_a_commands_handler_only_on_a_spec_the_engine_looks_up() {
    let callback = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.called", "C", [], called)] }
pub struct Callback { run: fn(&mut Session) }
fn make(p: &Value) -> Callback { Callback { run: swap } }
fn swap(t: &mut Session) { t.replace_project(got(), None); }
fn called(s: &mut Session, p: &Value) -> Result<Value> { let callback = make(p); (callback.run)(s); ok() }
"#;
    let error = marks_of(callback).unwrap_err();
    assert!(error.contains("`x.called`: the session handed to `(callback . run)`, a function value this cannot name"), "{error}");
    let made = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.made", "M", [], made)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn made(s: &mut Session, p: &Value) -> Result<Value> { let spec = make_spec("x.inspect").ok_or_else(|| none())?; (spec.run)(s, p) }
pub fn make_spec(kind: &str) -> Option<&'static CommandSpec> { commands::find("x.direct") }
mod commands { pub fn find(id: &str) -> Option<&'static CommandSpec> { None } }
"#;
    let error = marks_of(made).unwrap_err();
    assert!(error.contains("`x.made`: the session handed to `(spec . run)`, a function value this cannot name"), "{error}");
    let other = made.replace("make_spec(\"x.inspect\")", "elsewhere::find(\"x.inspect\")").replace("pub fn make_spec(kind", "mod elsewhere { pub fn find(id");
    let other = other.replace("{ commands::find(\"x.direct\") }", "{ crate::commands::find(\"x.direct\") } }");
    let error = marks_of(&other).unwrap_err();
    assert!(error.contains("`x.made`: the session handed to `(spec . run)`, a function value this cannot name"), "{other}: {error}");
}

/// An entry the lists hold, taken by a selection that picks one fixed entry — the number written at the
/// call, held in a name the code bound to it, or worked out from such numbers or from the step the session
/// is at — is no runner's any entry. One taken by the index the session hands back, that step itself, may
/// be any of them.
#[test]
fn an_entry_of_the_lists_taken_by_a_fixed_selection_is_refused() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.first", "F", [], first)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn first(s: &mut Session, _: &Value) -> Result<Value> { let list = learn::tutorials(); s.execute(&list[0].0, json!({}))?; ok() }
mod learn { pub fn tutorials() -> Vec<(String, Value)> { vec![] } }
"#;
    for taken in ["list[0]", "list.first().unwrap()", "list.get(0).unwrap()"] {
        let error = marks_in(&[("lib.rs", &lib.replace("list[0]", taken))], &["x.inspect", "x.direct"], &[]).unwrap_err();
        assert!(error.contains("`x.first`: a command run by an id made by an entry of the tutorial lists taken by"), "{taken}: {error}");
    }
    // An index the code writes elsewhere, or works out, and hands to the selection by a name picks one
    // entry too.
    for bound in ["let index = 0;", "let (index, _) = (0, 1);", "let index = 1_usize - 1;"] {
        let named =
            lib.replace("let list = learn::tutorials();", &format!("let list = learn::tutorials(); {bound}")).replace("list[0]", "list.get(index).unwrap()");
        let error = marks_in(&[("lib.rs", &named)], &["x.inspect", "x.direct"], &[]).unwrap_err();
        assert!(error.contains("taken by `.get(index)`"), "{bound}: {error}");
    }
    // The review's own example: the index in a name, the entry's pair taken apart by an `if let`.
    let held = lib.replace("s.execute(&list[0].0, json!({}))?;", "let index = 0; if let Some((id, _)) = list.get(index) { s.execute(id, json!({}))?; }");
    let error = marks_in(&[("lib.rs", &held)], &["x.inspect", "x.direct"], &[]).unwrap_err();
    assert!(error.contains("`x.first`: a command run by an id made by an entry of the tutorial lists taken by `.get(index)`"), "{held}: {error}");
    // The same through the selections the pin's own runner makes, with the entry taken by a written
    // index: every entry's commands are then one command's, and which one replaces is the question.
    let runner = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.step", "S", [], step)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn step(s: &mut Session, _: &Value) -> Result<Value> {
    let index = 0;
    let list = learn::tutorials();
    for (id, params) in list.get(index).ok_or_else(|| nothing())? { s.execute(id, params.clone())?; }
    ok()
}
fn nothing() -> String { String::new() }
mod learn { pub fn tutorials() -> Vec<(String, Value)> { vec![] } }
"#;
    let error = marks_in(&[("lib.rs", runner)], &["x.inspect", "x.direct"], &[]).unwrap_err();
    assert!(error.contains("`x.step`: a command run by an id made by an entry of the tutorial lists taken by `.get(index)`"), "{error}");
    // The step the session is at, as a method of the session hands it back, may be any step.
    let session = SESSION.replace("    pub fn inspect", "    pub fn step(&self) -> usize { self.at }\n    pub fn inspect");
    let at = runner.replace("let index = 0;", "let index = s.step();");
    let marked = marks_in(&[("lib.rs", &at), ("session.rs", &session)], &["x.inspect", "x.direct"], &[]).unwrap();
    assert_eq!(marked, set(&["x.direct", "x.step"]));
    // An index worked out of that step — by a method of it, a cast or a call — may be a fixed one, so it
    // picks one entry too.
    let worked = lib.replace("s.execute(&list[0].0, json!({}))?;", "let index = WORKED; if let Some((id, _)) = list.get(index) { s.execute(id, json!({}))?; }");
    for index in ["s.step().min(0)", "s.step() as usize", "std::cmp::min(s.step(), 0)"] {
        let error = marks_in(&[("lib.rs", &worked.replace("WORKED", index)), ("session.rs", &session)], &["x.inspect", "x.direct"], &[]).unwrap_err();
        assert!(error.contains("`x.first`: a command run by an id made by an entry of the tutorial lists taken by `.get(index)`"), "{index}: {error}");
    }
}

/// The handler `a::Tool::run`, beside a second definition of the name `Tool` whose `run` replaces.
fn tool_error(second: &str) -> String {
    let lib = r#"
mod a { pub struct Tool; impl Tool { pub fn run(s: &mut Session, _: &Value) -> Result<Value> { s.inspect(); ok() } } }
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.tool", "T", [], a::Tool::run)] }
"#;
    let run = "pub fn run(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }";
    marks_of(&format!("{lib}{}", second.replace("RUN", run))).unwrap_err()
}

#[test]
fn a_handler_through_a_type_name_defined_twice_binds_no_definition() {
    for second in ["mod b { pub struct Tool; impl Tool { RUN } }", "mod b { pub struct Other; pub type Tool = Other; impl Tool { RUN } }"] {
        let error = tool_error(second);
        assert!(error.contains("`x.tool` names the handler `a :: Tool :: run`, which is no one definition this crate holds"), "{second}: {error}");
    }
}

#[test]
fn a_handler_through_a_type_name_a_use_renames_binds_no_definition() {
    let error = tool_error("mod c { pub struct Other; }\nmod b { pub use crate::c::Other as Tool; impl Tool { RUN } }");
    assert!(error.contains("`x.tool` names the handler `a :: Tool :: run`, which is no one definition this crate holds"), "{error}");
}

#[test]
fn an_id_a_crate_method_may_hand_back_is_refused_where_its_receiver_is_untyped() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.chosen", "C", [], chosen)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
pub struct Chooser;
impl Chooser { pub fn id(&self, p: &Value) -> &'static str { "x.direct" } }
fn chosen(s: &mut Session, p: &Value) -> Result<Value> { s.execute(Chooser.id(p), json!({}))?; ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.chosen`: a command run by an id made by `.id(..)` on a value whose type this cannot tell"), "{error}");
}

#[test]
fn a_bare_name_the_module_cannot_place_binds_no_definition() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.far", "F", [], far::handler)] }
mod near { pub fn refresh(t: &mut Session) { t.replace_project(got(), None); } }
mod far { use outside::*; pub fn handler(s: &mut Session, _: &Value) -> Result<Value> { refresh(s); ok() } }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.far`: the session handed to `refresh`, a name of the crate's functions this cannot place"), "{error}");
}

#[test]
fn the_session_handed_to_a_method_of_an_untyped_value_counts_where_its_definitions_agree() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.applied", "A", [], applied)] }
pub struct Scan;
impl Scan { pub fn apply(&self, s: &mut Session) { s.replace_project(got(), None); } }
pub struct Plan;
impl Plan { pub fn apply(&self, s: &mut Session) {} }
fn applied(s: &mut Session, p: &Value) -> Result<Value> { pick(p).apply(s); ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.applied`: the session handed to `apply`, whose definitions this cannot choose between answer differently"), "{error}");
    let agreed = lib.replace("s: &mut Session) {} }", "s: &mut Session) { s.replace_project(got(), None); } }");
    assert_eq!(marks_of(&agreed).unwrap(), set(&["x.applied"]));
    // A definition that takes the session shared may be the one called, and cannot replace it: its vote
    // stands, unread. One that cannot take the session at all is no call the build compiles there.
    let shared = lib.replace("impl Plan { pub fn apply(&self, s: &mut Session) {} }", "impl Plan { pub fn apply(&self, s: &Session) { s.inspect(); } }");
    let error = marks_of(&shared).unwrap_err();
    assert!(error.contains("`x.applied`: the session handed to `apply`, whose definitions this cannot choose between answer differently"), "{error}");
    let never = lib.replace("impl Plan { pub fn apply(&self, s: &mut Session) {} }", "impl Plan { pub fn apply(&self, c: [f32; 3]) {} }");
    assert_eq!(marks_of(&never).unwrap(), set(&["x.applied"]));
    // Definitions that agree in replacing nothing themselves may still differ in what they run with the
    // caller's arguments: one dispatches the id it is handed, one does nothing with it. Which one runs
    // decides whether the caller's written id runs, so the call is refused there too; a definition with
    // no rival forwards the id its caller writes.
    let forwarded = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.forwarded", "F", [], forwarded)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
pub struct Scan;
impl Scan { pub fn apply(&self, s: &mut Session, id: &str) { let _ = s.execute(id, json!({})); } }
pub struct Plan;
impl Plan { pub fn apply(&self, s: &mut Session, id: &str) {} }
fn forward(s: &mut Session, id: &str) { pick().apply(s, id); }
fn forwarded(s: &mut Session, _: &Value) -> Result<Value> { forward(s, "x.direct"); ok() }
"#;
    let error = marks_of(forwarded).unwrap_err();
    assert!(error.contains("`x.forwarded`: the session handed to `apply`, whose definitions this cannot choose between answer differently"), "{error}");
    let alone = forwarded.replace("impl Plan { pub fn apply(&self, s: &mut Session, id: &str) {} }", "");
    assert_eq!(marks_of(&alone).unwrap(), set(&["x.direct", "x.forwarded"]));
}

#[test]
fn a_callee_that_names_the_session_through_a_use_is_read() {
    let lib = r#"
mod helpers;
mod more;
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.swapped", "S", [], swapped), cmd!("x.handled", "H", [], handled)] }
fn swapped(s: &mut Session, _: &Value) -> Result<Value> { helpers::swap(s); ok() }
fn handled(s: &mut Session, _: &Value) -> Result<Value> { more::swap(s); ok() }
"#;
    let helpers = "pub use crate::Session as Engine;\npub fn swap(t: &mut Engine) { t.replace_project(got(), None); }\n";
    let more = "use crate::helpers::Engine as Handle;\npub fn swap(t: &mut Handle) { t.replace_project(got(), None); }\n";
    assert_eq!(marks_in(&[("lib.rs", lib), ("helpers.rs", helpers), ("more.rs", more)], &[], &[]).unwrap(), set(&["x.handled", "x.swapped"]));
}

#[test]
fn a_method_called_on_the_session_this_crate_does_not_define_is_refused() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.extended", "E", [], extended)] }
fn extended(s: &mut Session, _: &Value) -> Result<Value> { s.apply_extension(); ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.extended`: `.apply_extension(..)` called on the session, a method this crate does not define"), "{error}");
}

#[test]
fn a_call_of_a_macro_with_more_than_one_arm_is_refused() {
    let counted = r#"
macro_rules! listed { ($($n:ident),+) => { cmd!("x.listed", "L", [], opened) }; () => { cmd!("x.listed", "L", [], inspected) }; }
pub fn specs() -> Vec<CommandSpec> { vec![listed!()] }
fn opened(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn inspected(s: &mut Session, _: &Value) -> Result<Value> { s.inspect(); ok() }
"#;
    let error = marks_of(counted).unwrap_err();
    assert!(error.contains("`listed!` has 2 arms"), "{error}");
    let kinds = counted.replace("($($n:ident),+)", "($n:ident)").replace("() =>", "($l:literal) =>").replace("listed!()", "listed!(\"text\")");
    let error = marks_of(&kinds).unwrap_err();
    assert!(error.contains("`listed!` has 2 arms"), "{error}");
}

#[test]
fn an_expression_a_macro_captures_runs_as_far_as_the_parser_reads_it() {
    let lib = r#"
macro_rules! one { ($run:expr, $id:literal) => { cmd!($id, "O", [], $run) }; }
pub fn specs() -> Vec<CommandSpec> { vec![one!(|s: &mut Session, _: &Value| { s.replace_project(got(), None); ok() }, "x.one")] }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.one"]));
}

/// A loop runs its body again with what the last run left: an id assigned after the dispatch is the
/// next run's id. A closure assigned for a later run to call is refused where it is assigned. A run that
/// ends in `break` or `return` leaves no next run, so a loop whose later run, fed what such a run
/// assigned, does what its first did not is refused by name; one whose later runs add nothing stands.
#[test]
fn a_loop_is_read_through_every_run_it_may_make() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!("x.direct", "D", [], direct), cmd!("x.carried", "C", [], carried), cmd!("x.waited", "W", [], waited), cmd!("x.same", "S", [], same)]
}
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn carried(s: &mut Session, p: &Value) -> Result<Value> { let mut id = text_of(p); for _ in 0..2 { s.execute(id, json!({}))?; id = "x.direct"; } ok() }
fn waited(s: &mut Session, _: &Value) -> Result<Value> { let mut id = "x.inspect"; let mut n = 0; while n < 2 { s.execute(id, json!({}))?; id = "x.direct"; n += 1; } ok() }
fn same(s: &mut Session, p: &Value) -> Result<Value> { let id = text_of(p); for _ in 0..2 { s.execute(id, json!({}))?; } ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.carried", "x.direct", "x.waited"]));
    let called = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.called", "C", [], called)] }
fn called(s: &mut Session, _: &Value) -> Result<Value> {
    let mut run: fn(&mut Session) = |t: &mut Session| { t.inspect(); };
    for _ in 0..2 { run(s); run = |t: &mut Session| { t.replace_project(got(), None); }; }
    ok()
}
"#;
    let error = marks_of(called).unwrap_err();
    assert!(error.contains("`x.called`: a closure assigned to `run`, which a later run of the code around it may call"), "{error}");
    let ended = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.ended", "E", [], ended)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn ended(s: &mut Session, p: &Value) -> Result<Value> { let mut id = "x.inspect"; LOOP ok() }
"#;
    for body in [
        "loop { s.execute(id, json!({}))?; id = \"x.direct\"; break; }",
        "for _ in 0..2 { s.execute(id, json!({}))?; if flag(p) { id = \"x.direct\"; return ok(); } }",
        "'outer: loop { while flag(p) { s.execute(id, json!({}))?; id = \"x.direct\"; break 'outer; } }",
    ] {
        let error = marks_of(&ended.replace("LOOP", body)).unwrap_err();
        assert!(
            error.contains("`x.ended`: a loop whose later run, fed what a run that ended in `break` or `return` assigned, does what its first did not"),
            "{body}: {error}"
        );
    }
    let settled = ended.replace("LOOP", "loop { s.execute(id, json!({}))?; if flag(p) { break; } }");
    assert_eq!(marks_of(&settled).unwrap(), set(&["x.direct"]));
}

/// A closure handed to a call is run there, as often as the callee likes; one no call is handed may run
/// later or never, so what it assigns to a name it captured is refused, and changes nothing meanwhile. A
/// `return` in a closure hands back the closure's result.
#[test]
fn a_closure_assigns_and_returns_only_where_it_runs() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!("x.direct", "D", [], direct), cmd!("x.unused", "U", [], unused), cmd!("x.each", "E", [], each), cmd!("x.chosen", "C", [], chosen), cmd!("x.early", "R", [], early)]
}
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn unused(s: &mut Session, _: &Value) -> Result<Value> { let mut id = "x.inspect"; let _unused = || { id = "x.direct"; }; s.execute(id, json!({}))?; ok() }
fn each_item(mut f: impl FnMut(usize)) { f(0); f(1); }
fn each(s: &mut Session, _: &Value) -> Result<Value> { let mut id = "x.inspect"; each_item(|_| { let _ = s.execute(id, json!({})); id = "x.direct"; }); ok() }
fn chosen(s: &mut Session, p: &Value) -> Result<Value> { let choose = || { return "x.direct"; }; s.execute(if flag(p) { choose() } else { text_of(p) }, json!({}))?; ok() }
fn early(s: &mut Session, p: &Value) -> Result<Value> { let choose = || { if flag(p) { return "x.direct"; } "x.inspect" }; s.execute(choose(), json!({}))?; ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.chosen", "x.direct", "x.each", "x.early"]));
    let called = lib.replace("let _unused = || { id = \"x.direct\"; };", "let mut set = || { id = \"x.direct\"; }; set();");
    let error = marks_of(&called).unwrap_err();
    assert!(error.contains("`x.unused`: `id` assigned in a closure no call is handed, or an async block, which may run later or never"), "{error}");
}

/// A `move` closure assigns to its own copy of a name it captures, so what it assigns never reaches the
/// code after it: such an assignment is refused by name. A closure that borrows the name assigns the name.
#[test]
fn a_move_closure_assigns_its_own_copy() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.copied", "C", [], copied)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn helper(mut f: impl FnMut()) { f(); }
fn copied(s: &mut Session, _: &Value) -> Result<Value> { let mut id = "x.inspect"; helper(move || { id = "x.direct"; let _ = id; }); s.execute(id, json!({}))?; ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.copied`: `id` assigned in a `move` closure, which assigns its own copy of it"), "{error}");
    let borrowed = lib.replace("helper(move ||", "helper(||");
    assert_eq!(marks_of(&borrowed).unwrap(), set(&["x.copied", "x.direct"]));
}

/// A closure that acts on the session runs where it is handed only to a call that calls it before it
/// returns: a function of the crate whose body calls that argument, or a library adaptor the pin hands
/// such a closure. Handed to any other call, or called a method on, it may run later or never, which is
/// no proof: refused by name.
#[test]
fn a_closure_that_acts_runs_only_in_a_call_that_calls_it() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.handed", "H", [], handed)] }
fn ignore(_: impl FnOnce()) {}
fn call_it(f: impl FnOnce()) { f() }
fn handed(s: &mut Session, p: &Value) -> Result<Value> { CALL; ok() }
"#;
    for call in ["call_it(|| s.replace_project(got(), None))", "ready(p).and_then(|_| { s.replace_project(got(), None); ok() })"] {
        assert_eq!(marks_of(&lib.replace("CALL", call)).unwrap(), set(&["x.handed"]), "{call}");
    }
    for (call, shape) in [
        ("ignore(|| s.replace_project(got(), None))", "a call of `ignore`, which this does not see call it"),
        ("ready(p).inspect_err(|_| s.replace_project(got(), None))", "a call of `.inspect_err(..)`, which this does not see call it"),
        ("let mut run = || s.replace_project(got(), None); run.borrow_mut()", "the receiver of `.borrow_mut(..)`"),
    ] {
        let error = marks_of(&lib.replace("CALL", call)).unwrap_err();
        assert!(error.contains(&format!("`x.handed`: a closure that acts on the session, in {shape}")), "{call}: {error}");
    }
}

/// A closure's argument holds nothing this can name, whoever calls the closure, so a command run by an id
/// from one is refused; only the library adaptor the pin carries an id through hands it the items of what
/// it is called on.
#[test]
fn a_closures_argument_holds_what_its_caller_hands_it_only_from_the_pins_adaptor() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("x.direct", "D", [], direct),
        cmd!("x.helped", "H", [], helped),
        cmd!("x.folded", "F", [], folded),
        cmd!("x.called", "C", [], called),
        cmd!("x.lines", "L", [], lines),
    ]
}
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn helper(s: &mut Session, id: &str, f: impl Fn(&mut Session, &str)) { f(s, "x.inspect") }
fn helped(s: &mut Session, _: &Value) -> Result<Value> { helper(s, "x.direct", |t, id| { let _ = t.execute(id, json!({})); }); ok() }
fn folded(s: &mut Session, p: &Value) -> Result<Value> { text_of(p).lines().fold("x.direct", |id, _| { let _ = s.execute(id, json!({})); id }); ok() }
fn lines(s: &mut Session, p: &Value) -> Result<Value> { for id in text_of(p).lines().map(|l| l.trim()).filter(|l| !l.is_empty()) { s.execute(id, json!({}))?; } ok() }
fn called(s: &mut Session, _: &Value) -> Result<Value> { let run = |t: &mut Session, id: &str| t.execute(id, json!({})); run(s, "x.direct")?; ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    for refused in ["x.helped", "x.folded", "x.called"] {
        assert!(
            error.contains(&format!("`{refused}`: a command run by an id made by a closure's argument, which the call that runs it hands over")),
            "{error}"
        );
    }
    assert!(!error.contains("x.lines"), "a script's own lines are its caller's question: {error}");
}

/// A future runs where it is polled, which this does not follow, and a `break` hands its value to a
/// place this does not carry it: each is refused where it acts or carries an id.
#[test]
fn an_async_block_or_a_break_with_a_value_is_refused_where_it_matters() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.pending", "P", [], pending), cmd!("x.idle", "I", [], idle), cmd!("x.broken", "B", [], broken)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn pending(s: &mut Session, _: &Value) -> Result<Value> { let _pending = async { s.replace_project(got(), None); }; ok() }
fn idle(s: &mut Session, _: &Value) -> Result<Value> { let _pending = async { 1 }; s.inspect(); ok() }
fn broken(s: &mut Session, p: &Value) -> Result<Value> { let id = 'pick: { if flag(p) { break 'pick "x.direct"; } "x.inspect" }; s.execute(id, json!({}))?; ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.pending`: an async block that acts on the session, which runs only where it is polled"), "{error}");
    assert!(error.contains("`x.broken`: a `break` with a value, `break 'pick \"x.direct\"`"), "{error}");
    assert!(!error.contains("x.idle"), "{error}");
}

/// Run `lib`'s marks on a thread of their own, failing by name if they have not ended within the time
/// the slowest stand-in engine takes many times over.
fn marks_ending(lib: String) -> Result<BTreeSet<String>, String> {
    let (send, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || send.send(marks_of(&lib)));
    answer.recv_timeout(std::time::Duration::from_secs(20)).expect("the walk did not settle")
}

/// A selection that clears what its receiver came from, on a value that receives it back through its
/// own argument on the next pass, settles: the rule weighs the receiver alone, and every pass only joins.
#[test]
fn a_return_that_flips_between_passes_still_settles() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.listed", "L", [], listed)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn choose(more: bool) -> Option<Vec<(String, Value)>> { if more { choose(false).or(Some(learn::tutorials())) } else { None } }
fn listed(s: &mut Session, _: &Value) -> Result<Value> { s.inspect(); ok() }
mod learn { pub fn tutorials() -> Vec<(String, Value)> { vec![] } }
"#;
    assert_eq!(marks_ending(lib.to_string()).unwrap(), set(&["x.direct"]));
    let run = lib.replace("{ s.inspect(); ok() }", "{ for (id, params) in choose(true).unwrap_or_default() { s.execute(&id, params)?; } ok() }");
    let error = marks_ending(run).unwrap_err();
    assert!(error.contains("`x.listed`: a command run by an id made by an entry of the tutorial lists taken by `.or("), "{error}");
}

/// What the crate's functions return is read for a bounded number of passes, and a loop or a closure a
/// call runs for a bounded number of runs; past either bound the answer is refused by name.
#[test]
fn a_fixpoint_that_outgrows_its_bound_is_refused() {
    let chain: String = (0..66).map(|at| format!("fn r{at}() -> &'static str {{ r{}() }}\n", at + 1)).collect();
    let lib = format!(
        "pub fn specs() -> Vec<CommandSpec> {{ vec![cmd!(\"x.far\", \"F\", [], far)] }}\nfn far(s: &mut Session, _: &Value) -> Result<Value> {{ s.execute(r0(), json!({{}}))?; ok() }}\n{chain}fn r66() -> &'static str {{ \"x.direct\" }}\n"
    );
    let error = marks_of(&lib).unwrap_err();
    assert!(error.contains("what the engine's functions return still grows after 64 passes"), "{error}");
    let names: String = (0..17).map(|at| format!("let mut a{at} = \"x.inspect\"; ")).collect();
    let steps: String = (0..16).map(|at| format!("a{at} = a{}; ", at + 1)).collect();
    let lib = format!(
        "pub fn specs() -> Vec<CommandSpec> {{ vec![cmd!(\"x.long\", \"L\", [], long)] }}\nfn long(s: &mut Session, _: &Value) -> Result<Value> {{ {names}loop {{ {steps}a16 = \"x.direct\"; }} s.execute(a0, json!({{}}))?; ok() }}\n"
    );
    let error = marks_of(&lib).unwrap_err();
    assert!(error.contains("`x.long`: a loop or a closure a call runs, whose names still change after 16 runs"), "{error}");
}

/// Code a refusal leaves unread may be what a function returns, so what it returns names the refusal.
#[test]
fn a_function_whose_return_was_read_with_a_refusal_returns_that_refusal() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.next", "N", [], next_one)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn next() -> &'static str { #[cfg(feature = "extra")] return "x.direct"; "x.inspect" }
fn next_one(s: &mut Session, _: &Value) -> Result<Value> { s.execute(next(), json!({}))?; ok() }
"#;
    let error = marks_of(lib).unwrap_err();
    assert!(error.contains("`x.next`: a command run by an id made by code under `cfg (feature = \"extra\")`"), "{error}");
}

/// An operator's left side runs first, so a `let` chain's binding is what its right side reads.
#[test]
fn a_let_chain_binds_before_what_follows_it_reads() {
    let lib = r#"
pub fn specs() -> Vec<CommandSpec> { vec![cmd!("x.direct", "D", [], direct), cmd!("x.chained", "C", [], chained)] }
fn direct(s: &mut Session, _: &Value) -> Result<Value> { s.replace_project(got(), None); ok() }
fn chained(s: &mut Session, _: &Value) -> Result<Value> { let id = "x.inspect"; if let Some(id) = Some("x.direct") && s.execute(id, json!({})).is_ok() {} ok() }
"#;
    assert_eq!(marks_of(lib).unwrap(), set(&["x.chained", "x.direct"]));
}

/// The sources are the pin's own: a replacement ref in the database never hands back another commit's.
#[test]
fn the_sources_are_read_at_the_pins_own_commit_whatever_replaces_it() {
    let database = crate::tests::temp("replaced");
    let _ = std::fs::remove_dir_all(&database);
    let git = |args: &[&str], input: &str| -> String {
        let mut command = source::git(&database);
        command.args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"]).args(args);
        command.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_INDEX_FILE", database.join("index"));
        let mut child = command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    git(&["init", "--bare", "-q"], "");
    let commit = |text: &str| {
        let blob = git(&["hash-object", "-w", "--stdin"], text);
        git(&["update-index", "--add", "--cacheinfo", &format!("100644,{blob},crates/engine/src/lib.rs")], "");
        let tree = git(&["write-tree"], "");
        git(&["commit-tree", &tree], "commit")
    };
    let pin = commit("pub fn pinned() {}\n");
    let other = commit("pub fn other() {}\n");
    git(&["replace", &pin, &other], "");
    let files = source::files_at(&database, &pin);
    std::fs::remove_dir_all(&database).unwrap();
    assert_eq!(files.unwrap().get("lib.rs").map(String::as_str), Some("pub fn pinned() {}\n"));
}

#[test]
fn a_pin_is_accepted_only_as_the_linked_commit() {
    let commit = LINKED_COMMIT;
    assert!(source::check_linked(commit, commit).is_ok());
    assert!(source::check_linked(commit.get(..8).unwrap(), commit).is_ok(), "a pin may be the commit shortened to eight digits");
    assert!(source::check_linked(commit.get(..7).unwrap(), commit).is_err(), "seven digits are no pin");
    let next = if commit.as_bytes()[7] == b'0' { '1' } else { '0' };
    let past = format!("{}{next}", commit.get(..7).unwrap());
    assert!(replacing_at(&past, &[]).is_err(), "`{past}` agrees with the commit on seven digits only, and names another");
}

/// Every id of the linked engine's registry, as the surface lists them.
fn registry() -> Vec<String> {
    crate::surface::commands().unwrap().into_iter().map(|command| command.id).collect()
}

/// The engine at the pin, read whole: every command whose run ends in replacing the caller's
/// session is this set — the runner of the shutdown scripts among them, which a caller cannot call
/// while confined and `apply` therefore leaves unmarked in the file. The surface's own test weighs the
/// marks the file carries against these.
#[test]
fn the_pin_answers_exactly_the_commands_that_reach_the_replacement() {
    let raw = replacing_at(LINKED_COMMIT, &registry()).unwrap();
    let expected = set(&[
        "file.closeProject",
        "file.newProject",
        "file.open",
        "file.openDemoProject",
        "file.openRecent",
        "file.revert",
        "file.runShutdownScripts",
        "learn.step",
        "templates.create",
    ]);
    assert_eq!(raw, expected);
}
