#!/usr/bin/env bash
set -euo pipefail

project_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
extension_uuid='ai-meter@local'
command -v gnome-extensions >/dev/null || { printf 'GNOME Extensions is required.\n' >&2; exit 1; }
command -v gjs >/dev/null || { printf 'GJS is required.\n' >&2; exit 1; }

"$project_dir/scripts/package.sh"
gnome-extensions install --force "$project_dir/target/package/$extension_uuid.shell-extension.zip"

if gnome-extensions info "$extension_uuid" >/dev/null 2>&1; then
    gnome-extensions enable "$extension_uuid"
    printf 'AI Meter installed and enabled. If upgrading, log out and back in to load the updated code.\n'
else
    # A running Wayland shell may not discover a newly installed extension until
    # the next login. Save its enabled state without disturbing other extensions.
    gjs -c '
        const Gio = imports.gi.Gio;
        const settings = new Gio.Settings({schema_id: "org.gnome.shell"});
        const uuid = "ai-meter@local";
        const enabled = settings.get_strv("enabled-extensions");
        if (!enabled.includes(uuid) && !settings.set_strv("enabled-extensions", [...enabled, uuid]))
            throw new Error("Could not enable AI Meter for the next login");
        const disabled = settings.get_strv("disabled-extensions");
        if (disabled.includes(uuid) && !settings.set_strv("disabled-extensions", disabled.filter(value => value !== uuid)))
            throw new Error("Could not clear the disabled state for AI Meter");
        Gio.Settings.sync();
    '
    printf 'AI Meter installed and enabled for your next login. Log out and back in to show it.\n'
fi
