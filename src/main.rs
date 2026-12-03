mod backend;
mod harness;
mod providers;
mod semantic;
mod state;
mod workbench;

use backend::{Message, Result};
use clap::{Parser, Subcommand};
use providers::{Kind, Profile, Profiles};
use state::{Config, Event, Snapshot};
use std::{
    env,
    io::{self, IsTerminal, Write},
    path::Path,
    process::{Command, ExitCode},
};

#[derive(Parser)]
#[command(version, about = "Rook | The local-first Linux terminal copilot")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Ask a question without opening a chat
    Query {
        /// Include your local system snapshot in the request
        #[arg(long)]
        context: bool,
        #[arg(required = true)]
        question: Vec<String>,
    },
    /// Start a conversation in this terminal
    Chat {
        /// Include your local system snapshot in each request
        #[arg(long)]
        context: bool,
        question: Vec<String>,
    },
    /// Diagnose the last failed command captured in this shell
    #[command(visible_alias = "error")]
    Explain {
        /// Allow sending the captured command to the active remote provider
        #[arg(long)]
        send: bool,
        /// Include your local system snapshot in the request
        #[arg(long)]
        context: bool,
    },
    /// Save a minimal, local snapshot of your system
    Scan,
    /// Inspect exactly what Rook saved
    #[command(name = "context")]
    Context,
    /// Show recent commands captured in this shell
    History,
    /// Remove saved context and history, keeping your configuration
    Clear {
        /// Confirm deletion across all Rook sessions
        #[arg(long)]
        yes: bool,
    },
    /// Show configuration and capture state without contacting Ollama
    Status,
    /// Check the active provider and configured model
    Doctor,
    /// Open the full-screen terminal workbench
    Workbench,
    /// Manage named model provider profiles
    Providers {
        #[command(subcommand)]
        action: ProviderAction,
    },
    /// Open the configuration file in your editor
    Config,
    #[command(hide = true)]
    Capture {
        #[arg(long)]
        session: String,
        #[arg(long, allow_hyphen_values = true)]
        exit_code: i32,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(last = true)]
        command: String,
    },
}

#[derive(Subcommand)]
enum ProviderAction {
    List,
    Add {
        name: String,
        #[arg(value_enum)]
        kind: Kind,
        #[arg(long)]
        model: String,
        #[arg(long)]
        url: Option<String>,
        /// Name of an environment variable holding an API key, not the key
        #[arg(long)]
        key_env: Option<String>,
    },
    Use {
        name: String,
    },
    Remove {
        name: String,
    },
    Models {
        name: Option<String>,
    },
}

fn provider_action(dir: &Path, action: ProviderAction) -> Result<()> {
    let mut profiles = Profiles::load(dir)?;
    match action {
        ProviderAction::List => {
            println!("Active profile: {}", profiles.active_name());
            println!("ollama   Built-in profile (config.json)");
            for (name, profile) in profiles.entries() {
                println!(
                    "{name}   {:?}   {}",
                    profile.kind,
                    state::printable(&profile.model, 180)
                );
            }
        }
        ProviderAction::Add {
            name,
            kind,
            model,
            url,
            key_env,
        } => {
            profiles.add(
                dir,
                name,
                Profile {
                    kind,
                    model,
                    base_url: url,
                    key_env,
                },
            )?;
            println!("Profile saved. Use rook providers use <name> to activate it.");
        }
        ProviderAction::Use { name } => {
            profiles.activate(dir, &name)?;
            println!("Active profile: {name}");
        }
        ProviderAction::Remove { name } => profiles.remove(dir, &name)?,
        ProviderAction::Models { name } => {
            for model in profiles.backend(dir, name.as_deref())?.list_models()? {
                println!("{model}");
            }
        }
    }
    Ok(())
}

fn active_session() -> Result<String> {
    env::var("ROOK_SESSION")
        .map_err(|_| "no capture session found; source ~/.rook/rook.sh, then run rook on".into())
}

fn load_context(dir: &Path, include: bool) -> Result<Option<Snapshot>> {
    if include {
        Ok(Some(
            Snapshot::load(dir)?.ok_or("no system context saved; run rook scan first")?,
        ))
    } else {
        Ok(None)
    }
}

fn ask(
    dir: &Path,
    context: bool,
    question: String,
    event: Option<Event>,
    remote_confirmed: bool,
) -> Result<()> {
    // Built-in facts work even without an API key or usable provider.
    let backend = Profiles::load(dir).and_then(|profiles| profiles.backend(dir, None));
    if event.is_none() {
        if let Some(answer) = harness::answer(dir, &question, backend.as_ref().ok()) {
            println!("{answer}");
            return Ok(());
        }
    }
    let snapshot = load_context(dir, context)?;
    let backend = backend?;
    if event.is_some() && !backend.local && !remote_confirmed {
        return Err(
            "remote failure sharing needs confirmation; review it in rook workbench or pass --send"
                .into(),
        );
    }
    if event.is_some() {
        let mut messages = backend::messages(snapshot.as_ref(), event.as_ref())?;
        messages.push(Message::new("user", harness::augment(&question)));
        println!("{}", backend.ask(&messages)?);
    } else {
        let mut messages = semantic::messages(snapshot.as_ref())?;
        messages.push(Message::new("user", harness::augment(&question)));
        println!("{}", semantic::ask(dir, &backend, &messages)?.text());
    }
    Ok(())
}

fn chat(dir: &Path, context: bool, question: Vec<String>) -> Result<()> {
    let snapshot = load_context(dir, context)?;
    let backend = Profiles::load(dir)?.backend(dir, None)?;
    let mut messages = semantic::messages(snapshot.as_ref())?;
    let prefix = messages.len();
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();

    if interactive {
        println!(
            "ROOK  /  {}  /  {}\n/clear clears chat • /activity recaps this shell • /quit exits",
            backend.model,
            if context {
                "system context on"
            } else {
                "system context off"
            }
        );
    }

    let mut pending = if question.is_empty() {
        None
    } else {
        Some(question.join(" "))
    };
    loop {
        let input = if let Some(initial) = pending.take() {
            initial
        } else {
            if interactive {
                print!("you › ");
                io::stdout().flush()?;
            }
            let mut line = String::new();
            if io::stdin().read_line(&mut line)? == 0 {
                break;
            }
            line
        };
        match input.trim() {
            "" => continue,
            "/quit" | "exit" | "quit" => break,
            question if harness::reset_requested(question) => {
                messages.truncate(prefix);
                if interactive {
                    if io::stdout().is_terminal() {
                        print!("\x1b[2J\x1b[H");
                        io::stdout().flush()?;
                    }
                    println!("Conversation cleared.");
                }
            }
            question => {
                if let Some(answer) = harness::answer(dir, question, Some(&backend)) {
                    println!("{answer}");
                    continue;
                }
                messages.push(Message::new("user", harness::augment(question)));
                match semantic::ask(dir, &backend, &messages) {
                    Ok(semantic::Reply::Local(answer)) => {
                        println!("{answer}");
                        messages.pop();
                    }
                    Ok(semantic::Reply::General(answer)) => {
                        if interactive {
                            println!("rook › {answer}\n");
                        } else {
                            println!("{answer}");
                        }
                        messages.push(semantic::prior_reply(&answer));
                        if messages.len() > prefix + 16 {
                            messages.drain(prefix..prefix + 2);
                        }
                    }
                    Err(err) if interactive => {
                        messages.pop();
                        eprintln!("rook: {err}");
                    }
                    Err(err) => return Err(err),
                }
            }
        }
    }
    Ok(())
}

fn doctor(dir: &Path) -> Result<()> {
    let backend = Profiles::load(dir)?.backend(dir, None)?;
    println!("Config   {}", dir.join("config.json").display());
    println!(
        "Endpoint {} ({}, {})",
        backend.url(),
        backend.label(),
        if backend.local {
            "local"
        } else {
            "remote, explicitly enabled"
        }
    );
    println!("Model    {}", backend.model);
    if !backend.check_model()? {
        if backend.local && backend.kind == Kind::Ollama {
            return Err(format!("model not installed; run: ollama pull {}", backend.model).into());
        }
        return Err(
            "model not listed by the configured server; check its ID and your access".into(),
        );
    }
    println!("Ready. Try: rook query \"How do I check free disk space?\"");
    Ok(())
}

fn run(command: Option<Commands>) -> Result<()> {
    use clap::CommandFactory;
    let Some(command) =
        command.or_else(|| io::stdin().is_terminal().then_some(Commands::Workbench))
    else {
        Cli::command().print_help()?;
        println!();
        return Ok(());
    };
    let dir = state::data_dir()?;
    match command {
        Commands::Query { context, question } => {
            ask(&dir, context, question.join(" "), None, false)?
        }
        Commands::Chat { context, question } => chat(&dir, context, question)?,
        Commands::Explain { context, send } => {
            let session = active_session()?;
            let event = state::latest_failure(&dir, &session)?
                .ok_or("no failed commands captured in this shell; run rook on before reproducing the error")?;
            ask(&dir, context, "Diagnose the captured failed command. Use the exit code as a clue, not as proof. Ask for missing output if needed.".into(), Some(event), send)?;
        }
        Commands::Scan => {
            Snapshot::scan(&dir)?;
            println!("Saved a minimal system snapshot. Run rook context to review it.");
        }
        Commands::Context => match Snapshot::load(&dir)? {
            Some(snapshot) => println!("{}", serde_json::to_string_pretty(&snapshot)?),
            None => println!("No snapshot saved. Run rook scan to create one."),
        },
        Commands::History => println!("{}", harness::activity(&dir, 20)),
        Commands::Clear { yes } => {
            if !yes {
                return Err("this removes saved history and context for all shells; run rook clear --yes to confirm".into());
            }
            state::clear(&dir)?;
            println!("Saved context and command history removed. Config kept.");
        }
        Commands::Status => {
            let backend = Profiles::load(&dir)?.backend(&dir, None)?;
            println!(
                "Rook {}\nData     {}\nModel    {}\nEndpoint {}",
                env!("CARGO_PKG_VERSION"),
                dir.display(),
                backend.model,
                backend.url()
            );
            println!(
                "Snapshot {}",
                if Snapshot::load(&dir)?.is_some() {
                    "saved (included only with --context)"
                } else {
                    "not saved"
                }
            );
            println!(
                "Capture  {}",
                if env::var("ROOK_CAPTURE_ACTIVE").as_deref() == Ok("1") {
                    "on in this shell"
                } else {
                    "off"
                }
            );
            println!("Run rook doctor to check model availability.");
        }
        Commands::Doctor => doctor(&dir)?,
        Commands::Workbench => workbench::run(&dir)?,
        Commands::Providers { action } => provider_action(&dir, action)?,
        Commands::Config => {
            let path = Config::init(&dir)?;
            if io::stdin().is_terminal() && io::stdout().is_terminal() {
                let editor = env::var_os("VISUAL")
                    .or_else(|| env::var_os("EDITOR"))
                    .unwrap_or_else(|| "vi".into());
                if !Command::new(&editor).arg(&path).status()?.success() {
                    return Err("editor exited unsuccessfully".into());
                }
            } else {
                println!("{}", path.display());
            }
        }
        Commands::Capture {
            session,
            exit_code,
            cwd,
            command,
        } => {
            state::record(&dir, &session, &command, exit_code, cwd.as_deref())?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("rook: {err}");
            ExitCode::FAILURE
        }
    }
}
