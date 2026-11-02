import assert from 'node:assert/strict';
import test from 'node:test';
import {formatCountdown, MAX_TIMER_SECONDS, ProviderState, timerDelay} from '../extension/model.js';

const NOW = 1800000000;
function snapshot(provider, windows, error = null) {
    return {provider, fetched_at: NOW, windows, error};
}

test('countdowns handle missing, expired, minute, hour, and day boundaries', () => {
    for (const [offset, expected] of [[-10, '0m'], [0, '0m'], [1, '<1m'], [59, '<1m'],
        [60, '1m'], [3599, '59m'], [3600, '1h0m'], [3660, '1h1m'], [86399, '23h59m'],
        [86400, '1d0h'], [90000, '1d1h']])
        assert.equal(formatCountdown(NOW + offset, NOW), expected);
    assert.equal(formatCountdown(null, NOW), '—');
});

test('readings show used quota, no provider name or total window duration', () => {
    const state = new ProviderState('claude');
    state.applySnapshot(snapshot('claude', {
        five_hour: {remaining_percent: 82, resets_at: NOW + 8100},
        weekly: {remaining_percent: 64, resets_at: NOW + 273600},
    }), NOW);
    assert.equal(state.reading('five_hour', NOW).text, '18% · 2h15m');
    assert.equal(state.reading('weekly', NOW).text, '36% · 3d4h');
    assert.equal(state.reading('five_hour', NOW).used, 18);
    assert.equal(state.reading('weekly', NOW).used, 36);
    assert.equal(state.nextPollAt, NOW + 600);
    assert.equal(state.isPollDue(NOW + 599), false);
    assert.equal(state.isPollDue(NOW + 600), true);
});

test('failures retain last known data and mark it stale', () => {
    const state = new ProviderState('codex');
    state.applySnapshot(snapshot('codex', {weekly: {remaining_percent: 71, resets_at: NOW + 3600}}), NOW);
    state.applySnapshot(snapshot('codex', {}, {code: 'auth_required', message: 'Sign in required.', retry_after: null}), NOW + 60);
    assert.equal(state.reading('weekly', NOW + 60).text, '29%* · 59m');
    assert.equal(state.fetchedAt, NOW);
    assert.equal(state.error.code, 'auth_required');
    assert.equal(state.nextPollAt, NOW + 660);
});

test('a failed provider does not change the other provider', () => {
    const claude = new ProviderState('claude');
    const codex = new ProviderState('codex');
    codex.applySnapshot(snapshot('codex', {weekly: {remaining_percent: 50, resets_at: null}}), NOW);
    claude.fail({code: 'network', message: 'Offline', retry_after: null}, NOW);
    assert.equal(codex.reading('weekly', NOW).text, '50% · —');
    assert.equal(claude.reading('weekly', NOW).text, '— · —');
});

test('Retry-After prevents manual refresh and delays the next poll', () => {
    const state = new ProviderState('claude');
    state.fail({code: 'rate_limited', message: 'Retry later', retry_after: 300}, NOW);
    assert.equal(state.nextPollAt, NOW + 600);
    assert.equal(state.canRefresh(NOW + 299), false);
    assert.equal(state.canRefresh(NOW + 300), true);
});

test('long Retry-After waits in bounded chunks without shortening its deadline', () => {
    const state = new ProviderState('claude');
    const retry = 2 ** 32 + 300;
    state.fail({code: 'rate_limited', message: 'Retry later', retry_after: retry}, NOW);
    assert.equal(state.nextPollAt, NOW + retry);
    assert.equal(timerDelay(state.nextPollAt - NOW), MAX_TIMER_SECONDS);
    assert.equal(state.isPollDue(NOW + MAX_TIMER_SECONDS), false);
    assert.equal(state.canRefresh(NOW + MAX_TIMER_SECONDS), false);
    // A clock moving backwards also causes another bounded wait, not a request.
    assert.equal(state.isPollDue(NOW - 60), false);
    assert.equal(timerDelay(state.nextPollAt - (NOW - 60)), MAX_TIMER_SECONDS);
    assert.equal(state.isPollDue(NOW + retry - 1), false);
    assert.equal(timerDelay(state.nextPollAt - (NOW + retry - 1)), 1);
    assert.equal(state.isPollDue(NOW + retry), true);
    assert.equal(state.isPollDue(NOW + retry + 60), true);
    assert.equal(timerDelay(-10), 1);
});

test('reset schedules a poll and expires the reading without assuming zero usage', () => {
    const state = new ProviderState('claude');
    state.applySnapshot(snapshot('claude', {five_hour: {remaining_percent: 0, resets_at: NOW + 10}}), NOW);
    assert.equal(state.nextPollAt, NOW + 10);
    assert.equal(state.reading('five_hour', NOW + 10).text, '100%* · 0m');
    state.applySnapshot({...snapshot('claude', {five_hour: {remaining_percent: 96, resets_at: NOW + 18010}}), fetched_at: NOW + 11}, NOW + 11);
    assert.equal(state.reading('five_hour', NOW + 11).text, '4% · 4h59m');
    assert.equal(state.reading('five_hour', NOW + 11).stale, false);
    state.applySnapshot(snapshot('claude', {five_hour: {remaining_percent: 100, resets_at: NOW + 18010}}), NOW + 12);
    assert.equal(state.reading('five_hour', NOW + 12).used, 0);
    assert.equal(state.reading('five_hour', NOW + 12).text, '0% · 4h59m');
});

test('unavailable windows clear previous values on a successful response', () => {
    const state = new ProviderState('codex');
    state.applySnapshot(snapshot('codex', {weekly: {remaining_percent: 71, resets_at: null}}), NOW);
    state.applySnapshot(snapshot('codex', {weekly: null}), NOW + 10);
    assert.equal(state.reading('weekly', NOW + 10).text, '— · —');
    assert.equal(state.reading('weekly', NOW + 10).used, null);
});

test('malformed snapshots cannot overwrite previously good data', () => {
    const state = new ProviderState('codex');
    state.applySnapshot(snapshot('codex', {weekly: {remaining_percent: 71, resets_at: null}}), NOW);
    for (const invalid of [snapshot('claude', {}), snapshot('codex', {weekly: {remaining_percent: 101, resets_at: null}}),
        snapshot('codex', {weekly: {remaining_percent: 10, resets_at: 'tomorrow'}}),
        snapshot('codex', {}, {code: 'network', message: 'Error', retry_after: -1})])
        assert.throws(() => state.applySnapshot(invalid, NOW));
    assert.equal(state.reading('weekly', NOW).text, '29% · —');
});

test('readings become stale when refreshes stop', () => {
    const state = new ProviderState('codex');
    state.applySnapshot(snapshot('codex', {weekly: {remaining_percent: 71, resets_at: null}}), NOW);
    assert.equal(state.reading('weekly', NOW + 600).stale, false);
    assert.equal(state.reading('weekly', NOW + 1199).stale, false);
    assert.equal(state.reading('weekly', NOW + 1200).stale, true);
});
