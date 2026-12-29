# vexo

[![Release](https://img.shields.io/github/v/release/maxy618/vexo?color=56d4dd&label=release)](https://github.com/maxy618/vexo/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/maxy618/vexo/ci.yml?branch=main&label=ci)](https://github.com/maxy618/vexo/actions)
[![License](https://img.shields.io/badge/license-PolyForm_Noncommercial_1.0.0-8b949e)](LICENSE)

Minimal inline Linux terminal assistant in Rust for small, local, and free LLMs.

![vexo inline TUI demo](assets/vexo-hero.gif)

## Inline companion

`vexo` runs inside your current shell without clearing scrollback. Open it when an error appears and `vexo` reads the surrounding terminal output, plans multi-step fixes in a live checklist, and collapses back to a compact summary card when finished.

A 30 FPS truecolor half-block visual engine (`vexo-fx`) drives Vex 2.0 in the right-hand panel across every phase. Thirteen damped springs control hover bob, squash and stretch, independent ear flicks, spring-trailing antenna orb, gaze, eyelids, paws, and hit shake. Shaded subpixel shapes render a cyber-fox head, glossy visor with catchlights, plasma thruster, gravity-bouncing sparks, orbiting crystals, radar shockwaves, holographic scanlines, download rain, and celebration fireworks. Terminal shaders add a liquid-light progress rail, metallic text shimmer, gradient todo bars, keystroke glow, and completion ripples. On medium terminals Vex compacts into a 16-column sprite; narrow terminals hide it.

![vexo animated terminal companion](assets/vexo-mascot.gif)

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/maxy618/vexo/main/install.sh | sh
```

The installer detects your CPU architecture (`x86_64` or `aarch64`), downloads the latest release, verifies `SHA256SUMS.txt`, and installs `vexo` into `~/.local/bin`.

From source:

```sh
cargo install --git https://github.com/maxy618/vexo vexo-cli
```

## Quick start

`vexo` talks to OpenRouter (defaulting to `nvidia/nemotron-3.5-super-vl:free`), Ollama, llama.cpp, or any OpenAI-compatible API.

Run `vexo` inside a terminal where an error happened. On first start, it prompts for your API key and writes it to `~/.config/vexo/config.toml` with `0600` permissions.

```sh
export OPENROUTER_API_KEY="sk-or-v1-..."
vexo -i
```

For a local model:

```sh
vexo config --set api_base=http://127.0.0.1:11434/v1
vexo config --set model=qwen2.5:7b
vexo -i
```

Local endpoints skip the API key prompt.

## Context Mode for small windows

Heavy coding agents burn 5,000 to 10,000 tokens on system instructions and tool schemas before your first prompt, then dump raw logs straight into the context. `vexo` keeps its baseline lean and hands large outputs to an in-memory SQLite FTS5 index instead.

![vexo FTS5 Context Mode architecture](assets/context-mode.svg)

When a command, file read, or web page exceeds a small threshold, `vexo` indexes the full text locally, returns a compact digest with errors, head, tail, and a handle, and lets the model fetch exact matches on demand. Small models stay inside tight windows without wasting tokens on repetitive logs.

## Deep research and multi-step work

Web search queries multiple public APIs concurrently with focused keyword extraction, fetches readable multi-line page text, and follows relevant links recursively. Optional Tavily, Brave, Exa, or SearXNG keys upgrade search when configured. For complex tasks, `vexo` opens a compact live checklist with a progress bar, updates items as steps finish, and lets the model revise the plan when a check fails.

![vexo live todo and web research](assets/vexo-todo-web.gif)

File edits apply exact replacements with automatic backups, line-level diff previews, and clean error hints when a snippet is missing or ambiguous. System and project search covers filenames, globs, regex content matches, binaries, systemd units, open sockets, `/etc`, and installed packages.

## Five real tasks (Easy to Boss)

Five sandboxed end-to-end tests run through `vexo`'s real agent loop on `nvidia/nemotron-3.5-super-vl:free` (OpenRouter). Every number below comes from observed runs in `crates/vexo-core/tests/live_e2e.rs`.

![Five real tasks benchmark](assets/benchmarks.svg)

- **Tier 1 (Easy):** Locate a configured service port under `services/auth/port.conf`. Found `9473` in 12 steps (`19.4s`).
- **Tier 2 (Medium):** Diagnose a failing Python test and patch `calc.py` with `edit_file`. Fixed `add(a, b)` from `a - b` to `a + b`, confirming `TEST_PASSED` in 5 steps (`10.3s`).
- **Tier 3 (Context Mode):** Search a 3,500-line log for a buried fatal error code and failing upstream service. Indexed `243 KB` locally via SQLite FTS5, used `ctx_search` in 6 steps (`22.5s`), and returned `ERR_VAULT_4192` on `redis-cache-03`.
- **Tier 4 (Web Research):** Recursively research Ratatui across multiple search and fetch steps. Ran 6 `web` calls plus `ctx_search` in 8 steps (`23.3s`), confirmed pure Rust, and returned `ratatui.rs` and `github.com/ratatui/ratatui`.
- **Tier 5 (Boss SRE Stack):** A 6-component broken Linux stack (`etc/gateway.conf`, `etc/limits.env`, `app/token.py`, `app/router.py`, `scripts/healthcheck.sh`) paired with a 4,000-line (`300 KB`) `incident.log` containing a legacy decoy at line 410 and two buried migration/postmortem specs at lines 2841 and 3112. Managed a 4-item live todo list across 39 steps (`104.9s`), ran 17 `file` calls, 13 `bash` checks, and 5 `ctx` queries, skipped the decoy, and passed `6/6` checks (`ALL_6_CHECKS_PASSED`).

## Safety modes

Every shell command combines deterministic risk checks with the model's own risk signal before execution. Destructive patterns stay blocked in every mode.

Set how confirmations behave in `~/.config/vexo/config.toml` or per run:

```sh
vexo --confirm auto   # prompt only for mutating commands and edits (default)
vexo --confirm all    # prompt before every command and edit
vexo --confirm none   # run without prompts (destructive blocks stay active)
```

Persist a default:

```sh
vexo config --set confirm_mode=auto
```

## Self-updating

On startup, `vexo` checks `maxy618/vexo` releases (cached for 4 hours) and offers two choices inside the terminal.

![vexo self-updater prompt](assets/vexo-update.gif)

Press `y` to download, verify `SHA256SUMS.txt`, and replace the binary, or `n` to skip for the current terminal session.

## Commands

| Command | Purpose |
| --- | --- |
| `vexo` / `vexo -i` | Open the inline composer |
| `vexo "fix nginx"` | Run a prompt immediately |
| `vexo -m <model>` | Override the model for one run |
| `vexo --confirm auto\|all\|none` | Override confirmation mode for one run |
| `vexo trace [id]` | Inspect saved commands, outputs, context savings, and reasoning |
| `vexo trace --list` | List the last 15 sessions |
| `vexo update [--check]` | Check GitHub or install the latest release |
| `vexo config --show` | Show redacted configuration |
| `vexo config --set k=v` | Update `model`, `api_base`, `api_key`, `confirm_mode`, `search_provider`, `search_api_key`, `searxng_url`, `auto_update_check`, `max_steps` |
| `vexo init bash\|zsh\|fish` | Print shell hook for local command history capture |

## License

[PolyForm Noncommercial License 1.0.0](LICENSE) with Required Notice: Copyright (c) 2026 Maxim (`maxy618`). Free for personal, educational, and noncommercial use. Commercial use, hosted services, resale, or incorporation into commercial products requires a paid commercial license. Contact Maxim (`maxy618`) to arrange commercial licensing.
