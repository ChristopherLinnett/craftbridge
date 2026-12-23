//! The descriptions of the reads' replies the surface carries, read from the file the conformance runner
//! writes them to, `read-replies.json`, which `cargo xtask generate` makes before the surface: each read's
//! description goes on the tool or the command the read is made through, as one of its `replies`, under the
//! arguments that pick its form. The runner derives each by running the reads over the conformance corpus,
//! never from EffectCraft's sources (`conformance/effects/README.md`), and the surface takes it as the file
//! gives it.
//!
//! The file's model — the [`Shape`] a description is made of, its entries and their doors, its reading and
//! its writing — is defined once in `craftbridge-read-replies`, which the runner and this codegen both take:
//! neither may depend on the other (AGENTS.md §2), so the shared crate is where the two meet. A description
//! the runner comes to write otherwise stops the surface's generation, naming the key, rather than reach the
//! surface in part ([`parse`]).

use crate::model::{Command, Reply, Tool};
pub(crate) use craftbridge_read_replies::{Door, Entry};

/// The reads the text of a descriptions file describes, in its order; text that is no such file is refused
/// with a reason ([`craftbridge_read_replies::parse`]).
pub(crate) fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let file = craftbridge_read_replies::parse(text).map_err(|error| format!("not the descriptions of the reads' replies: {error}"))?;
    Ok(file.reads)
}

/// Each read of `reads`, in order, given as one of its `replies` to the tool of `tools` or the command of
/// `commands` it is made through; a read of an entry neither holds is refused, naming it.
pub(crate) fn attach(reads: Vec<Entry>, commands: &mut [Command], tools: &mut [Tool]) -> Result<(), String> {
    for read in reads {
        let replies = match read.kind {
            Door::Tool => tools.iter_mut().find(|tool| tool.name == read.name).map(|tool| &mut tool.replies),
            Door::Command => commands.iter_mut().find(|command| command.id == read.name).map(|command| &mut command.replies),
        };
        let word = read.kind.word();
        let replies = replies.ok_or_else(|| format!("the replies of the {word} `{}` are described, and the engine has no such {word}", read.name))?;
        let Entry { name: _, kind: _, arguments, shape } = read;
        replies.push(Reply { arguments, shape });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A descriptions file of one read, of `name` through `kind`, as the runner writes one.
    fn one_read(kind: &str, name: &str) -> String {
        json!({"largestEnum": 3, "reads": [{"arguments": {}, "kind": kind, "name": name, "shape": {"types": ["object"]}}]}).to_string()
    }

    /// Each read goes on the entry it is made through, in the file's order, and a read of an entry the engine
    /// lacks, or made through the other door, is refused, naming it, with nothing given to any entry.
    #[test]
    fn each_read_goes_on_the_tool_or_the_command_it_is_made_through() {
        let read = |kind: &str, name: &str| parse(&one_read(kind, name)).unwrap();
        let (mut commands, mut tools) = (vec![Command::of("jobs.list", "Jobs", vec![])], vec![Tool::of("get_layer", json!({}))]);
        let flat = r#"{"reads": [{"arguments": {"flat": true}, "kind": "tool", "name": "get_layer", "shape": {}}]}"#;
        for reads in [read("tool", "get_layer"), parse(flat).unwrap(), read("command", "jobs.list")] {
            attach(reads, &mut commands, &mut tools).unwrap();
        }
        let forms = |replies: &[Reply]| replies.iter().map(Reply::form).collect::<Vec<_>>();
        assert_eq!(forms(&tools.first().unwrap().replies), ["{}", r#"{"flat":true}"#]);
        assert_eq!(forms(&commands.first().unwrap().replies), ["{}"]);
        assert_eq!(tools.first().unwrap().replies.first().unwrap().shape.types.iter().map(|kind| kind.name()).collect::<Vec<_>>(), ["object"]);
        let (mut fresh_commands, mut fresh_tools) = (commands.clone(), tools.clone());
        for (kind, name, word) in [("tool", "jobs.list", "tool"), ("command", "get_layer", "command"), ("tool", "get_comp", "tool")] {
            let error = attach(read(kind, name), &mut fresh_commands, &mut fresh_tools).unwrap_err();
            assert_eq!(error, format!("the replies of the {word} `{name}` are described, and the engine has no such {word}"));
        }
        assert_eq!((fresh_commands, fresh_tools), (commands, tools), "a refused read gives nothing to any entry");
    }

    /// Text that is no descriptions file is refused with a reason, as is a read of another door or with a key a
    /// read does not have.
    #[test]
    fn text_that_is_no_descriptions_file_is_refused_with_a_reason() {
        let unknown_key = one_read("tool", "get_state").replace("\"kind\"", "\"form\": 1, \"kind\"");
        for text in ["", "[]", "{}", r#"{"reads": [{"name": "get_state"}]}"#, &one_read("door", "get_state"), &unknown_key] {
            let error = parse(text).unwrap_err();
            assert!(error.starts_with("not the descriptions of the reads' replies: "), "{text}: {error}");
        }
        assert!(parse(r#"{"reads": []}"#).unwrap().is_empty(), "a file of no reads gives no replies");
    }
}
