//! `--replies` as `cargo xtask generate` runs it: the whole corpus, each step a process of its own, written into a
//! folder of the test's, holds every reply to the descriptions the repository holds and writes them byte for byte,
//! bound by the largest enum the repository's file was written with. Run as a process, because a step that loads a
//! plug-in leaves it registered in the process that ran it. Which checkout's corpus the runner reads, for this and
//! every form of it that names none, is held here too, by the folder that process is started in.

use craftbridge_read_replies::FILE_NAME;
use std::path::Path;
use std::process::{Command, Output};

/// The runner run with `args`.
fn runner(args: &[&Path]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_craftbridge-effects-conformance")).args(args).output()
}

#[test]
#[cfg_attr(target_os = "linux", ignore = "a hosted Linux runner has no GPU adapter, which a step of the corpus asks for")]
fn the_runner_holds_every_reply_to_the_repositorys_descriptions_and_writes_them_as_it_holds_them() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("generated").join(FILE_NAME);
    let committed = std::fs::read_to_string(&file).expect("the repository's file");
    let described = craftbridge_read_replies::parse(&committed).expect("the repository's descriptions");
    let most = described.largest_enum.expect("the bound it was written with").to_string();
    let scratch = tempfile::tempdir().expect("scratch");
    let ran =
        runner(&[Path::new("--largest-enum"), Path::new(&most), Path::new("--hold"), &file, Path::new("--replies"), scratch.path()]).expect("start the runner");
    assert!(ran.status.success(), "{}: {}", ran.status, String::from_utf8_lossy(&ran.stderr));
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(said.contains(&format!("fits the descriptions in {}", file.display())), "every reply of the whole corpus is held: {said}");
    let written = std::fs::read_to_string(scratch.path().join(FILE_NAME)).expect("the file it wrote");
    assert!(written == committed, "the runner describes the replies apart from the repository's file");
}

/// The runner reads the corpus of the checkout it is started in, from any folder of it, and not of the one it was
/// built in, whose path a release that ships the runner would carry; started in none, it names the file it lacks.
#[test]
fn the_corpus_is_the_one_of_the_checkout_the_runner_is_started_in() {
    let scratch = tempfile::tempdir().expect("scratch");
    let listed = |folder: &Path| {
        Command::new(env!("CARGO_BIN_EXE_craftbridge-effects-conformance")).arg("--list").current_dir(folder).output().expect("start the runner")
    };
    // The one folder with none above it: the temporary one may stand inside a checkout.
    let none = listed(Path::new("/"));
    let said = String::from_utf8_lossy(&none.stderr);
    assert_eq!(none.status.code(), Some(2), "{said}");
    assert!(said.contains("conformance/effects/figures/generated/pin-figures.json"), "{said}");
    let data = scratch.path().join("checkout/conformance/effects");
    std::fs::create_dir_all(data.join("figures/generated")).expect("the data's folder");
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/effects/figures/generated/pin-figures.json");
    std::fs::copy(repository, data.join("figures/generated/pin-figures.json")).expect("the figures");
    let step = "[[scenario.step]]\n[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\"\n";
    std::fs::write(data.join("corpus.toml"), format!("[[scenario]]\nid = \"R\"\ntitle = \"its own\"\nsides = \"plugin\"\n{step}")).expect("the corpus");
    let inside = scratch.path().join("checkout/rust/effects");
    std::fs::create_dir_all(&inside).expect("a folder to start in");
    let own = listed(&inside);
    assert_eq!(String::from_utf8_lossy(&own.stdout), "R  its own\n", "{}", String::from_utf8_lossy(&own.stderr));
}

/// A reply that parts from the descriptions `--hold` names stops the run before anything is written, naming the
/// read and the field, and the same replies held to their own descriptions are written: over a corpus of one step
/// that asks for no GPU, so every machine checks it, and that makes a layer, so every read is answered.
#[test]
fn a_reply_that_parts_from_the_held_descriptions_stops_the_writing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let corpus = scratch.path().join("corpus.toml");
    let steps = "[{ command = \"comp.new\", params = { name = \"C\" } }, { command = \"layer.newSolid\", params = { comp = 1, name = \"Bg\" } }]";
    let call = format!("[[scenario.step.call]]\nkind = \"request\"\nmethod = \"run\"\nparams = {{ steps = {steps} }}\n");
    std::fs::write(&corpus, format!("[[scenario]]\nid = \"R\"\ntitle = \"r\"\nsides = \"plugin\"\n[[scenario.step]]\n{call}")).expect("the corpus");
    let (own, renamed, refused) = (scratch.path().join("own"), scratch.path().join("renamed"), scratch.path().join("refused"));
    let replies = |out: &Path, hold: &[&Path]| {
        let mut args = vec![Path::new("--corpus"), &corpus, Path::new("--largest-enum"), Path::new("32")];
        args.extend(hold);
        args.extend([Path::new("--replies"), out]);
        runner(&args).expect("start the runner")
    };
    let own_run = replies(&own, &[]);
    assert!(own_run.status.success(), "{}", String::from_utf8_lossy(&own_run.stderr));
    let own_file = own.join(FILE_NAME);
    let text = std::fs::read_to_string(&own_file).expect("the descriptions it wrote");
    std::fs::create_dir(&renamed).expect("a folder for the renamed descriptions");
    let renamed_file = renamed.join(FILE_NAME);
    let mut described = craftbridge_read_replies::parse(&text).expect("the descriptions it wrote");
    let project = described.reads.iter_mut().find(|read| read.name == "get_project").expect("`get_project` is described");
    let items = project.shape.fields.remove("items").expect("a project lists its items");
    project.shape.fields.insert("listed".to_string(), items);
    std::fs::write(&renamed_file, craftbridge_read_replies::render(&described).expect("the renamed descriptions' text")).expect("the renamed descriptions");
    let ran = replies(&refused, &[Path::new("--hold"), &renamed_file]);
    assert!(!ran.status.success(), "a reply that parts from what it is held to stops the run");
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert!(stderr.contains("`get_project`: `/items` is a field its description does not hold"), "{stderr}");
    assert!(!refused.exists(), "nothing is written where a reply parts from its description");
    let held = replies(&refused, &[Path::new("--hold"), &own_file]);
    assert!(held.status.success(), "{}", String::from_utf8_lossy(&held.stderr));
    assert_eq!(std::fs::read_to_string(refused.join(FILE_NAME)).expect("written"), text);
}
