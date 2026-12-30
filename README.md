# agent-cargo

[简体中文](README.zh-CN.md) · [Releases](https://github.com/Alonoril/ai-agent-cargo/releases) · [MIT](LICENSE)

By default, run two Rust builds at once on a Mac without giving every agent a permanent target directory. A third build waits for a free slot. Ordinary terminals and rust-analyzer keep their existing Cargo settings.

## Install on Apple Silicon or Intel

The installer downloads the latest matching GitHub release, checks SHA256 against the release manifest, and runs setup without sudo. You trust the repository and its release assets. Inspect [the installer](scripts/install.sh) first if needed.

```sh
curl -fsSL https://raw.githubusercontent.com/Alonoril/ai-agent-cargo/main/scripts/install.sh | bash
export PATH="$HOME/.local/bin:$PATH"
agent-cargo doctor
```

Keep the export in your shell profile if needed. Install Rust with rustup for builds. The runner invokes `~/.cargo/bin/cargo`. RTK is needed for the RTK examples and rules. The installer does not install Rust or RTK.

```sh
agent-cargo run codex rtk cargo check
agent-cargo run gemini rtk cargo test
agent-cargo run antigravity rtk cargo clippy
agent-cargo run claude cargo build
agent-cargo status --sizes
```

## Manage the queue

For immediate scheduling, set `scheduling = "immediate"` and `jobs_per_agent = 20` under `[pool]` in the local config. An eligible free slot starts the build. If all eligible slots are busy, the command exits with an error. The runner samples CPU idle time for 150 ms at launch and sets the default Cargo jobs to the estimated idle logical cores, with a minimum of one and a maximum of `jobs_per_agent`. Cargo's explicit `--jobs` still applies. Disk limits and slot leases apply in both modes. Status shows the active mode and how many slots disk policy allows.

The default `scheduling = "queued"` mode uses FIFO and optional priority.

When enabling immediate scheduling, let waiters from older binaries finish first so they can still read their configuration. Any requests already queued in the current version keep their tickets. New immediate requests can claim a slot before them.

Find a waiting PID in `agent-cargo status`. For example, for `Waiting ... pid=12345`, run `agent-cargo prioritize 12345`. The entry marked `PRIORITY` gets first choice of the next available slot without interrupting running builds. Selecting another PID replaces the choice. Use `agent-cargo prioritize --clear` to cancel it. Priority expires when the request starts or exits. Other requests run in arrival order.

Waiting processes reload the configuration. Increasing `slots` makes the new slots and current `jobs_per_agent` available to the queue. Reducing capacity leaves existing builds running. Queued requests wait out incomplete configuration writes. Disk limits still apply.

Waiters started by older versions appear as `LEGACY`. They compete independently for the slots they knew at launch and cannot be prioritized. Let them finish normally.

## What changes

- The command resides in `~/.local/bin`. Only `run` prepends the Cargo shim to PATH. Absolute Cargo paths and shells that reset PATH bypass scheduling.
- Setup backs up and edits existing `~/.codex/AGENTS.md`, `~/.gemini/GEMINI.md` (shared with Antigravity) and `~/.claude/CLAUDE.md`. Managed instructions authorize bootstrapping from this repository if missing. Restart agent sessions after setup. Run `agent-cargo setup` again after adding an agent.
- Edit `~/.local/share/agent-cargo/config.toml` to change [defaults](config.toml). Two shared slots use up to eight Cargo jobs each by default. Slot zero uses `~/.rust_target`. The runner probes native debug and release locks but cannot prevent races with other tools. Never store personal files in managed spare slots.
- Each foreground command receives a scratch directory under `~/agents-tmp/<agent>/`. It is removed on exit. Copy deliverables out first. Future runs reclaim unlocked marked leftovers after 24 hours and idle spare caches after seven days. Below 60 GiB free, runs reclaim idle spares and restrict builds to slot zero if still low. Below 30 GiB new builds stop. Primary cache contents are preserved.
- Once a day at most, a run checks GitHub for a newer release. Offline checks do not block use. Use `agent-cargo update` to install explicitly, `agent-cargo --version` to inspect, and `agent-cargo uninstall` to remove the installed executable, shim and managed instructions. Config, backups and caches remain.

## Development

Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`. The [CI workflow](.github/workflows/ci.yml) also runs the installer lifecycle in a disposable home on each architecture. A matching `vX.Y.Z` tag publishes both binaries and the checksum manifest after checks pass.
