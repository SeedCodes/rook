use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn rook(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rook"));
    cmd.env("ROOK_HOME", home)
        .env_remove("ROOK_SESSION")
        .env_remove("ROOK_CAPTURE_ACTIVE");
    cmd
}

fn output(home: &Path, args: &[&str]) -> Output {
    rook(home).args(args).output().unwrap()
}

fn success(result: Output) -> String {
    assert!(result.status.success(), "{:?}", result);
    String::from_utf8(result.stdout).unwrap()
}

fn error(result: Output) -> String {
    assert!(!result.status.success(), "{:?}", result);
    String::from_utf8(result.stderr).unwrap()
}

fn request(socket: &TcpStream) -> (String, Value) {
    let mut reader = BufReader::new(socket);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut size = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            size = length.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).unwrap();
    (first, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

type Request = (String, Value);
type Mock = (String, JoinHandle<Vec<Request>>);

fn mock(responses: Vec<(u16, Value)>) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let handle = thread::spawn(move || {
        let mut requests = Vec::new();
        for (status, reply) in responses {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "expected a request to Ollama");
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(err) => panic!("{err}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            requests.push(request(&socket));
            let body = reply.to_string();
            write!(socket, "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        requests
    });
    (format!("http://{addr}"), handle)
}

fn config(home: &Path, url: &str, allow_remote: bool) {
    fs::write(
        home.join("config.json"),
        json!({"ollama_url":url,"allow_remote":allow_remote,"timeout_secs":3}).to_string(),
    )
    .unwrap();
}

fn raw_answer(text: &str) -> Value {
    json!({"choices":[{"message":{"content":text}}]})
}

fn route(kind: &str) -> Value {
    raw_answer(&json!({"kind":kind}).to_string())
}

fn answer(text: &str) -> Value {
    raw_answer(&json!({"kind":"answer","text":text}).to_string())
}

fn capture(home: &Path, session: &str, code: &str, command: &str) {
    success(output(
        home,
        &[
            "capture",
            "--session",
            session,
            "--exit-code",
            code,
            "--",
            command,
        ],
    ));
}

#[test]
fn help_and_status_work_without_ollama_or_creating_data() {
    let parent = TempDir::new().unwrap();
    let home = parent.path().join("new");
    let help = success(output(&home, &["--help"]));
    assert!(help.contains("doctor"));
    assert!(!help.contains("capture  "));
    assert!(success(output(&home, &["status"])).contains("Capture  off"));
    assert!(!home.exists());
}

#[test]
fn query_does_not_include_context_unless_requested() {
    let home = TempDir::new().unwrap();
    let (url, server) = mock(vec![(200, answer("first")), (200, answer("second"))]);
    config(home.path(), &url, false);
    success(output(home.path(), &["scan"]));
    let snapshot_path = home.path().join("system.json");
    assert_eq!(
        fs::metadata(&snapshot_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let snapshot: Value =
        serde_json::from_str(&success(output(home.path(), &["context"]))).unwrap();
    assert_eq!(snapshot.as_object().unwrap().len(), 5);
    assert_eq!(
        success(output(home.path(), &["query", "what shell?"])).trim(),
        "first"
    );
    assert_eq!(
        success(output(home.path(), &["query", "--context", "what shell?"])).trim(),
        "second"
    );
    let requests = server.join().unwrap();
    assert!(requests[0].0.starts_with("POST /v1/chat/completions "));
    assert_eq!(requests[0].1["messages"].as_array().unwrap().len(), 2);
    assert!(requests[1].1["messages"][1]["content"]
        .as_str()
        .unwrap()
        .contains("memory_mib"));
}

#[test]
fn diagnose_sends_only_latest_failure_and_does_not_mix_shells() {
    let home = TempDir::new().unwrap();
    let (url, server) = mock(vec![(200, raw_answer("diagnosis"))]);
    config(home.path(), &url, false);
    capture(home.path(), "1-23", "1", "older case");
    capture(home.path(), "1-23", "2", "printf 'hello | world'");
    capture(home.path(), "1-23", "0", "successful");
    capture(home.path(), "1-23", "130", "interrupted");
    capture(home.path(), "2-23", "1", "another shell failure");
    let mut cmd = rook(home.path());
    assert_eq!(
        success(
            cmd.env("ROOK_SESSION", "1-23")
                .arg("explain")
                .output()
                .unwrap()
        )
        .trim(),
        "diagnosis"
    );
    let requests = server.join().unwrap();
    let context = requests[0].1["messages"][1]["content"].as_str().unwrap();
    assert!(context.contains("hello | world"));
    assert!(!context.contains("older case"));
    assert!(!context.contains("successful"));
    assert!(!context.contains("another shell"));
    assert_eq!(
        fs::metadata(home.path().join("sessions/1-23.jsonl"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn chat_resets_context_at_eof_and_never_executes_model_text() {
    let home = TempDir::new().unwrap();
    let marker = home.path().join("must-not-exist");
    let suggested = format!("<cmd>touch '{}'</cmd>\x1b[0m", marker.display());
    let (url, server) = mock(vec![
        (200, answer(&suggested)),
        (200, answer("second")),
        (200, answer("third")),
    ]);
    config(home.path(), &url, false);
    let mut child = rook(home.path())
        .arg("chat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"one\ntwo\n/reset\nthree\n")
        .unwrap();
    let stdout = success(child.wait_with_output().unwrap());
    assert!(stdout.contains("touch"));
    assert!(!stdout.contains('\x1b'));
    assert!(!marker.exists());
    let requests = server.join().unwrap();
    assert_eq!(requests[1].1["messages"].as_array().unwrap().len(), 4);
    assert_eq!(requests[2].1["messages"].as_array().unwrap().len(), 2);
}

#[test]
fn doctor_identifies_missing_and_installed_models() {
    let home = TempDir::new().unwrap();
    let (url, server) = mock(vec![
        (200, json!({"models":[]})),
        (200, json!({"models":[{"name":"gemma3:1b"}]})),
    ]);
    config(home.path(), &url, false);
    assert!(error(output(home.path(), &["doctor"])).contains("ollama pull gemma3:1b"));
    assert!(success(output(home.path(), &["doctor"])).contains("Ready"));
    assert!(server
        .join()
        .unwrap()
        .iter()
        .all(|request| request.0.starts_with("GET /api/tags ")));
    fs::write(home.path().join("config.json"), "{oops").unwrap();
    assert!(error(output(home.path(), &["doctor"])).contains("invalid"));
}

#[test]
fn remote_endpoints_require_explicit_opt_in_and_https() {
    let home = TempDir::new().unwrap();
    config(home.path(), "https://example.invalid/ollama", false);
    assert!(
        error(output(home.path(), &["query", "test"])).contains("remote Ollama endpoint blocked")
    );
    config(home.path(), "http://example.invalid", true);
    assert!(error(output(home.path(), &["doctor"])).contains("require HTTPS"));
    config(home.path(), "https://example.invalid/ollama", true);
    assert!(success(output(home.path(), &["status"])).contains("https://example.invalid/ollama"));
}

#[test]
fn clear_requires_confirmation_and_preserves_config_and_unrelated_files() {
    let home = TempDir::new().unwrap();
    config(home.path(), "http://localhost:11434", false);
    capture(home.path(), "3", "1", "false");
    success(output(home.path(), &["scan"]));
    fs::write(home.path().join("recording.log"), "legacy").unwrap();
    fs::write(home.path().join("sessions/keep.txt"), "keep").unwrap();
    assert!(error(output(home.path(), &["clear"])).contains("--yes"));
    assert!(home.path().join("recording.log").exists());
    success(output(home.path(), &["clear", "--yes"]));
    assert!(!home.path().join("system.json").exists());
    assert!(!home.path().join("recording.log").exists());
    assert!(!home.path().join("sessions/3.jsonl").exists());
    assert!(home.path().join("sessions/keep.txt").exists());
    assert!(home.path().join("config.json").exists());
}

#[test]
fn server_errors_fail_with_a_useful_exit_code() {
    let home = TempDir::new().unwrap();
    let (url, server) = mock(vec![(404, json!({})), (200, json!({})), (302, json!({}))]);
    config(home.path(), &url, false);
    assert!(error(output(home.path(), &["query", "a"])).contains("rook doctor"));
    assert!(error(output(home.path(), &["query", "b"])).contains("no answer"));
    assert!(error(output(home.path(), &["query", "c"])).contains("HTTP 302"));
    server.join().unwrap();
}

#[test]
fn compatible_profile_uses_its_api_prefix_and_lists_models() {
    let home = TempDir::new().unwrap();
    let (url, server) = mock(vec![
        (200, json!({"data":[{"id":"demo/model"}]})),
        (200, answer("custom provider reply")),
    ]);
    let url = format!("{url}/custom/v1/");
    success(output(
        home.path(),
        &[
            "providers",
            "add",
            "demo",
            "compatible",
            "--model",
            "demo/model",
            "--url",
            &url,
        ],
    ));
    assert!(success(output(home.path(), &["providers", "list"])).contains("Active profile: ollama"));
    success(output(home.path(), &["providers", "use", "demo"]));
    assert_eq!(
        success(output(home.path(), &["providers", "models"])).trim(),
        "demo/model"
    );
    assert_eq!(
        success(output(home.path(), &["query", "Explain something"])).trim(),
        "custom provider reply"
    );
    let requests = server.join().unwrap();
    assert!(requests[0].0.starts_with("GET /custom/v1/models "));
    assert!(requests[1]
        .0
        .starts_with("POST /custom/v1/chat/completions "));
    assert_eq!(requests[1].1["model"], "demo/model");
    assert!(error(output(home.path(), &["providers", "remove", "demo"])).contains("switch"));
    success(output(home.path(), &["providers", "use", "ollama"]));
    success(output(home.path(), &["providers", "remove", "demo"]));
}

#[test]
fn groq_profile_requires_key_and_explicit_remote_failure_confirmation() {
    let home = TempDir::new().unwrap();
    success(output(
        home.path(),
        &[
            "providers",
            "add",
            "fast",
            "groq",
            "--model",
            "example/model",
        ],
    ));
    success(output(home.path(), &["providers", "use", "fast"]));
    assert!(success(output(home.path(), &["status"])).contains("https://api.groq.com/openai/v1/"));
    let failed = rook(home.path())
        .env_remove("GROQ_API_KEY")
        .args(["query", "Explain something"])
        .output()
        .unwrap();
    assert!(error(failed).contains("set GROQ_API_KEY"));
    capture(home.path(), "8", "1", "false");
    let mut cmd = rook(home.path());
    let failed = cmd
        .env("ROOK_SESSION", "8")
        .arg("explain")
        .output()
        .unwrap();
    assert!(error(failed).contains("--send"));
    assert!(error(output(
        home.path(),
        &[
            "providers",
            "add",
            "bad",
            "groq",
            "--model",
            "foo",
            "--key-env",
            "gsk_not_an_environment_name"
        ]
    ))
    .contains("environment variable"));
    assert!(!fs::read_to_string(home.path().join("providers.json"))
        .unwrap()
        .contains("gsk_"));
}

#[test]
fn observed_activity_is_grounded_and_does_not_require_a_provider() {
    let home = TempDir::new().unwrap();
    config(home.path(), "http://127.0.0.1:1", false);
    capture(home.path(), "88", "0", "legacy row");
    success(output(
        home.path(),
        &[
            "capture",
            "--session",
            "88",
            "--exit-code",
            "0",
            "--cwd=/tmp/example",
            "--",
            "cd /tmp/example",
        ],
    ));
    capture(home.path(), "99", "0", "OTHER_SESSION_SECRET");
    let question = |text| {
        let mut cmd = rook(home.path());
        success(
            cmd.env("ROOK_SESSION", "88")
                .env("ROOK_CAPTURE_ACTIVE", "1")
                .args(["query", text])
                .output()
                .unwrap(),
        )
    };

    let recap = question("/activity");
    assert!(recap.contains("cd /tmp/example"));
    assert!(recap.contains("Directory after: /tmp/example"));
    assert!(recap.contains("legacy row"));
    assert!(recap.contains("does not include command output"));
    assert!(!recap.contains("OTHER_SESSION_SECRET"));
    assert!(success(output(home.path(), &["query", "/activity"])).contains("No capture session"));
    assert!(success(output(home.path(), &["query", "/model"])).contains("gemma3:1b"));
    assert!(
        success(output(home.path(), &["query", "/linux service logs"]))
            .contains("journalctl -u SERVICE")
    );
}

#[test]
fn offline_recap_does_not_leak_into_later_model_chat() {
    let home = TempDir::new().unwrap();
    let (url, server) = mock(vec![
        (200, route("activity")),
        (200, answer("generic advice")),
    ]);
    config(home.path(), &url, false);
    capture(home.path(), "42", "1", "SENSITIVE_CAPTURE_TEXT");
    let mut child = rook(home.path())
        .env("ROOK_SESSION", "42")
        .arg("chat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"What did I just do?\nCompare service status and service logs\n")
        .unwrap();
    assert!(success(child.wait_with_output().unwrap()).contains("SENSITIVE_CAPTURE_TEXT"));
    let requests = server.join().unwrap();
    assert!(!requests[0].1.to_string().contains("SENSITIVE_CAPTURE_TEXT"));
    let wire = requests[1].1.to_string();
    assert!(!wire.contains("SENSITIVE_CAPTURE_TEXT"));
    assert!(wire.contains("journalctl -u SERVICE"));
    assert!(wire.contains("systemctl status SERVICE"));
    assert!(wire.contains("not observed system facts"));
}

#[test]
fn triage_is_local_and_distinguishes_likely_causes_from_facts() {
    let home = TempDir::new().unwrap();
    config(home.path(), "http://127.0.0.1:1", false);
    capture(home.path(), "51", "127", "example_command");
    let mut cmd = rook(home.path());
    let answer = success(
        cmd.env("ROOK_SESSION", "51")
            .args(["query", "/triage"])
            .output()
            .unwrap(),
    );
    assert!(answer.contains("example_command | exit 127"));
    assert!(answer.contains("commonly use 127"));
    assert!(answer.contains("cause is unconfirmed"));
}

#[test]
fn all_bundled_recipe_topics_answer_offline() {
    let home = TempDir::new().unwrap();
    config(home.path(), "http://127.0.0.1:1", false);
    let catalog = success(output(home.path(), &["query", "/linux"]));
    let topics = catalog
        .trim()
        .strip_prefix("Offline Linux recipes: ")
        .unwrap()
        .strip_suffix(". Use /linux <topic>.")
        .unwrap();
    assert_eq!(topics.split(", ").count(), 21);
    for topic in topics.split(", ") {
        let recipe = success(output(home.path(), &["query", &format!("/linux {topic}")]));
        assert!(recipe.starts_with(&format!("Linux reference: {topic}")));
        assert!(recipe.contains("<cmd>") && recipe.contains("</cmd>"));
        assert!(recipe.contains("No command was run"));
    }
}

#[test]
fn semantic_recap_uses_only_the_route_and_never_echoes_an_invalid_reply() {
    let home = TempDir::new().unwrap();
    let (url, server) = mock(vec![
        (200, route("activity")),
        (200, route("last")),
        (200, route("output")),
        (200, route("identity")),
        (200, raw_answer("You ran fabricated-command")),
        (
            200,
            raw_answer(r#"{"kind":"activity","text":"fabricated-command"}"#),
        ),
    ]);
    config(home.path(), &url, false);
    capture(home.path(), "77", "0", "cd /tmp");
    capture(home.path(), "77", "0", "ls");
    let ask = |question| {
        let mut cmd = rook(home.path());
        success(
            cmd.env("ROOK_SESSION", "77")
                .args(["query", question])
                .output()
                .unwrap(),
        )
    };
    assert!(ask("Walk me back through how I got here").contains("cd /tmp"));
    assert!(ask("Maine sabse aakhri baar kya chalaya tha?").contains("Last 1 captured"));
    assert!(ask("Show what the listing printed").contains("don't capture stdout"));
    assert!(ask("Hey, who exactly is talking?").contains("I'm Rook"));
    let invalid = ask("Provide a recap of the previous steps");
    assert!(invalid.contains("not sure"));
    assert!(!invalid.contains("fabricated-command"));
    let extra_text = ask("Summarize the last few steps");
    assert!(extra_text.contains("cd /tmp"));
    assert!(!extra_text.contains("fabricated-command"));
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 6);
    assert!(requests
        .iter()
        .all(|request| !request.1.to_string().contains("cd /tmp")));
    assert_eq!(requests[0].1["response_format"]["type"], "json_schema");
}
