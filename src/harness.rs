//! Resolve questions with local evidence before spending a model call.
use crate::{active_session, backend::Backend, state};
use std::{env, path::Path};

struct Recipe {
    name: &'static str,
    aliases: &'static [&'static str],
    command: &'static str,
    note: &'static str,
}

macro_rules! recipe {
    ($name:literal, [$($alias:literal),*], $cmd:literal, $note:literal) => {
        Recipe { name: $name, aliases: &[$($alias),*], command: $cmd, note: $note }
    };
}

const RECIPES: &[Recipe] = &[
    recipe!("disk space", ["free disk space", "disk usage", "df"], "df -h", "Shows free and used space by mounted filesystem. It does not identify large individual files."),
    recipe!("folder sizes", ["largest folders", "biggest directories", "du"], "du -h --max-depth=1 . | sort -hr", "Shows sizes one level below the current directory. It may take time in large trees or skip unreadable entries."),
    recipe!("memory", ["free ram", "memory usage", "free -h"], "free -h", "Use the available column to estimate RAM still usable by applications."),
    recipe!("load", ["system load", "load average", "uptime"], "uptime", "Shows load averages over 1, 5, and 15 minutes, not CPU percentages."),
    recipe!("processes", ["highest cpu", "cpu usage", "ps"], "ps -eo pid,comm,%cpu,%mem --sort=-%cpu | head -n 11", "Lists the leading processes by CPU usage. It does not stop anything."),
    recipe!("distribution", ["linux version", "ubuntu version", "os version"], "cat /etc/os-release", "Prints the distribution name and release."),
    recipe!("kernel", ["kernel version", "uname"], "uname -r", "Prints the running kernel release, not the distribution version."),
    recipe!("package info", ["apt info", "apt package", "package version"], "apt-cache policy PACKAGE", "Replace PACKAGE with the package name. Uses the existing APT cache; it does not install or update anything."),
    recipe!("installed packages", ["list installed packages", "dpkg"], "dpkg-query -W", "Lists packages known to Debian/Ubuntu's local package database."),
    recipe!("service status", ["systemctl status", "check service"], "systemctl status SERVICE --no-pager", "Replace SERVICE with the unit name. Requires a systemd-based environment."),
    recipe!("failed services", ["failed units", "systemd failures"], "systemctl --failed --no-pager", "Lists systemd units in a failed state."),
    recipe!("service logs", ["journalctl", "systemd logs"], "journalctl -u SERVICE -n 50 --no-pager", "Replace SERVICE with the unit name. Output may depend on permissions and can contain private data."),
    recipe!("interfaces", ["local ip", "my ip", "ip address", "network interfaces"], "ip -brief address", "Lists local interfaces and assigned addresses, not your public IP address."),
    recipe!("routes", ["default gateway", "routing table"], "ip route", "Shows the system's IPv4 routes. Look for the default line."),
    recipe!("file permissions", ["inspect permissions", "file owner", "stat"], "stat -- FILE", "Replace FILE with the path to inspect its mode and owner without modifying it."),
    recipe!("find files", ["find a file", "filename search"], "find . -type f -iname 'PATTERN'", "Replace PATTERN with a name or glob such as '*.txt'. Searches under the current directory."),
    recipe!("file text", ["search file contents", "grep"], "grep -RIn -- 'PATTERN' .", "Replace PATTERN with a search pattern. Searches recursively and reports line numbers."),
    recipe!("block devices", ["list disks", "lsblk"], "lsblk -f", "Lists block devices, filesystem types, and mount points. Makes no changes."),
    recipe!("git status", ["repository status", "uncommitted changes"], "git status --short --branch", "Shows branch and working-tree status from inside a Git repository."),
    recipe!("current directory", ["working directory", "pwd"], "pwd", "Prints the current working directory. It does not change directories."),
    recipe!("command location", ["is a command installed", "locate an executable"], "command -v COMMAND", "Replace COMMAND with the shell command name. The shell may report a builtin, alias, function, or path."),
];

fn normalize(question: &str) -> String {
    question
        .to_ascii_lowercase()
        .replace(['\'', '’'], "")
        .split(|ch: char| !ch.is_alphanumeric() && ch != '-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn has(text: &str, phrase: &str) -> bool {
    text.match_indices(phrase).any(|(start, _)| {
        let end = start + phrase.len();
        (start == 0 || text.as_bytes()[start - 1] == b' ')
            && (end == text.len() || text.as_bytes()[end] == b' ')
    })
}

fn render(recipe: &Recipe) -> String {
    format!(
        "Linux reference: {}\n<cmd>{}</cmd>\n{} No command was run.",
        recipe.name, recipe.command, recipe.note
    )
}

fn exact(text: &str) -> Option<&'static Recipe> {
    RECIPES
        .iter()
        .find(|recipe| recipe.name == text || recipe.aliases.contains(&text))
}

/// Public reference material only, never a user's shell history.
pub fn augment(question: &str) -> String {
    let text = normalize(question);
    let mut hits = RECIPES
        .iter()
        .filter_map(|recipe| {
            std::iter::once(&recipe.name)
                .chain(recipe.aliases)
                .filter(|term| term.len() >= 6 && has(&text, term))
                .map(|term| term.len())
                .max()
                .map(|score| (std::cmp::Reverse(score), recipe))
        })
        .collect::<Vec<_>>();
    hits.sort_by_key(|(score, _)| *score);
    if hits.is_empty() {
        return question.to_owned();
    }
    let references = hits
        .iter()
        .take(3)
        .map(|(_, recipe)| render(recipe))
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("Question: {question}\n\nBundled Linux reference excerpts (general guidance, not observed system facts):\n{references}")
}

pub fn activity(dir: &Path, count: usize) -> String {
    let Ok(session) = active_session() else {
        return "No capture session is available here. In the shell you want Rook to observe, run `rook on` first. I can't reconstruct past commands.".into();
    };
    let rows = match state::events(dir, &session, count) {
        Ok(rows) => rows,
        Err(_) => {
            return "I couldn't read this shell's capture file. I won't guess what ran.".into()
        }
    };
    if rows.is_empty() {
        return "This shell has no captured commands yet. Run a command with capture on, then ask again. I didn't see what happened earlier.".into();
    }
    let active = env::var("ROOK_CAPTURE_ACTIVE").as_deref() == Ok("1");
    let mut out = format!(
        "Last {} captured command{} in this shell{}:\n",
        rows.len(),
        if rows.len() == 1 { "" } else { "s" },
        if active { "" } else { " (capture is off now)" },
    );
    for row in rows {
        use std::fmt::Write;
        let command = state::printable(&row.command, 2048);
        let at = state::printable(&row.at, 40);
        let _ = writeln!(out, "• {at} | exit {} | {command}", row.exit_code);
        if let Some(cwd) = row.cwd_after {
            let _ = writeln!(out, "  Directory after: {}", state::printable(&cwd, 1024));
        }
    }
    out.push_str("This record shows command text, exit status and (when captured) the directory afterward. It does not include command output or prove what files changed.");
    out
}

/// Triage a captured failure without inventing stderr or an exact diagnosis.
fn triage(dir: &Path) -> String {
    let Ok(session) = active_session() else {
        return "I don't have a capture session. Run rook on and reproduce the failure in this shell first.".into();
    };
    let failure = match state::latest_failure(dir, &session) {
        Ok(Some(event)) => event,
        Ok(None) => return "No failed command was recorded in this shell. I can't diagnose a failure I didn't see.".into(),
        Err(_) => return "I couldn't read this shell's failure history.".into(),
    };
    let hint = match failure.exit_code {
        126 => "Shells commonly use 126 when a command is found but can't be executed. Confirm the path and its permissions before changing anything.",
        127 => "Shells commonly use 127 when a command can't be found. Verify its spelling and whether it is on PATH before installing anything.",
        128..=255 => "Some programs use codes in this range for signal-related exits, but programs can also return them directly. The code alone doesn't establish the cause.",
        _ => "This code indicates a nonzero result, but its meaning depends on the command. Check that command's documentation and its actual error text.",
    };
    format!(
        "Captured failure (local evidence):\n{} | exit {}\n{}\nI did not capture stderr, so the cause is unconfirmed. Read the original error and redact sensitive details before sharing. I won't rerun the command.",
        state::printable(&failure.command, 2048), failure.exit_code, hint
    )
}

fn activity_question(text: &str) -> bool {
    // Match the observation being requested, not a single demo sentence.
    // The generic advice path does not have access to the session journal.
    [
        "what did i just",
        "what happened just now",
        "what have i been doing",
        "what ive been doing",
        "what ive been running",
        "what i just did",
        "what have i done",
        "what have i run",
        "what did i run",
        "what did i do",
        "what commands did i",
        "what just happened",
        "what happened in my terminal",
        "what happened in this terminal",
        "what was my last command",
        "what was the last command",
        "my recent commands",
        "my terminal history",
        "show my history",
        "show my terminal history",
        "recap my terminal",
        "summarize my shell",
        "recap my shell",
        "what ive done",
        "what i did",
        "what i ran",
        "what i typed",
        "what i executed",
        "what was i doing",
        "where did i go",
        "where i went",
        "what paths did i",
        "what directories did i",
        "which folder did i",
        "what command did i",
        "which commands have i",
        "what commands have i",
        "command history for this shell",
        "commands from this session",
    ]
    .iter()
    .any(|phrase| has(text, phrase))
        || (["did i", "have i", "i previously", "i just", "i last"]
            .iter()
            .any(|phrase| has(text, phrase))
            && [
                "run",
                "type",
                "execute",
                "navigate",
                "change directories",
                "cd",
            ]
            .iter()
            .any(|word| has(text, word)))
}

pub fn reset_requested(question: &str) -> bool {
    matches!(
        question.trim().to_ascii_lowercase().as_str(),
        "/reset" | "/clear" | "cls" | "clear"
    )
}

pub fn answer(dir: &Path, question: &str, backend: Option<&Backend>) -> Option<String> {
    let trimmed = question.trim();
    let text = normalize(trimmed);
    if [
        "who are you",
        "what are you",
        "whats your name",
        "who am i talking to",
    ]
    .contains(&text.as_str())
    {
        return Some("I'm Rook, your Linux terminal companion. I can recap captured activity from this shell or consult a model for general help. Use /model to see the configured model.".into());
    }
    if ["hi", "hey", "hello"].contains(&text.as_str()) {
        return Some(
            "Hi, I'm Rook. Ask about this shell, or use /linux for offline command help.".into(),
        );
    }
    if trimmed == "/output"
        || [
            "last command output",
            "output of my last command",
            "previous command output",
            "what did ls show",
            "what did ls print",
            "what did my command print",
        ]
        .iter()
        .any(|phrase| has(&text, phrase))
    {
        return Some("I don't capture stdout or stderr, so I can't tell you what the command printed. Paste the relevant output if you'd like help interpreting it.".into());
    }
    if trimmed == "/triage"
        || [
            "why did my last command fail",
            "why did that command fail",
            "what was my last error",
            "what command just failed",
        ]
        .contains(&text.as_str())
    {
        return Some(triage(dir));
    }
    if trimmed == "/activity" || activity_question(&text) {
        let single = text.contains("last command") || text.contains("what did i just run");
        return Some(activity(dir, if single { 1 } else { 8 }));
    }
    if trimmed == "/cwd"
        || [
            "where am i",
            "where am i now",
            "what is my current directory",
            "whats my current directory",
        ]
        .contains(&text.as_str())
    {
        return Some(env::current_dir().map_or_else(
            |_| "I couldn't read Rook's current directory.".into(),
            |path| {
                format!(
                    "Rook's current directory: {}",
                    state::printable(&path.to_string_lossy(), 1024)
                )
            },
        ));
    }
    if trimmed == "/model"
        || [
            "which model are you using",
            "what model are you using",
            "which model do you use",
            "what model do you use",
            "what model is running",
            "what model are you",
        ]
        .contains(&text.as_str())
    {
        return Some(backend.map_or_else(
            || "There is no usable active provider profile. Open Setup to review it.".into(),
            |backend| {
                format!(
                    "Configured model: {} · {} ({})",
                    backend.model,
                    backend.label(),
                    if backend.local { "local" } else { "remote" }
                )
            },
        ));
    }
    if let Some(topic) = trimmed.strip_prefix("/linux ") {
        return Some(exact(&normalize(topic)).map_or_else(
            || format!("No exact recipe for {topic}. Use /linux to see the supported topics."),
            render,
        ));
    }
    if trimmed == "/linux" {
        return Some(format!(
            "Offline Linux recipes: {}. Use /linux <topic>.",
            RECIPES
                .iter()
                .map(|recipe| recipe.name)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let topic = [
        "how do i check ",
        "how can i check ",
        "how do i see ",
        "how do i show ",
    ]
    .iter()
    .find_map(|prefix| text.strip_prefix(prefix));
    topic.and_then(exact).map(render)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipes_are_specific_and_bounded() {
        assert!(!augment("assess class names").contains("Linux reference"));
        assert!(augment("how do I inspect disk space and service logs?")
            .contains("journalctl -u SERVICE"));
        assert!(augment("how do I inspect disk space and service logs?").contains("df -h"));
        assert_eq!(augment("unrelated question"), "unrelated question");
    }

    #[test]
    fn matches_observation_requests_without_catching_linux_how_to() {
        assert!(activity_question(&normalize(
            "Can you tell me what I just did?"
        )));
        assert!(!activity_question(&normalize(
            "How do I view history on Ubuntu?"
        )));
    }
}
