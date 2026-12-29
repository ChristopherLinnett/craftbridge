//! Runs the EffectCraft conformance corpus (`conformance/effects/corpus.toml`, plan §28) on the EffectCraft
//! command line, the oracle, and on the plug-in, `craftbridge-effects`, and compares what each produces with
//! what the corpus says it must and with each other: values in the JSON output, documents, and files byte
//! for byte or, for an encoded export, frame by frame within the 40 dB PSNR of D-12.
//!
//! ```text
//! craftbridge-effects-conformance --oracle <effectcraft-cli> [--corpus <corpus.toml>] [--scenario <id>]…
//! craftbridge-effects-conformance --list [--corpus <corpus.toml>]
//! craftbridge-effects-conformance --answers
//! craftbridge-effects-conformance --replies <out-dir> --largest-enum <n> [--hold <read-replies.json>] [--corpus <corpus.toml>]
//! ```
//!
//! Every form that reads the corpus takes `--figures <pin-figures.json>`: the figures of the pin the corpus names,
//! in place of the ones the repository holds. No flag names `runner-rules.toml`, whose table `failure` judges every
//! step: it is read from the checkout the runner is started in, as the corpus and the figures are where no flag names
//! them, so a run of scenarios starts inside a checkout, whichever corpus it is given. `--answers` reads none of these
//! files.
//!
//! `tools/oracle.sh` builds the oracle from the pinned official revision. The plug-in runs as this runner
//! started again for each step (`--plugin-step`, which is not for a person), so both sides are processes
//! in the one environment `oracle.rs` makes. Exit status: 0 when every scenario passed, 1 when one failed
//! (each is named), 2 for a bad command line or corpus, and [`NO_GPU`] for `--replies` on a machine that
//! gives no GPU.
//!
//! `--answers` runs no scenario: it answers the engine calls on its input as the SDKs answer them, for a
//! binding's tests (`answers.rs`; `conformance/effects/README.md` says what each line holds).
//!
//! `--replies` runs every scenario on the plug-in alone, each step held to what its scenario states and
//! recording the reads of the document it left, and writes what those replies hold, `read-replies.json`,
//! into `<out-dir>` (`replies.rs`); `cargo xtask generate` runs it, handing it the figures of the pin it has just
//! written and the most words an enum key of the engine's registry offers. With `--hold`, every reply is first held
//! to the descriptions of the file it names, and none is written where one parts from them. A step of the corpus
//! asks for the GPU, so on a machine that gives none `--replies` writes nothing, says why on one line and ends with
//! [`NO_GPU`], which `cargo xtask generate` reads as keeping the file the repository holds: the hosted macOS job
//! makes it again.

// Every line goes through `say!` or `complain!`: `print!`, `dbg!` and their kin panic on a closed pipe,
// and the runner's output is piped, so a line written any other way would crash it where its reader stops
// early. `forbid`, not `deny`: an item may lift a `deny` (the workspace's own `dbg_macro` is one), and no
// item in this crate has a print to justify — the same reason §3 sets the panicking shortcuts to `forbid`
// rather than `deny`. Clippy does not look inside a macro this crate defines, so the two macros' own
// bodies are held by `tests/closed_pipes.rs`.
#![forbid(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]

mod answers;
mod check;
mod corpus;
mod documents;
mod frames;
mod hold;
mod host;
mod oracle;
mod plugin;
mod pointer;
mod replies;
mod rules;
#[cfg(test)]
mod testing;
mod timings;
mod under_way;

use corpus::{Corpus, Figures};
use oracle::Cli;
use plugin::Plugin;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// A line on standard output. `println!` panics when stdout cannot be written (a reader that closed the pipe,
/// as `| head` does), and the runner never crashes (AGENTS.md §3): a line nobody reads is dropped, and the
/// scenarios still run and decide the exit status.
macro_rules! say {
    ($($t:tt)*) => {{
        let _ = writeln!(std::io::stdout().lock(), $($t)*);
    }};
}

/// A line on standard error, dropped when it cannot be written, for the same reason as [`say!`].
macro_rules! complain {
    ($($t:tt)*) => {{
        let _ = writeln!(std::io::stderr().lock(), $($t)*);
    }};
}

/// The status of `--replies` on a machine that gives no GPU, where a step of the corpus asks for one.
const NO_GPU: u8 = 3;

/// Longest a single step of either side may take. The slowest one in the corpus is an export the plug-in
/// encodes in the runner's debug build, under a minute on a loaded machine; a step this far past that is
/// hung.
const STEP_TIMEOUT: Duration = Duration::from_secs(300);

struct Options {
    oracle: Option<PathBuf>,
    corpus: PathBuf,
    figures: PathBuf,
    only: Vec<String>,
    list: bool,
    /// The plan of one step the plug-in makes, which is what this process then does (see `plugin.rs`).
    plugin_step: Option<String>,
    /// Answer the calls on standard input, which is all this process then does (see `answers.rs`).
    answers: bool,
    /// The folder to write the descriptions of the reads' replies into, which is all this process then
    /// does (see `replies.rs`), and the most words an enum key of the engine's registry offers.
    replies: Option<PathBuf>,
    largest_enum: Option<usize>,
    /// The descriptions every reply `--replies` gathers is held to before any is written.
    hold: Option<PathBuf>,
}

/// The corpus beside the repository's other platform-independent data, in the checkout the runner is started in: the
/// nearest folder up from the working one that holds it. The folder this crate was built in would find it from
/// anywhere, but that path, compiled in, is one of the machine that built the runner, which a release ships
/// (AGENTS.md §1). Outside a checkout it is the name alone, so what cannot be read is named by it.
fn default_corpus() -> PathBuf {
    let file = Path::new("conformance/effects/corpus.toml");
    let here = std::env::current_dir().unwrap_or_default();
    here.ancestors().map(|folder| folder.join(file)).find(|corpus| corpus.is_file()).unwrap_or_else(|| file.to_path_buf())
}

/// The figures of the pin the corpus names, as the repository holds them beside it.
fn default_figures() -> PathBuf {
    default_corpus().with_file_name("figures/generated/pin-figures.json")
}

/// The arguments as the system gives them: a path is any bytes the system allows, and a flag or a scenario
/// id that is no UTF-8 is an error the runner names, never the panic `std::env::args` would raise.
fn parse_options(args: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut options = Options {
        oracle: None,
        corpus: default_corpus(),
        figures: default_figures(),
        only: Vec::new(),
        list: false,
        plugin_step: None,
        answers: false,
        replies: None,
        largest_enum: None,
        hold: None,
    };
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        let flag = flag.into_string().map_err(|flag| format!("unknown argument {flag:?}"))?;
        let mut value = |what: &str| args.next().ok_or_else(|| format!("{flag} needs {what}"));
        match flag.as_str() {
            "--oracle" => options.oracle = Some(PathBuf::from(value("the path of the EffectCraft command line")?)),
            "--corpus" => options.corpus = PathBuf::from(value("the path of corpus.toml")?),
            "--figures" => options.figures = PathBuf::from(value("the path of pin-figures.json")?),
            "--scenario" => {
                let id = value("a scenario id")?.into_string().map_err(|id| format!("scenario id {id:?} is not UTF-8, as every corpus id is"))?;
                options.only.push(id);
            }
            "--list" => options.list = true,
            plugin::FLAG => {
                let plan = value("the step's calls")?.into_string().map_err(|_| "the step's calls are not UTF-8".to_string())?;
                options.plugin_step = Some(plan);
            }
            answers::FLAG => options.answers = true,
            replies::FLAG => options.replies = Some(PathBuf::from(value("the folder to write the descriptions into")?)),
            replies::LARGEST_ENUM => {
                let most = value("the most words an enum key of the registry offers")?;
                let parsed = most.to_str().and_then(|most| most.parse().ok());
                options.largest_enum = Some(parsed.ok_or_else(|| format!("{} takes a whole number, not {most:?}", replies::LARGEST_ENUM))?);
            }
            replies::HOLD => options.hold = Some(PathBuf::from(value("the file of the descriptions to hold every reply to")?)),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if options.replies.is_some() != options.largest_enum.is_some() {
        return Err(format!(
            "{} and {} are given together: the descriptions hold a field of words to the registry's largest enum",
            replies::FLAG,
            replies::LARGEST_ENUM
        ));
    }
    if options.hold.is_some() && options.replies.is_none() {
        return Err(format!("{} holds the replies {} gathers, and is given with it", replies::HOLD, replies::FLAG));
    }
    if options.oracle.is_none() && !options.list && options.plugin_step.is_none() && !options.answers && options.replies.is_none() {
        return Err("--oracle <effectcraft-cli> is required (tools/oracle.sh builds it from the pin)".to_string());
    }
    Ok(options)
}

/// The corpus in the file `corpus`, read and checked whole, each figure it names given its value in the file
/// `figures`.
fn read_corpus(corpus: &Path, figures: &Path) -> Result<Corpus, String> {
    let text_of = |file: &Path| std::fs::read_to_string(file).map_err(|error| format!("cannot read {}: {error}", file.display()));
    let held: Figures = serde_json::from_str(&text_of(figures)?).map_err(|error| format!("{}: {error}", figures.display()))?;
    Corpus::parse(&text_of(corpus)?, &held).map_err(|error| format!("{}: {error}", corpus.display()))
}

/// The plug-in's side: this runner started again for each step.
fn plugin(reads: bool) -> Result<Plugin, String> {
    let me = std::env::current_exe().map_err(|error| format!("cannot find the runner's own binary: {error}"))?;
    Ok(Plugin { cli: Cli { binary: me, timeout: STEP_TIMEOUT }, reads })
}

/// The corpus's own folder, which a scenario's fixtures are read from.
fn fixtures(options: &Options) -> &Path {
    options.corpus.parent().unwrap_or(Path::new("."))
}

fn run(options: &Options) -> Result<bool, String> {
    let corpus = read_corpus(&options.corpus, &options.figures)?;
    if let Some(unknown) = options.only.iter().find(|id| !corpus.scenarios.iter().any(|scenario| &scenario.id == *id)) {
        return Err(format!("the corpus has no scenario {unknown}"));
    }
    let chosen = corpus.scenarios.iter().filter(|scenario| options.only.is_empty() || options.only.contains(&scenario.id));
    if options.list {
        chosen.for_each(|scenario| say!("{}  {}", scenario.id, scenario.title));
        return Ok(true);
    }
    let Some(binary) = &options.oracle else { return Err("--oracle is required".to_string()) };
    // Absolute, because every step runs in its own scratch folder, where a relative path leads nowhere.
    let binary = std::fs::canonicalize(binary).map_err(|error| format!("cannot find the oracle {}: {error}", binary.display()))?;
    let oracle = Cli { binary, timeout: STEP_TIMEOUT };
    let plugin = plugin(false)?;
    let sides = check::Sides { oracle: &oracle, plugin: &plugin };
    let (mut ran, mut failed) = (0_usize, Vec::new());
    for scenario in chosen {
        ran += 1;
        let failures = check::run(&sides, scenario, fixtures(options));
        if failures.is_empty() {
            say!("conformance: {} ok: {}", scenario.id, scenario.title);
        } else {
            say!("conformance: {} FAILED: {}", scenario.id, scenario.title);
            failures.iter().for_each(|failure| say!("  {}: {failure}", scenario.id));
            failed.push(scenario.id.as_str());
        }
    }
    if failed.is_empty() {
        say!("conformance: ok ({ran} scenarios)");
    } else {
        say!("conformance: {} of {ran} scenarios failed: {}", failed.len(), failed.join(", "));
    }
    Ok(failed.is_empty())
}

/// One step of the plug-in's: the calls in `plan` made on an app, what the step prints written to standard
/// output. The step's lines are read from standard input only when a call answers them.
fn step_host(plan: &str) -> Result<(), String> {
    let stdin = std::io::read_to_string(std::io::stdin()).map_err(|error| format!("cannot read the step's input: {error}"))?;
    let config = std::env::var_os(oracle::CONFIG_VARIABLE).map(PathBuf::from).ok_or_else(|| format!("{} is not set", oracle::CONFIG_VARIABLE))?;
    say!("{}", host::run(plan, &stdin, &working_folder()?, config)?);
    Ok(())
}

/// `--replies`: the descriptions written into `out` ([`write_replies`]), or, on a machine that gives no GPU
/// where a step of the corpus asks for one, nothing, with why said on one line and the status [`NO_GPU`].
fn replies_into(options: &Options, out: &Path, most: usize) -> ExitCode {
    let corpus = match read_corpus(&options.corpus, &options.figures) {
        Ok(corpus) => corpus,
        Err(error) => return done(Err(error)),
    };
    if let Some(lacking) = replies::lacking_the_gpu(&corpus.scenarios, host::gpu) {
        complain!("craftbridge-effects-conformance: {lacking}, so no reads are described here");
        return ExitCode::from(NO_GPU);
    }
    done(write_replies(options, &corpus, out, most))
}

/// The descriptions of the reads' replies over `corpus`, written into `out` ([`replies`]) once every reply is
/// held to the descriptions `--hold` names, where it names any.
fn write_replies(options: &Options, corpus: &Corpus, out: &Path, most: usize) -> Result<(), String> {
    let replies = replies::gathered(&plugin(true)?, &corpus.scenarios, fixtures(options))?;
    if let Some(file) = &options.hold {
        let held = replies::held_to(file, &replies)?;
        say!("conformance: every reply, {held} of them, fits the descriptions in {}", file.display());
    }
    let text = replies::render(&replies::described(&replies, most)?, most)?;
    std::fs::create_dir_all(out).map_err(|error| format!("cannot make {}: {error}", out.display()))?;
    let file = out.join(replies::FILE_NAME);
    std::fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    say!(
        "conformance: {} describes the replies of {} reads, from {} answers",
        file.display(),
        replies::READS.len(),
        replies.of.values().map(Vec::len).sum::<usize>()
    );
    Ok(())
}

/// Every call on standard input answered on standard output, by an engine whose container is the working
/// folder, as an app's engine works in the app's own.
fn answer_calls() -> Result<(), String> {
    answers::answer_all(std::io::stdin().lock(), &mut std::io::stdout().lock(), &working_folder()?)
}

/// The folder the process was started in, which is the container of the app it makes.
fn working_folder() -> Result<PathBuf, String> {
    std::env::current_dir().map_err(|error| format!("no working folder: {error}"))
}

/// The status of a mode that does one job: 0 once it is done, and 2 when it could not be, with why said.
fn done(job: Result<(), String>) -> ExitCode {
    match job {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            complain!("craftbridge-effects-conformance: {error}");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let options = match parse_options(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            complain!("craftbridge-effects-conformance: {error}");
            return ExitCode::from(2);
        }
    };
    if let Some(plan) = &options.plugin_step {
        return done(step_host(plan));
    }
    if options.answers {
        return done(answer_calls());
    }
    if let (Some(out), Some(most)) = (&options.replies, options.largest_enum) {
        return replies_into(&options, out, most);
    }
    match run(&options) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            complain!("craftbridge-effects-conformance: {error}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> Result<Options, String> {
        parse_options(args.iter().map(OsString::from))
    }

    #[test]
    fn the_command_line_names_an_oracle_unless_it_only_lists() {
        assert!(parsed(&[]).err().is_some_and(|error| error.contains("--oracle")));
        assert!(parsed(&["--list"]).is_ok_and(|options| options.list));
        let options = parsed(&["--oracle", "cli", "--scenario", "T1", "--scenario", "T5", "--corpus", "c.toml", "--figures", "f.json"]).expect("parses");
        assert_eq!((options.only, options.corpus), (vec!["T1".to_string(), "T5".to_string()], PathBuf::from("c.toml")));
        assert_eq!(options.figures, PathBuf::from("f.json"));
    }

    #[test]
    fn a_plug_in_step_needs_its_calls_and_no_oracle() {
        let options = parsed(&["--plugin-step", "{\"host\":{},\"calls\":[]}"]).expect("parses without an oracle");
        assert_eq!(options.plugin_step.as_deref(), Some("{\"host\":{},\"calls\":[]}"));
        assert!(parsed(&["--plugin-step"]).err().is_some_and(|error| error.contains("needs the step's calls")));
    }

    #[test]
    fn answering_calls_needs_no_oracle() {
        assert!(parsed(&["--answers"]).is_ok_and(|options| options.answers && options.oracle.is_none()));
        assert!(parsed(&["--corpus", "c.toml"]).err().is_some_and(|error| error.contains("--oracle")), "only the flag itself stands in for an oracle");
    }

    #[test]
    fn describing_the_replies_needs_the_registrys_largest_enum_and_no_oracle() {
        let options = parsed(&["--replies", "out", "--largest-enum", "32"]).expect("parses without an oracle");
        assert_eq!((options.replies, options.largest_enum), (Some(PathBuf::from("out")), Some(32)));
        for alone in [&["--replies", "out"][..], &["--largest-enum", "32"], &["--oracle", "cli", "--largest-enum", "32"]] {
            assert!(parsed(alone).err().is_some_and(|error| error.contains("given together")), "{alone:?}");
        }
        assert!(parsed(&["--replies", "out", "--largest-enum", "many"]).err().is_some_and(|error| error.contains("whole number")));
        let held = parsed(&["--replies", "out", "--largest-enum", "32", "--hold", replies::FILE_NAME]).expect("parses");
        assert_eq!(held.hold, Some(PathBuf::from(replies::FILE_NAME)));
        assert!(
            parsed(&["--oracle", "cli", "--hold", replies::FILE_NAME]).err().is_some_and(|error| error.contains("given with it")),
            "a hold of nothing gathered"
        );
    }

    #[test]
    fn a_flag_without_its_value_or_unknown_is_refused() {
        assert!(parsed(&["--oracle"]).err().is_some_and(|error| error.contains("needs")));
        assert!(parsed(&["--oracle", "cli", "--bogus"]).err().is_some_and(|error| error.contains("--bogus")));
    }

    /// A byte string no UTF-8 decoder accepts, as a shell passes one through.
    #[cfg(unix)]
    fn not_utf8(prefix: &str) -> OsString {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = prefix.as_bytes().to_vec();
        bytes.push(0xff);
        OsString::from_vec(bytes)
    }

    #[test]
    #[cfg(unix)]
    fn an_argument_that_is_no_utf8_is_an_error_for_a_flag_or_an_id_and_still_a_path() {
        let args = |list: Vec<OsString>| parse_options(list);
        let id = args(vec!["--oracle".into(), "cli".into(), "--scenario".into(), not_utf8("T")]);
        assert!(id.err().is_some_and(|error| error.contains("not UTF-8")));
        assert!(args(vec![not_utf8("--oracle")]).err().is_some_and(|error| error.contains("unknown argument")));
        let path = args(vec!["--oracle".into(), not_utf8("/opt/cli")]).expect("a path is any bytes");
        assert_eq!(path.oracle.map(PathBuf::into_os_string), Some(not_utf8("/opt/cli")));
    }

    #[test]
    fn the_default_corpus_is_the_repositorys() {
        assert!(default_corpus().ends_with("conformance/effects/corpus.toml") && default_corpus().is_file(), "{}", default_corpus().display());
    }
}
