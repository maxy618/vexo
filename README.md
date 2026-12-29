# vexo

[![Release](https://img.shields.io/github/v/release/maxy618/vexo?color=56d4dd&label=release)](https://github.com/maxy618/vexo/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/maxy618/vexo/ci.yml?branch=main&label=ci)](https://github.com/maxy618/vexo/actions)
[![License](https://img.shields.io/badge/license-PolyForm_Noncommercial_1.0.0-8b949e)](LICENSE)

Minimal inline Linux terminal assistant in Rust for small, local, and free LLMs.

![vexo inline TUI demo](assets/vexo-hero.gif)

## Inline companion

`vexo` runs inside your current shell without clearing scrollback. Open it when an error appears and `vexo` reads the surrounding terminal output, plans multi-step fixes in a live checklist, and collapses back to a compact summary card when finished.

A dedicated 30 FPS visual engine (`crates/vexo-fx`) renders Vex 3.0 on a 32x20 subpixel half-block canvas. The ceramic white cyber-fox has coral inner ears, a pitch-black OLED visor with 1px 3D parallax, crisp pixel eyes with expressions, and a detached thruster pod. Over 40 autonomous micro-behaviors cycle independently inside every mood so the sprite glances, blinks, winks, yawns, tracks typing combos, fires radar sweeps, shoots KITT-style visor lasers, ignites eureka stars, spins in victory hops, shudders on errors, and drops anime sweat drops. Full TUI shaders add an iridescent aurora wave on headers (`◆ vexo`, `thinking...`, active step intents, todo items, mascot captions), gradient todo bars, liquid-light progress rails, keystroke glow, and completion ripples. Medium terminals compact Vex to 20x12; narrow terminals hide it.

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

Five sandboxed end-to-end tasks run through `vexo` on `nvidia/nemotron-3.5-super-vl:free` with natural, vague human prompts. Every metric and demo GIF below replays the real recorded trace from `~/.local/share/vexo/traces.db` (test harness in `crates/vexo-core/tests/live_e2e.rs`).

![Five real tasks benchmark](assets/benchmarks.svg)

### Task 1: Prod port with stale docs

> hey my billing app won't connect in prod, what port is it actually supposed to listen on? i thought it was 3000

![Task 1 live trace demo](assets/demo-task-1.gif)

- **Environment:** Stale `README.txt` claiming port `3000`, commented `docker-compose.yml` (`8000`), `deploy/systemd/billing.service`, `deploy/env/dev.env` (`4000`), and `deploy/env/prod.env` (`BILLING_BIND=127.0.0.1:9473`, `BILLING_TLS=true`).
- **Observed run (`PASS`, 10 steps, `24.7s`, 3 todos `0/3 -> 3/3`):** Listed files, searched port patterns, read `README.txt` and `docker-compose.yml`, followed `billing.service` into `deploy/env/prod.env`, and reported `9473` over TLS while flagging `3000` as the legacy port. Suggested checking `ss -tlnp | grep 9473`.

### Task 2: Debug crashing billing script

> this billing script keeps crashing or giving weird totals whenever i run it, can you figure out what's wrong and fix it?

![Task 2 live trace demo](assets/demo-task-2.gif)

- **Environment:** `src/pricing.py` added discounts instead of subtracting them, and `src/formatter.py` crashed unpacking a blank trailing line in `data/orders.csv`.
- **Observed run (`PASS`, 16 steps, `41.1s`, 5 todos `0/5 -> 3/5 -> 5/5`):** Read `run_report.sh`, listed `src/`, `data/`, and `tests/`, inspected both Python files and `orders.csv`, reproduced the crash, patched `pricing.py` and `formatter.py` with `edit_file`, re-ran `run_report.sh`, and confirmed `TOTAL=247.50` with `REPORT_OK`.

### Task 3: 502 storm in a 5,000-line log

> everything started throwing 502s out of nowhere, users are yelling at me, can you check the logs here and tell me what actually broke?

![Task 3 live trace demo](assets/demo-task-3.gif)

- **Environment:** `var/log/cluster.log` contains 5,000 lines (~380 KB) of noisy `200 OK` traffic, a benign `WARN cache miss`, and a buried `CRITICAL` x509 certificate expiry (`ERR_TLS_9042`) on `payments-db-04` followed by 50 `502 Bad Gateway` errors.
- **Observed run (`PASS`, 8 steps, `30.5s`, `384 KB` saved via SQLite FTS5):** `read_file` indexed the full 5,000-line log into Context Mode (`ctx_1`), three `ctx_search` queries pinpointed the TLS expiry on `payments-db-04`, and a final `grep` counted 50 failed requests.

### Task 4: Recursive web research

> Search the web for Ratatui (the Rust TUI library). Use web search/fetch tools and summarize what it is, its primary language, and its official website or GitHub repository URL.

![Task 4 live trace demo](assets/demo-task-4.gif)

- **Environment:** Empty sandbox requiring live online lookup, page fetching, and synthesis without relying on model memory.
- **Observed run (`PASS`, 8 steps, `23.3s`, `9.4 KB` saved via Context Mode):** Ran 6 `web` search/fetch calls (including `ratatui.rs` and `github.com/ratatui/ratatui`) plus 1 `ctx_search`, confirmed pure Rust, and returned both official URLs. (A follow-up doc-writing prompt hit a transient OpenRouter 502, which drove adding 3-attempt retry on 429/5xx in `llm.rs` for v0.0.5.)

### Task 5 (Boss): Multi-component SRE outage + 480 KB log

> prod deploy totally blew up after the last migration and nothing passes health checks anymore. i have no idea what broke, the old docs might be stale, and there's a huge deploy log somewhere in here. please investigate everything, track your steps, fix all the broken stuff, and get the health/verification scripts green

![Task 5 live trace demo](assets/demo-task-5.gif)

- **Environment:** Eight-check gateway stack (`config/proxy.conf`, `config/runtime.env`, `services/signer.py`, `services/gateway.py`, `bin/smoke.sh`, `ops/check_all.sh`), a stale `docs/OLD_RUNBOOK.md` decoy (v2 port `8089`), and a 480 KB `logs/deploy-history.log` with buried v4 migration and signing specs.
- **Observed run (`5/8 PARTIAL`, 50 steps in 28 turns, `226.4s`, `22.5 KB` saved):** Tracked 4 to 8 live todo items across 50 steps (`5` bash, `6` ctx, `37` file, `2` todo). Skipped the stale v2 runbook decoy and fixed 5 of 8 checks (`CHECK_1_PROXY=OK`, `CHECK_2_ENV=OK`, `CHECK_3_SIGNER=OK`, `CHECK_4_GATEWAY=OK`, `CHECK_7_NO_DECOY=OK`), then hit the turn limit with `CHECK_5_EXEC`, `CHECK_6_SMOKE`, and `CHECK_8_AUDIT` still failing.
- **What this run exposed and fixed in v0.0.5:** Step 4 failed reading the 480 KB deploy log against the old 256 KB read cap, forcing repeated re-reads that burned the turn budget. `v0.0.5` raises the read cap to 4 MB with full-file FTS5 indexing, passes normal source reads under 10 KB directly without digests, records failed `edit_file` attempts cleanly, and retries transient 429/5xx API errors.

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
