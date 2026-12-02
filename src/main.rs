use chrono::{Local, TimeZone};
use clap::{CommandFactory, Parser, Subcommand};
use regex::Regex;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use sysinfo::System;
use wait_timeout::ChildExt;
use walkdir::WalkDir;

const VERSION: &str = "0.1.0";

#[derive(Parser)]
#[command(name = "rook", about = "Rook — System-aware AI terminal copilot")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    Query { query: Vec<String> },
    Chat { chat: Vec<String> },
    Error,
    Scan,
    Status,
    Config,
    Update,
}

#[derive(Serialize, Deserialize, Clone)]
struct ChatMessage {
    role: String,
    content: String,
}

fn rook_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".rook")
}

fn config_path() -> PathBuf {
    rook_dir().join("config.json")
}

fn context_path() -> PathBuf {
    rook_dir().join("context.json")
}

fn load_json(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_else(|| json!({}))
}

fn run_shell(cmd: &str, timeout_secs: u64) -> String {
    let mut child = match Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return String::new(),
    };

    match child.wait_timeout(Duration::from_secs(timeout_secs)) {
        Ok(Some(_)) => {}
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            return String::new();
        }
        Err(_) => return String::new(),
    }

    let out = child.wait_with_output().ok();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn get_disk() -> Value {
    let output = run_shell("df -BG / | awk 'NR==2 {print $2,$3,$4}'", 5);
    let parts: Vec<_> = output.split_whitespace().collect();
    if parts.len() == 3 {
        json!({"total": parts[0], "used": parts[1], "free": parts[2]})
    } else {
        json!({"total": "0G", "used": "0G", "free": "0G"})
    }
}

fn list_limited_lines(cmd: &str, timeout: u64, limit: usize) -> Vec<String> {
    let output = run_shell(cmd, timeout);
    output
        .lines()
        .take(limit)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn get_home_structure() -> Value {
    let mut result = BTreeMap::<String, Vec<String>>::new();
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    if let Ok(entries) = fs::read_dir(&home) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = match path.file_name().and_then(|s| s.to_str()) {
                Some(n) => n,
                None => continue,
            };
            if name.starts_with('.') || name == "__pycache__" || name == "node_modules" {
                continue;
            }
            if !path.is_dir() {
                continue;
            }
            let mut subs = vec![];
            if let Ok(sub_entries) = fs::read_dir(&path) {
                for sub in sub_entries.flatten().take(10) {
                    if let Some(sub_name) = sub.file_name().to_str() {
                        if !sub_name.starts_with('.') {
                            subs.push(sub_name.to_string());
                        }
                    }
                }
            }
            result.insert(format!("~/{}", name), subs);
        }
    }
    serde_json::to_value(result).unwrap_or_else(|_| json!({}))
}

fn get_dotfiles() -> Value {
    let names = [
        ".zshrc",
        ".bashrc",
        ".gitconfig",
        ".env",
        ".vimrc",
        ".tmux.conf",
    ];
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let mut map = Map::new();
    for name in names {
        let p = home.join(name);
        if p.exists() {
            let content = fs::read_to_string(&p)
                .map(|s| s.chars().take(2000).collect::<String>())
                .unwrap_or_else(|_| "<unreadable>".to_string());
            map.insert(name.to_string(), Value::String(content));
        }
    }
    Value::Object(map)
}

fn get_git_repos() -> Value {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let mut repos = vec![];
    for entry in WalkDir::new(&home)
        .max_depth(5)
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.file_name() != ".git" || !entry.path().is_dir() {
            continue;
        }
        let repo = match entry.path().parent() {
            Some(p) => p,
            None => continue,
        };
        let rel = match repo.strip_prefix(&home) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if rel
            .components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        {
            continue;
        }
        let repo_s = repo.to_string_lossy().to_string();
        let remote = run_shell(
            &format!("git -C '{}' remote get-url origin 2>/dev/null", repo_s),
            3,
        );
        let branch = run_shell(
            &format!("git -C '{}' branch --show-current 2>/dev/null", repo_s),
            3,
        );
        repos.push(json!({"path": repo_s, "remote": remote, "branch": branch}));
        if repos.len() >= 20 {
            break;
        }
    }
    Value::Array(repos)
}

fn scan_system() -> Value {
    println!("▸ Scanning system...");
    let mut sys = System::new_all();
    sys.refresh_all();

    let os = run_shell("lsb_release -d 2>/dev/null | cut -f2", 3);
    let os_value = if os.is_empty() {
        System::long_os_version().unwrap_or_else(|| "unknown".to_string())
    } else {
        os
    };

    let package_managers: Vec<Value> = ["apt", "pip", "npm", "cargo"]
        .iter()
        .filter(|pm| !run_shell(&format!("command -v {}", pm), 2).is_empty())
        .map(|pm| Value::String((*pm).to_string()))
        .collect();

    let installed_packages = json!({
        "apt": list_limited_lines("dpkg --get-selections 2>/dev/null | grep -v deinstall | awk '{print $1}'", 8, 50),
        "pip": list_limited_lines("pip3 list --format=columns 2>/dev/null | tail -n+3 | awk '{print $1}'", 8, 50),
        "npm": list_limited_lines("npm list -g --depth=0 2>/dev/null | tail -n+2 | sed 's/.*── //' | sed 's/@.*//'", 8, 30),
        "cargo": list_limited_lines("ls ~/.cargo/bin/ 2>/dev/null", 5, 30)
    });

    let services_running = list_limited_lines("systemctl list-units --type=service --state=running --no-legend --no-pager 2>/dev/null | awk '{print $1}' | sed 's/.service$//'", 8, 20);
    let services_available = list_limited_lines("systemctl list-unit-files --type=service --no-legend --no-pager 2>/dev/null | awk '{print $1}' | sed 's/.service$//'", 8, 30);

    let path_bins = list_limited_lines(
        "echo $PATH | tr ':' '\n' | while read d; do [ -d \"$d\" ] && ls \"$d\" 2>/dev/null | head -5 | sed \"s#^#$d/#\"; done",
        8,
        30,
    );

    let env_vars: Vec<Value> = env::vars()
        .filter(|(k, _)| !k.starts_with('_'))
        .take(30)
        .map(|(k, _)| Value::String(k))
        .collect();

    let ctx = json!({
        "os": os_value,
        "kernel": System::kernel_version().unwrap_or_else(|| "unknown".to_string()),
        "shell": env::var("SHELL").unwrap_or_else(|_| "unknown".to_string()),
        "user": env::var("USER").unwrap_or_else(|_| "unknown".to_string()),
        "home": dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")).to_string_lossy().to_string(),
        "hostname": System::host_name().unwrap_or_else(|| "unknown".to_string()),
        "cpu": sys.cpus().first().map(|c| c.brand().to_string()).unwrap_or_else(|| "unknown".to_string()),
        "ram_gb": ((sys.total_memory() as f64) / (1024.0 * 1024.0 * 1024.0)).round() as i64,
        "disk": get_disk(),
        "package_managers": package_managers,
        "installed_packages": installed_packages,
        "path_binaries": path_bins,
        "home_structure": get_home_structure(),
        "dotfiles": get_dotfiles(),
        "services": {"running": services_running, "available": services_available},
        "env_vars": env_vars,
        "python_venvs": list_limited_lines("find ~ -name pyvenv.cfg 2>/dev/null | sed 's#/pyvenv.cfg##'", 8, 10),
        "docker_images": list_limited_lines("docker images --format '{{.Repository}}:{{.Tag}}' 2>/dev/null", 5, 20),
        "git_repos": get_git_repos(),
        "last_scanned": Local::now().to_rfc3339(),
    });

    let path = context_path();
    let _ = fs::create_dir_all(path.parent().unwrap_or_else(|| Path::new(".")));
    let _ = fs::write(
        &path,
        serde_json::to_string_pretty(&ctx).unwrap_or_else(|_| "{}".to_string()),
    );
    println!("▸ System context saved to {}", path.display());
    ctx
}

fn build_system_prompt(context: &Value) -> String {
    let ctx_str = if context.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
        let home_projects = context
            .get("home_structure")
            .and_then(|v| v.as_object())
            .map(|o| o.keys().take(10).cloned().collect::<Vec<_>>())
            .unwrap_or_default();

        let compact = json!({
            "os": context.get("os").cloned().unwrap_or_else(|| json!("")),
            "kernel": context.get("kernel").cloned().unwrap_or_else(|| json!("")),
            "shell": context.get("shell").cloned().unwrap_or_else(|| json!("")),
            "user": context.get("user").cloned().unwrap_or_else(|| json!("")),
            "hostname": context.get("hostname").cloned().unwrap_or_else(|| json!("")),
            "cpu": context.get("cpu").cloned().unwrap_or_else(|| json!("")),
            "ram_gb": context.get("ram_gb").cloned().unwrap_or_else(|| json!("")),
            "disk": context.get("disk").cloned().unwrap_or_else(|| json!({})),
            "package_managers": context.get("package_managers").cloned().unwrap_or_else(|| json!([])),
            "projects": home_projects,
        });
        serde_json::to_string_pretty(&compact).unwrap_or_else(|_| "{}".to_string())
    } else {
        "No system context available. Run: rook scan".to_string()
    };

    format!(
        "You are Rook. You help the user with their Linux terminal. The user has shared their system info with you (see below). Your job is to suggest shell commands that solve their problem.\n\nWhen the user asks a question, suggest a command wrapped in <cmd>...</cmd>. Keep your text very short (1-2 sentences). The command matters more than your explanation.\n\nExamples of good responses:\n- User: \"where is firefox\" -> Rook: Let me find it. <cmd>which firefox || find /usr -name \"firefox\" 2>/dev/null | head -3</cmd>\n- User: \"how much ram\" -> Rook: <cmd>free -h | grep Mem</cmd>\n- User: \"what's using disk\" -> Rook: <cmd>du -h --max-depth=1 / 2>/dev/null | sort -hr | head -10</cmd>\n- User: \"fix my wifi\" -> Rook: <cmd>nmcli device status</cmd>\n\nNever say you cannot access the system. The system info below is yours to use. Never invent output. If you need to check something, suggest a command that checks it. No markdown. No asterisks. No bullet points. No code fences. Plain text and <cmd> tags only.\n\nIf asked who you are: \"I'm Rook, your terminal copilot.\"\n\nSystem info: {}",
        ctx_str
    )
}

fn parse_response(text: &str) -> String {
    let no_lang = Regex::new(r"```[a-zA-Z]*\n?").unwrap();
    let mut out = no_lang.replace_all(text, "").to_string();
    out = out.replace("```", "");
    out.trim().to_string()
}

fn run_cmd(command: &str) -> (String, i32) {
    let mut child = match Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return (format!("[error: {}]", e), -1),
    };

    match child.wait_timeout(Duration::from_secs(30)) {
        Ok(Some(_)) => {
            let out = child.wait_with_output().ok();
            if let Some(o) = out {
                let mut text = String::new();
                text.push_str(String::from_utf8_lossy(&o.stdout).trim());
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                if !stderr.is_empty() {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&stderr);
                }
                (text, o.status.code().unwrap_or(-1))
            } else {
                ("[error reading output]".to_string(), -1)
            }
        }
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            ("[command timed out after 30s]".to_string(), -1)
        }
        Err(_) => ("[error waiting for command]".to_string(), -1),
    }
}

fn handle_response(resp: &str, messages: &mut Vec<ChatMessage>) {
    let cmd_re = Regex::new(r"<cmd>(.*?)</cmd>").unwrap();
    let before = cmd_re.split(resp).next().unwrap_or("").trim().to_string();
    if !before.is_empty() {
        println!("\x1b[1;32mRook:\x1b[0m {}", before);
    }

    for cap in cmd_re.captures_iter(resp) {
        let command = cap.get(1).map(|m| m.as_str().trim()).unwrap_or("");
        println!("\x1b[1;36m▸ {}\x1b[0m", command);
        let (output, exit_code) = run_cmd(command);
        if !output.is_empty() {
            println!("{}", output);
        }
        messages.push(ChatMessage {
            role: "assistant".to_string(),
            content: format!(
                "[command] {}\n[output] {}\n[exit code] {}",
                command, output, exit_code
            ),
        });
    }

    if !cmd_re.is_match(resp) && before.is_empty() {
        println!("\x1b[1;32mRook:\x1b[0m {}", resp);
    }

    messages.push(ChatMessage {
        role: "assistant".to_string(),
        content: resp.to_string(),
    });
}

fn call_ai(messages: &[ChatMessage], cfg: &Value) -> String {
    let model = cfg
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("gemma3:1b");
    let base_url = cfg
        .get("ollama_url")
        .and_then(Value::as_str)
        .unwrap_or("http://localhost:11434");
    let url = format!("{}/v1/chat/completions", base_url);

    let body = json!({
        "model": model,
        "messages": messages,
        "temperature": 0.3,
        "max_tokens": 512
    });

    let client = match Client::builder().timeout(Duration::from_secs(120)).build() {
        Ok(c) => c,
        Err(e) => return format!("API error: {}", e),
    };

    let resp = match client.post(url).json(&body).send() {
        Ok(r) => r,
        Err(e) => return format!("API error: {}", e),
    };

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().unwrap_or_default();
        return format!(
            "API error {}: {}",
            status,
            text.chars().take(200).collect::<String>()
        );
    }

    let data: Value = match resp.json() {
        Ok(v) => v,
        Err(e) => return format!("API error parsing response: {}", e),
    };

    data.get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|v| v.get("message"))
        .and_then(|v| v.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn ai_query(user_input: &str, mode: &str) -> String {
    let cfg = load_json(&config_path());
    let context = load_json(&context_path());
    let sys_prompt = build_system_prompt(&context);

    let user_msg = if mode == "error" {
        format!(
            "The user ran a command that failed. Diagnose the error and suggest a fix.\n\n{}",
            user_input
        )
    } else {
        user_input.to_string()
    };

    let messages = vec![
        ChatMessage {
            role: "system".to_string(),
            content: sys_prompt,
        },
        ChatMessage {
            role: "user".to_string(),
            content: user_msg,
        },
    ];

    parse_response(&call_ai(&messages, &cfg))
}

fn load_recording_with_dir(base: &Path, max_lines: usize) -> String {
    let path = base.join("recording.log");
    let Ok(mut text) = fs::read_to_string(path) else {
        return String::new();
    };

    let ansi_re = Regex::new(r"\x1b\[[0-9;]*[a-zA-Z]").unwrap();
    text = ansi_re.replace_all(&text, "").to_string();

    let start_re = Regex::new(r"Script started[^\n]*\n").unwrap();
    text = start_re.replace_all(&text, "").to_string();
    let done_re = Regex::new(r"Script done[^\n]*\n?").unwrap();
    text = done_re.replace_all(&text, "").to_string();
    text = text.replace("\r\n", "\n").replace('\r', "\n");

    let noise_patterns = [
        r"^=+\s*$",
        r"^\s*I am Cipher\s*$",
        r"^\s*Disciplined\s*\|.*$",
        r"^\s*Build\.\s*Learn\..*$",
        r"^\s*Focused\s*\|.*$",
        r"^\s*Relentless\s*\|.*$",
    ];

    for pat in noise_patterns {
        let re = Regex::new(pat).unwrap();
        text = re.replace_all(&text, "").to_string();
    }

    let lines: Vec<String> = text
        .lines()
        .map(|l| l.trim_end().to_string())
        .filter(|l| !l.trim().is_empty())
        .collect();

    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

fn load_recording(max_lines: usize) -> String {
    load_recording_with_dir(&rook_dir(), max_lines)
}

fn rotate_recordings() {
    for f in ["recording.log", "terminal.log"] {
        let p = rook_dir().join(f);
        if p.exists() {
            let _ = fs::write(p, "");
        }
    }
}

fn load_cmd_log_with_dir(base: &Path, max_lines: usize) -> String {
    let path = base.join("terminal.log");
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<_> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..]
        .iter()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '|');
            let ts = parts.next()?;
            let code = parts.next()?;
            let cmd = parts.next()?;
            if let Ok(epoch) = ts.parse::<i64>() {
                if let Some(dt) = Local.timestamp_opt(epoch, 0).single() {
                    return Some(format!("  {} [{}] {}", dt.format("%H:%M:%S"), code, cmd));
                }
            }
            Some(format!("  {}", line))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn load_cmd_log(max_lines: usize) -> String {
    load_cmd_log_with_dir(&rook_dir(), max_lines)
}

fn print_banner() {
    let cfg = load_json(&config_path());
    let model = cfg
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    println!(
        "\n\x1b[1;32mRook v{}\x1b[0m  \x1b[0;90mSystem-aware AI copilot\x1b[0m\n\x1b[0;90mModel: {} | Type 'exit' or Ctrl+D to quit\x1b[0m\n",
        VERSION, model
    );
}

fn cmd_query(query: &[String]) {
    let joined = query.join(" ");
    println!("{}", ai_query(&joined, "query"));
}

fn cmd_error() {
    use std::io::IsTerminal;
    if io::stdin().is_terminal() {
        eprintln!("Error: no payload on stdin. Expected JSON with command, exit_code, stderr.");
        std::process::exit(1);
    }

    let mut buf = String::new();
    if io::stdin().read_to_string(&mut buf).is_err() {
        eprintln!("Error: failed to read payload from stdin");
        std::process::exit(1);
    }

    let payload: Value = serde_json::from_str(&buf).unwrap_or_else(|_| json!({}));
    let prompt = format!(
        "Command: {}\nExit code: {}\nStderr:\n{}",
        payload
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("?"),
        payload
            .get("exit_code")
            .and_then(Value::as_i64)
            .unwrap_or(-1),
        payload.get("stderr").and_then(Value::as_str).unwrap_or("")
    );
    println!("{}", ai_query(&prompt, "error"));
}

fn cmd_status() {
    let cfg = load_json(&config_path());
    let ctx = load_json(&context_path());
    let recording = rook_dir().join("recording.log").exists();
    println!("  Version: {}", VERSION);
    println!(
        "  Model: {}",
        cfg.get("model")
            .and_then(Value::as_str)
            .unwrap_or("gemma3:1b")
    );
    println!(
        "  Ollama URL: {}",
        cfg.get("ollama_url")
            .and_then(Value::as_str)
            .unwrap_or("http://localhost:11434")
    );
    println!(
        "  Context: {}",
        if ctx.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
            "loaded"
        } else {
            "not scanned yet"
        }
    );
    if let Some(scanned) = ctx.get("last_scanned").and_then(Value::as_str) {
        println!("  Last scan: {}", scanned);
    }
    println!(
        "  Terminal recording: {}",
        if recording { "active" } else { "not active" }
    );
}

fn cmd_config() {
    let editor = env::var("EDITOR").unwrap_or_else(|_| "nano".to_string());
    let _ = Command::new(editor).arg(config_path()).status();
}

fn cmd_update() {
    println!("▸ Update requires git clone from the repository.");
    println!("  Run: git clone <repo-url> /tmp/rook && bash /tmp/rook/install.sh");
}

fn cmd_chat(initial_chat: &[String]) {
    let cfg = load_json(&config_path());
    let context = load_json(&context_path());
    let mut messages = vec![ChatMessage {
        role: "system".to_string(),
        content: build_system_prompt(&context),
    }];

    let recording = load_recording(100);
    let cmd_log = load_cmd_log(30);
    rotate_recordings();

    let mut parts = vec![];
    if !cmd_log.is_empty() {
        parts.push(format!(
            "Recent commands (timestamp | exit_code | command):\n{}",
            cmd_log
        ));
    }
    if !recording.is_empty() {
        parts.push(format!(
            "Terminal output:\n{}",
            recording.chars().take(2000).collect::<String>()
        ));
    }
    let terminal_ctx = parts.join("\n\n");

    if !terminal_ctx.is_empty() {
        messages.push(ChatMessage {
            role: "system".to_string(),
            content: format!(
                "Terminal context from the user's current session:\n{}",
                terminal_ctx
            ),
        });
    }

    print_banner();

    if !initial_chat.is_empty() {
        messages.push(ChatMessage {
            role: "user".to_string(),
            content: initial_chat.join(" "),
        });
        let resp = parse_response(&call_ai(&messages, &cfg));
        handle_response(&resp, &mut messages);
    } else {
        let greeting = "Hello! I'm Rook, your terminal copilot. What can I help you with?";
        println!("\x1b[1;32mRook:\x1b[0m {}\n", greeting);
        messages.push(ChatMessage {
            role: "assistant".to_string(),
            content: greeting.to_string(),
        });
    }

    loop {
        print!("\x1b[1;36myou ▸ \x1b[0m");
        let _ = io::stdout().flush();
        let mut user = String::new();
        if io::stdin().read_line(&mut user).is_err() {
            println!("\nBye.");
            break;
        }
        let user = user.trim().to_string();
        if user.is_empty() {
            continue;
        }
        if ["exit", "quit", "q"].contains(&user.to_lowercase().as_str()) {
            println!("Bye.");
            break;
        }

        messages.push(ChatMessage {
            role: "user".to_string(),
            content: user,
        });
        let resp = parse_response(&call_ai(&messages, &cfg));
        handle_response(&resp, &mut messages);
    }
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Some(Commands::Query { query }) => cmd_query(&query),
        Some(Commands::Chat { chat }) => cmd_chat(&chat),
        Some(Commands::Error) => cmd_error(),
        Some(Commands::Scan) => {
            let _ = scan_system();
        }
        Some(Commands::Status) => cmd_status(),
        Some(Commands::Config) => cmd_config(),
        Some(Commands::Update) => cmd_update(),
        None => {
            let _ = Cli::command().print_help();
            println!();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parse_response_removes_code_fences() {
        assert_eq!(parse_response("```bash\necho hello\n```"), "echo hello");
    }

    #[test]
    fn load_recording_filters_script_headers() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("recording.log"),
            "Script started on now\nhello\nScript done on now\n",
        )
        .unwrap();
        let out = load_recording_with_dir(dir.path(), 20);
        assert_eq!(out, "hello");
    }

    #[test]
    fn load_cmd_log_parses_rows() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("terminal.log"),
            "1780405450|0|echo $SHELL\n",
        )
        .unwrap();
        let out = load_cmd_log_with_dir(dir.path(), 10);
        assert!(out.contains("[0] echo $SHELL"));
    }

    #[test]
    fn build_prompt_handles_empty_context() {
        let p = build_system_prompt(&json!({}));
        assert!(p.contains("No system context available"));
    }

    #[test]
    fn build_prompt_includes_context_values() {
        let p = build_system_prompt(&json!({
            "os": "Ubuntu",
            "kernel": "x",
            "shell": "zsh",
            "user": "alice",
            "hostname": "box",
            "cpu": "Ryzen",
            "ram_gb": 16,
            "disk": {"total": "100G", "used": "20G", "free": "80G"},
            "package_managers": ["apt"],
            "home_structure": {"~/Desktop": []}
        }));
        assert!(p.contains("Ubuntu"));
        assert!(p.contains("Rook"));
        assert!(p.contains("<cmd>"));
    }
}
