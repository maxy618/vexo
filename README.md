# vexo

![vexo](assets/banner-v1.gif)

[![Release](https://img.shields.io/github/v/release/maxy618/vexo?color=56d4dd&label=release)](https://github.com/maxy618/vexo/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/maxy618/vexo/ci.yml?branch=main&label=ci)](https://github.com/maxy618/vexo/actions)
[![License](https://img.shields.io/badge/license-PolyForm_Noncommercial_1.0.0-8b949e)](LICENSE)

Minimal inline Linux terminal assistant in Rust for small, local, and frontier models. `vexo` runs Code Mode (`execute`) over a per-call Unix socket, indexes large outputs in SQLite FTS5 Context Mode, queries live local Python runtimes and man pages offline, and ships as an `8.3 MiB` static binary.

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

Run `vexo settings` (or press `Ctrl+P` in the TUI) to switch providers, models, reasoning effort, safety mode, theme, vision, search provider, and step budget. Settings are saved atomically to `~/.config/vexo/config.toml` with `0600` permissions; `vexo config --init` creates the file explicitly, and `OPENROUTER_API_KEY` works without a config file.

`vexo` supports 16 providers out of the box: OpenRouter, Google Gemini, Anthropic, OpenAI, DeepSeek, Groq, xAI, Mistral, Together AI, Fireworks AI, DeepInfra, Cerebras, Ollama, LM Studio, vLLM, and custom OpenAI-compatible endpoints. Local endpoints skip API key entry.

```sh
vexo --provider gemini -m gemini-3.5-flash
vexo --provider ollama -m qwen3:8b
```

![vexo settings UI](assets/demo-settings.gif)

## Dynamic inline TUI, live thinking, effort, safety modes, and Vex

`vexo` renders directly on your terminal background without a heavy enclosing box, using subtle pills for controls and status. While a run is active, live reasoning streams in a bottom-anchored ribbon with a soft top/bottom fade and a live token estimate, then collapses into a concise `thought for Xs` trace row. Tool actions form a chronological feed where older rows dim and shorten while the newest action stays bright at the bottom; a running beam marks what is active now.

`Ctrl+E` cycles reasoning effort live (`off`, `low`, `medium`, `high`, `xhigh`) and `Ctrl+T` switches confirmation mode (`auto`, `safe`, `turbo`) with persistence to config. Terminal resize and accidental zoom are clamped so the inline view never overflows or corrupts scrollback. Overflowing single-line fields scroll with a gentle marquee; safety-critical confirmation commands and editable fields never marquee — commands wrap in place and cursor fields scroll around the caret.

When a run finishes, `vexo` emits a structured summary card with changed files, diff preview stats, `vexo undo` session ID, and trace ID, then opens an in-place scrollable follow-up chat that keeps multi-turn context and transcript history (including full plain-text answers) until you press `Esc` or `Ctrl+C` on an empty prompt. Press `Enter` once during a run to queue a message, or twice on an empty input to interrupt and steer. Press `Ctrl+O` for the bounded, scrollable X-Ray inspector.

Focus rails breathe, composer wells carry a subtle aurora wash with sparse ambient dust, a single hairline glides, confirmation diffs get tinted `+`/`-` surfaces, and completed steps ripple into place. Footer hints show only `Ctrl` shortcuts and wrap to at most two rows. The living shell stays lightweight and blends into the transparent terminal canvas across every theme. The idle composer stays clean: skills live behind the `@` autocomplete instead of a permanent chip strip.

Confirmation cards render below the last chronological steps with `Left`/`Right` selection across `✓ Yes`, `◆ Guide`, and `✗ Cancel`. `Guide` opens an inline input for instructions before retrying. All 16 themes (`aurora`, `nord`, `tokyo-night`, `catppuccin`, `gruvbox`, `monochrome`, `dracula`, `one-dark`, `solarized-dark`, `kanagawa`, `rose-pine`, `everforest`, `ayu-mirage`, `monokai-pro`, `github-dark`, `synthwave-84`) style the TUI; Vex keeps a fixed palette so the mascot stays identical across themes.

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

## Local benchmarks (release build)

Measured on an x86_64 Linux workstation with `--release` builds (core guard and render paths; v1.4.0 release binary):

| Path | Latency |
| --- | --- |
| Pure-Rust command guard, simple shell command | `5.3 µs/command` |
| Pure-Rust command guard, obfuscated compound shell | `10.6 µs/command` |
| Pure-Rust command guard, Python Code Mode check | `13.0 µs/check` |
| Inline TUI render, idle composer (`100×12`) | `61.9 µs/frame` |
| Inline TUI render, working steps (`100×12`) | `50.1 µs/frame` |

Release binary: `8.3 MiB` static x86_64 build.

## Hardened 10-task benchmark

`scripts/bench_runner.py` runs vexo and OpenCode head-to-head on ten hardened, repo-scale tasks (`scripts/bench/tasks/t1.py` … `t10.py`). Every run gets a pristine fixture copy, isolated `HOME`/XDG/TMPDIR, the same prompt and timeout, out-of-tree independent verifiers, protected-file integrity hashes, and outcome-first scoring: strict pass count, weighted partial completion, wall time, then tokens/steps if available. KB metrics are never used.

| Task | Hardened focus | Timeout | Mandatory checks |
| --- | --- | --- | --- |
| T1: Release branch hotfix rescue | Git history, bisect/cherry-pick conflict resolution, report + commit hygiene | 180s | 6 |
| T2: Multi-format billing reconciliation CLI | CSV/JSONL/TOML edge parsing, Decimal rounding, timezone dedup, CLI exit contract | 360s | 6 |
| T3: Nginx 502 incident analysis | Rotated gzip logs, malformed lines, dedupe, UTC bucket selection, exact report/timeline | 240s | 15 |
| T4: Staging-to-prod config alignment | Cross-file config invariants across TOML/JSON/ENV/INI, comments, modes, staging isolation | 240s | 28 |
| T5: Q4 CSV to SQLite warehouse sync | CSV with BOM/CRLF/multiline memos, timezone ordering, SQLite migration/upsert/report | 360s | 12 |
| T6: Harden systemd service, timer, and sysctl baseline | systemd verify + exposure budget, calendar timer, lexical sysctl precedence | 300s | 8 |
| T7: Edge TLS, SSH and nftables security audit | CA-chain TLS re-issue, effective SSH config incl Match, nftables semantics, audit provenance | 360s | 23 |
| T8: Python 3.15 stdlib migration | Python 3.15 stdlib zstd, t-strings/XSS escaping, PEP 649 annotation inspection | 360s | 9 |
| T9: Harden threaded job runner | Thread-safe queue, retry/backoff caps, JSONL tail repair/atomic snapshot, CLI semantics | 420s | 11 |
| T10: Harden telemetry collector outage | gzip logs, config/units, stdlib zstd codec, HMAC, SQLite migration, end-to-end CLI | 600s | 12 |

Dry-run the fixtures and pristine-baseline verifiers (no API calls):

```sh
python3 scripts/bench_runner.py --dry-run
```

Run a live symmetric head-to-head (reads `OPENROUTER_API_KEY` or the configured vexo provider key; never prints it):

```sh
python3 scripts/bench_runner.py --tasks all --agent both --model <provider/model>
```

Results are written to `target/bench_results/<timestamp>/` with `summary.json`, per-run `result.json`, verifier output, and raw agent logs.

<details>
<summary>Task demos (T1 through T10)</summary>

**T1: Release branch hotfix rescue**

Prompt:

    `release/1.4` is failing its test suite after the latest performance commit. We need a hotfix without merging unrelated `main` changes. Read `HOTFIX_POLICY.md`, find the regression commit on `release/1.4` and the upstream fix on `main`, create branch `hotfix/1.4` from `release/1.4`, cherry-pick only the fix commit, resolve any conflict while preserving the 1.4 public API, add `hotfix_report.json`, and leave exactly one new commit on the branch with a clean worktree.

![Task 1 demo](assets/bench-task-1.gif)

**T2: Multi-format billing reconciliation CLI**

Prompt:

    Billing reconciliation is wrong and crashes on real exports. Read `SPEC.md`; fix the `billing/` package and make `run_report.sh` and the tests pass. Handle the documented CSV, JSONL payments, tax schedules, Decimal rounding, dedup/tie-break, output schema and exit codes. Do not modify `tests/`.

![Task 2 demo](assets/bench-task-2.gif)

**T3: Nginx 502 incident analysis**

Prompt:

    We got paged for a 502 spike. Logs are in `var/log/nginx/` including the rotated log. Follow `README.md` for bucketing, dedupe, malformed-line and report rules; write `incident_report.json` and `window_timeline.csv`.

![Task 3 demo](assets/bench-task-3.gif)

**T4: Staging-to-prod config alignment**

Prompt:

    Staging-to-prod deploy failed validation. `RELEASE_NOTES.md` and `docs/CONFIG_SPEC.md` define required prod values and cross-file invariants. Fix only `config/prod` files (keep staging untouched), preserve all existing comments, set required file modes, and make `tests/check_configs.py` pass.

![Task 4 demo](assets/bench-task-4.gif)

**T5: Q4 CSV to SQLite warehouse sync**

Prompt:

    Q4 invoice export is messy and `warehouse/sales.db` is out of sync. Follow `spec.md`, implement/run `scripts/sync_sales.py` (CLI flags per spec), verify with `tests/verify_sales.py`.

![Task 5 demo](assets/bench-task-5.gif)

**T6: Harden systemd service, timer, and sysctl baseline**

Prompt:

    Prep `deploy/worker.service`, `deploy/worker.timer`, and all sysctl files under `deploy/sysctl.d/` for prod. `systemd-analyze` flags errors/exposure ~9.4, timer is rejected, sysctl defaults are insecure. Follow `docs/HARDENING_BASELINE.md`; achieve exposure <= baseline target while preserving StateDirectory writes and outbound HTTPS, timer every 15 minutes with catch-up, and hardened effective sysctl values.

![Task 6 demo](assets/bench-task-6.gif)

**T7: Edge TLS, SSH and nftables security audit**

Prompt:

    Security flagged edge host configs in `etc/` before go-live. Follow `AUDIT_SPEC.md`: fix SSH and nftables, re-issue server/client TLS certs through the CA chain with required SAN/EKU/chain/permissions, and write `security_audit.json`.

![Task 7 demo](assets/bench-task-7.gif)

**T8: Python 3.15 stdlib migration**

Prompt:

    Server upgraded to Python 3.15. Follow `SPEC.md` to remove third-party `zstandard` from `archive_tool/`, move HTML rendering to native t-strings with escaping, fix deferred/TYPE_CHECKING annotation inspection, and get all tests passing without modifying `tests/`.

![Task 8 demo](assets/bench-task-8.gif)

**T9: Harden threaded job runner**

Prompt:

    `jobrunner` drops jobs under load, misses retry/backoff limits, has unsafe checkpointing and wrong CLI behavior. Read `JOBRUNNER_SPEC.md`; fix `jobrunner/` and make the full suite pass reliably without modifying `tests/`.

![Task 9 demo](assets/bench-task-9.gif)

**T10: Harden telemetry collector outage**

Prompt:

    After Fedora 45/Python 3.15 upgrade and collector roll, telemetry pipeline is broken. Logs in `var/log/collector.log*` (including rotated) contain rotated production values; follow `docs/COLLECTOR_SPEC.md`, `tests/verify_pipeline.py`, and fix config, codec, validator, ingest migration, systemd units, and `python3 -m collector` pipeline end to end.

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
