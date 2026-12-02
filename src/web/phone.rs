use super::{action_command, dispatch, play_command};
use topcoat::{
    Result,
    context::Cx,
    router::{content::Js, header, page, route},
    runtime::{Event, procedure, signal},
    view::{View, view},
};

#[procedure("/remote/play")]
pub(super) async fn play_url(cx: &Cx, url: String) -> Result<String> {
    command_message(cx, play_command(url)).await
}

#[procedure("/remote/control")]
pub(super) async fn control(cx: &Cx, action: String) -> Result<String> {
    command_message(cx, action_command(&action)).await
}

#[procedure("/remote/subtitle")]
pub(super) async fn select_subtitle(cx: &Cx, entry: String, track: String) -> Result<String> {
    let selection = entry
        .parse::<i64>()
        .ok()
        .filter(|entry| *entry > 0)
        .zip(if track == "off" {
            Some(None)
        } else {
            track.parse::<i64>().ok().filter(|id| *id > 0).map(Some)
        });
    let Some((entry, track)) = selection else {
        return Ok("Invalid subtitle selection".into());
    };
    command_message(
        cx,
        Some(super::Command::Subtitle(crate::player::SubtitleSelection {
            entry,
            track,
        })),
    )
    .await
}

async fn command_message(cx: &Cx, command: Option<super::Command>) -> Result<String> {
    Ok(dispatch(cx, command)
        .await
        .err()
        .map_or_else(String::new, |error| error.message().into()))
}

#[page("/")]
pub(super) async fn remote(cx: &Cx) -> Result<impl View> {
    let message = signal(cx, String::new);
    let empty = String::new();
    Ok(view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8">
                <meta name="viewport" content="width=device-width,initial-scale=1">
                <title>"Media Launcher"</title>
                <link rel="stylesheet" href="/phone.css">
                <script type="module" src="/topcoat.js" data-topcoat-usize-bits=(usize::BITS)></script>
                <script defer=(true) src="/phone.js"></script>
            </head>
            <body>
                <main>
                    <h1>"Media Launcher"</h1>
                    <p id="status">"Connecting…"</p>
                    <form method="post" action="/play" id="play"
                        @submit=$(async |event: Event| {
                            event.prevent_default();
                            message.set(empty);
                            let url = raw!("document.getElementById('url').value", String::new());
                            let _reply = play_url(url);
                            let result = raw!(
                                "await Promise.resolve(${_reply}).catch(() => 'The launcher did not confirm the command')",
                                String::new()
                            );
                            message.set(result);
                        })
                    >
                        <div id="url-field">
                            <input id="url" type="url" name="url" aria-label="Media URL"
                                placeholder="Paste a URL" inputmode="url" autocomplete="off" required=(true)>
                            <button type="button" id="clear-url" aria-label="Clear URL" title="Clear URL"
                                @click=$(|_event| message.set(empty))
                            >"×"</button>
                        </div>
                        <button type="submit">"Play URL"</button>
                    </form>
                    <p id="message" role="status">$(message.get())</p>
                    <div id="controls">
                        for (action, label) in [
                            ("pause", "Play / pause"),
                            ("stop", "Stop"),
                            ("seek_back", "−10 seconds"),
                            ("seek_forward", "+10 seconds"),
                            ("volume_down", "Volume −"),
                            ("volume_up", "Volume +"),
                            ("mute", "Mute / unmute"),
                        ] {
                            { let action = action.to_owned(); }
                            <button type="button" data-action=(&action) disabled=(true)
                                @click=$(async |_event| {
                                    message.set(empty);
                                    let _reply = control(action);
                                    let result = raw!(
                                        "await Promise.resolve(${_reply}).catch(() => 'The launcher did not confirm the command')",
                                        String::new()
                                    );
                                    message.set(result);
                                })
                            >(label)</button>
                        }
                    </div>
                    <div id="subtitle-controls" hidden=(true)>
                        <label for="subtitles">"Subtitles"</label>
                        <select id="subtitles" disabled=(true)
                            @change=$(async |_event| {
                                message.set(empty);
                                let entry = raw!("document.getElementById('subtitles').dataset.entry", String::new());
                                let track = raw!(
                                    "(() => { const picker = document.getElementById('subtitles'); const requested = picker.value; picker.value = picker.dataset.selected; return requested; })()",
                                    String::new()
                                );
                                let _reply = select_subtitle(entry, track);
                                let result = raw!(
                                    "await Promise.resolve(${_reply}).catch(() => 'The launcher did not confirm the command')",
                                    String::new()
                                );
                                message.set(result);
                            })
                        >
                            <option>"Loading subtitle tracks…"</option>
                        </select>
                    </div>
                </main>
            </body>
        </html>
    })
}

#[route(GET "/topcoat.js")]
pub(super) async fn runtime_script(cx: &Cx) -> Result<Js<&'static str>> {
    Ok(Js(include_str!(concat!(env!("OUT_DIR"), "/topcoat.js"))))
}

#[route(GET "/phone.js")]
pub(super) async fn status_script(cx: &Cx) -> Result<Js<&'static str>> {
    Ok(Js(include_str!("phone.js")))
}

#[route(GET "/phone.css")]
pub(super) async fn stylesheet(
    cx: &Cx,
) -> Result<(
    [(topcoat::router::HeaderName, &'static str); 1],
    &'static str,
)> {
    Ok((
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("phone.css"),
    ))
}
