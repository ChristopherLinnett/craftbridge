//! What a staging run of `tools/release.sh` leaves for its owner to publish and an app to read, held by
//! running it whole on a scratch repository: the assets under the names an app asks for them by, the file
//! of places, the commit its tag names and the commands that publish it.
//!
//! The script takes a repository by path and builds with that repository's own scripts, so the scratch one
//! brings stand-ins for the builds, each of which makes in an instant a file of the shape the real one makes
//! in half an hour. What the script itself decides is its own code: git, SwiftPM and jq are the machine's,
//! and the Swift package is this tree's, so a manifest the script cannot carry to a repository's root fails
//! here, in the change that writes it, and not at a release.

use crate::release_lock::tests::{PUBLISHED as REPOSITORY, github, staging};
use crate::scratch::{Scratch, Withheld, copy_tree, xtask_binary};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc;

const VERSION: &str = "0.1.0";
const GROUP: &str = "io.github.christopherlinnett.craftbridge";
/// The one row of the release's changelog.
const ROW: &str = "- The first of everything.";

/// Stands for `android/sdk`'s publish: a publication for each module in the folder the release names, as
/// Gradle lays a Maven repository out, at the version it hands in.
const GRADLE: &str = r#"#!/bin/sh
for argument; do
  case "$argument" in
  -Pcraftbridge.version=*) version="${argument#*=}" ;;
  -Pcraftbridge.localRepo=*) repository="${argument#*=}" ;;
  esac
done
group=io.github.christopherlinnett.craftbridge
for module in core effects; do
  folder="$repository/$(printf %s "$group" | tr . /)/$module/$version"
  mkdir -p "$folder"
  file="$folder/$module-$version"
  echo "the library $module" >"$file.aar"
  echo "the POM of $module" >"$file.pom"
  printf '{"component": {"group": "%s", "module": "%s", "version": "%s"}, "variants": [{"files": [{"url": "%s"}]}, {"files": [{"url": "%s"}]}]}' \
    "$group" "$module" "$version" "$module-$version.aar" "$module-$version.aar" >"$file.module"
done
"#;

/// Stands for `tools/build-xcframework.sh`: a framework in the folder the package's manifest reads it from.
const XCFRAMEWORK: &str = "#!/bin/sh
framework=\"$(dirname \"$0\")/../ios/sdk/Frameworks/CraftBridgeFFIBinary.xcframework\"
mkdir -p \"$framework\" && echo 'the native library' >\"$framework/Info.plist\"
";

/// Stands for `tools/answers.sh`: a program in the build folder, named on the standard output.
const ANSWERS: &str = "#!/bin/sh
built=\"$(cd \"$(dirname \"$0\")/../rust/target\" && pwd)/craftbridge-effects-conformance\"
echo 'the host command line' >\"$built\" && echo \"$built\"
";

/// A repository a release can be staged of, and the staging runs made of it.
struct Release {
    scratch: Scratch,
    repository: PathBuf,
}

/// What one staging run said and how it ended.
struct Run {
    passed: bool,
    said: String,
    errors: String,
}

impl Release {
    /// The repository, each of `plants` made in it before its one commit: a file's path, words it holds and
    /// what stands in their place.
    fn planted(tag: &str, plants: &[(&str, &str, &str)]) -> Self {
        let scratch = Scratch::new(tag);
        let repository = scratch.0.join("repository");
        let root = crate::repo_root();
        copy_tree(&root.join("ios/sdk/Sources"), &repository.join("ios/sdk/Sources"));
        for file in [".gitignore", "ios/sdk/Package.swift", "rust/rust-toolchain.toml"] {
            scratch.write(&format!("repository/{file}"), std::fs::read(root.join(file)).unwrap());
        }
        scratch.write("repository/README.md", "The tree the release is of.\n");
        scratch.write("repository/CHANGELOG.md", format!("# Changelog\n\n## [Unreleased]\n\n### Added\n\n{ROW}\n"));
        scratch.write(
            "repository/rust/Cargo.toml",
            format!("[workspace]\nmembers = [\"xtask\"]\nresolver = \"3\"\n\n[workspace.package]\nversion = \"{VERSION}\"\n"),
        );
        scratch.write("repository/rust/Cargo.lock", format!("version = 4\n\n[[package]]\nname = \"xtask\"\nversion = \"{VERSION}\"\n"));
        scratch.write("repository/rust/xtask/Cargo.toml", "[package]\nname = \"xtask\"\nversion.workspace = true\nedition = \"2024\"\n");
        // The checks a release asks for are this tree's own, asked of this tree, bar the one that reads a real
        // AAR's native libraries, which has tests of its own.
        scratch.write(
            "repository/rust/xtask/src/main.rs",
            format!(
                "fn main() {{
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments[0] == \"aar-native-libraries\" {{
        return println!(\"the AAR is one of a stand-in's\");
    }}
    let ended = std::process::Command::new({:?}).args(arguments).current_dir({root:?}).status().unwrap();
    std::process::exit(ended.code().unwrap_or(1));
}}
",
                xtask_binary()
            ),
        );
        for (script, text) in [
            ("android/sdk/gradlew", GRADLE),
            ("tools/build-android.sh", "#!/bin/sh\n"),
            ("tools/build-xcframework.sh", XCFRAMEWORK),
            ("tools/answers.sh", ANSWERS),
        ] {
            scratch.program(&format!("repository/{script}"), text);
        }
        for (file, from, to) in plants {
            let path = repository.join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains(from), "the plant's anchor {from:?} is in {file}");
            // Written over the file, which keeps its mode: a stand-in stays a program.
            std::fs::write(&path, text.replace(from, to)).unwrap();
        }
        crate::git::committed(&repository);
        let release = Self { scratch, repository };
        release.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        release
    }

    fn git(&self, args: &[&str]) -> String {
        String::from_utf8(crate::git::output(&self.repository, args).unwrap()).unwrap().trim().to_string()
    }

    fn stage(&self) -> Run {
        let ended = staging(&self.scratch, &self.repository).output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        Run { passed: ended.status.success(), said: text(&ended.stdout), errors: text(&ended.stderr) }
    }

    /// What `commands`, of those a run ends with, came to in a shell whose git finds `place` at the address the
    /// repository has on GitHub, and reads no configuration of this machine's and asks nobody a question. An
    /// address `place` does not stand for is refused, never asked: GitHub's all are `https`.
    fn published(&self, commands: &[&str], place: &str) -> Output {
        crate::git::without_callers_repository(Command::new("bash"))
            .args(["-ec", &commands.join("\n")])
            .env("PATH", format!("{}:{}", self.scratch.0.join("bin").display(), std::env::var("PATH").unwrap()))
            .envs([("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_TERMINAL_PROMPT", "0"), ("GIT_ALLOW_PROTOCOL", "file:http")])
            .envs([("GIT_CONFIG_COUNT", "1"), ("GIT_CONFIG_KEY_0", &format!("url.{place}.insteadOf")), ("GIT_CONFIG_VALUE_0", &format!("{REPOSITORY}.git"))])
            .output()
            .unwrap()
    }

    /// The folder the release is kept in for its owner.
    fn staged(&self) -> PathBuf {
        self.repository.join("release").join(VERSION)
    }

    /// The run fails, says `why` and leaves neither a tag nor a staged release: what it said.
    fn is_refused(&self, why: &str) -> String {
        let run = self.stage();
        assert!(!run.passed, "the run passed: {}", run.said);
        assert!(run.said.contains(why), "the run did not say {why:?}: {}{}", run.said, run.errors);
        assert_eq!(self.git(&["tag", "--list"]), "", "a refused run left its tag");
        assert!(!self.staged().exists(), "a refused run left a staged release");
        run.said + &run.errors
    }
}

/// A server at the address answered, which asks whoever comes for a sign-in, and refuses the first that brings
/// one, telling the receiver what it was.
fn asking_for_a_sign_in() -> (String, mpsc::Receiver<String>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/", server.local_addr().unwrap());
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        for caller in server.incoming() {
            let mut caller = caller.unwrap();
            let request = BufReader::new(&caller).lines().map(Result::unwrap).take_while(|line| !line.is_empty()).collect::<Vec<_>>();
            let signed_in = request.iter().find_map(|line| line.strip_prefix("Authorization: "));
            let answer = if signed_in.is_some() { "403 Forbidden" } else { "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"origin\"" };
            write!(caller, "HTTP/1.1 {answer}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            if let Some(signed_in) = signed_in {
                return tell.send(signed_in.to_string()).unwrap();
            }
        }
    });
    (address, told)
}

/// The names in a folder, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// The address an app downloads a module's file at, as Gradle makes it of the places the file names.
fn asked(places: &Value, module: &str, extension: &str) -> String {
    let pattern = places["android"]["pattern"].as_str().unwrap();
    let file = pattern
        .replace("(-[classifier])", "")
        .replace("[revision]", places["version"].as_str().unwrap())
        .replace("[artifact]", module)
        .replace("[ext]", extension);
    format!("{}/{file}", places["android"]["repository"].as_str().unwrap())
}

/// A staged release holds together: the file of places names the values it was staged by, each library is an
/// asset at the address those places give, the tag is the released commit with a root manifest whose zip is an
/// asset too, `main` and the work tree stand as they did, and the commands it ends with publish that tag and
/// every asset.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "the release asks SwiftPM, which only macOS has")]
fn a_staged_release_is_what_its_places_its_tag_and_its_commands_say() {
    let release = Release::planted("release-staged", &[]);
    let released = release.git(&["rev-parse", "HEAD"]);
    let run = release.stage();
    assert!(run.passed, "the run failed: {}{}", run.said, run.errors);
    let assets = release.staged().join("assets");

    // The places, whole, and each library under the name they give.
    let places: Value = serde_json::from_slice(&std::fs::read(assets.join("craftbridge-release.json")).unwrap()).unwrap();
    let expected = json!({
        "schema": 1,
        "version": VERSION,
        "commit": released,
        "android": {
            "group": GROUP,
            "repository": format!("{REPOSITORY}/releases/download"),
            "layout": "github-release",
            "pattern": "[revision]/[artifact]-[revision](-[classifier]).[ext]",
        },
        "swift": { "package": REPOSITORY },
    });
    assert_eq!(places, expected);
    // The lines the README has an app add, which are read before any release's own file of places is.
    let readme = std::fs::read_to_string(crate::repo_root().join("README.md")).unwrap();
    let android = &places["android"];
    for line in [
        format!("ivy({})", android["repository"]),
        format!("artifact({})", android["pattern"]),
        format!("includeGroup({})", android["group"]),
        format!("implementation(\"{GROUP}:effects:"),
        format!(".package(url: {}, from:", places["swift"]["package"]),
    ] {
        assert!(readme.contains(&line), "the README has an app add other lines than {line}");
    }
    let published = release.staged().join("maven").join(GROUP.replace('.', "/"));
    for module in ["core", "effects"] {
        for extension in ["aar", "module", "pom"] {
            let address = asked(&places, module, extension);
            let name = address.strip_prefix(&format!("{REPOSITORY}/releases/download/{VERSION}/")).unwrap();
            let proof = published.join(module).join(VERSION).join(format!("{module}-{VERSION}.{extension}"));
            assert_eq!(std::fs::read(assets.join(name)).unwrap(), std::fs::read(proof).unwrap(), "{address}");
        }
    }

    // The tag, as an app's SwiftPM checks it out.
    let tagged = release.git(&["rev-parse", "0.1.0^{commit}"]);
    assert_eq!(release.git(&["rev-parse", "0.1.0^{commit}^@"]), released, "the tag's commit is no child of the released one alone");
    assert_eq!(release.git(&["diff", "--name-status", &released, &tagged]), "A\tPackage.swift");
    for (who, name) in [("%an <%ae>", "author"), ("%cn <%ce>", "committer")] {
        assert_eq!(release.git(&["log", "-1", &format!("--format={who}"), &tagged]), "CraftBridge release <release@invalid>", "the {name}");
    }
    release.git(&["clone", "-q", "--branch", VERSION, ".", "../taken"]);
    let taken = release.scratch.0.join("taken");
    let root = crate::direction::dump_package(&taken, "the root manifest").unwrap().unwrap();
    let source = crate::direction::dump_package(&taken.join("ios/sdk"), "the source's manifest").unwrap().unwrap();
    for kept in ["name", "platforms", "products", "swiftLanguageVersions", "toolsVersion"] {
        assert_eq!(root[kept], source[kept], "{kept}");
    }
    assert_eq!(root["dependencies"], json!([]), "an app would fetch what the package's tests read");
    let targets = crate::direction::describe_package(&taken, "the root manifest").unwrap().unwrap();
    let mut placed: Vec<_> = targets.iter().map(|target| (target.name.as_str(), target.path.as_str())).collect();
    placed.sort_unstable();
    let (zip, sources): (Vec<_>, Vec<_>) = placed.into_iter().partition(|(name, _)| *name == "CraftBridgeFFIBinary");
    assert_eq!(zip.len(), 1);
    assert_eq!(
        sources,
        [
            ("CraftBridge", "ios/sdk/Sources/CraftBridge"),
            ("CraftBridgeEffects", "ios/sdk/Sources/CraftBridgeEffects"),
            ("CraftBridgeFFI", "ios/sdk/Sources/CraftBridgeFFI"),
        ]
    );
    let binary = root["targets"].as_array().unwrap().iter().find(|target| target["type"] == "binary").unwrap();
    let zip = format!("CraftBridgeFFIBinary-{VERSION}.xcframework.zip");
    assert_eq!(binary["url"], format!("{}/{VERSION}/{zip}", places["android"]["repository"].as_str().unwrap()));
    let summed = Command::new("shasum").args(["-a", "256"]).arg(assets.join(&zip)).output().unwrap();
    assert_eq!(String::from_utf8(summed.stdout).unwrap().split(' ').next(), binary["checksum"].as_str(), "the checksum is not the asset's");

    // `main` and the work tree, as they were.
    assert_eq!(release.git(&["rev-parse", "HEAD"]), released);
    assert_eq!(release.git(&["status", "--porcelain"]), "");
    assert_eq!(release.git(&["for-each-ref", "--contains", &tagged, "--format=%(refname)"]), "refs/tags/0.1.0", "a branch holds the release's commit");

    // The commands, run as they are printed, with a `gh` that says what it was asked. The push signs in as the
    // account the release is made by, though the owner's git has another's sign-in at hand.
    let asked_of_gh = release.scratch.0.join("asked-of-gh");
    release.scratch.program(
        "bin/gh",
        format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n'auth token') echo \"the token of $4\" ;;\n'auth git-credential') printf 'username=x-access-token\\npassword=%s\\n' \"$GH_TOKEN\" ;;\n*) printf '%s\\n' \"$GH_TOKEN\" \"$@\" >{asked_of_gh:?} ;;\nesac\n"
        ),
    );
    release.git(&["config", "credential.helper", "!printf 'username=another\\npassword=theirs\\n'; :"]);
    let lines: Vec<_> = run.said.lines().collect();
    let commands = &lines[lines.len() - 2..];
    let (server, signed_in) = asking_for_a_sign_in();
    let refused = release.published(&commands[..1], &server);
    let signed_in = signed_in.try_recv().unwrap_or_else(|_| panic!("the push signed in with nothing: {}", String::from_utf8_lossy(&refused.stderr)));
    // `x-access-token:the token of ChristopherLinnett`, as HTTP's basic scheme writes it.
    assert_eq!(signed_in, "Basic eC1hY2Nlc3MtdG9rZW46dGhlIHRva2VuIG9mIENocmlzdG9waGVyTGlubmV0dA==", "the push signed in as another account");
    let origin = github(&release.scratch);
    let ran = release.published(commands, &origin.display().to_string());
    assert!(ran.status.success(), "{commands:?}: {}", String::from_utf8_lossy(&ran.stderr));
    let pushed = crate::git::output(&origin, &["for-each-ref", "--format=%(refname) %(*objectname)"]).unwrap();
    assert_eq!(String::from_utf8(pushed).unwrap().trim(), format!("refs/tags/0.1.0 {tagged}"), "the first command pushes the tag and nothing else");
    let staged = release.repository.canonicalize().unwrap().join("release").join(VERSION);
    let words = std::fs::read_to_string(&asked_of_gh).unwrap();
    let mut words = words.lines();
    let notes = staged.join("notes.md").display().to_string();
    let published = ["the token of ChristopherLinnett", "release", "create", VERSION, "--repo", "ChristopherLinnett/craftbridge"];
    let titled = ["--verify-tag", "--title", "CraftBridge 0.1.0", "--notes-file", &notes];
    assert_eq!(words.by_ref().take(11).collect::<Vec<_>>(), [&published[..], &titled[..]].concat());
    let mut uploaded: Vec<_> = words.map(|path| Path::new(path).strip_prefix(staged.join("assets")).unwrap().display().to_string()).collect();
    uploaded.sort();
    assert_eq!(uploaded, names(&assets), "the second command uploads every asset once");
    assert!(std::fs::read_to_string(notes).unwrap().ends_with(&format!("\n### Added\n\n{ROW}\n")), "the notes quote the rows");
}

/// A release GitHub holds and the repository does not, or holds under another tag, is never read as one that is
/// not there: the run is refused with the command that brings the tag as it is published, and reads it once that
/// has run. A run that cannot ask GitHub is refused too, and not taken for the first release.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "the release asks for swift before it starts, which only macOS has")]
fn a_published_release_the_repository_lacks_is_refused_naming_its_fetch() {
    let release = Release::planted("release-unfetched", &[]);
    let origin = github(&release.scratch);
    release.git(&["-c", "user.name=another", "-c", "user.email=another@invalid", "tag", "-a", "-m", "The first release", VERSION]);
    release.git(&["push", "-q", &origin.display().to_string(), &format!("refs/tags/{VERSION}"), "HEAD:refs/tags/no-release"]);
    release.git(&["tag", "-d", VERSION]);
    let fetched = || {
        let run = release.stage();
        let said = run.said.trim_end();
        assert!(!run.passed && said.contains(&format!("does not hold every release tag as it stands at {REPOSITORY}: run `git -C ")), "{said}{}", run.errors);
        let command = said.split('`').nth(1).unwrap();
        let ran = release.published(&[command], &origin.display().to_string());
        assert!(ran.status.success(), "{command}: {}", String::from_utf8_lossy(&ran.stderr));
        let now = release.stage().said;
        assert!(now.contains(&format!("{VERSION} is tagged already: a version releases once")), "after `{command}`: {now}");
        assert_eq!(release.git(&["tag", "--list"]), VERSION, "the command brought a tag that names no release");
    };
    fetched();
    release.git(&["tag", "--force", VERSION, "HEAD"]);
    fetched();

    release.git(&["tag", "-d", VERSION]);
    std::fs::remove_dir_all(origin.join("refs")).unwrap();
    release.is_refused(&format!("git could not read which releases stand at {REPOSITORY}"));
}

/// Notes that would be longer than GitHub takes, which would refuse the release after its tag was pushed, name
/// the tag's changelog in place of the rows.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "the release asks SwiftPM, which only macOS has")]
fn rows_too_long_for_githubs_notes_are_pointed_at() {
    let long = format!("- {}", "A long row. ".repeat(11_000));
    let release = Release::planted("release-long-notes", &[("CHANGELOG.md", ROW, &long)]);
    let run = release.stage();
    assert!(run.passed, "the run failed: {}{}", run.said, run.errors);
    let notes = std::fs::read_to_string(release.staged().join("notes.md")).unwrap();
    assert!(notes.len() < 125_000, "the notes are {} bytes", notes.len());
    let pointed = format!("they stand in its [CHANGELOG.md]({REPOSITORY}/blob/{VERSION}/CHANGELOG.md).\n");
    assert!(notes.ends_with(&pointed), "{}", notes.lines().last().unwrap());
}

/// A run whose release cannot be kept where its owner would publish it from takes its tag back, though it had
/// passed: the tag stands on the release's own commit, not on the released one.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "the release asks SwiftPM, which only macOS has")]
fn a_release_that_cannot_be_kept_keeps_no_tag() {
    let release = Release::planted("release-unkept", &[]);
    release.scratch.mkdir("repository/release");
    let _full = Withheld::new(release.repository.join("release"), 0o500);
    release.is_refused("nothing is kept staged and the tag 0.1.0 is taken back");
}

/// An asset no app could find is refused before anything is tagged: a file Gradle would download by another
/// name than the release serves it under, a library outside the one group the places name, and a name GitHub
/// would change.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "the release asks for swift before it starts, which only macOS has")]
fn an_asset_no_app_could_find_is_refused() {
    let gradle = "android/sdk/gradlew";
    for (tag, plants, why) in [
        (
            "release-other-file",
            &[(gradle, "\"$module-$version.aar\" \"$module-$version.aar\"", "\"$module-$version.aar\" \"$module.aar\"")][..],
            "names other files than core-0.1.0.aar: an app downloads the files the metadata names, and the release ships that one",
        ),
        (
            "release-other-group",
            &[(gradle, "    \"$group\" \"$module\"", "    \"$group.$module\" \"$module\"")][..],
            "is published at io.github.christopherlinnett.craftbridge.effects:effects:0.1.0, not in the group io.github.christopherlinnett.craftbridge.core",
        ),
        (
            "release-renamed",
            &[("tools/answers.sh", "craftbridge-effects-conformance", "craftbridge+effects")][..],
            "the release cannot ship an asset named \"craftbridge+effects-0.1.0-",
        ),
    ] {
        Release::planted(tag, plants).is_refused(why);
    }
}

/// A file that holds an absolute home-folder path stops the release before its tag, named with how many it holds and
/// never the path: an asset that ships as it is, one inside the XCFramework's zip, which the JDK's own `jar` opens, one
/// that only Gradle's repository holds, the notes and the root manifest.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "the release asks SwiftPM, which only macOS has")]
fn a_staged_file_that_holds_a_home_folder_path_is_refused() {
    // Built here, so that this file, which git tracks, holds none itself.
    let path = format!("/{}/somebody/.cargo/registry/src/x.rs", "Users");
    for (tag, plants, why) in [
        (
            "release-home-raw",
            &[("tools/answers.sh", "the host command line", format!("{path} and {path}"))],
            "2 absolute home-folder paths in assets/craftbridge-effects-conformance-0.1.0-",
        ),
        (
            "release-home-packed",
            &[("tools/build-xcframework.sh", "the native library", path.clone())],
            "1 absolute home-folder path in CraftBridgeFFIBinary.xcframework/Info.plist in assets/CraftBridgeFFIBinary-0.1.0.xcframework.zip",
        ),
        (
            "release-home-repository",
            &[(
                "android/sdk/gradlew",
                "echo \"the POM of $module\" >\"$file.pom\"",
                format!("echo \"the POM of $module\" >\"$file.pom\"; echo {path} >\"$repository/left\""),
            )],
            "1 absolute home-folder path in maven/left",
        ),
        ("release-home-notes", &[("CHANGELOG.md", ROW, format!("- The first of {path}."))], "1 absolute home-folder path in notes.md"),
        (
            "release-home-manifest",
            &[("ios/sdk/Package.swift", "    name: \"CraftBridge\",\n    platforms", format!("    name: \"{path}\",\n    platforms"))],
            "1 absolute home-folder path in tmp/checkout/Package.swift",
        ),
    ] {
        let plants: Vec<_> = plants.iter().map(|(file, from, to)| (*file, *from, to.as_str())).collect();
        let said = Release::planted(tag, &plants).is_refused(why);
        assert!(!said.contains("somebody"), "{tag}: the run repeated the path: {said}");
    }
}

/// A manifest that says something the root one is not written to carry stops the release, by name: a target of
/// a product that takes a package, and a setting of a target.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "the release asks SwiftPM, which only macOS has")]
fn a_manifest_the_root_cannot_carry_is_refused() {
    let core = ".target(name: \"CraftBridge\", dependencies: [\"CraftBridgeFFI\"])";
    for (tag, target, why) in [
        (
            "release-package",
            ".target(name: \"CraftBridge\", dependencies: [\"CraftBridgeFFI\", .product(name: \"TOMLDecoder\", package: \"TOMLDecoder\")])",
            "the root manifest could not be made of ios/sdk/Package.swift",
        ),
        (
            "release-setting",
            ".target(name: \"CraftBridge\", dependencies: [\"CraftBridgeFFI\"], swiftSettings: [.define(\"PLANTED\")])",
            "the root Package.swift does not read as ios/sdk/Package.swift does, bar what a release changes",
        ),
    ] {
        Release::planted(tag, &[("ios/sdk/Package.swift", core, target)]).is_refused(why);
    }
}
