# AI Meter

Ubuntu 26.04 / GNOME Shell 50 top-bar extension. Shows percentage used and time until reset, in this order:

1. Claude five-hour allowance
2. Claude weekly allowance
3. Claude Fable weekly allowance

Each group shows percentage used with the time until reset in parentheses, e.g. `18% (2h15m)`, separated by `|`. Usage refreshes every 10 minutes and at resets. Countdowns update every 30 seconds. Click for group names (`5h | weekly | fable`), manual refresh and connection details. `*` marks stale data; `—` means unavailable.

## Install

Requires Ubuntu 26.04 / GNOME Shell 50, GJS, `gnome-extensions`, and a subscription login in Claude Code. API keys are not supported.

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

AI Meter reads the Claude Code login from `~/.claude/.credentials.json`. Set `CLAUDE_CONFIG_DIR` to use another directory; the override must be available to the GNOME session.

Logins renew automatically. The endpoint is undocumented and may change.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
node --test tests/*.test.js
./scripts/test-gnome.sh
```

The GNOME test requires `gnome-shell-test-tool`, `dbus-run-session`, and Python 3. Results are saved under `target/gnome-smoke.*`.

Read usage JSON: `cargo run -- snapshot claude`.

Build the extension archive: `./scripts/package.sh`. Output: `target/package/ai-meter@local.shell-extension.zip`.

### Releasing

Push a version tag matching `Cargo.toml` (for example, `v0.3.0`). CI runs the checks, builds the x86_64 package, and publishes it as a GitHub release.

```sh
git tag v0.3.0
git push origin v0.3.0
```

## License

[MIT](LICENSE). See [third-party references](THIRD_PARTY.md).
