#!/usr/bin/env bash
set -euo pipefail

extension_uuid='ai-meter@local'
command -v gnome-extensions >/dev/null || { printf 'GNOME Extensions is required.\n' >&2; exit 1; }
extension_dir="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$extension_uuid"
if [[ ! -d "$extension_dir" ]]; then
    printf 'AI Meter is not installed for this user.\n'
    exit 0
fi
gnome-extensions disable "$extension_uuid" || true
gnome-extensions uninstall "$extension_uuid"
printf 'AI Meter uninstalled. Provider sign-ins were not changed.\n'
