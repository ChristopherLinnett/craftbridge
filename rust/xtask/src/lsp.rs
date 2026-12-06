//! The language server's JSON-RPC pipe, shared by every check that reads Swift through the compiler's
//! language server: the stage of §3's Swift rules (`swift_lint`) and the reader of the tests that limit the
//! whole process (`whole_process`). The pipe's own work — starting the pinned server alone, framing messages,
//! reading them on a side thread so a silent server fails the check loudly, waiting each question with a
//! deadline of its own, and ending the server with the check that started it — is defined once here, because
//! §5 keeps one definition where two callers need it.

use serde_json::{Map, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

/// How long one language-server question may take before the check calls the server broken.
pub(crate) const ANSWER_WAIT: Duration = Duration::from_secs(120);

/// A language server over its JSON-RPC pipe. One server answers every question of one reading, with each
/// file opened once; messages are read on a side thread so a silent server fails the check loudly, not
/// silently and not forever.
pub(crate) struct Pipes {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    next_id: u64,
}

/// SourceKit-LSP merges a configuration file of the machine's over the options the check starts it with, so
/// one could hand the analysis another platform or other compiler flags. The check runs only where there is
/// none; a workspace's own `.sourcekit-lsp` folder is the tree's, which `rules: machinery` refuses.
fn refuse_global_configuration() -> Result<(), String> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut candidates = vec![
        home.join(".sourcekit-lsp/config.json"),
        home.join("Library/Application Support/org.swift.sourcekit-lsp/config.json"),
        PathBuf::from("/Library/Application Support/org.swift.sourcekit-lsp/config.json"),
    ];
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        candidates.push(PathBuf::from(xdg).join("sourcekit-lsp/config.json"));
    }
    match candidates.iter().find(|path| path.is_file()) {
        Some(found) => Err(format!(
            "{}: SourceKit-LSP merges this configuration over the gate's own options, so the Swift checks would not read the build the gate makes; move it away",
            found.display()
        )),
        None => Ok(()),
    }
}

impl Pipes {
    /// Start the language server the pinned Xcode ships, ask it what it can do, and say it is ready: the
    /// answer to `initialize` comes back for the caller, which knows what else its reading needs (a semantic
    /// tokens legend, say). `root_uri` names the workspace the server reads for its own context; `None`
    /// asks no workspace of it, so every answer comes from the text of each opened file alone.
    pub(crate) fn spawn(root_uri: Option<&str>, init_options: Value, capabilities: Value) -> Result<(Self, Value), String> {
        refuse_global_configuration()?;
        let located =
            Command::new("xcrun").args(["--find", "sourcekit-lsp"]).output().map_err(|error| format!("cannot ask xcrun for sourcekit-lsp: {error}"))?;
        if !located.status.success() {
            return Err("xcrun cannot find sourcekit-lsp: the language server this check reads Swift through comes with Xcode".to_string());
        }
        let binary = String::from_utf8_lossy(&located.stdout).trim().to_string();
        let mut child = Command::new(&binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("cannot start {binary}: {error}"))?;
        let stdin = child.stdin.take().ok_or("sourcekit-lsp's stdin is not a pipe this check can write")?;
        let stdout = child.stdout.take().ok_or("sourcekit-lsp's stdout is not a pipe this check can read")?;
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Some(message) = read_message(&mut reader) {
                if sender.send(message).is_err() {
                    return;
                }
            }
        });
        let mut pipes = Self { child, stdin, messages, next_id: 0 };
        let initialized = pipes.request(
            "initialize",
            object([
                ("processId", Value::from(std::process::id())),
                ("clientInfo", object([("name", Value::from("craftbridge-gate"))])),
                ("rootUri", root_uri.map_or(Value::Null, Value::from)),
                ("initializationOptions", init_options),
                ("capabilities", capabilities),
            ]),
            ANSWER_WAIT,
        )?;
        pipes.notify("initialized", object([]))?;
        Ok((pipes, initialized))
    }

    /// Ask, and wait for this request's answer. A request the server sends meanwhile (a progress token, a
    /// refresh) is answered at once, so the server never waits on the check while the check waits on it.
    pub(crate) fn request(&mut self, method: &str, params: Value, wait: Duration) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&object([("jsonrpc", Value::from("2.0")), ("id", Value::from(id)), ("method", Value::from(method)), ("params", params)]))?;
        let stdin = &mut self.stdin;
        await_answer(&self.messages, id, method, wait, &mut |reply| send_message(stdin, reply))
    }

    pub(crate) fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(&object([("jsonrpc", Value::from("2.0")), ("method", Value::from(method)), ("params", params)]))
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        send_message(&mut self.stdin, message)
    }
}

/// A run that stops on an error still ends its server: a language server left behind keeps whatever it holds
/// locked, and the next run would wait on it.
impl Drop for Pipes {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Wait for the answer to request `id`, until `wait` has passed since it was asked. A request the server sends
/// meanwhile (a progress token, a capability it registers) is answered at once through `reply`, so the server
/// never waits on the check while the check waits on it, and a notification is passed over. The deadline is
/// the request's, not the last message's, and it is enforced after every receive and before that message is
/// handled: a receive hands back what the server had already queued even past the deadline, so handling what
/// it hands back — a progress report to answer, someone else's reply to pass over, or this request's own
/// answer — would keep the check working past its own wait on messages that arrived too late to count.
fn await_answer(
    messages: &Receiver<Value>,
    id: u64,
    method: &str,
    wait: Duration,
    reply: &mut dyn FnMut(&Value) -> Result<(), String>,
) -> Result<Value, String> {
    let deadline = Instant::now() + wait;
    let silent = || {
        format!(
            "the language server gave no answer to the `{method}` request within {} seconds: a check cannot read a verdict from a silent analyser",
            wait.as_secs()
        )
    };
    loop {
        let message = messages.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => silent(),
            mpsc::RecvTimeoutError::Disconnected => {
                format!("the language server closed its output before it answered the `{method}` request: a check cannot read a verdict from an analyser that is gone")
            }
        })?;
        if Instant::now() >= deadline {
            return Err(silent());
        }
        if message.get("method").is_some() {
            if let Some(asked) = message.get("id") {
                reply(&object([("jsonrpc", Value::from("2.0")), ("id", asked.clone()), ("result", Value::Null)]))?;
            }
            continue;
        }
        if message.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        if let Some(error) = message.get("error") {
            return Err(format!(
                "the language server refused the `{method}` request: {}",
                error.get("message").and_then(Value::as_str).unwrap_or("no message")
            ));
        }
        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
    }
}

/// One JSON-RPC message onto the server's stdin, framed as the protocol frames it.
fn send_message(stdin: &mut impl Write, message: &Value) -> Result<(), String> {
    let body = message.to_string();
    stdin
        .write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
        .map_err(|error| format!("cannot write to the language server: {error}"))?;
    stdin.flush().map_err(|error| format!("cannot flush the language server's stdin: {error}"))
}

/// One JSON-RPC message from the server's stdout, or `None` once the pipe closes or stops making sense.
fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut length = None;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).ok()? == 0 {
                return None;
            }
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            if let Some(value) = header.strip_prefix("Content-Length:") {
                length = value.trim().parse::<usize>().ok();
            }
        }
        let mut body = vec![0u8; length?];
        reader.read_exact(&mut body).ok()?;
        if let Ok(message) = serde_json::from_slice::<Value>(&body) {
            return Some(message);
        }
    }
}

/// The URI a file is named by to the server.
pub(crate) fn uri_of(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut uri = String::from("file://");
    for byte in absolute.to_string_lossy().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => uri.push(*byte as char),
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// A JSON object from ordered key-value pairs; `json!` is not usable here because its macro expands
/// through `unwrap`, which the workspace forbids outside tests.
pub(crate) fn object<const N: usize>(items: [(&str, Value); N]) -> Value {
    let mut fields = Map::new();
    for (key, value) in items {
        fields.insert(key.to_string(), value);
    }
    Value::Object(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_are_read_off_the_pipe_one_at_a_time() {
        let body = r#"{"id":1,"result":null}"#;
        let pipe = format!("Content-Length: {}\r\n\r\n{body}Content-Length: 2\r\n\r\n{{}}", body.len());
        let mut reader = std::io::Cursor::new(pipe.into_bytes());
        assert_eq!(read_message(&mut reader), Some(json!({"id": 1, "result": null})));
        assert_eq!(read_message(&mut reader), Some(json!({})));
        assert_eq!(read_message(&mut reader), None);
    }

    #[test]
    fn a_question_has_its_own_deadline_however_much_the_server_says_meanwhile() {
        // A server that reports progress every few milliseconds and never answers: the question must still
        // fail once its own wait is up, not wait on for as long as the server keeps talking.
        let (sender, messages) = mpsc::channel();
        let talker = thread::spawn(move || {
            for _ in 0..300 {
                if sender.send(json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3, "message": "Indexing"}})).is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        let asked = Instant::now();
        let answer = await_answer(&messages, 7, "textDocument/semanticTokens/full", Duration::from_millis(300), &mut |_| Ok(()));
        let waited = asked.elapsed();
        drop(messages);
        let _ = talker.join();
        assert!(answer.is_err_and(|error| error.contains("gave no answer to the `textDocument/semanticTokens/full` request")));
        assert!(waited < Duration::from_secs(2), "the question waited {waited:?}, past its own deadline, while the server talked on");
    }

    #[test]
    fn a_wait_that_ended_picks_nothing_up_from_the_queue() {
        // A zero wait has ended before it starts, and a receive that cannot wait can still hand back what
        // the server had already queued. Answering those queued messages is work the deadline ended: the
        // wait returns its timeout at once and answers nothing, however full the queue is.
        let (sender, messages) = mpsc::channel();
        sender.send(json!({"jsonrpc": "2.0", "id": 41, "method": "window/logMessage", "params": {"type": 3, "message": "Indexing"}})).unwrap();
        sender.send(json!({"jsonrpc": "2.0", "id": 7, "result": {"data": [1]}})).unwrap();
        let mut answered = 0;
        let answer = await_answer(&messages, 7, "textDocument/semanticTokens/full", Duration::ZERO, &mut |_| {
            answered += 1;
            Ok(())
        });
        assert!(
            answer.as_ref().is_err_and(|error| error.contains("gave no answer to the `textDocument/semanticTokens/full` request")),
            "the wait past its deadline still took an answer: {answer:?}"
        );
        assert_eq!(answered, 0, "a wait that ended answers nothing the server still had queued");
    }

    #[test]
    fn a_question_answers_what_the_server_asks_and_reads_its_own_answer() {
        let (sender, messages) = mpsc::channel();
        for message in [
            json!({"jsonrpc": "2.0", "id": 1, "method": "client/registerCapability", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 6, "result": "another question's"}),
            json!({"jsonrpc": "2.0", "id": 7, "result": {"data": [1]}}),
        ] {
            sender.send(message).unwrap();
        }
        let mut replies = Vec::new();
        let answer = await_answer(&messages, 7, "textDocument/semanticTokens/full", Duration::from_secs(5), &mut |reply| {
            replies.push(reply.clone());
            Ok(())
        });
        assert_eq!(answer, Ok(json!({"data": [1]})));
        assert_eq!(replies, [json!({"jsonrpc": "2.0", "id": 1, "result": null})], "the server's own request is answered at once");
        sender.send(json!({"jsonrpc": "2.0", "id": 8, "error": {"message": "no such document"}})).unwrap();
        assert_eq!(
            await_answer(&messages, 8, "textDocument/diagnostic", Duration::from_secs(5), &mut |_| Ok(())),
            Err("the language server refused the `textDocument/diagnostic` request: no such document".to_string())
        );
    }
}
