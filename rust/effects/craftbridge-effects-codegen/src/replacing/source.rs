//! Which sources the marks are read from: the commit the linked engine was built from, read out of
//! Cargo's own git database by that commit. A commit names its files by their content, so the files
//! read are exactly the ones the engine was compiled from, whatever a checkout's working tree holds.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The package whose sources the marks are read from.
const ENGINE_PACKAGE: &str = "effectcraft-engine";
/// Where that package's sources sit in its repository.
const ENGINE_SOURCES: &str = "crates/engine/src";
/// No source file of the engine comes near this; a larger answer from git is no source to hold.
const LARGEST_FILE: usize = 1 << 24;

#[derive(serde::Deserialize)]
struct Lock {
    #[serde(default)]
    package: Vec<Package>,
}

#[derive(serde::Deserialize)]
struct Package {
    name: String,
    source: Option<String>,
}

/// The commit the generator's own engine was built from: the one `rust/Cargo.lock` locks the engine
/// package at, which is what Cargo compiled into this binary and what `cargo xtask generate` passes
/// as the pin. The registry, the confinement and the tutorial lists the surface holds are that
/// build's, so its sources are the only ones that can answer for them.
pub(crate) fn linked_commit() -> Result<String, String> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"))
        .map_err(|error| format!("cannot read the workspace's Cargo.lock: {error}"))?;
    let lock: Lock = toml::from_str(&text).map_err(|error| format!("the workspace's Cargo.lock does not parse: {error}"))?;
    let mut commits = lock
        .package
        .iter()
        .filter(|package| package.name == ENGINE_PACKAGE)
        .map(|package| package.source.as_deref().and_then(|source| source.rsplit_once('#')).map(|(_, commit)| commit.to_string()).unwrap_or_default());
    match (commits.next(), commits.next()) {
        (Some(commit), None) if commit.len() == 40 && commit.chars().all(|digit| matches!(digit, '0'..='9' | 'a'..='f')) => Ok(commit),
        (Some(_), None) => Err(format!("the workspace's Cargo.lock builds `{ENGINE_PACKAGE}` from no git commit")),
        (None, _) => Err(format!("the workspace's Cargo.lock holds no `{ENGINE_PACKAGE}`")),
        (Some(_), Some(_)) => Err(format!("the workspace's Cargo.lock holds `{ENGINE_PACKAGE}` twice")),
    }
}

/// Accept `pin` only as the linked commit, written whole or shortened to the eight digits a pin has at
/// least: a pin naming any other commit would read that commit's sources against this build's
/// registry, and answer for neither.
pub(crate) fn check_linked(pin: &str, commit: &str) -> Result<(), String> {
    if pin.len() >= 8 && commit.starts_with(pin) {
        Ok(())
    } else {
        Err(format!("`{pin}` is not the commit the linked engine was built from, {commit}: the marks are read only for the engine this generator links"))
    }
}

/// The engine's `.rs` files at `commit`, by their path under its source folder.
pub(crate) fn engine_files(commit: &str) -> Result<BTreeMap<String, String>, String> {
    let database = database_holding(commit)?;
    let listing = run(git(&database).args(["ls-tree", "-r", "-z", "--full-tree", commit, "--", ENGINE_SOURCES]))?;
    let listing = String::from_utf8(listing).map_err(|error| format!("git listed the engine's files in other than UTF-8: {error}"))?;
    let mut paths = Vec::new();
    let mut objects = Vec::new();
    for entry in listing.split('\0').filter(|entry| !entry.is_empty()) {
        let (head, path) = entry.split_once('\t').ok_or_else(|| format!("git listed `{entry}`, which names no file"))?;
        let mut fields = head.split(' ');
        let (Some(_), Some(kind), Some(object)) = (fields.next(), fields.next(), fields.next()) else {
            return Err(format!("git listed `{entry}`, which names no object"));
        };
        if let Some(path) = path.strip_prefix(ENGINE_SOURCES).and_then(|path| path.strip_prefix('/'))
            && kind == "blob"
            && path.ends_with(".rs")
        {
            paths.push(path.to_string());
            objects.push(object.to_string());
        }
    }
    if paths.is_empty() {
        return Err(format!("commit {commit} holds no `{ENGINE_SOURCES}`: the engine's sources moved"));
    }
    Ok(paths.into_iter().zip(read_objects(&database, &objects)?).collect())
}

/// The git database under the cargo home that holds `commit`: Cargo fetches every git dependency into
/// one there, named after the remote, and keeps the commits it built in it.
fn database_holding(commit: &str) -> Result<PathBuf, String> {
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))
        .ok_or("no cargo home to find the linked engine's sources in: set CARGO_HOME")?;
    let databases = cargo_home.join("git").join("db");
    let entries = std::fs::read_dir(&databases).map_err(|error| format!("cannot read Cargo's git databases: {error}"))?;
    let mut folders: Vec<PathBuf> = entries.filter_map(|entry| entry.ok().map(|entry| entry.path())).filter(|path| path.is_dir()).collect();
    folders.sort();
    for folder in folders {
        let holds = git(&folder)
            .args(["cat-file", "-e", &format!("{commit}^{{commit}}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if holds {
            return Ok(folder);
        }
    }
    Err(format!("no git database of Cargo's holds commit {commit}: build the workspace once so Cargo fetches the pin"))
}

/// A git command on one database alone. A variable that points git at other objects would read a
/// commit out of another store than the one named, so those are taken out of its environment.
fn git(database: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("--git-dir").arg(database);
    for variable in ["GIT_DIR", "GIT_WORK_TREE", "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_NAMESPACE"] {
        command.env_remove(variable);
    }
    command
}

/// What a git command writes, or its failure in git's own words.
fn run(command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command.output().map_err(|error| format!("cannot run git: {error}"))?;
    if output.status.success() { Ok(output.stdout) } else { Err(format!("git failed: {}", String::from_utf8_lossy(&output.stderr).trim())) }
}

/// The contents of every object named, in order, through one `git cat-file --batch`. Git answers each
/// line as it reads it, so the request is written beside the reading rather than before it: written
/// first, a long request could fill the pipe git answers into while git waits for this side to read.
fn read_objects(database: &Path, objects: &[String]) -> Result<Vec<String>, String> {
    let mut child = git(database)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot run git: {error}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("git's pipes were not opened".to_string());
    };
    let request: String = objects.iter().map(|object| format!("{object}\n")).collect();
    let texts = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(request.as_bytes()));
        let texts = answers(BufReader::new(stdout), objects);
        let written = writer.join().map_err(|_| "the request to git was cut off".to_string())?;
        written.map_err(|error| format!("cannot write to git: {error}"))?;
        texts
    });
    let status = child.wait().map_err(|error| format!("git did not end: {error}"))?;
    if !status.success() {
        return Err(format!("git cat-file failed: {status}"));
    }
    texts
}

/// Read `git cat-file --batch`'s answers: per object a header naming it, its kind and its size, that
/// many bytes, and a newline.
fn answers(mut out: impl BufRead, objects: &[String]) -> Result<Vec<String>, String> {
    let mut texts = Vec::with_capacity(objects.len());
    for object in objects {
        let mut header = String::new();
        out.read_line(&mut header).map_err(|error| format!("cannot read git's answer: {error}"))?;
        let mut words = header.split_whitespace();
        let (Some(name), Some("blob"), Some(size)) = (words.next(), words.next(), words.next()) else {
            return Err(format!("git did not hand over {object}: {}", header.trim()));
        };
        let size: usize = size.parse().map_err(|_| format!("git gave {object} the size `{size}`"))?;
        if name != object || size > LARGEST_FILE {
            return Err(format!("git answered {object} with `{}`", header.trim()));
        }
        let mut body = vec![0; size];
        out.read_exact(&mut body).map_err(|error| format!("cannot read {object} from git: {error}"))?;
        let mut newline = [0; 1];
        out.read_exact(&mut newline).map_err(|error| format!("cannot read {object} from git: {error}"))?;
        texts.push(String::from_utf8(body).map_err(|error| format!("{object} is not UTF-8: {error}"))?);
    }
    Ok(texts)
}
