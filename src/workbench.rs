use crate::{
    active_session,
    backend::{self, Backend, Message, Result},
    harness,
    providers::{Kind, Profile, Profiles},
    semantic,
    state::{self, Event, Snapshot},
};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event as TerminalEvent, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Color, Print, ResetColor, SetForegroundColor},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::{
    io::{self, IsTerminal, Write},
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};
use unicode_width::UnicodeWidthChar;

const MINT: Color = Color::Rgb {
    r: 111,
    g: 227,
    b: 180,
};
const DIM: Color = Color::Rgb {
    r: 155,
    g: 168,
    b: 178,
};
const AMBER: Color = Color::Rgb {
    r: 255,
    g: 196,
    b: 101,
};

struct Screen;

impl Screen {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let screen = Self;
        execute!(io::stdout(), EnterAlternateScreen, Hide)?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(io::stdout(), ResetColor, Show, LeaveAlternateScreen);
    }
}

const TABS: [&str; 4] = ["Chat", "Last failure", "Context", "Setup"];
const FIELDS: [&str; 4] = [
    "Profile name",
    "Model ID",
    "Base URL",
    "Key environment variable",
];

enum Reply {
    Local(String),
    Answer(String),
    Check(String),
    Models(String, Vec<String>),
}

struct Form {
    kind: Kind,
    field: usize,
    values: [String; 4],
}

impl Form {
    fn new(kind: Kind) -> Self {
        let (name, endpoint, key) = match kind {
            Kind::Groq => ("groq", "", "GROQ_API_KEY"),
            Kind::Compatible => ("custom", "", ""),
            Kind::Ollama => ("local", "http://localhost:11434", ""),
        };
        Self {
            kind,
            field: 0,
            values: [name.into(), String::new(), endpoint.into(), key.into()],
        }
    }

    fn save(&self, profiles: &mut Profiles, dir: &Path) -> Result<()> {
        let [name, model, base_url, key_env] = self.values.each_ref().map(|entry| entry.trim());
        profiles.add(
            dir,
            name.into(),
            Profile {
                kind: self.kind,
                model: model.into(),
                base_url: (!base_url.is_empty()).then(|| base_url.into()),
                key_env: (!key_env.is_empty()).then(|| key_env.into()),
            },
        )
    }
}

struct App<'a> {
    dir: &'a Path,
    profiles: Profiles,
    backend: Option<Backend>,
    failure: Option<Event>,
    snapshot: Option<Snapshot>,
    include: bool,
    tab: usize,
    selected: usize,
    input: String,
    turns: Vec<(String, String)>,
    diagnosis: Option<String>,
    local_answer: Option<String>,
    notice: String,
    pending: Option<Receiver<std::result::Result<Reply, String>>>,
    form: Option<Form>,
    picker: Option<(String, Vec<String>, usize)>,
    clear_armed: bool,
    scroll: usize,
}

impl<'a> App<'a> {
    fn new(dir: &'a Path) -> Result<Self> {
        let profiles = Profiles::load(dir)?;
        let (backend, notice) = match profiles.backend(dir, Some(profiles.active_name())) {
            Ok(backend) => (
                Some(backend),
                "Ask about your terminal, or open Setup to check your model.".into(),
            ),
            Err(err) => (None, err.to_string()),
        };
        let snapshot = Snapshot::load(dir)?;
        let failure = active_session()
            .ok()
            .map(|id| state::latest_failure(dir, &id))
            .transpose()?
            .flatten();
        Ok(Self {
            dir,
            profiles,
            backend,
            failure,
            snapshot,
            include: false,
            tab: 0,
            selected: 0,
            input: String::new(),
            turns: Vec::new(),
            diagnosis: None,
            local_answer: None,
            notice,
            pending: None,
            form: None,
            picker: None,
            clear_armed: false,
            scroll: 0,
        })
    }

    fn reset_chat(&mut self) {
        self.turns.clear();
        self.local_answer = None;
        self.input.clear();
        self.scroll = 0;
        self.notice = "Conversation cleared. Captured shell history was kept.".into();
    }

    fn send(&mut self, failure: bool) -> Result<()> {
        if !failure {
            if harness::reset_requested(&self.input) {
                self.reset_chat();
                return Ok(());
            }
            if let Some(answer) = harness::answer(self.dir, &self.input, self.backend.as_ref()) {
                // Keep captured command text out of the conversation sent to the provider.
                self.local_answer = Some(answer);
                self.input.clear();
                self.scroll = 0;
                self.notice = "Answered locally. Nothing sent to the model.".into();
                return Ok(());
            }
        }
        let backend = self
            .backend
            .clone()
            .ok_or("choose a usable profile in Setup first")?;
        let snapshot = self.snapshot.as_ref().filter(|_| self.include && !failure);
        let mut messages = if failure {
            backend::messages(snapshot, self.failure.as_ref())?
        } else {
            semantic::messages(snapshot)?
        };
        if failure {
            if self.failure.is_none() {
                return Err("no failed command captured in this shell".into());
            }
            messages.push(Message::new("user", "Explain the previewed failed command using its exit code. Ask for missing error output instead of guessing.".into()));
        } else {
            if self.input.trim().is_empty() {
                return Ok(());
            }
            for (question, answer) in &self.turns {
                messages.push(Message::new("user", question.clone()));
                messages.push(semantic::prior_reply(answer));
            }
            messages.push(Message::new("user", harness::augment(self.input.trim())));
        }
        let dir = self.dir.to_path_buf();
        self.start(
            move || {
                if failure {
                    backend.ask(&messages).map(Reply::Answer)
                } else {
                    semantic::ask(&dir, &backend, &messages).map(|answer| match answer {
                        semantic::Reply::Local(answer) => Reply::Local(answer),
                        semantic::Reply::General(answer) => Reply::Answer(answer),
                    })
                }
            },
            if failure {
                "Diagnosing…"
            } else {
                "Waiting for response…"
            },
        );
        Ok(())
    }

    fn start(&mut self, task: impl FnOnce() -> Result<Reply> + Send + 'static, notice: &str) {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(task().map_err(|err| err.to_string()));
        });
        self.pending = Some(rx);
        self.notice = notice.into();
    }

    fn receive(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        let reply = match rx.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("provider worker stopped unexpectedly".into()),
        };
        self.pending = None;
        match reply {
            Ok(Reply::Local(answer)) => {
                self.local_answer = Some(answer);
                self.input.clear();
                self.notice =
                    "Answer rendered locally. Shell capture stayed on this machine.".into();
            }
            Ok(Reply::Answer(answer)) if self.tab == 1 => {
                self.diagnosis = Some(answer);
                self.notice = "Diagnosis ready.".into();
            }
            Ok(Reply::Answer(answer)) => {
                let question = std::mem::take(&mut self.input);
                self.local_answer = None;
                self.turns.push((question, answer));
                if self.turns.len() > 8 {
                    self.turns.remove(0);
                }
                self.notice = "Reply ready. Use PageUp to read earlier messages.".into();
            }
            Ok(Reply::Check(result)) => self.notice = result,
            Ok(Reply::Models(name, models)) => {
                if models.is_empty() {
                    self.notice =
                        "This provider returned no models. For Ollama, pull a model first.".into();
                } else {
                    self.picker = Some((name, models, 0));
                    self.notice = "Select a model for this profile.".into();
                }
            }
            Err(err) => self.notice = err,
        }
        self.scroll = 0;
        true
    }

    fn handle(&mut self, code: KeyCode, keys: KeyModifiers) -> Result<bool> {
        if code == KeyCode::Char('c') && keys.contains(KeyModifiers::CONTROL) {
            return Ok(false);
        }
        if self.pending.is_some() {
            return Ok(true);
        }
        if let Some((name, models, selected)) = self.picker.as_mut() {
            match code {
                KeyCode::Esc => self.picker = None,
                KeyCode::Up => *selected = selected.saturating_sub(1),
                KeyCode::Down => *selected = (*selected + 1).min(models.len() - 1),
                KeyCode::Enter => {
                    self.profiles
                        .choose_model(self.dir, name, models[*selected].clone())?;
                    if name == self.profiles.active_name() {
                        self.backend = Some(self.profiles.backend(self.dir, Some(name))?);
                        self.turns.clear();
                        self.local_answer = None;
                        self.diagnosis = None;
                    }
                    self.notice = format!("Model saved: {}", models[*selected]);
                    self.picker = None;
                }
                _ => {}
            }
            return Ok(true);
        }
        if let Some(form) = &mut self.form {
            match code {
                KeyCode::Esc => self.form = None,
                KeyCode::Tab | KeyCode::Down => form.field = (form.field + 1) % FIELDS.len(),
                KeyCode::BackTab | KeyCode::Up => {
                    form.field = (form.field + FIELDS.len() - 1) % FIELDS.len()
                }
                KeyCode::Backspace => {
                    form.values[form.field].pop();
                }
                KeyCode::Char(ch)
                    if !ch.is_control()
                        && !keys.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    if form.values[form.field].len() < 512 {
                        form.values[form.field].push(ch);
                    }
                }
                KeyCode::Enter => {
                    form.save(&mut self.profiles, self.dir)?;
                    self.form = None;
                    self.notice = "Profile saved. Select it and press Enter to switch.".into();
                }
                _ => {}
            }
            return Ok(true);
        }
        match code {
            KeyCode::Esc => return Ok(false),
            KeyCode::F(2) => {
                self.tab = 0;
                self.local_answer = Some(harness::activity(self.dir, 8));
                self.notice = "Captured activity · scroll with PageUp / PageDown".into();
                self.scroll = 0;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.tab = (self.tab + if code == KeyCode::Tab { 1 } else { 3 }) % TABS.len();
                self.scroll = 0;
                self.clear_armed = false;
            }
            KeyCode::PageUp if self.tab == 0 && self.local_answer.is_none() => {
                self.scroll = self.scroll.saturating_add(8).min(2000);
            }
            KeyCode::PageDown if self.tab == 0 && self.local_answer.is_none() => {
                self.scroll = self.scroll.saturating_sub(8);
            }
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(8).min(2000),
            _ => match self.tab {
                0 => match code {
                    KeyCode::Enter => self.send(false)?,
                    KeyCode::Char('y') if keys.contains(KeyModifiers::CONTROL) => {
                        self.copy_command(false)?
                    }
                    KeyCode::Backspace => {
                        self.input.pop();
                    }
                    KeyCode::Char('l') if keys.contains(KeyModifiers::CONTROL) => {
                        self.reset_chat();
                    }
                    KeyCode::Char(ch)
                        if !ch.is_control()
                            && !keys.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            && self.input.len() < 8000 =>
                    {
                        self.input.push(ch);
                    }
                    _ => {}
                },
                1 => match code {
                    KeyCode::Enter => self.send(true)?,
                    KeyCode::Char('y') if keys.contains(KeyModifiers::CONTROL) => {
                        self.copy_command(true)?
                    }
                    KeyCode::Char('r') => {
                        self.failure = active_session()
                            .ok()
                            .map(|id| state::latest_failure(self.dir, &id))
                            .transpose()?
                            .flatten();
                        self.diagnosis = None;
                    }
                    _ => {}
                },
                2 => {
                    if code != KeyCode::Char('x') {
                        self.clear_armed = false;
                    }
                    match code {
                        KeyCode::Char('s') => {
                            self.snapshot = Some(Snapshot::scan(self.dir)?);
                            self.notice = "Snapshot saved locally.".into();
                        }
                        KeyCode::Char('i') if self.snapshot.is_some() => {
                            self.include = !self.include;
                            // Old answers may have incorporated context. Do not silently carry them over.
                            self.turns.clear();
                            self.local_answer = None;
                            self.notice =
                                "Context preference changed. Chat history cleared.".into();
                        }
                        KeyCode::Char('x') if self.clear_armed => {
                            state::clear(self.dir)?;
                            self.snapshot = None;
                            self.failure = None;
                            self.diagnosis = None;
                            self.include = false;
                            self.clear_armed = false;
                            self.turns.clear();
                            self.local_answer = None;
                            self.notice = "Saved context and history cleared.".into();
                        }
                        KeyCode::Char('x') => {
                            self.clear_armed = true;
                            self.notice = "Press x again to erase context and captured history in all shells.".into();
                        }
                        _ => {}
                    }
                }
                _ => match code {
                    KeyCode::Up => self.selected = self.selected.saturating_sub(1),
                    KeyCode::Down => {
                        self.selected = (self.selected + 1).min(self.profiles.entries().count())
                    }
                    KeyCode::Char('g') => self.form = Some(Form::new(Kind::Groq)),
                    KeyCode::Char('a') => self.form = Some(Form::new(Kind::Compatible)),
                    KeyCode::Char('o') => self.form = Some(Form::new(Kind::Ollama)),
                    KeyCode::Enter => {
                        let name = self.selected_profile().to_owned();
                        let backend = self.profiles.backend(self.dir, Some(&name))?;
                        self.profiles.activate(self.dir, &name)?;
                        self.backend = Some(backend);
                        self.turns.clear();
                        self.local_answer = None;
                        self.diagnosis = None;
                        self.include = false;
                        self.notice = format!("Switched to {name}. Chat cleared; context is off.");
                    }
                    KeyCode::Char('m') => {
                        let name = self.selected_profile().to_owned();
                        let backend = self.profiles.backend(self.dir, Some(&name))?;
                        self.start(
                            move || {
                                backend
                                    .list_models()
                                    .map(|names| Reply::Models(name, names))
                            },
                            "Loading model list…",
                        );
                    }
                    KeyCode::Char('t') => {
                        let backend = self
                            .profiles
                            .backend(self.dir, Some(self.selected_profile()))?;
                        self.start(
                            move || {
                                let ready = backend.check_model()?;
                                let text = if ready {
                                    format!(
                                        "{} is reachable and {} is listed.",
                                        backend.label(),
                                        backend.model
                                    )
                                } else if backend.local && backend.kind == Kind::Ollama {
                                    format!("Model missing. Run: ollama pull {}", backend.model)
                                } else {
                                    format!("Check model ID and access: {}", backend.model)
                                };
                                Ok(Reply::Check(text))
                            },
                            "Checking provider and model…",
                        );
                    }
                    _ => {}
                },
            },
        }
        Ok(true)
    }

    fn copy_command(&mut self, failure: bool) -> Result<()> {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let answer = if failure {
            self.diagnosis.as_deref()
        } else {
            match &self.local_answer {
                Some(answer) if answer.starts_with("Linux reference: ") => Some(answer.as_str()),
                Some(_) => None,
                None => self.turns.last().map(|turn| turn.1.as_str()),
            }
        };
        let command = answer
            .and_then(|value| value.split_once("<cmd>"))
            .and_then(|(_, right)| right.split_once("</cmd>"))
            .map(|(value, _)| value.trim())
            .filter(|value| !value.is_empty() && value.len() < 4096)
            .ok_or("there is no command suggestion to copy")?;
        print!("\x1b]52;c;{}\x07", STANDARD.encode(command));
        io::stdout().flush()?;
        self.notice = "Clipboard copy requested. Review the command before pasting.".into();
        Ok(())
    }

    fn selected_profile(&self) -> &str {
        self.selected
            .checked_sub(1)
            .and_then(|i| self.profiles.entries().nth(i))
            .map(|entry| entry.0)
            .unwrap_or("ollama")
    }

    fn render(&self, out: &mut impl Write) -> io::Result<()> {
        let (width, height) = terminal::size()?;
        queue!(out, MoveTo(0, 0), Clear(ClearType::All))?;
        if width < 24 || height < 10 {
            row(out, 0, width, AMBER, "Enlarge terminal · Esc")?;
            return out.flush();
        }
        let endpoint = self
            .backend
            .as_ref()
            .map(|b| if b.local { "local" } else { "remote" })
            .unwrap_or("setup needed");
        row(
            out,
            0,
            width,
            MINT,
            &format!(
                " ROOK  /  WORKBENCH    {} · {}",
                self.profiles.active_name(),
                endpoint
            ),
        )?;
        let capture = if std::env::var("ROOK_CAPTURE_ACTIVE").as_deref() == Ok("1") {
            "on"
        } else {
            "off"
        };
        row(
            out,
            1,
            width,
            DIM,
            &format!(
                " Capture: {capture}  ·  Context: {}  ·  Model: {}",
                if self.include { "on" } else { "off" },
                self.backend
                    .as_ref()
                    .map(|backend| backend.model.as_str())
                    .unwrap_or("not set")
            ),
        )?;
        let navigation = TABS
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                if i == self.tab {
                    format!("[{tab}]")
                } else {
                    (*tab).into()
                }
            })
            .collect::<Vec<_>>()
            .join("  ");
        row(
            out,
            3,
            width,
            MINT,
            if width >= 46 {
                &navigation
            } else {
                TABS[self.tab]
            },
        )?;

        let mut body = Vec::<(Color, String)>::new();
        let footer: &str;
        if let Some((name, models, selected)) = &self.picker {
            body.push((MINT, format!("Models for {name}")));
            let visible = usize::from(height.saturating_sub(10)).max(1);
            let start = selected.saturating_sub(visible - 1);
            for (index, model) in models.iter().enumerate().skip(start).take(visible) {
                body.push((
                    if index == *selected { MINT } else { DIM },
                    format!("{} {model}", if index == *selected { "›" } else { " " }),
                ));
            }
            footer = "↑/↓ select · Enter save · Esc back";
        } else if let Some(form) = &self.form {
            body.push((MINT, format!("Add {:?} profile", form.kind)));
            for (index, label) in FIELDS.iter().enumerate() {
                body.push((
                    if index == form.field { MINT } else { DIM },
                    format!(
                        "{} {label}: {}",
                        if index == form.field { "›" } else { " " },
                        form.values[index]
                    ),
                ));
            }
            body.push((
                DIM,
                "Only enter the key variable name here, not the secret.".into(),
            ));
            footer = "Tab field · Enter save · Esc back";
        } else {
            match self.tab {
                0 => {
                    if self.turns.is_empty() && self.local_answer.is_none() {
                        body.push((DIM, "Ask about Linux, recap this shell with /activity, or look up offline recipes with /linux.".into()));
                    }
                    if self.local_answer.is_none() {
                        for (question, answer) in &self.turns {
                            body.push((MINT, format!("You   {question}")));
                            body.push((
                                Color::Reset,
                                format!("Model advice  {}", display_answer(answer)),
                            ));
                            body.push((DIM, String::new()));
                        }
                    }
                    if let Some(answer) = &self.local_answer {
                        body.push((MINT, "LOCAL ANSWER · NO GENERATED SHELL FACTS".into()));
                        body.push((
                            Color::Reset,
                            if answer.starts_with("Linux reference: ") {
                                display_answer(answer)
                            } else {
                                answer.clone()
                            },
                        ));
                    }
                    footer = "Enter send · F2 activity · /linux · /model · Tab view";
                }
                1 => {
                    if let Some(failure) = &self.failure {
                        body.push((
                            AMBER,
                            format!(
                                "PRESS ENTER TO SEND TO {} · exit {}",
                                self.profiles.active_name(),
                                failure.exit_code
                            ),
                        ));
                        body.push((Color::Reset, failure.command.clone()));
                        body.push((
                            DIM,
                            "Rook sends this command and exit code, not the full shell history."
                                .into(),
                        ));
                        if let Some(answer) = &self.diagnosis {
                            body.push((Color::Reset, display_answer(answer)));
                        }
                    } else {
                        body.push((DIM, "No failure captured. Quit, run rook on, and reproduce the command in this shell.".into()));
                    }
                    footer = "Enter send · Ctrl+Y copy · r refresh · Tab view";
                }
                2 => {
                    if let Some(snapshot) = &self.snapshot {
                        body.push((
                            DIM,
                            format!(
                                "Saved {} · {} · {} · {} MiB",
                                snapshot.os,
                                snapshot.shell,
                                snapshot.architecture,
                                snapshot.memory_mib
                            ),
                        ));
                        body.push((DIM, format!("Scanned: {}", snapshot.scanned_at)));
                    } else {
                        body.push((
                            DIM,
                            "No system snapshot. Press s to save a minimal one.".into(),
                        ));
                    }
                    body.push((DIM, format!("Chat destination: {} ({endpoint}). No terminal output, dotfiles, or environment values are collected.", self.profiles.active_name())));
                    footer = "s scan · i include in chat · x clear · Tab view";
                }
                _ => {
                    body.push((MINT, "MODEL PROVIDERS".into()));
                    body.push((
                        if self.selected == 0 { MINT } else { DIM },
                        format!(
                            "{} ollama       Built in",
                            if self.selected == 0 { "›" } else { " " }
                        ),
                    ));
                    for (index, (name, profile)) in self.profiles.entries().enumerate() {
                        body.push((
                            if self.selected == index + 1 {
                                MINT
                            } else {
                                DIM
                            },
                            format!(
                                "{} {name}   {:?}   {}",
                                if self.selected == index + 1 {
                                    "›"
                                } else {
                                    " "
                                },
                                profile.kind,
                                profile.model
                            ),
                        ));
                    }
                    body.push((
                        DIM,
                        "Provider switches reset chat and context. No automatic fallback.".into(),
                    ));
                    footer = "↑/↓ select · Enter switch · t test · m models · g Groq · a custom · o Ollama";
                }
            }
        }
        let mut lines = Vec::new();
        for (color, value) in body {
            for line in wrap(&value, width.saturating_sub(2).into()) {
                lines.push((color, line));
            }
        }
        let available = usize::from(height.saturating_sub(9));
        let tail = if self.tab == 0 && self.local_answer.is_none() {
            lines.len().saturating_sub(available + self.scroll)
        } else {
            self.scroll.min(lines.len().saturating_sub(available))
        };
        for (y, (color, line)) in lines.iter().skip(tail).take(available).enumerate() {
            row(out, 5 + y as u16, width, *color, line)?;
        }
        if self.tab == 0 {
            let input = wrap(&self.input, width.saturating_sub(4).into());
            row(
                out,
                height - 4,
                width,
                MINT,
                &format!("› {}", input.last().map(String::as_str).unwrap_or("")),
            )?;
        }
        row(out, height - 3, width, AMBER, &self.notice)?;
        row(out, height - 2, width, DIM, footer)?;
        if width < 64 {
            row(
                out,
                height - 1,
                width,
                DIM,
                "Tab switches views · Esc quits",
            )?;
        }
        out.flush()
    }
}

fn display_answer(answer: &str) -> String {
    answer
        .replace("<cmd>", "\nSUGGESTED COMMAND · NOT RUN\n  ")
        .replace("</cmd>", "\n")
}

fn row(out: &mut impl Write, y: u16, width: u16, color: Color, value: &str) -> io::Result<()> {
    let text = state::printable(value, 24_000);
    let mut used = 0;
    let clipped: String = text
        .chars()
        .take_while(|ch| {
            if ch.is_control() {
                return false;
            }
            used += ch.width().unwrap_or_default();
            used < usize::from(width)
        })
        .collect();
    queue!(
        out,
        MoveTo(0, y),
        SetForegroundColor(color),
        Print(clipped),
        ResetColor
    )
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut used = 0;
    for ch in state::printable(text, 24_000).chars() {
        if ch == '\n' {
            lines.push(String::new());
            used = 0;
            continue;
        }
        let ch = if ch == '\t' { ' ' } else { ch };
        let size = ch.width().unwrap_or_default();
        if used + size > width && used > 0 {
            lines.push(String::new());
            used = 0;
        }
        if let Some(line) = lines.last_mut() {
            line.push(ch);
        }
        used += size;
    }
    lines
}

pub fn run(dir: &Path) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("workbench requires a terminal; use rook query for scripts".into());
    }
    let mut app = App::new(dir)?;
    let _screen = Screen::enter()?;
    let mut out = io::stdout().lock();
    let mut dirty = true;
    loop {
        dirty |= app.receive();
        if dirty {
            app.render(&mut out)?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(if app.pending.is_some() {
            75
        } else {
            450
        }))? {
            continue;
        }
        match event::read()? {
            TerminalEvent::Key(key) if key.kind != KeyEventKind::Release => {
                match app.handle(key.code, key.modifiers) {
                    Ok(false) => return Ok(()),
                    Ok(true) => {}
                    Err(err) => app.notice = err.to_string(),
                }
                dirty = true;
            }
            TerminalEvent::Resize(_, _) => dirty = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wraps_wide_unicode_and_removes_terminal_controls() {
        assert_eq!(super::wrap("a界b\nc\x1b", 3), ["a界", "b", "c"]);
    }
}
