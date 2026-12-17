//! The one way xtask starts the SDK's Gradle wrapper.
//!
//! Hosted CI sets `CRAFTBRIDGE_GRADLE_OFFLINE` when its Gradle cache is an exact hit on the key of every file
//! that decides what Gradle resolves, and every Gradle run of the gate then adds `--offline`, so a repository
//! that fails to answer cannot fail a run that needs nothing from it. The switch changes only where Gradle may
//! download from, never what a check reads. `tools/ci.sh`'s `android_gradle` states the same rule for the
//! shell's launches; every Rust launcher of Gradle builds its command here, so the rule is written once.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

/// The variable hosted CI sets, and `tools/ci.sh`'s `android_gradle` reads, to run Gradle offline.
const OFFLINE_SWITCH: &str = "CRAFTBRIDGE_GRADLE_OFFLINE";

/// The wrapper at `wrapper`, started on the build at `project` (`-p <project>`), with `--offline` after it when
/// the switch is set and non-empty.
pub(crate) fn gradle_command(wrapper: &Path, project: &Path) -> Command {
    gradle_command_with(wrapper, project, std::env::var_os(OFFLINE_SWITCH).as_deref())
}

/// [`gradle_command`] with the switch's value given, so the rule is tested without touching the process's
/// environment: an empty value is the same as an unset one.
fn gradle_command_with(wrapper: &Path, project: &Path, switch: Option<&OsStr>) -> Command {
    let mut command = Command::new(wrapper);
    command.arg("-p").arg(project);
    if switch.is_some_and(|value| !value.is_empty()) {
        command.arg("--offline");
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(switch: Option<&str>) -> Vec<String> {
        let command = gradle_command_with(Path::new("gradlew"), Path::new("build"), switch.map(OsStr::new));
        command.get_args().map(|argument| argument.to_string_lossy().into_owned()).collect()
    }

    /// Unset and empty leave Gradle online; any non-empty value adds `--offline` right after the build.
    #[test]
    fn the_switch_adds_offline_only_when_set_and_non_empty() {
        assert_eq!(arguments(None), ["-p", "build"], "an unset switch ran Gradle other than online");
        assert_eq!(arguments(Some("")), ["-p", "build"], "an empty switch was read as set");
        assert_eq!(arguments(Some("1")), ["-p", "build", "--offline"], "a set switch did not run Gradle offline");
    }
}
