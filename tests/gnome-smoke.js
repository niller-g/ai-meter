import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as Scripting from 'resource:///org/gnome/shell/ui/scripting.js';

export const METRICS = {};
const UUID = 'ai-meter@local';
const TEST_DIR = GLib.getenv('AI_METER_TEST_DIR');
let runPromise = null;

export function init() {
    // The isolated test session needs no overview startup animation.
    global.settings.set_boolean('start-in-overview', false);
    Main.layoutManager._startInOverview = false;
    // Fast headless startup can finish before main.js attaches its
    // startup-complete handler after importing this module.
    GLib.timeout_add_once(GLib.PRIORITY_DEFAULT, 1500, () => {
        if (!runPromise && !Main.layoutManager._startingUp)
            Scripting.runPerfScript({run, METRICS}, GLib.getenv('SHELL_PERF_OUTPUT'));
    });
}

function assert(condition, message) {
    if (!condition)
        throw new Error(`AI Meter smoke test: ${message}`);
}

async function until(predicate, message, timeout = 10000) {
    const deadline = GLib.get_monotonic_time() / 1000 + timeout;
    while (!predicate()) {
        if (GLib.get_monotonic_time() / 1000 > deadline)
            throw new Error(`AI Meter smoke test timed out: ${message}`);
        await Scripting.sleep(50);
    }
}

function setState(claude) {
    GLib.file_set_contents(`${TEST_DIR}/state.json`, JSON.stringify({claude}));
}

function attempts() {
    const [ok, bytes] = GLib.file_get_contents(`${TEST_DIR}/attempts.jsonl`);
    assert(ok, 'fixture attempts log exists');
    return new TextDecoder().decode(bytes).trim().split('\n').filter(Boolean).map(JSON.parse);
}

async function refresh(extension) {
    extension._refreshItem.emit('activate', null);
    await until(() => Object.keys(extension._requests).length === 0, 'refresh completes');
}

async function screenshot(name) {
    const stream = Gio.File.new_for_path(`${TEST_DIR}/${name}.png`).replace(null, false, Gio.FileCreateFlags.NONE, null);
    await new Shell.Screenshot().screenshot(false, stream);
    stream.close(null);
}

export function run() {
    runPromise ??= runAssertions();
    return runPromise;
}

async function runAssertions() {
    await until(() => Main.extensionManager.lookup(UUID)?.stateObj?._labels?.length === 3,
        'extension enabled with three readings');
    const extension = Main.extensionManager.lookup(UUID).stateObj;
    await until(() => extension._states.claude.fetchedAt !== null, 'fixture provider loads');
    assert(Main.panel.statusArea[UUID] === extension._indicator, 'indicator registered in panel');
    const leftChildren = Main.panel._leftBox.get_children();
    assert(leftChildren.indexOf(extension._indicator.container) === 1, 'indicator is after Activities');
    assert(extension._labels[0].get_previous_sibling() === null, 'no logo before the first reading');
    const separators = extension._labels.slice(1).map(label => label.get_previous_sibling()?.text);
    assert(separators.every(text => text === '|'), 'bar between each reading');
    assert(extension._legendItem.label.text === '5h | weekly | fable', 'menu names each reading');
    const expected = ['18%', '36%', '29%'];
    extension._labels.forEach((label, index) => {
        assert(label.text.startsWith(expected[index]), `reading ${index} percentage and order`);
        assert(/^\d+% \(\d+[dh]\d+[hm]\)$/.test(label.text), `reading ${index} shows countdown in parentheses`);
        assert(!/claude|fable|weekly/i.test(label.text), `reading ${index} contains no provider/period label`);
        assert(label.accessible_name.includes('allowance'), `reading ${index} has accessibility description`);
        assert(label.accessible_name.includes('percent used'), `reading ${index} describes used percentage`);
    });
    Main.overview.hide();
    await Scripting.sleep(300);
    await screenshot('panel');

    setState('network');
    await refresh(extension);
    assert(extension._labels[0].text.startsWith('18%*'), 'failed Claude retains stale previous value');
    assert(extension._statusItems.claude.label.text.includes('Fixture connection unavailable'), 'failure detail visible');

    setState('rate_limited');
    await refresh(extension);
    const before = attempts().filter(item => item.provider === 'claude').length;
    await refresh(extension);
    assert(attempts().filter(item => item.provider === 'claude').length === before, 'manual refresh respects Retry-After');
    assert(extension._states.claude.retryNotBefore > Date.now() / 1000, 'backoff scheduled');

    setState('success');
    extension._states.claude.retryNotBefore = 0;
    await refresh(extension);
    assert(!extension._labels[0].text.includes('*'), 'successful retry clears stale mark');

    const helper = Gio.File.new_for_path(`${extension.path}/bin/ai-meter`);
    const hiddenHelper = Gio.File.new_for_path(`${extension.path}/bin/ai-meter.hidden`);
    helper.move(hiddenHelper, Gio.FileCopyFlags.NONE, null, null);
    await refresh(extension);
    assert(extension._states.claude.error?.code === 'collector_unavailable', 'missing helper is handled');
    hiddenHelper.move(helper, Gio.FileCopyFlags.NONE, null, null);
    await refresh(extension);

    setState('hang');
    extension._refreshItem.emit('activate', null);
    await until(() => attempts().filter(item => item.mode === 'hang').length === 1, 'hanging collector starts');
    const pids = attempts().filter(item => item.mode === 'hang').map(item => item.pid);
    const sources = [...extension._sources];
    Main.extensionManager.disableExtension(UUID);
    await until(() => extension._indicator === null, 'extension disabled');
    assert(extension._sources.size === 0, 'all timer sources cleared');
    assert(Object.keys(extension._requests).length === 0, 'pending requests cleared');
    assert(!Main.panel.statusArea[UUID], 'panel indicator removed');
    assert(sources.every(source => GLib.MainContext.default().find_source_by_id(source) === null), 'timer sources removed from GLib');
    await until(() => pids.every(pid => !GLib.file_test(`/proc/${pid}`, GLib.FileTest.EXISTS)), 'collector processes exit');

    setState('success');
    Main.extensionManager.enableExtension(UUID);
    await until(() => extension._states.claude?.fetchedAt !== null && extension._states.claude?.fetchedAt !== undefined,
        'extension re-enabled and reads fresh data');
    assert(extension._labels.length === 3, 're-enable restores exactly three readings');
    extension._indicator.menu.open();
    await Scripting.sleep(300);
    await screenshot('menu');
    GLib.file_set_contents(`${TEST_DIR}/result.json`, JSON.stringify({passed: true, checks: [
        'panel placement, labels, separators and accessibility', 'stale recovery',
        'Retry-After', 'missing helper', 'disable cleans timers and processes', 're-enable',
    ]}, null, 2));
}
