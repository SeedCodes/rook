use chrono::Local;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, BufRead, BufReader, ErrorKind, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use sysinfo::System;

const EVENT_BYTES: usize = 2048;
const LOG_LIMIT: u64 = 64 * 1024;

pub fn data_dir() -> io::Result<PathBuf> {
    env::var_os("ROOK_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".rook")))
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "no home directory; set ROOK_HOME"))
}

pub fn ensure_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|err| {
            io::Error::new(
                ErrorKind::InvalidData,
                format!("invalid {}: {err}", path.display()),
            )
        }),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub fn write_json<T: Serialize>(path: &Path, name: &str, data: &T) -> io::Result<()> {
    ensure_dir(path)?;
    let destination = path.join(name);
    let temp = path.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        serde_json::to_writer_pretty(&mut file, data)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temp, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub model: String,
    pub ollama_url: String,
    pub allow_remote: bool,
    pub timeout_secs: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: "gemma3:1b".into(),
            ollama_url: "http://localhost:11434".into(),
            allow_remote: false,
            timeout_secs: 90,
        }
    }
}

impl Config {
    pub fn load(dir: &Path) -> io::Result<Self> {
        read_json(&dir.join("config.json")).map(|config| config.unwrap_or_default())
    }

    pub fn init(dir: &Path) -> io::Result<PathBuf> {
        ensure_dir(dir)?;
        let path = dir.join("config.json");
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut file) => {
                serde_json::to_writer_pretty(&mut file, &Self::default())?;
                file.write_all(b"\n")?;
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        Ok(path)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub os: String,
    pub shell: String,
    pub architecture: String,
    pub memory_mib: u64,
    pub scanned_at: String,
}

impl Snapshot {
    pub fn scan(dir: &Path) -> io::Result<Self> {
        let mut system = System::new();
        system.refresh_memory();
        let data = Self {
            os: System::long_os_version().unwrap_or_else(|| "Linux".into()),
            shell: env::var_os("SHELL")
                .and_then(|shell| {
                    PathBuf::from(shell)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "unknown".into()),
            architecture: env::consts::ARCH.into(),
            memory_mib: system.total_memory() / (1024 * 1024),
            scanned_at: Local::now().to_rfc3339(),
        };
        write_json(dir, "system.json", &data)?;
        Ok(data)
    }

    pub fn load(dir: &Path) -> io::Result<Option<Self>> {
        read_json(&dir.join("system.json"))
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Event {
    pub command: String,
    pub exit_code: i32,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd_after: Option<String>,
}

pub fn printable(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|ch| {
            matches!(ch, '\n' | '\t')
                || (!ch.is_control()
                    && !matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        })
        .take(limit)
        .collect()
}

pub fn event_path(dir: &Path, session: &str) -> io::Result<PathBuf> {
    if session.is_empty()
        || session.len() > 64
        || !session.bytes().all(|c| c.is_ascii_digit() || c == b'-')
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "invalid capture session ID",
        ));
    }
    Ok(dir.join("sessions").join(format!("{session}.jsonl")))
}

pub fn record(
    dir: &Path,
    session: &str,
    command: &str,
    exit_code: i32,
    cwd: Option<&str>,
) -> io::Result<()> {
    if command.trim().is_empty() || command.starts_with(' ') {
        return Ok(());
    }
    let path = event_path(dir, session)?;
    ensure_dir(&dir.join("sessions"))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    if file.metadata()?.len() >= LOG_LIMIT {
        file.set_len(0)?;
    }
    let event = Event {
        command: printable(command, EVENT_BYTES),
        exit_code,
        at: Local::now().to_rfc3339(),
        cwd_after: cwd.map(|path| printable(path, 1024)),
    };
    let mut row = serde_json::to_vec(&event)?;
    row.push(b'\n');
    file.write_all(&row)
}

pub fn events(dir: &Path, session: &str, count: usize) -> io::Result<Vec<Event>> {
    let path = event_path(dir, session)?;
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let skip = file.metadata()?.len().saturating_sub(LOG_LIMIT);
    file.seek(SeekFrom::Start(skip))?;
    let mut rows = BufReader::new(file);
    if skip > 0 {
        let mut partial = Vec::new();
        rows.read_until(b'\n', &mut partial)?;
    }
    let mut events = std::collections::VecDeque::new();
    for row in rows.lines() {
        let row = row?;
        if let Ok(event) = serde_json::from_str(&row) {
            if events.len() == count {
                events.pop_front();
            }
            if count > 0 {
                events.push_back(event);
            }
        }
    }
    Ok(events.into())
}

pub fn latest_failure(dir: &Path, session: &str) -> io::Result<Option<Event>> {
    Ok(events(dir, session, 4000)?
        .into_iter()
        .rev()
        .find(|event| !matches!(event.exit_code, 0 | 130)))
}

pub fn clear(dir: &Path) -> io::Result<()> {
    for name in [
        "system.json",
        "context.json",
        "recording.log",
        "recording.log.1",
        "terminal.log",
        "terminal.log.1",
        "recording_active",
        "last_cmd.txt",
        "last_error_cmd.txt",
        "last_error_code.txt",
        "inject.pipe",
        "inject.pipe.tmp",
    ] {
        match fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    let sessions = dir.join("sessions");
    match fs::read_dir(&sessions) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "jsonl")
                    && path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .is_some_and(|stem| event_path(dir, stem).is_ok())
                {
                    fs::remove_file(path)?;
                }
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}
