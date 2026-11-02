// Pure display and polling state shared by GNOME Shell and the Node tests.
export const POLL_SECONDS = 10 * 60;
export const STALE_SECONDS = 2 * POLL_SECONDS;
export const MAX_TIMER_SECONDS = 86400;

// GLib accepts uint32 timer intervals. Long server backoffs are waited in chunks;
// the absolute deadline remains in ProviderState and is checked at every wakeup.
export function timerDelay(seconds) {
    return Math.max(1, Math.min(MAX_TIMER_SECONDS, Math.ceil(seconds)));
}

const WINDOWS = {
    claude: ['five_hour', 'weekly'],
    codex: ['weekly'],
};

export function formatCountdown(resetsAt, now) {
    if (!Number.isInteger(resetsAt))
        return '—';

    const seconds = Math.max(0, resetsAt - now);
    if (seconds === 0)
        return '0m';
    if (seconds < 60)
        return '<1m';
    if (seconds >= 86400)
        return `${Math.floor(seconds / 86400)}d${Math.floor(seconds % 86400 / 3600)}h`;
    if (seconds >= 3600)
        return `${Math.floor(seconds / 3600)}h${Math.floor(seconds % 3600 / 60)}m`;
    return `${Math.floor(seconds / 60)}m`;
}

function readWindow(value) {
    if (value === null || value === undefined)
        return null;
    if (!Number.isInteger(value.remaining_percent) || value.remaining_percent < 0 ||
        value.remaining_percent > 100 ||
        !(value.resets_at === null || Number.isInteger(value.resets_at) && value.resets_at >= 0))
        throw new Error('Invalid usage window');
    return {remaining_percent: value.remaining_percent, resets_at: value.resets_at};
}

export class ProviderState {
    constructor(provider) {
        if (!Object.hasOwn(WINDOWS, provider))
            throw new Error('Unknown provider');
        this.provider = provider;
        this.windows = {};
        this.fetchedAt = null;
        this.error = null;
        this.nextPollAt = 0;
        this.retryNotBefore = 0;
    }

    applySnapshot(snapshot, now) {
        if (snapshot?.provider !== this.provider || !Number.isInteger(snapshot.fetched_at) ||
            snapshot.fetched_at < 0 || !snapshot.windows || typeof snapshot.windows !== 'object')
            throw new Error('Invalid collector response');

        if (snapshot.error !== null) {
            const error = snapshot.error;
            if (!error || typeof error.code !== 'string' || typeof error.message !== 'string' ||
                !(error.retry_after === null ||
                    Number.isInteger(error.retry_after) && error.retry_after >= 0))
                throw new Error('Invalid collector error');
            this.fail(error, now);
            return;
        }

        // Validate the complete response before replacing any previous good data.
        const windows = {};
        for (const key of WINDOWS[this.provider])
            windows[key] = readWindow(snapshot.windows[key]);
        this.windows = windows;
        this.fetchedAt = snapshot.fetched_at;
        this.error = null;
        this.retryNotBefore = 0;
        this.nextPollAt = now + POLL_SECONDS;
        for (const window of Object.values(windows)) {
            if (window?.resets_at > now)
                this.nextPollAt = Math.min(this.nextPollAt, window.resets_at);
        }
    }

    fail(error, now) {
        this.error = {
            code: error.code,
            message: error.message.replace(/[\r\n\t]/g, ' ').slice(0, 180),
        };
        const retry = Math.max(0, error.retry_after ?? 0);
        this.retryNotBefore = now + retry;
        this.nextPollAt = now + Math.max(POLL_SECONDS, retry);
    }

    canRefresh(now) {
        return now >= this.retryNotBefore;
    }

    isPollDue(now) {
        return now >= this.nextPollAt && this.canRefresh(now);
    }

    reading(key, now) {
        const window = this.windows[key];
        if (!window)
            return {text: '— · —', stale: false, remaining: null, countdown: '—'};
        const stale = this.error !== null || now - this.fetchedAt >= STALE_SECONDS ||
            window.resets_at !== null && window.resets_at <= now;
        const countdown = formatCountdown(window.resets_at, now);
        return {
            text: `${window.remaining_percent}%${stale ? '*' : ''} · ${countdown}`,
            stale,
            remaining: window.remaining_percent,
            countdown,
        };
    }
}
