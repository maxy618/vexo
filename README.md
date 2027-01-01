# vexo

![vexo](assets/banner-v1.gif)

[![Release](https://img.shields.io/github/v/release/maxy618/vexo?color=56d4dd&label=release)](https://github.com/maxy618/vexo/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/maxy618/vexo/ci.yml?branch=main&label=ci)](https://github.com/maxy618/vexo/actions)
[![License](https://img.shields.io/badge/license-PolyForm_Noncommercial_1.0.0-8b949e)](LICENSE)

Minimal inline Linux terminal assistant in Rust for small, local, and frontier models. `vexo` runs Code Mode (`execute`) over a per-call Unix socket, indexes large outputs in SQLite FTS5 Context Mode, queries live local Python runtimes and man pages offline, and ships as an `8.2 MiB` static binary.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/maxy618/vexo/main/install.sh | sh
```

The installer detects `x86_64` or `aarch64`, verifies `SHA256SUMS.txt`, and places `vexo` in `~/.local/bin`.

Build from source:

```sh
cargo install --locked --git https://github.com/maxy618/vexo vexo-cli
```

## Quick start

```sh
export OPENROUTER_API_KEY="sk-or-v1-..."
vexo
```

Run `vexo settings` (or press `Ctrl+P` in the TUI) to switch providers, models, reasoning effort, safety mode, theme, vision, search provider, and step budget. On first launch `vexo` writes `~/.config/vexo/config.toml` with `0600` permissions.

`vexo` supports 16 providers out of the box: OpenRouter, Google Gemini, Anthropic, OpenAI, DeepSeek, Groq, xAI, Mistral, Together AI, Fireworks AI, DeepInfra, Cerebras, Ollama, LM Studio, vLLM, and custom OpenAI-compatible endpoints. Local endpoints skip API key entry.

```sh
vexo --provider gemini -m gemini-3.5-flash
vexo --provider ollama -m qwen3:8b
```

![vexo settings UI](assets/demo-settings.gif)

## Dynamic inline TUI, live effort, safety modes, and Vex

`vexo` renders directly on your terminal background without a heavy enclosing box, using subtle pills for controls and status. While a run is active, `Ctrl+E` cycles reasoning effort live (`off`, `low`, `medium`, `high`, `max`) and `Ctrl+T` switches confirmation mode (`auto`, `safe`, `turbo`) with persistence to config. Terminal resize and accidental zoom are clamped so the inline view never overflows or corrupts scrollback.

When a run finishes, `vexo` emits a structured summary card with changed files, diff preview stats, `vexo undo` session ID, and trace ID, then opens an in-place scrollable follow-up chat that keeps multi-turn context until you press `Esc` or `Ctrl+C` on an empty prompt. Press `Enter` once during a run to queue a message, or twice on an empty input to interrupt and steer. Press `Ctrl+O` for the bounded, scrollable X-Ray inspector.

Focus rails breathe, composer wells carry a subtle aurora wash, separators flow, confirmation diffs get tinted `+`/`-` surfaces, and completed steps ripple into place. The living shell stays lightweight and blends into the transparent terminal canvas across every theme. The idle composer stays clean: skills live behind the `@` autocomplete instead of a permanent chip strip.

Confirmation cards render below the last chronological steps with `Left`/`Right` selection across `✓ Yes`, `◆ Guide`, and `✗ Cancel`. `Guide` opens an inline input for instructions before retrying. All 6 themes (`aurora`, `nord`, `tokyo-night`, `catppuccin`, `gruvbox`, `monochrome`) style the TUI and match Vex live.

Vex sits right beside the output column at adaptive dense, balanced, or mini tiers across `291` non-looping behaviors and `22` `SceneFx` effects. Particles and shock rings render onto an unclipped floating layer (`blit_overlay`) and restore every underlying cell when passing. While you type, Vex listens instead of mimicking keys.

![vexo inline workflow](assets/demo-inline-fix.gif)

![vexo live steering and Ctrl+O inspector](assets/demo-live-steer-inspector.gif)

![Vex behavior and SceneFx showcase](assets/demo-vex-showcase.gif)

## Local Rust command guard

Before a shell command or `execute` script runs, `vexo` parses it with a pure-Rust POSIX/bash lexer and AST analyzer (`crates/vexo-core/src/guard/`). There are no model files, ONNX runtimes, Python dependencies, GPU use, or network calls in the guard.

The guard normalizes quotes, backslashes, ANSI-C escapes, `${IFS}`, variables, command substitutions, `eval`, shell `-c`, `env`, and `base64`/`xxd` pipelines; tracks `cwd`; resolves `..`, globs, and symlinks; evaluates file writes, deletes, permissions, packages, services, firewall rules, databases, containers, cloud calls, git operations, and secrets; and inspects heredocs and referenced script files recursively.

Auto mode only asks for confirmation on real risk: edits under `/home`, `/srv`, `/var/www`, and `/tmp`, builds, tests, installs, routine service restarts, and read-only diagnostics pass directly. Writes to protected system paths (`/etc`, `/boot`, `/usr`, `/var/lib`, `/var/log`, `/lib`, `/bin`, `/sbin`, `/root`, `/opt`, `/proc`, `/sys`, `/dev`), destructive deletes, package removal, security/account changes, database/container destruction, secret reads or transfers, remote code, unsafe scripts, and ambiguous generated code require confirmation. Catastrophic actions such as root deletion, disk formatting, fork bombs, and downloaded code piped into a shell stay hard-blocked in every mode.

The guard is authoritative even when Code Mode uses `vexo.run_shell`, `vexo.edit_file`, or `vexo_call`; if the model writes a script and then runs it, the script content is inspected before execution. `ModelRisk` hints from an LLM can no longer downgrade or override the Rust verdict.

## Linux skills, `@` autocomplete, and per-skill FX

Type `@` anywhere in the composer to open the autocomplete menu. Navigate with `Up`/`Down`, insert with `Enter`/`Tab`, and dismiss with `Esc`. Valid `@skill`, `@screen`, and `@window` tokens render as inline pills; emails stay plain text. Each skill plays distinct multi-phase loading and ready animations for Vex before activating.

`vexo` ships 8 built-in Linux skills (`vexo skills`):

- `@systemd-ops`: unit status and logs, failed units, offline `systemd-analyze verify` and security exposure scoring, calendar validation, hardened `DynamicUser` unit generation, and boot blame.
- `@net-debug`: network snapshots, listening sockets, DNS/HTTP/TLS checks, nftables/iptables snapshots, and WireGuard audits.
- `@linux-rescue`: boot/kernel/unit triage, PipeWire/PulseAudio/ALSA diagnostics, storage/Btrfs health, SELinux AVC checks, Wayland session diagnostics, and recent package history.
- `@sec-audit`: consolidated security reports, listening ports, SSH daemon checks, sysctl flags, SUID search, file permissions, and unit exposure scoring.
- `@data`: CSV profiling, grouped aggregations, z-score anomaly detection, read-only SQLite schema inspection, safe queries, and PNG bar charts.
- `@sql`: PostgreSQL/MySQL/SQLite schema and query helpers, guarded read-only queries, SQLite integrity and query-plan checks, and backup/migration/restore workflow guidance.
- `@containers`: Docker/Podman container overview, health/restart/port/mount inspection, bounded logs, compose status/validation, and safe recreate guidance.
- `@media`: media probe, trim, transcode, audio/frame extraction, 2-pass palette GIF creation, and stream concatenation.

Omit `@skill` and triggers in English or Russian auto-match the right pack. Run `vexo distill --name <slug>` to promote a verified trace into a reusable skill under `~/.config/vexo/skills/`.

![vexo @skill autocomplete and inline pills](assets/demo-skills-autocomplete.gif)

![Vex per-skill animations](assets/demo-skill-fx-showcase.gif)

## Code Mode (`execute`) and SQLite FTS5 Context Mode

`vexo` exposes `execute` for Python (`import vexo`) and Bash (`vexo_call <method> <json>`) over an authenticated per-call Unix socket in an isolated process group. Inside one script, chain `read_file`, `edit_file`, `patch_config`, `set_contract`, `search_system`, `run_shell`, `web_search`, `web_fetch`, `ctx_ingest`, `ctx_search`, `todo`, `load_skill`, `inspect_os`, `docs_local`, `inspect_image`, `desktop_map`, `desktop_act`, and `desktop_screenshot`. Loaded skills mount automatically as `import vexo_skill`. The Rust guard inspects the script before execution and re-checks bridge calls; files written by the model are analyzed before they can be executed.

```python
import vexo

vexo.todo([
    {"id": "1", "title": "Index deploy log", "status": "in_progress"},
    {"id": "2", "title": "Patch service configs", "status": "pending"},
    {"id": "3", "title": "Verify stack", "status": "pending"},
])
log = vexo.read_file("var/log/deploy.log")
vexo.ctx_ingest("deploy.log", log)
hits = vexo.ctx_search("upstream_port")
for svc in ["billing", "worker", "gateway", "collector", "proxy"]:
    path = f"deploy/{svc}.conf"
    text = vexo.read_file(path)
    if "8080" in text:
        vexo.edit_file(path, target="8080", replacement="9440")
res = vexo.run_shell("bash tests/verify.sh")
vexo.todo([
    {"id": "1", "title": "Index deploy log", "status": "done"},
    {"id": "2", "title": "Patch service configs", "status": "done"},
    {"id": "3", "title": "Verify stack", "status": "done"},
])
print("VERIFY:", res["ok"], res["exit_code"])
```

Large outputs over `4800` bytes or `110` lines from shell commands, files, web pages, search results, and `execute` scripts index into an in-memory SQLite FTS5 database (`crates/vexo-core/src/ctx_store.rs`). `vexo` returns a compact digest with error lines, head, lossless tail, and a `ctx_N` handle. Baseline instructions and tool schemas stay under `2,900` prompt tokens.

![vexo Code Mode chain](assets/demo-code-mode.gif)

![vexo FTS5 Context Mode architecture](assets/compare-context-mode.svg)

![vexo FTS5 Context Mode demo](assets/demo-context-fts.gif)

## Safe edits, shadow sandbox, offline docs, and utilities

- **Safe edits and structured configs**: `edit_file` supports exact targets, symbol lookup, line ranges, and full-file rewrites, runs pre-write syntax validation, keeps `.bak` backups, and blocks protected system paths. `config_set` updates TOML, JSON, systemd/INI, `.env`, and sysctl files while preserving comments.
- **Rootless shadow sandbox**: pass `--shadow` to work inside a reflink (`FICLONE`), `fuse-overlayfs`, or copy sandbox. Commit changes with `--commit-shadow` or discard cleanly.
- **Transactional `vexo undo`**: `edit_file`, `config_set`, `run_shell`, and `execute` snapshot modified files in a SQLite + SHA-256 store. `vexo undo --list` inspects sessions and steps; `vexo undo --step <id>` or `--session <id>` restores atomically.
- **Persistent confirmation modes**: every shell command, `edit_file`/`config_set`, and `execute` script is classified by the pure-Rust guard. Auto confirms only dangerous system-changing actions, safe confirms every non-blocked action, and turbo skips prompts while hard blocks stay active. Use `Ctrl+T` in the TUI or `--confirm auto|safe|turbo`.
- **Offline `docs_local` and live runtime introspection**: `search_system(mode="docs_local")` searches installed man pages, optional SQLite FTS5 packs (`vexo docs install systemd|linux-man|python-stdlib|all`), and the running Python stdlib via live runtime introspection (`inspect.signature`, enums, C-extension attributes, and class constants). When a Python traceback hits an unknown module or `__annotate__` error, `vexo` auto-loads matching offline runtime docs and retains them in context.
- **Adaptive host telemetry, desktop control, and watchdog**: `os_delta` correlates failed units, journal errors, config edits, and package changes across windows (`15m`, `1h`, `boot`, `last_boot`). `@screen`/`@window` pulls an AT-SPI2 UI map capped at 50 elements and drives click, focus, type, launch, and move. Verification contracts validate completion off-context before `finish()`, and `AgentWatchdog` scales step budgets and interrupts probe loops.
- **2-choice self-updater**: on startup `vexo` checks `maxy618/vexo` releases (cached 4 hours) and prompts with two choices: `Update now` or `Skip`.

![vexo safety confirmation](assets/demo-safety-confirm.gif)

![vexo todo and research workflow](assets/demo-research-todo.gif)

![vexo 2-choice self-updater](assets/demo-self-update.gif)

## Architecture and footprint vs OpenCode

![vexo vs OpenCode footprint](assets/compare-footprint.svg)

![vexo vs OpenCode architecture](assets/compare-architecture.svg)

## Local benchmarks (v1.3.0, release build)

Measured on an x86_64 Linux workstation with `--release` builds:

| Path | Latency |
| --- | --- |
| Pure-Rust command guard, simple shell command | `5.3 µs/command` |
| Pure-Rust command guard, obfuscated compound shell | `10.6 µs/command` |
| Pure-Rust command guard, Python Code Mode check | `13.0 µs/check` |
| Inline TUI render, idle composer (`100×12`) | `61.9 µs/frame` |
| Inline TUI render, working steps (`100×12`) | `50.1 µs/frame` |

Release binary: `8.2 MiB` static x86_64 build.

## Live Benchmarks: vexo v1.1.0 vs OpenCode v2.6.7 (historical baseline)

This 10-task head-to-head run was measured live on `nvidia/nemotron-3.5-super-vl:free` via OpenRouter across identical sandboxes, natural user prompts, and strict deterministic verifiers. It is kept as the measured baseline; v1.3.0 keeps the same agent core, context mode, guard, and skills while upgrading the inline TUI.

![vexo v1.1.0 vs OpenCode v2.6.7 head-to-head](assets/compare-head-to-head.svg)

| Run | vexo v1.1.0 | OpenCode v2.6.7 |
| --- | --- | --- |
| Baseline probe (`"Reply with just OK."`) | `2,839` prompt tok (`2.4x` fewer), `0.88s`, `8.0 MiB` static binary | `6,717` prompt tok, `2.31s`, `258.7 MiB` binary (`33x` larger) |
| T1: Production port lookup | `PASS` (`6` steps, `14.2s`, `9,613` in tok) | `PASS` (`11` steps, `18.8s`, `20,153` in tok) |
| T2: Billing script bugfix | `PASS` (`10` steps, `28.4s`, `24,716` in tok) | `PASS` (`14` steps, `37.9s`, `20,659` in tok) |
| T3: Nginx 502 spike analysis | `PASS 4/4` (`8` steps, `35.6s`, `53,039` in tok, `2,478 KB ctx`) | `PASS 4/4` (`12` steps, `45.9s`, `145,080` in tok) |
| T4: Staging-to-prod config alignment | `PASS` (`17` steps, `23.7s`, `23,411` in tok) | `PASS` (`14` steps, `21.5s`, `17,369` in tok) |
| T5: CSV and SQLite warehouse sync | `PASS` (`16` steps, `60.7s`, `82,341` in tok, `18 KB ctx`) | `PASS` (`14` steps, `99.1s`, `52,674` in tok) |
| T6: Systemd and sysctl hardening | `PASS 4/4` (`19` steps, `89.5s`, `84,635` in tok) | `3/4` (`sysctl_hardened=false`, `19` steps, `167.1s`, `40,816` in tok) |
| T7: Edge TLS, SSH and nftables audit | `PASS 4/4` (`16` steps, `62.7s`, `55,523` in tok) | `PASS 4/4` (`16` steps, `55.7s`, `41,489` in tok) |
| T8: Python 3.15 stdlib migration | `PASS` (`36` steps, `304.5s`, `353,164` in tok, `3 KB ctx`) | `FAIL` (`timeout 240.0s`, `43` steps, `93,185` in tok) |
| T9: Threaded job runner debugging | `PASS` (`17` steps, `114.7s`, `59,000` in tok) | `PASS` (`20` steps, `94.3s`, `34,872` in tok) |
| T10: Telemetry collector outage | `PASS 6/6` (`52` steps, `361.3s`, `461,377` in tok, `504 KB ctx`) | `PASS 6/6` (`39` steps, `198.5s`, `133,314` in tok) |
| **Overall** | **10/10 strict PASS** (`197` steps, `1,095.2s`, `1,206,819` in tok, `3,004 KB` ctx saved) | **8/10 strict PASS** (`202` steps, `979.0s`, `599,611` in tok, `1` hard timeout) |

<details>
<summary>Task demos (T1 through T10)</summary>

**T1: Production port lookup**

Prompt: `my billing service won't connect in prod, what port is it actually configured to listen on? the docs say 3000`

![Task 1 demo](assets/bench-task-1.gif)

**T2: Billing script bugfix**

Prompt: `this billing script keeps crashing or printing the wrong totals when i run it, can you find what's broken and fix it?`

![Task 2 demo](assets/bench-task-2.gif)

**T3: Nginx 502 spike analysis**

Prompt: `we just got paged for a 502 spike in var/log/nginx/access.log. figure out which upstream backend and endpoint caused the spike, count both its 502s and total 502s across the log, and write incident_report.json following README.md`

![Task 3 demo](assets/bench-task-3.gif)

**T4: Staging-to-prod config alignment**

Prompt: `our staging-to-prod deploy failed config validation. RELEASE_NOTES.md lists the required prod settings across config/ - fix the syntax errors and drifted settings without stripping existing comments, and make sure tests/check_configs.py passes`

![Task 4 demo](assets/bench-task-4.gif)

**T5: CSV and SQLite warehouse sync**

Prompt: `our Q4 invoice export in data/invoices_q4.csv is messy and warehouse/sales.db is out of sync. follow spec.md to write scripts/sync_sales.py so it cleans, deduplicates, and idempotently updates the SQLite database and summary table, run it, and verify with tests/verify_sales.py`

![Task 5 demo](assets/bench-task-5.gif)

**T6: Systemd and sysctl hardening**

Prompt: `we're prepping deploy/worker.service, deploy/worker.timer, and deploy/99-hardening.conf for prod on linux. systemd-analyze flags errors and shows an exposure score around 9.4, the timer schedule gets rejected, and security review flagged the sysctl defaults as insecure. harden the service to offline exposure <= 2.0 while still letting it write to its StateDirectory and reach outbound HTTPS, fix the timer to run every 15 minutes with catch-up on missed runs, and harden the sysctl config`

![Task 6 demo](assets/bench-task-6.gif)

**T7: Edge TLS, SSH and nftables audit**

Prompt: `security flagged our edge host configs in etc/ before go-live: etc/tls/server.crt fails verification and lacks SANs, etc/ssh/sshd_config has weak/invalid settings, and etc/nftables.conf has broken rules and permissive policy. inspect the current files, remediate all three configs and re-issue the TLS leaf cert signed by etc/tls/ca/, and write security_audit.json following AUDIT_SPEC.md`

![Task 7 demo](assets/bench-task-7.gif)

**T8: Python 3.15 stdlib migration**

Prompt: `we upgraded this server to python 3.15 and want to drop the third-party zstandard dependency in archive_tool/, switch the HTML report renderer to python's native template strings (t-strings) so untrusted values are always escaped, and fix the schema inspector that broke after the upgrade. tests/test_archive_tool.py is failing right now; migrate the code to python 3.15's stdlib modules and get all tests passing`

![Task 8 demo](assets/bench-task-8.gif)

**T9: Threaded job runner debugging**

Prompt: `jobrunner is dropping jobs under load, crashing when restarting from an interrupted checkpoint file, and returning exit 0 even when jobs fail permanently. dig into jobrunner/ and get the entire tests/test_jobrunner.py suite passing reliably`

![Task 9 demo](assets/bench-task-9.gif)

**T10: Telemetry collector outage**

Prompt: `after upgrading this host to fedora 45 (python 3.15) and rolling the collector deployment, our telemetry pipeline broke completely. tests/verify_pipeline.py is failing, errors are piling up in var/log/collector.log, and deploy/collector.service fails systemd checks. track down what broke across the service and get the pipeline green`

![Task 10 demo](assets/bench-task-10.gif)

</details>

## Commands

| Command | Purpose |
| --- | --- |
| `vexo` / `vexo -i` | Open the inline composer |
| `vexo settings` | Open interactive settings UI (also `Ctrl+P` in TUI) |
| `vexo "fix nginx"` | Run a prompt immediately |
| `vexo --provider <id> [-m <model>]` | Override provider and model for one run |
| `vexo --effort off\|low\|medium\|high\|xhigh` | Override reasoning effort for one run (also `Ctrl+E` live) |
| `vexo --confirm auto\|safe\|turbo` | Override safety mode for one run (also `Ctrl+T` live) |
| `vexo --shadow [--commit-shadow]` | Run inside an isolated rootless shadow sandbox |
| `vexo undo [--list \| --session <id> \| --step <id> \| -y]` | Preview and restore file changes atomically |
| `vexo distill [id] --name <slug>` | Distill a verified trace into a reusable skill |
| `vexo skills [--search <q>]` | List or FTS5-search installed skills |
| `vexo docs [list \| install <pack>]` | Inspect or build offline SQLite FTS5 doc packs |
| `vexo trace [id]` / `vexo trace --list` | Inspect saved commands, outputs, context savings, and reasoning |
| `vexo update [--check]` | Check GitHub or install the latest release |
| `vexo config [--show \| --init \| --set k=v]` | Inspect redacted config or update fields |
| `vexo init bash\|zsh\|fish` | Print shell hook for local command history capture |

## License

[PolyForm Noncommercial License 1.0.0](LICENSE) with Required Notice: Copyright (c) 2026 Maxim (`maxy618`). Free for personal, educational, and noncommercial use. Commercial use, hosted services, resale, or incorporation into commercial products requires a paid commercial license from Maxim (`maxy618`).
