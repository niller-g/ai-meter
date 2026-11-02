#!/usr/bin/env bash
set -euo pipefail

project_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
output_dir="$project_dir/target/package"
archive="$output_dir/ai-meter@local.shell-extension.zip"

for program in cargo zip; do
    command -v "$program" >/dev/null || { printf 'Required program missing: %s\n' "$program" >&2; exit 1; }
done

cargo build --manifest-path "$project_dir/Cargo.toml" --target-dir "$project_dir/target" --release --locked
mkdir -p "$output_dir"
staging_dir=$(mktemp -d "$output_dir/staging.XXXXXXXX")
trap 'rm -rf -- "$staging_dir"' EXIT

cp -a "$project_dir/extension/." "$staging_dir/"
mkdir -p "$staging_dir/bin"
install -m 755 "$project_dir/target/release/ai-meter" "$staging_dir/bin/ai-meter"
install -m 644 "$project_dir/LICENSE" "$staging_dir/LICENSE"
install -m 644 "$project_dir/THIRD_PARTY.md" "$staging_dir/THIRD_PARTY.md"
rm -f -- "$archive"
(cd -- "$staging_dir" && zip -qr "$archive" .)
printf '%s\n' "$archive"
