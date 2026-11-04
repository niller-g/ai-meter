# AI Meter

Ubuntu 26.04 / GNOME Shell 50 top-bar extension. Shows percentage used and time until reset, in this order:

1. Claude five-hour allowance
2. Claude weekly allowance
3. Codex / ChatGPT Work weekly allowance

Usage refreshes every 10 minutes and at resets. Countdowns update every 30 seconds. Click for manual refresh and connection details. `*` marks stale data; `—` means unavailable.

## Install

Requires Ubuntu 26.04 / GNOME Shell 50, GJS, `gnome-extensions`, and subscription logins in Claude Code and Codex. API keys are not supported.

Download `ai-meter@local.shell-extension.zip` from the [latest release](https://github.com/niller-g/ai-meter/releases/latest). The prebuilt package supports x86_64 and includes the helper; Rust/Cargo is not required.

```sh
gnome-extensions install --force ai-meter@local.shell-extension.zip
```

Log out and back in, then enable the extension:

```sh
gnome-extensions enable ai-meter@local
```

The extension starts at login. Log out and back in after updates.

### Build from source

With Rust/Cargo and `zip` installed, run from this repository:

```sh
./scripts/install.sh
```

Log out and back in after installing or updating.

### Uninstall

```sh
gnome-extensions disable ai-meter@local
gnome-extensions uninstall ai-meter@local
```

## Authentication

| Provider | Credential file | Directory override |
| --- | --- | --- |
| Claude | `~/.claude/.credentials.json` | `CLAUDE_CONFIG_DIR` |
| Codex | `~/.codex/auth.json` | `CODEX_HOME` |

Overrides must be available to the GNOME session. Claude logins renew automatically; renew Codex logins through its CLI. The endpoints are undocumented and may change.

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

### Releasing

Push a version tag matching `Cargo.toml` (for example, `v0.1.0`). CI runs the checks, builds the x86_64 package, and publishes it as a GitHub release.

```sh
git tag v0.1.0
git push origin v0.1.0
```

## License

[MIT](LICENSE). See [third-party attribution](THIRD_PARTY.md) for bundled assets.
