use std::io::{self, IsTerminal, Write};

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use vexo_core::agent::{InProcessAgent, run_collect_trace};
use vexo_core::config::Config;
use vexo_core::distill;
use vexo_core::local_docs;
use vexo_core::shadow::ShadowSession;
use vexo_core::skills::{SkillRegistry, SkillSource};
use vexo_core::store::TraceStore;
use vexo_core::terminal_ctx;
use vexo_core::undo::{UndoStore, UndoTarget};
use vexo_core::updater::{self, CURRENT_VERSION, GITHUB_REPO};
use vexo_protocol::{ConfirmMode, EffortLevel, RunRequest};
use vexo_tui::app::{TuiOptions, run_inline_tui};
use vexo_tui::settings::run_settings_tui;

fn safe_terminal_text(s: &str) -> String {
    s.lines()
        .map(vexo_tui::text::sanitize_inline)
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ConfirmArg {
    Auto,
    #[value(alias = "all")]
    Safe,
    #[value(alias = "none")]
    Turbo,
}

impl From<ConfirmArg> for ConfirmMode {
    fn from(value: ConfirmArg) -> Self {
        match value {
            ConfirmArg::Auto => ConfirmMode::Auto,
            ConfirmArg::Safe => ConfirmMode::All,
            ConfirmArg::Turbo => ConfirmMode::None,
        }
    }
}

#[derive(Parser)]
#[command(
    name = "vexo",
    version = CURRENT_VERSION,
    about = "Minimal Linux terminal assistant for small and frontier LLMs"
)]
struct Cli {
    /// Run in inline mode (default)
    #[arg(short = 'i', long = "inline")]
    inline: bool,

    /// Override provider for this run (openrouter, gemini, openai, anthropic, ...)
    #[arg(long)]
    provider: Option<String>,

    /// Override model for this run
    #[arg(short = 'm', long)]
    model: Option<String>,

    /// Confirmation safety mode (auto, safe, turbo)
    #[arg(long, value_enum)]
    confirm: Option<ConfirmArg>,

    /// Override reasoning effort for this run (off, low, medium, high, xhigh)
    #[arg(long)]
    effort: Option<String>,

    /// Run in an isolated rootless shadow sandbox workspace
    #[arg(long)]
    shadow: bool,

    /// Commit shadow sandbox changes automatically in non-interactive mode
    #[arg(long)]
    commit_shadow: bool,

    /// Skip checking GitHub releases on startup
    #[arg(long)]
    no_update_check: bool,

    #[command(subcommand)]
    command: Option<Commands>,

    /// Optional prompt to run immediately
    prompt: Vec<String>,
}

#[derive(Subcommand)]
enum Commands {
    /// Open the interactive settings UI (provider, model, effort, mode, theme)
    Settings,
    /// Inspect saved execution traces
    Trace {
        /// Trace id to print (defaults to latest)
        id: Option<i64>,

        /// List recent traces
        #[arg(long)]
        list: bool,
    },
    /// Preview and restore file changes from previous runs
    Undo {
        /// List active undoable sessions and steps
        #[arg(long)]
        list: bool,

        /// Undo an entire session by ID
        #[arg(long)]
        session: Option<i64>,

        /// Undo a specific step ID (and any later steps in that session)
        #[arg(long)]
        step: Option<i64>,

        /// Apply undo without confirmation prompt
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// Distill a verified trace into an executable skill pack
    Distill {
        /// Trace ID to distill (defaults to latest trace)
        id: Option<i64>,

        /// Skill slug name
        #[arg(long)]
        name: String,
    },
    /// List or search installed skill packs
    Skills {
        /// Search skills via FTS5
        #[arg(long)]
        search: Option<String>,
    },
    /// List or build local offline OS documentation packs
    Docs {
        #[command(subcommand)]
        action: Option<DocsAction>,
    },
    /// Check for updates or install the latest release
    Update {
        /// Only check without installing
        #[arg(long)]
        check: bool,
    },
    /// Inspect or update configuration
    Config {
        /// Print current redacted config
        #[arg(long)]
        show: bool,

        /// Write default config file
        #[arg(long)]
        init: bool,

        /// Set key=value (provider, model, api_base, api_key, api_key_env, confirm_mode, effort, theme, search_provider, search_api_key, searxng_url, auto_update_check, escalation_model, vision_mode, max_steps)
        #[arg(long = "set")]
        set: Option<String>,
    },
    /// Print shell hook for terminal history capture
    Init {
        /// Shell name: bash, zsh, or fish
        shell: String,
    },
    /// Internal shell ring hook entrypoint
    #[command(name = "_ring", hide = true)]
    Ring {
        cwd: String,
        exit_code: i32,
        command: Vec<String>,
    },
}

#[derive(Subcommand)]
enum DocsAction {
    /// Show local documentation pack statuses
    List,
    /// Build a local FTS5 documentation pack from installed man pages / Python stdlib
    Install {
        /// Pack id: systemd, linux-man, python-stdlib, or all
        pack: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Some(Commands::Ring {
        cwd,
        exit_code,
        command,
    }) = &cli.command
    {
        let joined = command.join(" ");
        if !joined.trim().is_empty() {
            terminal_ctx::append_shell_ring(cwd, &joined, *exit_code)?;
        }
        return Ok(());
    }

    let confirm_override = cli.confirm.map(ConfirmMode::from);
    let effort_override = match cli.effort.as_deref() {
        Some(raw) => Some(EffortLevel::parse(raw).ok_or_else(|| {
            anyhow::anyhow!("invalid --effort '{raw}' (use off, low, medium, high, xhigh)")
        })?),
        None => None,
    };

    match cli.command {
        Some(Commands::Settings) => {
            let config = Config::load()?;
            if !io::stdout().is_terminal() {
                println!(
                    "Interactive settings require a TTY. Use `vexo config --show` or `vexo config --set key=value`."
                );
                return Ok(());
            }
            let before = config.clone();
            let updated = run_settings_tui(config).await?;
            if updated != before {
                println!("Settings saved to {}", Config::path()?.display());
            }
            Ok(())
        }
        Some(Commands::Trace { id, list }) => handle_trace(id, list),
        Some(Commands::Undo {
            list,
            session,
            step,
            yes,
        }) => handle_undo(list, session, step, yes),
        Some(Commands::Distill { id, name }) => handle_distill(id, &name),
        Some(Commands::Skills { search }) => handle_skills(search.as_deref()),
        Some(Commands::Docs { action }) => handle_docs(action),
        Some(Commands::Update { check }) => handle_update(check).await,
        Some(Commands::Config { show, init, set }) => handle_config(show, init, set),
        Some(Commands::Init { shell }) => {
            print!("{}", terminal_ctx::shell_init_script(&shell)?);
            Ok(())
        }
        Some(Commands::Ring { .. }) | None => {
            let mut config = Config::load()?;
            if let Some(ref prov) = cli.provider {
                config.switch_provider(prov)?;
            }
            if let Some(model) = cli.model.clone() {
                config.model = model;
            }
            if let Some(mode) = confirm_override {
                config.confirm_mode = mode;
            }
            if let Some(eff) = effort_override {
                config.effort = eff;
            }
            let prompt = if cli.prompt.is_empty() {
                None
            } else {
                Some(cli.prompt.join(" "))
            };

            if cli.shadow {
                let orig_cwd = std::env::current_dir()?;
                let shadow = ShadowSession::create(&orig_cwd)?;
                println!(
                    "Shadow sandbox active [{}]: {}",
                    shadow.strategy().label(),
                    shadow.work_dir().display()
                );
                std::env::set_current_dir(shadow.work_dir())?;
                let run_res = run_cli_session(
                    config,
                    cli.model,
                    confirm_override,
                    effort_override,
                    prompt,
                    cli.no_update_check,
                )
                .await;
                let _ = std::env::set_current_dir(&orig_cwd);
                let delta = shadow.compute_delta()?;
                println!("{}", delta.format_summary(shadow.strategy()));
                if !delta.is_empty() {
                    let commit_now = if io::stdin().is_terminal() && io::stdout().is_terminal() {
                        print!("Commit shadow changes to workspace? [c] commit  [d] discard: ");
                        let _ = io::stdout().flush();
                        let mut line = String::new();
                        let _ = io::stdin().read_line(&mut line);
                        matches!(
                            line.trim().to_ascii_lowercase().as_str(),
                            "c" | "y" | "yes" | "commit"
                        )
                    } else {
                        cli.commit_shadow
                    };
                    if commit_now {
                        let report = shadow.commit()?;
                        println!(
                            "Committed shadow changes: +{} ~{} -{} chmod {}",
                            report.added, report.modified, report.deleted, report.chmodded
                        );
                    } else {
                        println!("Discarded shadow changes.");
                    }
                }
                shadow.discard()?;
                run_res
            } else {
                run_cli_session(
                    config,
                    cli.model,
                    confirm_override,
                    effort_override,
                    prompt,
                    cli.no_update_check,
                )
                .await
            }
        }
    }
}

async fn run_cli_session(
    config: Config,
    model_override: Option<String>,
    confirm_mode_override: Option<ConfirmMode>,
    effort_override: Option<EffortLevel>,
    prompt: Option<String>,
    no_update_check: bool,
) -> Result<()> {
    if !io::stdout().is_terminal() {
        return run_non_interactive(config, prompt).await;
    }

    let update_info = if !no_update_check && config.auto_update_check {
        match updater::check_for_update(false).await {
            Ok(Some(info)) if updater::should_prompt() => Some(info),
            Ok(_) | Err(_) => None,
        }
    } else {
        None
    };

    run_inline_tui(
        config,
        TuiOptions {
            initial_prompt: prompt,
            model_override,
            confirm_mode_override,
            effort_override,
            update_info,
        },
    )
    .await
}

async fn run_non_interactive(config: Config, prompt: Option<String>) -> Result<()> {
    let Some(prompt) = prompt else {
        anyhow::bail!("stdout is not a TTY; pass a prompt argument for non-interactive mode");
    };
    if !config.has_required_credentials() {
        anyhow::bail!(
            "missing API key for provider '{}' ({})",
            config.provider,
            config.api_base
        );
    }
    let agent = InProcessAgent::new(config);
    let run = run_collect_trace(
        &agent,
        RunRequest {
            prompt,
            model_override: None,
            confirm_mode_override: None,
            effort_override: None,
            prior_turns: Vec::new(),
        },
    )
    .await;
    let card = run.record.summary;
    println!("vexo: {}", safe_terminal_text(&card.summary));
    for d in &card.details {
        println!("  - {}", safe_terminal_text(d));
    }
    if let Some(next) = &card.next_step {
        println!("  next: {}", safe_terminal_text(next));
    }
    Ok(())
}

fn handle_trace(id: Option<i64>, list: bool) -> Result<()> {
    let store = TraceStore::open_default()?;
    if list {
        let rows = store.list_recent(15)?;
        if rows.is_empty() {
            println!("No traces recorded yet.");
            return Ok(());
        }
        for rec in rows {
            let short_prompt: String = rec.prompt.chars().take(48).collect();
            println!(
                "#{:<4} {}  {}  | {}",
                rec.id,
                rec.created_at.get(..19).unwrap_or(&rec.created_at),
                rec.model,
                short_prompt
            );
        }
        return Ok(());
    }

    let rec = match id {
        Some(n) => store.get_trace(n)?,
        None => store.get_latest()?,
    };
    let Some(rec) = rec else {
        println!("Trace not found.");
        return Ok(());
    };

    println!("Trace #{}  {}  model={}", rec.id, rec.created_at, rec.model);
    if let (Some(pt), Some(ct)) = (rec.prompt_tokens, rec.completion_tokens) {
        println!("Tokens: prompt={pt} completion={ct}");
    }
    if rec.summary.ctx_saved_bytes >= 1024 {
        println!("Context saved: {} KB", rec.summary.ctx_saved_bytes / 1024);
    }
    println!("Prompt: {}", safe_terminal_text(&rec.prompt));
    if !rec.thinking.trim().is_empty() {
        println!("\nThinking:");
        println!("{}", safe_terminal_text(rec.thinking.trim()));
    }
    if !rec.steps.is_empty() {
        println!("\nSteps ({}):", rec.steps.len());
        for (i, step) in rec.steps.iter().enumerate() {
            let mark = if step.ok { "ok" } else { "fail" };
            println!(
                "  {}. [{}] {} - {}",
                i + 1,
                mark,
                step.tool,
                safe_terminal_text(&step.intent)
            );
            if let Some(cmd) = &step.command {
                println!("     $ {}", safe_terminal_text(cmd));
            }
            if let Some(code) = step.exit_code {
                println!("     exit={code}");
            }
            if !step.output.trim().is_empty() {
                for line in step.output.lines().take(20) {
                    println!("     | {}", safe_terminal_text(line));
                }
            }
        }
    }
    println!("\nSummary:");
    println!("  {}", safe_terminal_text(&rec.summary.summary));
    for d in &rec.summary.details {
        println!("  - {d}");
    }
    if let Some(next) = &rec.summary.next_step {
        println!("  next: {next}");
    }
    Ok(())
}

fn handle_undo(list: bool, session: Option<i64>, step: Option<i64>, yes: bool) -> Result<()> {
    let store = UndoStore::open_default()?;
    if list {
        let sessions = store.list_sessions(15)?;
        if sessions.is_empty() {
            println!("No active undo sessions recorded.");
            return Ok(());
        }
        for s in sessions {
            println!(
                "Session #{}  {}  ({} files)  prompt: {}",
                s.id,
                s.created_at.get(..19).unwrap_or(&s.created_at),
                s.unique_files,
                s.prompt.chars().take(64).collect::<String>()
            );
            for st in &s.steps {
                println!(
                    "  step #{} [{}] {} - {}",
                    st.id, st.tool, st.intent, st.status
                );
                for (path, kind) in &st.files {
                    println!("    [{kind}] {path}");
                }
            }
        }
        return Ok(());
    }

    let target = if let Some(step_id) = step {
        UndoTarget::Step(step_id)
    } else if let Some(sid) = session {
        UndoTarget::Session(sid)
    } else {
        UndoTarget::LatestSession
    };

    let preview = store.preview_restore(target)?;
    println!("{}", preview.format_human());
    let apply = if yes {
        true
    } else if io::stdin().is_terminal() {
        print!("Apply undo? [y/N]: ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    } else {
        false
    };

    if !apply {
        println!("Aborted (use --yes to apply non-interactively).");
        return Ok(());
    }
    let report = store.apply_restore(target)?;
    println!(
        "Undid {}: restored {} file(s), removed {} created file(s) across {} step(s).",
        report.scope_label, report.files_restored, report.files_deleted, report.steps_reverted
    );
    Ok(())
}

fn handle_distill(id: Option<i64>, name: &str) -> Result<()> {
    let trace_store = TraceStore::open_default()?;
    let rec = match id {
        Some(n) => trace_store.get_trace(n)?,
        None => trace_store.get_latest()?,
    };
    let Some(rec) = rec else {
        anyhow::bail!("no trace found to distill");
    };
    let skills_root = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("vexo")
        .join("skills");
    let res = distill::distill_trace_to_skill(&rec, name, &skills_root)?;
    println!(
        "Distilled trace #{} into @{} ({}/{} verified steps kept, {} dropped)",
        rec.id,
        res.skill_name,
        res.steps_kept,
        res.steps_kept + res.steps_dropped,
        res.steps_dropped
    );
    println!("Saved to: {}", res.skill_dir.display());
    println!("Use it in vexo with: @{}", res.skill_name);
    Ok(())
}

fn handle_skills(search: Option<&str>) -> Result<()> {
    let reg = SkillRegistry::load_default();
    if let Some(q) = search {
        println!("{}", reg.search(q, 10)?);
        return Ok(());
    }
    for sk in reg.list() {
        let src = match &sk.source {
            SkillSource::BuiltIn => "built-in",
            SkillSource::UserDir(_) => "user",
            SkillSource::WorkspaceDir(_) => "workspace",
        };
        println!(
            "@{:<14} [{}] {} - {}",
            sk.name, src, sk.title, sk.description
        );
        if !sk.triggers.is_empty() {
            let tr: Vec<&str> = sk.triggers.iter().take(6).map(String::as_str).collect();
            println!("    triggers: {}", tr.join(", "));
        }
    }
    Ok(())
}

fn handle_docs(action: Option<DocsAction>) -> Result<()> {
    match action.unwrap_or(DocsAction::List) {
        DocsAction::List => {
            println!("Live offline search (man pages + Python stdlib) works out of the box.");
            println!("Optional pre-built SQLite FTS5 packs:");
            for (pack, installed, size) in local_docs::list_pack_statuses() {
                let status = if installed {
                    format!("installed ({:.1} KiB)", size as f64 / 1024.0)
                } else {
                    "not built".to_string()
                };
                println!("  {:<16} {:<20} {}", pack.id, status, pack.description);
            }
            println!("Build with: vexo docs install <systemd|linux-man|python-stdlib|all>");
        }
        DocsAction::Install { pack } => {
            println!("{}", local_docs::install_pack(&pack)?);
        }
    }
    Ok(())
}

async fn handle_update(check_only: bool) -> Result<()> {
    println!("vexo {CURRENT_VERSION} ({GITHUB_REPO})");
    match updater::check_for_update(true).await? {
        None => {
            println!("Already up to date.");
            Ok(())
        }
        Some(info) => {
            if check_only {
                println!("Update available: v{} -> v{}", info.current, info.latest);
                if !info.release_url.is_empty() {
                    println!("Release: {}", info.release_url);
                }
                Ok(())
            } else {
                println!("Downloading v{} and verifying SHA256...", info.latest);
                let installed = updater::install_update(&info).await?;
                println!("Updated to v{installed}.");
                Ok(())
            }
        }
    }
}

fn handle_config(show: bool, init: bool, set: Option<String>) -> Result<()> {
    let mut cfg = Config::load()?;
    if init {
        cfg.save()?;
        println!("Config written to {}", Config::path()?.display());
    }
    if let Some(ref pair) = set {
        cfg.apply_kv(pair)?;
        cfg.save()?;
        println!("Updated {}", Config::path()?.display());
    }
    if show || (!init && set.is_none()) {
        print!("{}", cfg.redacted_display());
    }
    Ok(())
}
