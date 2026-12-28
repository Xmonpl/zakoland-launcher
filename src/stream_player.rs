//! Twitch playback in the Streamy tab or in the background without a window or chat.
use crate::{
    assets::Icon,
    community::{Stream, valid_channel},
    net::api_agent,
    twitch_chat::Chat,
    ui::open_url,
    ui_kit::{GOLD, MUTED, alpha, ghost_button, icon_button},
    video::{Playback, Video},
};
use anyhow::Context as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, CursorStyle, FontWeight, IntoElement, MouseButton, MouseMoveEvent, Render,
    Task, Window, div, linear_color_stop, linear_gradient, list, prelude::*, px, rgb,
};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const CHAT: f32 = 300.;
/// The bar over the picture leaves this long after the last move of the mouse.
const BAR_SECONDS: f32 = 2.5;
const VOLUME_STEPS: usize = 20;

/// Client ID of Twitch's own web player. Twitch has no public API for native playback, so this
/// may stop working without notice; the player then offers the channel page instead.
const TWITCH_WEB_CLIENT: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const TOKEN_QUERY: &str = r#"query($login: String!) {
    streamPlaybackAccessToken(channelName: $login, params: {platform: "web", playerBackend: "mediaplayer", playerType: "site"}) { value signature }
}"#;

pub(crate) fn channel_url(login: &str) -> String {
    format!("https://www.twitch.tv/{login}")
}

/// HLS address of a live channel. Ads stay in the stream, exactly as Twitch sends it.
fn address(login: &str, lowest: bool) -> anyhow::Result<String> {
    anyhow::ensure!(valid_channel(login), "Zła nazwa kanału");
    let login = login.to_ascii_lowercase();
    let reply: serde_json::Value = api_agent(10)
        .post("https://gql.twitch.tv/gql")
        .set("Client-ID", TWITCH_WEB_CLIENT)
        .send_json(serde_json::json!({"query": TOKEN_QUERY, "variables": {"login": login}}))?
        .into_json()?;
    let token = &reply["data"]["streamPlaybackAccessToken"];
    let (value, signature) = token["value"].as_str().zip(token["signature"].as_str()).context("Brak dostępu do transmisji")?;
    let url = url::Url::parse_with_params(
        &format!("https://usher.ttvnw.net/api/channel/hls/{login}.m3u8"),
        [("token", value), ("sig", signature), ("allow_source", "true")],
    )?;
    if !lowest {
        return Ok(url.into());
    }
    let list = api_agent(10).get(url.as_str()).call()?.into_string()?;
    lowest_quality(&list).map(str::to_string).context("Brak jakości wideo")
}

/// Compare pixel counts first. Bitrate only breaks ties between variants of the same size.
fn lowest_quality(list: &str) -> Option<&str> {
    let mut pending = None;
    let mut best = None;
    for line in list.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attr = |key| info.split(',').find_map(|part| part.trim().strip_prefix(key));
            pending = attr("RESOLUTION=").and_then(|size| {
                let (w, h) = size.split_once('x')?;
                let pixels = u64::from(w.parse::<u32>().ok()?) * u64::from(h.parse::<u32>().ok()?);
                let rate = attr("BANDWIDTH=").and_then(|r| r.parse().ok()).unwrap_or(u64::MAX);
                (pixels > 0 && attr("VIDEO=") != Some("\"audio_only\"")).then_some((pixels, rate))
            });
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some(rank) = pending.take() {
                if line.starts_with("https://") && best.is_none_or(|(old, _)| rank < old) {
                    best = Some((rank, line));
                }
            }
        }
    }
    best.map(|(_, url)| url)
}

/// A lookup can finish after a channel change. Only the current receiver can start playback.
enum BackgroundState {
    Pending,
    Opening(mpsc::Receiver<anyhow::Result<String>>),
    Playing(Playback),
    RetryAt(Instant),
}

pub(crate) struct BackgroundStream {
    pub login: String,
    state: BackgroundState,
}

impl BackgroundStream {
    fn lookup(login: &str, cx: &App) -> BackgroundState {
        let login = login.to_owned();
        let (tx, rx) = mpsc::channel();
        cx.background_executor().spawn(async move {
            let _ = tx.send(address(&login, true));
        }).detach();
        BackgroundState::Opening(rx)
    }

    /// Reordering the directory must not interrupt a channel that is still live.
    pub fn sync(slot: &mut Option<Self>, live: &[Stream]) {
        if let Some(current) = slot {
            if live.iter().any(|s| s.login.eq_ignore_ascii_case(&current.login)) {
                return;
            }
        }
        *slot = live.first().map(|stream| Self {
            login: stream.login.clone(),
            state: BackgroundState::Pending,
        });
    }

    /// The launcher polls this once a second, even when minimized. No frame pump is needed.
    pub fn update(&mut self, cx: &App) -> bool {
        use BackgroundState::*;
        let retry = || RetryAt(Instant::now() + Duration::from_secs(30));
        self.state = match &self.state {
            Pending => Self::lookup(&self.login, cx),
            Opening(rx) => match rx.try_recv() {
                Ok(result) => result.and_then(|url| Playback::background(&url)).map(Playing).unwrap_or_else(|_| retry()),
                Err(mpsc::TryRecvError::Disconnected) => retry(),
                Err(mpsc::TryRecvError::Empty) => return false,
            },
            Playing(player) if player.failed() => retry(),
            RetryAt(deadline) if Instant::now() >= *deadline => Self::lookup(&self.login, cx),
            _ => return false,
        };
        true
    }

    pub fn status(&self) -> &'static str {
        match self.state {
            BackgroundState::Pending | BackgroundState::Opening(_) => "Łączenie z Twitchem…",
            BackgroundState::Playing(_) => "Bez dźwięku · najniższa rozdzielczość",
            BackgroundState::RetryAt(_) => "Błąd połączenia · ponowimy próbę",
        }
    }
}

fn bar_opacity(still: Duration) -> f32 {
    ((BAR_SECONDS - still.as_secs_f32()) / 0.3).clamp(0., 1.)
}

pub(crate) struct Player {
    pub login: String,
    video: Option<Video>,
    /// Asks Twitch for the address; dropping it gives up.
    opening: Option<Task<()>>,
    failed: bool,
    paused: bool,
    volume: f32,
    muted: bool,
    mouse_moved: Instant,
    /// Opacity of the bar over the picture.
    bar: f32,
    chat: Option<Chat>,
    chat_hidden: bool,
}

impl Player {
    pub fn new(login: &str, cx: &mut Context<Self>) -> Self {
        // Ends with the player: update fails once the entity is gone.
        cx.spawn(async move |this, cx| {
            while this.update(cx, Self::tick).is_ok() {
                cx.background_executor().timer(Duration::from_millis(10)).await;
            }
        })
        .detach();
        cx.on_release(|player, cx| {
            if let Some(video) = player.video.take() {
                video.close(cx);
            }
            if let Some(chat) = player.chat.take() {
                chat.close(cx);
            }
        })
        .detach();
        let mut player = Player {
            login: login.into(),
            video: None,
            opening: None,
            failed: false,
            paused: false,
            volume: 0.5,
            muted: false,
            mouse_moved: Instant::now(),
            bar: 1.,
            chat: Some(Chat::open(login)),
            chat_hidden: false,
        };
        player.play(cx);
        player
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        (self.paused, self.failed) = (false, false);
        let login = self.login.clone();
        let address = cx.background_executor().spawn(async move { address(&login, false) });
        self.opening = Some(cx.spawn(async move |this, cx| {
            let address = address.await;
            let _ = this.update(cx, |player, cx| {
                player.video = address.and_then(|url| Video::open(&url, player.heard())).ok();
                player.failed = player.video.is_none();
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A live stream has nothing to come back to, so playing again opens it anew.
    fn stop(&mut self, cx: &mut Context<Self>) {
        self.opening = None;
        if let Some(video) = self.video.take() {
            video.close(cx);
        }
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.video.as_ref().is_some_and(Video::failed) {
            self.failed = true;
            self.stop(cx);
        }
        let talked = self.chat.as_mut().is_some_and(|chat| chat.update(cx));
        let moved = self.video.as_mut().is_some_and(|video| video.next_frame(cx));
        let bar = bar_opacity(self.mouse_moved.elapsed());
        if talked || moved || bar != self.bar {
            self.bar = bar;
            cx.notify();
        }
    }

    fn heard(&self) -> f32 {
        if self.muted { 0. } else { self.volume }
    }

    fn set_volume(&mut self, volume: f32, muted: bool, cx: &mut Context<Self>) {
        (self.volume, self.muted) = (volume, muted);
        if let Some(video) = &self.video {
            video.set_volume(self.heard());
        }
        cx.notify();
    }

    pub fn chat_width(&self) -> f32 {
        if self.chat.is_some() && !self.chat_hidden { CHAT } else { 0. }
    }

    /// Steps instead of one track: a step knows its volume, a track would have to measure itself.
    fn view_volume(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let heard = self.heard();
        div().flex().children((1..=VOLUME_STEPS).map(|step| {
            let volume = step as f32 / VOLUME_STEPS as f32;
            let color = if volume <= heard + 0.001 { rgb(GOLD) } else { alpha(0xffffff, 0x40) };
            div().id(("player-volume", step)).w(px(5.)).h(px(24.)).flex().items_center().cursor_pointer()
                .child(div().w_full().h(px(5.)).bg(color))
                .on_mouse_down(MouseButton::Left, cx.listener(move |p, _, _, cx| p.set_volume(volume, false, cx)))
                .on_mouse_move(cx.listener(move |p, e: &MouseMoveEvent, _, cx| {
                    if e.dragging() {
                        p.set_volume(volume, false, cx);
                    }
                }))
        }))
    }

    fn view_bar(&self, opacity: f32, full: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let url = channel_url(&self.login);
        let stopped = self.paused || self.failed;
        let silent = self.heard() == 0.;
        div()
            .absolute().bottom_0().left_0().right_0().h(px(84.)).px_3().pt(px(30.)).flex().items_center().gap_2()
            .bg(linear_gradient(0., linear_color_stop(alpha(0, 0xe8), 0.45), linear_color_stop(alpha(0, 0), 1.)))
            .opacity(opacity)
            // the picture below must not take clicks meant for the bar
            .occlude()
            .on_mouse_move(cx.listener(|p, _, _, _| p.mouse_moved = Instant::now()))
            .child(icon_button("player-play", if stopped { Icon::Play } else { Icon::Pause }, 34.)
                .on_click(cx.listener(move |p, _, _, cx| {
                    if stopped {
                        p.play(cx);
                    } else {
                        p.paused = true;
                        p.stop(cx);
                    }
                })))
            .child(icon_button("player-mute", if silent { Icon::VolumeOff } else { Icon::Volume }, 34.)
                .on_click(cx.listener(|p, _, _, cx| p.set_volume(p.volume, !p.muted, cx))))
            .child(self.view_volume(cx))
            .child(div().w(px(42.)).text_sm().child(format!("{:.0}%", self.heard() * 100.)))
            .when(!stopped, |bar| {
                bar.child(div().flex_shrink_0().rounded_md().px_2().py_1().bg(rgb(0xc63546)).text_xs()
                    .font_weight(FontWeight::BOLD).text_color(rgb(0xffffff)).child("NA ŻYWO"))
            })
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(self.login.clone()))
            .when(self.chat.is_some(), |bar| {
                let label = if self.chat_hidden { "Pokaż czat" } else { "Ukryj czat" };
                bar.child(ghost_button("player-chat", None, label)
                    .on_click(cx.listener(|p, _, _, cx| { p.chat_hidden = !p.chat_hidden; cx.notify(); })))
            })
            .child(ghost_button("player-twitch", Some(Icon::External), "Twitch").on_click(move |_, _, _| open_url(&url)))
            .child(icon_button("player-full", if full { Icon::Close } else { Icon::Maximize }, 34.)
                .on_click(|_, window, _| window.toggle_fullscreen()))
    }

    fn view_chat(&self, chat: &Chat, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let url = format!("https://www.twitch.tv/popout/{}/chat", self.login);
        let lines = if chat.is_empty() {
            div().p_3().text_sm().text_color(rgb(MUTED)).child("Tu pojawią się nowe wiadomości z czatu.").into_any_element()
        } else {
            let row = cx.processor(|player: &mut Self, i: usize, _, _| match &player.chat {
                Some(chat) => chat.row(i).into_any_element(),
                None => div().into_any_element(),
            });
            list(chat.list.clone(), row).size_full().into_any_element()
        };
        div().w(px(CHAT)).h_full().flex_shrink_0().flex().flex_col()
            .child(div().flex_1().min_h_0().child(lines))
            .child(div().p_2().child(ghost_button("chat-write", Some(Icon::External), "Napisz na Twitchu").w_full()
                .on_click(move |_, _, _| open_url(&url))))
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let full = window.is_fullscreen();
        let picture = self.video.as_ref().and_then(Video::view);
        // without a picture there is nothing to uncover
        let bar = if picture.is_some() { self.bar } else { 1. };
        let picture: AnyElement = picture.unwrap_or_else(|| {
            let message = match (self.failed, self.paused) {
                (true, _) => "Nie udało się odtworzyć transmisji. Otwórz ją na Twitchu.",
                (_, true) => "Transmisja wstrzymana.",
                _ => "Łączymy się z Twitchem…",
            };
            div().px_4().text_center().child(message).into_any_element()
        });
        let screen = div()
            .id("player-screen").relative().flex_1().min_w_0().h_full().flex().items_center().justify_center().bg(rgb(0x000000))
            .on_mouse_move(cx.listener(|p, _, _, _| p.mouse_moved = Instant::now()))
            .on_click(|e: &ClickEvent, window, _| {
                if e.click_count() == 2 {
                    window.toggle_fullscreen();
                }
            })
            .when(full && bar == 0., |screen| screen.cursor(CursorStyle::None))
            .child(picture)
            .when(bar > 0., |screen| screen.child(self.view_bar(bar, full, cx)));
        let chat = self.chat.as_ref().filter(|_| !self.chat_hidden).map(|chat| self.view_chat(chat, cx));
        div().size_full().flex().bg(rgb(0x17100c)).text_color(rgb(0xffdb94)).child(screen).children(chat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_leaves_a_still_mouse() {
        assert_eq!(bar_opacity(Duration::from_secs(1)), 1.);
        assert!((0.4..0.6).contains(&bar_opacity(Duration::from_millis(2350))));
        assert_eq!(bar_opacity(Duration::from_secs(9)), 0.);
    }

    #[test]
    fn picks_the_smallest_variant_with_a_picture() {
        let list = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=8042999,RESOLUTION=1920x1080,CODECS=\"avc1.4D402A,mp4a.40.2\"\nhttps://a/1080\n\
            #EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"160p30\"\n\
            #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=1,BANDWIDTH=216299,RESOLUTION=284x160\nhttps://a/160\n\
            #EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"mp4a.40.2\",VIDEO=\"audio_only\"\nhttps://a/audio\n";
        assert_eq!(lowest_quality(list), Some("https://a/160"));
        assert_eq!(lowest_quality("#EXTM3U\n"), None);
        assert!(address("../zly", false).is_err());
    }

    #[test]
    fn resolution_precedes_bitrate_and_audio_is_never_selected() {
        let list = r#"#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=100,RESOLUTION=640x360
https://a/360
#EXT-X-STREAM-INF:BANDWIDTH=300,RESOLUTION=284x160
https://a/160-high
#EXT-X-STREAM-INF:RESOLUTION=284x160,BANDWIDTH=200
# comment
https://a/160-low
#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=1x1,VIDEO="audio_only"
https://a/audio
#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=0x0
https://a/invalid
#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=1x1
http://a/insecure"#;
        assert_eq!(lowest_quality(list), Some("https://a/160-low"));
        assert_eq!(lowest_quality("#EXT-X-STREAM-INF:BANDWIDTH=1\nhttps://a/audio"), None);
    }

    #[test]
    fn background_keeps_one_live_channel_until_it_goes_offline() {
        let mut streams: Vec<Stream> = serde_json::from_value(serde_json::json!([
            {"login":"first","name":"First","title":"RP","viewers":12},
            {"login":"second","name":"Second","title":"RP","viewers":5}
        ])).unwrap();
        let mut slot = None;
        BackgroundStream::sync(&mut slot, &streams);
        assert_eq!(slot.as_ref().unwrap().login, "first");
        let (tx, rx) = mpsc::channel();
        slot.as_mut().unwrap().state = BackgroundState::Opening(rx);

        streams.reverse();
        streams[1].login = "FIRST".into();
        BackgroundStream::sync(&mut slot, &streams);
        assert!(matches!(slot.as_ref().unwrap().state, BackgroundState::Opening(_)));
        assert_eq!(slot.as_ref().unwrap().login, "first");

        BackgroundStream::sync(&mut slot, &streams[..1]);
        assert_eq!(slot.as_ref().unwrap().login, "second");
        assert!(tx.send(Ok("late reply".into())).is_err());
        BackgroundStream::sync(&mut slot, &[]);
        assert!(slot.is_none());
    }
}
