# AI Meter

Ubuntu 26.04 / GNOME Shell 50 top-bar extension. Shows percentage used and time until reset, in this order:

1. Claude five-hour allowance
2. Claude weekly allowance
3. Codex / ChatGPT Work weekly allowance

Usage refreshes every 10 minutes and at resets. Countdowns update every 30 seconds. Click for manual refresh and connection details. `*` marks stale data; `—` means unavailable.

## Install

Requires Rust/Cargo, `zip`, GJS, `gnome-extensions`, and subscription logins in Claude Code and Codex. API keys are not supported.

```sh
./scripts/install.sh
```

Log out and back in after installing or updating. The extension starts at login.

Uninstall:

```sh
./scripts/uninstall.sh
```

## Authentication

| Provider | Credential file | Directory override |
| --- | --- | --- |
| Claude | `~/.claude/.credentials.json` | `CLAUDE_CONFIG_DIR` |
| Codex | `~/.codex/auth.json` | `CODEX_HOME` |

Overrides must be available to the GNOME session. Renew expired logins through the provider CLI. The usage endpoints are undocumented and may change.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
node --test tests/*.test.js
./scripts/test-gnome.sh
```

The GNOME test requires `gnome-shell-test-tool`, `dbus-run-session`, and Python 3. Results are saved under `target/gnome-smoke.*`.

Read usage JSON: `cargo run -- snapshot <claude|codex>`.

Build the extension archive: `./scripts/package.sh`. Output: `target/package/ai-meter@local.shell-extension.zip`.

## License

[MIT](LICENSE). See [third-party attribution](THIRD_PARTY.md) for bundled assets.
