(() => {
    const status = document.querySelector('#status');
    const buttons = document.querySelectorAll('[data-action]');
    const url = document.querySelector('#url');
    const subtitleControls = document.querySelector('#subtitle-controls');
    const subtitlePicker = document.querySelector('#subtitles');
    let subtitleOptions;

    document.querySelector('#clear-url').addEventListener('click', () => {
        url.value = '';
        url.focus();
    });

    url.addEventListener('paste', event => {
        const text = event.clipboardData?.getData('text/plain');
        if (!text) return;
        event.preventDefault();
        url.value = text.trim();
    });

    function time(value) {
        if (value === null) return 'Live';
        return Math.floor(value / 60) + ':' + String(Math.floor(value % 60)).padStart(2, '0');
    }

    function renderSubtitles(snapshot) {
        subtitleControls.hidden = !snapshot.active || !snapshot.embedded;
        const state = snapshot.subtitles;
        subtitlePicker.disabled = subtitleControls.hidden || snapshot.loading || !state?.tracks.length;
        const options = subtitlePicker.disabled
            ? [['', snapshot.loading ? 'Loading subtitle tracks…' : 'No subtitles available']]
            : [['off', 'Off'], ...state.tracks.map(track => [String(track.id), track.label])];
        const key = JSON.stringify(options);
        if (key !== subtitleOptions) {
            subtitlePicker.replaceChildren(...options.map(([value, label]) => new Option(label, value)));
            subtitleOptions = key;
        }
        subtitlePicker.dataset.entry = state ? String(state.entry) : '';
        subtitlePicker.dataset.selected = subtitlePicker.disabled ? '' : String(state.selected ?? 'off');
        subtitlePicker.value = subtitlePicker.dataset.selected;
    }

    function render(snapshot) {
        status.textContent = snapshot.error ? 'Playback error — see TV'
            : !snapshot.active ? 'Ready for media'
            : !snapshot.embedded ? 'Playing in external mpv'
            : snapshot.loading ? 'Loading…'
            : (snapshot.paused ? 'Paused' : 'Playing') + ' · '
                + time(snapshot.position) + ' / ' + time(snapshot.duration)
                + ' · Volume ' + Math.round(snapshot.volume) + (snapshot.muted ? ' (muted)' : '');
        buttons.forEach(button => { button.disabled = !snapshot.active || !snapshot.embedded; });
        renderSubtitles(snapshot);
    }

    let polling = null;
    let generation = 0;
    function startPolling() {
        if (polling !== null) return;
        const current = ++generation;
        let pending = false;
        async function refresh() {
            if (pending) return;
            pending = true;
            try {
                const response = await fetch('/status', { signal: AbortSignal.timeout(2000) });
                if (!response.ok) throw new Error('Status unavailable');
                const snapshot = await response.json();
                if (current === generation) render(snapshot);
            } catch {
                if (current === generation) {
                    status.textContent = 'Launcher unavailable';
                    buttons.forEach(button => { button.disabled = true; });
                    subtitlePicker.disabled = true;
                }
            } finally {
                pending = false;
            }
        }
        polling = setInterval(refresh, 1000);
        refresh();
    }

    startPolling();
    if (typeof EventSource !== 'undefined') {
        const events = new EventSource('/events');
        events.onmessage = event => {
            try {
                render(JSON.parse(event.data));
                if (polling !== null) {
                    ++generation;
                    clearInterval(polling);
                    polling = null;
                }
            } catch {
                startPolling();
            }
        };
        events.onerror = startPolling;
    }
})();
