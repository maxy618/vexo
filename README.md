# vexo

[![Release](https://img.shields.io/github/v/release/maxy618/vexo?color=56d4dd&label=release)](https://github.com/maxy618/vexo/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/maxy618/vexo/ci.yml?branch=main&label=ci)](https://github.com/maxy618/vexo/actions)
[![License](https://img.shields.io/badge/license-MIT-8b949e)](LICENSE)

Minimal inline Linux terminal assistant in Rust for small, local, and free LLMs.

![vexo inline TUI demo](assets/vexo-hero.gif)

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/maxy618/vexo/main/install.sh | sh
```

The installer detects your CPU architecture (`x86_64` or `aarch64`), downloads the latest release, verifies `SHA256SUMS.txt`, and places `vexo` in `~/.local/bin`.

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

## Small context, clean terminal

Heavy coding agents burn 5,000 to 10,000 tokens on system instructions and tool schemas before your first prompt. `vexo` keeps its baseline near 480 tokens so 7B local models and free reasoning endpoints have room for the actual problem.

![vexo baseline context and architecture](assets/prompt-budget.svg)

`vexo` runs inline under your shell prompt, leaving scrollback above untouched. It reads recent terminal output only when needed, shows plain-language step labels while hiding raw bash commands behind `Ctrl+O`, and asks for confirmation before mutating system state. When the task ends, the live block collapses into a short summary card; full commands, outputs, and reasoning stay in SQLite for `vexo trace`.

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
| `vexo trace [id]` | Inspect saved commands, outputs, and reasoning |
| `vexo trace --list` | List the last 15 sessions |
| `vexo update [--check]` | Check GitHub or install the latest release |
| `vexo config --show` | Show redacted configuration |
| `vexo config --set k=v` | Update `model`, `api_base`, `api_key`, `auto_update_check`, `max_steps` |
| `vexo init bash\|zsh\|fish` | Print shell hook for local command history capture |

## License

MIT
