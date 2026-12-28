use std::io::IsTerminal;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use vexo_core::agent::{InProcessAgent, run_collect_trace};
use vexo_core::config::Config;
use vexo_core::terminal_ctx;
use vexo_core::updater::{self, CURRENT_VERSION, GITHUB_REPO};
use vexo_protocol::{ConfirmMode, RunRequest};
use vexo_tui::app::{TuiOptions, run_inline_tui};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ConfirmArg {
    Auto,
    All,
    None,
}

impl From<ConfirmArg> for ConfirmMode {
    fn from(value: ConfirmArg) -> Self {
        match value {
            ConfirmArg::Auto => ConfirmMode::Auto,
            ConfirmArg::All => ConfirmMode::All,
            ConfirmArg::None => ConfirmMode::None,
        }
    }
}

#[derive(Parser)]
#[command(
    name = "vexo",
    version = CURRENT_VERSION,
    about = "Minimal inline Linux terminal assistant for small and free LLMs"
)]
struct Cli {
    /// Run in inline mode (default)
    #[arg(short = 'i', long = "inline")]
    inline: bool,

    /// Override model for this run
    #[arg(short = 'm', long)]
    model: Option<String>,

    /// Confirmation mode for mutating commands and edits (auto, all, none)
    #[arg(long, value_enum)]
    confirm: Option<ConfirmArg>,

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
    /// Inspect saved execution traces
    Trace {
        /// Trace id to print (defaults to latest)
        id: Option<i64>,

        /// List recent traces
        #[arg(long)]
        list: bool,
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

        /// Set key=value (model, api_base, api_key, confirm_mode, search_provider, search_api_key, searxng_url, auto_update_check)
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

    match cli.command {
        Some(Commands::Trace { id, list }) => handle_trace(id, list),
        Some(Commands::Update { check }) => handle_update(check).await,
        Some(Commands::Config { show, init, set }) => handle_config(show, init, set),
        Some(Commands::Init { shell }) => {
            print!("{}", terminal_ctx::shell_init_script(&shell)?);
            Ok(())
        }
        Some(Commands::Ring { .. }) | None => {
            let mut config = Config::load()?;
            if let Some(model) = cli.model.clone() {
                config.model = model;
            }
            if let Some(mode) = confirm_override {
                config.confirm_mode = mode;
            }
            let prompt = if cli.prompt.is_empty() {
                None
            } else {
                Some(cli.prompt.join(" "))
            };

            if !std::io::stdout().is_terminal() {
                return run_non_interactive(config, prompt).await;
            }

            let update_info = if !cli.no_update_check && config.auto_update_check {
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
                    model_override: cli.model,
                    confirm_mode_override: confirm_override,
                    update_info,
                },
            )
            .await
        }
    }
}

async fn run_non_interactive(config: Config, prompt: Option<String>) -> Result<()> {
    let Some(prompt) = prompt else {
        anyhow::bail!("stdout is not a TTY; pass a prompt argument for non-interactive mode");
    };
    if !config.has_required_credentials() {
        anyhow::bail!(
            "missing API key for {}; run `vexo config --set api_key=...` or set OPENROUTER_API_KEY",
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
        },
    )
    .await;
    let card = run.record.summary;
    println!("vexo: {}", card.summary);
    for d in &card.details {
        println!("  - {d}");
    }
    if let Some(next) = &card.next_step {
        println!("  next: {next}");
    }
    Ok(())
}

fn handle_trace(id: Option<i64>, list: bool) -> Result<()> {
    let store = vexo_core::store::TraceStore::open_default()?;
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
    println!("Prompt: {}", rec.prompt);
    if !rec.thinking.trim().is_empty() {
        println!("\nThinking:");
        println!("{}", rec.thinking.trim());
    }
    if !rec.steps.is_empty() {
        println!("\nSteps ({}):", rec.steps.len());
        for (i, step) in rec.steps.iter().enumerate() {
            let mark = if step.ok { "ok" } else { "fail" };
            println!("  {}. [{}] {} - {}", i + 1, mark, step.tool, step.intent);
            if let Some(cmd) = &step.command {
                println!("     $ {cmd}");
            }
            if let Some(code) = step.exit_code {
                println!("     exit={code}");
            }
            if !step.output.trim().is_empty() {
                for line in step.output.lines().take(20) {
                    println!("     | {line}");
                }
            }
        }
    }
    println!("\nSummary:");
    println!("  {}", rec.summary.summary);
    for d in &rec.summary.details {
        println!("  - {d}");
    }
    if let Some(next) = &rec.summary.next_step {
        println!("  next: {next}");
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
