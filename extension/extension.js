import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {ProviderState, timerDelay} from './model.js';

const PROVIDERS = ['claude', 'codex'];
const PROVIDER_NAMES = {claude: 'Claude', codex: 'OpenAI (Codex / ChatGPT Work)'};
const READINGS = [
    {provider: 'claude', window: 'five_hour', icon: 'claude', name: 'Claude five-hour allowance'},
    {provider: 'claude', window: 'weekly', icon: 'claude', name: 'Claude weekly allowance'},
    {provider: 'codex', window: 'weekly', icon: 'openai', name: 'OpenAI weekly allowance'},
];

function nowSeconds() {
    return Math.floor(Date.now() / 1000);
}

export default class AiMeterExtension extends Extension {
    enable() {
        // A generation token keeps callbacks from a previous enable() harmless.
        this._generation = {};
        this._sources = new Set();
        this._requests = {};
        this._pollSources = {};
        this._states = Object.fromEntries(PROVIDERS.map(provider => [provider, new ProviderState(provider)]));
        this._indicator = new PanelMenu.Button(0.0, 'AI Meter');
        this._labels = [];
        this._statusItems = {};

        const box = new St.BoxLayout({style_class: 'ai-meter-readings'});
        this._indicator.add_child(box);
        for (const [index, reading] of READINGS.entries()) {
            const startsProvider = index === 0 || reading.provider !== READINGS[index - 1].provider;
            if (startsProvider && index > 0) {
                box.add_child(new St.Label({
                    text: '|',
                    style_class: 'ai-meter-separator',
                    y_align: Clutter.ActorAlign.CENTER,
                }));
            }
            const group = new St.BoxLayout({style_class: 'ai-meter-reading'});
            if (startsProvider) {
                group.add_child(new St.Icon({
                    gicon: new Gio.FileIcon({file: Gio.File.new_for_path(`${this.path}/icons/${reading.icon}-symbolic.svg`)}),
                    style_class: 'system-status-icon',
                    icon_size: 16,
                    y_align: Clutter.ActorAlign.CENTER,
                }));
            }
            const label = new St.Label({text: '— · —', y_align: Clutter.ActorAlign.CENTER});
            group.add_child(label);
            box.add_child(group);
            this._labels.push({group, label});
        }

        this._refreshItem = this._indicator.menu.addAction('Refresh', () => {
            for (const provider of PROVIDERS)
                this._refresh(provider);
        });
        this._indicator.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        for (const provider of PROVIDERS) {
            const item = new PopupMenu.PopupMenuItem('', {reactive: false, can_focus: false});
            this._indicator.menu.addMenuItem(item);
            this._statusItems[provider] = item;
        }
        this._indicator.menu.addMenuItem(new PopupMenu.PopupMenuItem('* Last known reading; waiting for an update', {
            reactive: false,
            can_focus: false,
        }));
        Main.panel.addToStatusArea(this.uuid, this._indicator, 1, 'left');

        this._addTimer(30, () => {
            this._render();
            // A resumed desktop or wall-clock change must not leave polling paused.
            const now = nowSeconds();
            for (const provider of PROVIDERS) {
                if (this._states[provider].isPollDue(now))
                    this._refresh(provider);
            }
            return GLib.SOURCE_CONTINUE;
        });
        this._render();
        for (const provider of PROVIDERS)
            this._refresh(provider);
    }

    disable() {
        this._generation = null;
        for (const source of this._sources ?? [])
            GLib.Source.remove(source);
        this._sources?.clear();
        for (const request of Object.values(this._requests ?? {})) {
            request.cancellable.cancel();
            // Cancelling an async read does not terminate its subprocess.
            request.process.force_exit();
        }
        this._requests = {};
        this._pollSources = {};
        this._indicator?.destroy();
        this._indicator = null;
        this._labels = [];
        this._statusItems = {};
        this._refreshItem = null;
        this._states = {};
    }

    _addTimer(seconds, callback) {
        const generation = this._generation;
        const source = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, timerDelay(seconds), () => {
            if (this._generation !== generation)
                return GLib.SOURCE_REMOVE;
            const result = callback();
            if (result === GLib.SOURCE_REMOVE)
                this._sources.delete(source);
            return result;
        });
        this._sources.add(source);
        return source;
    }

    _removeTimer(source) {
        if (source && this._sources.delete(source))
            GLib.Source.remove(source);
    }

    _schedule(provider) {
        this._removeTimer(this._pollSources[provider]);
        this._pollSources[provider] = this._addTimer(this._states[provider].nextPollAt - nowSeconds(), () => {
            delete this._pollSources[provider];
            if (this._states[provider].isPollDue(nowSeconds()))
                this._refresh(provider);
            else
                this._schedule(provider);
            return GLib.SOURCE_REMOVE;
        });
    }

    _refresh(provider) {
        const state = this._states[provider];
        if (!this._generation || this._requests[provider] || !state.canRefresh(nowSeconds()))
            return;
        this._removeTimer(this._pollSources[provider]);
        delete this._pollSources[provider];

        const generation = this._generation;
        const cancellable = new Gio.Cancellable();
        let process;
        try {
            process = Gio.Subprocess.new(
                [`${this.path}/bin/ai-meter`, 'snapshot', provider],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
        } catch {
            state.fail({code: 'collector_unavailable', message: 'Collector unavailable. Reinstall AI Meter.', retry_after: null}, nowSeconds());
            this._schedule(provider);
            this._render();
            return;
        }
        const request = {process, cancellable, timedOut: false, watchdog: null};
        this._requests[provider] = request;
        request.watchdog = this._addTimer(20, () => {
            request.timedOut = true;
            process.force_exit();
            return GLib.SOURCE_REMOVE;
        });
        this._render();

        process.communicate_utf8_async(null, cancellable, (child, result) => {
            let stdout;
            let successful = false;
            try {
                const [completed, output] = child.communicate_utf8_finish(result);
                stdout = output;
                successful = completed && child.get_successful();
            } catch {
                // Provider data and process output are never logged.
            }
            if (this._generation !== generation)
                return;
            this._removeTimer(request.watchdog);
            delete this._requests[provider];
            try {
                if (!successful || typeof stdout !== 'string' || stdout.length > 65536)
                    throw new Error('Collector failed');
                state.applySnapshot(JSON.parse(stdout), nowSeconds());
            } catch {
                state.fail({
                    code: request.timedOut ? 'timeout' : 'collector_error',
                    message: request.timedOut ? 'Usage request timed out.' : 'Could not read usage from the collector.',
                    retry_after: null,
                }, nowSeconds());
            }
            this._schedule(provider);
            this._render();
        });
    }

    _render() {
        const now = nowSeconds();
        const accessible = [];
        READINGS.forEach((definition, index) => {
            const reading = this._states[definition.provider].reading(definition.window, now);
            const {group, label} = this._labels[index];
            label.text = reading.text;
            if (reading.stale)
                group.add_style_class_name('ai-meter-stale');
            else
                group.remove_style_class_name('ai-meter-stale');
            const description = reading.used === null
                ? `${definition.name}: unavailable`
                : `${definition.name}: ${reading.used} percent used, reset in ${reading.countdown}${reading.stale ? ', last known reading' : ''}`;
            group.accessible_name = description;
            accessible.push(description);
        });
        this._indicator.accessible_name = accessible.join('; ');

        for (const provider of PROVIDERS) {
            const state = this._states[provider];
            let detail;
            if (this._requests[provider])
                detail = 'Refreshing…';
            else if (state.error)
                detail = state.error.message;
            else if (state.fetchedAt === null)
                detail = 'Waiting for usage';
            else if (!Object.values(state.windows).some(Boolean))
                detail = 'Requested allowance is unavailable';
            else
                detail = `Updated ${new Date(state.fetchedAt * 1000).toLocaleTimeString()}`;
            if (state.retryNotBefore > now)
                detail += ` Retry in ${Math.ceil((state.retryNotBefore - now) / 60)}m.`;
            this._statusItems[provider].label.text = `${PROVIDER_NAMES[provider]}: ${detail}`;
        }
        this._refreshItem.setSensitive(PROVIDERS.some(provider =>
            !this._requests[provider] && this._states[provider].canRefresh(now)));
    }
}
