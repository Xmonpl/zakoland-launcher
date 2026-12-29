//! All rendering for the launcher window.
//!
//! Layout: a glass top bar with sliding tab indicator sits over a full-bleed,
//! slowly panning scenery carousel. Home is a "launch screen" (hero copy, big
//! play button, news cards); the other tabs are scrollable pages that dim the
//! scenery behind them.

use crate::art::Scene;
use crate::assets::Icon;
use crate::core::save_settings;
use crate::screenshots::ScreenshotEntry;
use crate::self_update::start_install;
use crate::system_info::memory_limits;
use crate::text_edit::byte;
use crate::ui::{DISCORD, NavTab, StreamStatus, WEBSITE, ZakolandApp, copy_to_clipboard, open_path, open_url};
use crate::ui_kit::*;
use crate::ui_kit::fill;
use crate::version::VERSION;
use gpui::prelude::*;
use gpui::*;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// Logo Zakolandu z press kitu (zakoland.pl/media, PNG 640×583, przezroczyste tło), wbudowane w program.
fn logo() -> Arc<Image> {
    static LOGO: OnceLock<Arc<Image>> = OnceLock::new();
    LOGO.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../assets/brand/zakoland-logo.png").to_vec())))
        .clone()
}

/// Szerokość logo dla danej wysokości (proporcje 640×583).
fn logo_w(h: f32) -> f32 {
    h * 640.0 / 583.0
}

#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
const MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MONO: &str = "monospace";

const TOPBAR_H: f32 = 64.0;
const TAB_W: f32 = 96.0;
const TABS: [NavTab; 6] = [NavTab::Home, NavTab::Screenshots, NavTab::Mods, NavTab::Streams, NavTab::Shop, NavTab::Settings];

#[cfg(target_os = "macos")]
const TRAFFIC_LIGHT_INSET: f32 = 78.0;
#[cfg(not(target_os = "macos"))]
const TRAFFIC_LIGHT_INSET: f32 = 0.0;

/// Puste pole paska, za które przeciąga się okno (Windows: obszar sterowania, Linux: ruch okna przez kompozytor).
fn drag_area(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h_full()
        .flex()
        .items_center()
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
}

fn nav_icon(t: NavTab) -> Icon {
    match t {
        NavTab::Home => Icon::Home,
        NavTab::Screenshots => Icon::Images,
        NavTab::Mods => Icon::Wrench,
        NavTab::Streams => Icon::Play,
        NavTab::Shop => Icon::Cart,
        NavTab::Settings => Icon::Settings,
    }
}

fn tab_index(t: NavTab) -> usize {
    TABS.iter().position(|x| *x == t).unwrap_or(0)
}

fn text_hash(s: &str) -> u64 {
    s.bytes().fold(7u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64))
}

struct Slide {
    path: PathBuf,
    title: String,
    caption: String,
}

/// Slow pan + zoom over an image that always covers its parent.
fn ken_burns(on: bool, path: PathBuf, id: impl Into<ElementId>, flip: bool) -> AnyElement {
    let image = img(path).absolute().object_fit(ObjectFit::Cover);
    let image = looping(on, image, id, 26_000, pulsating_between(0.0, 1.0), 0.5, move |el, v| {
        let v = if flip { 1.0 - v } else { v };
        let size = 1.10 + 0.08 * v;
        let slack = size - 1.0;
        el.w(relative(size))
            .h(relative(size))
            .left(relative(-slack * (0.15 + 0.7 * v)))
            .top(relative(-slack * (0.6 - 0.3 * v)))
    });
    fill().overflow_hidden().child(image).into_any_element()
}

/// Wind-blown sand and a tumbleweed just above the cards.
fn prairie_wind() -> AnyElement {
    looping(true, div().size_full(), "prairie-wind", 14500, |t| t, 0.0, |el, t| {
        el.child(canvas(|_, _, _| (), move |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let at = |x, y| bounds.origin + point(px(x), px(y));
            for i in 0..28 {
                let seed = i as f32;
                let u = (t * (2.0 + seed % 3.0) + seed * 0.618).fract();
                let x = width * u;
                let y = 52.0 - (seed * 11.7 % 33.0) + 5.0 * (u * 9.0 + seed).sin();
                let fade = (u * std::f32::consts::PI).sin();
                window.paint_quad(gpui::fill(Bounds::new(at(x, y), size(px(2.0 + seed % 5.0), px(1.6))),
                    alpha(0xffcb78, (145.0 * fade) as u8)));
            }
            // Cross in a gust, then leave the scene still for a few seconds.
            let u = (t - 0.12) / 0.52;
            if !(0.0..1.0).contains(&u) { return; }
            let distance = u * (width + 44.0);
            let x = distance - 22.0;
            let bounce = (u * 19.0).sin().abs() * (4.0 + 10.0 * (u * 7.0).sin().abs());
            let y = 43.0 - bounce;
            window.paint_quad(gpui::fill(Bounds::new(at(x - 15.0, 60.0), size(px(30.), px(4.))),
                alpha(0x261005, 0x66)).corner_radii(px(2.)));
            for (layer, color) in [0x381d0a, 0x9a5720, 0xf0b661].into_iter().enumerate() {
                let mut twigs = PathBuilder::stroke(px(1.8 - layer as f32 * 0.4));
                for j in 0..8 {
                    let k = (8 * layer + j) as f32;
                    let a = distance / 17.0 + k * 2.4 + (k * 1.7).sin() * 0.32;
                    let p = |r: f32, angle: f32| at(x + r * angle.cos(), y + r * angle.sin());
                    let tip = 14.0 + (k * 5.3).sin() * 4.0;
                    twigs.move_to(p(12.0, a - 2.3));
                    twigs.curve_to(p(tip, a), p(4.0 + k % 14.0, a - 1.3));
                    twigs.move_to(p(tip * 0.66, a - 0.45));
                    twigs.line_to(p(tip + 1.0, a - 0.62));
                }
                if let Ok(path) = twigs.build() { window.paint_path(path, rgb(color)); }
            }
        }).size_full())
    })
}

fn character_portrait(portrait: Arc<Image>) -> Div {
    // The inventory render leaves 58 of 640 pixels below the soles.
    let mut ground = div().absolute().left_0().bottom(px(28.0)).w_full().h_0();
    for i in 0..14 {
        let r = i as f32 / 13.0;
        let width = 164.0 - 106.0 * r;
        let height = 26.0 - 19.0 * r;
        ground = ground.child(div().absolute().rounded_full()
            .left(px((208.0 - width) / 2.0)).top(px(-height / 2.0))
            .w(px(width)).h(px(height)).bg(alpha(0x170903, 0x19)));
    }
    div().flex().flex_col().items_center().justify_center().gap_1().w(px(208.0))
        .child(div().relative().w_full().h(px(310.0)).flex_shrink_0()
            .child(ground)
            .child(img(portrait).absolute().top_0().left(px(11.0)).w(px(186.0)).h(px(310.0)).object_fit(ObjectFit::Contain)))
        .child(div().rounded_full().bg(alpha(0x160f0b, 0xb0)).px_3().py_1()
            .child(eyebrow("OSTATNIA POSTAĆ")))
}

impl ZakolandApp {
    fn thumb_for(&self, entry: &ScreenshotEntry) -> Option<PathBuf> {
        self.thumb_map.get(&entry.path).cloned()
    }

    fn scene(&self, scene: Scene) -> Option<PathBuf> {
        let idx = Scene::ALL.iter().position(|s| *s == scene)?;
        self.art.get(idx).cloned()
    }

    fn slides(&self) -> Vec<Slide> {
        let mut v: Vec<Slide> = Scene::ALL
            .iter()
            .zip(self.art.iter())
            .map(|(s, p)| Slide { path: p.clone(), title: s.title().to_string(), caption: s.caption().to_string() })
            .collect();
        for e in self.screenshots.iter().take(2) {
            if let Some(t) = self.thumb_for(e) {
                v.push(Slide { path: t, title: "Twój zrzut".to_string(), caption: format!("Zrzut ekranu z {}", e.date_label()) });
            }
        }
        v
    }

    fn account_label(&self) -> &'static str {
        match &self.account.profile {
            None => "Wybierz konto",
            Some(p) if p.offline.is_some() => "Non-premium",
            Some(_) => "Konto Microsoft",
        }
    }

    /// EXP points of the signed-in account, once the API has told them.
    pub(crate) fn exp_label(&self) -> Option<String> {
        let (id, exp) = self.account_exp.as_ref()?;
        (&self.account.profile.as_ref()?.id == id).then(|| format!("{exp} pkt EXP"))
    }

    pub(crate) fn signed_in(&self) -> bool {
        self.account.profile.is_some()
    }

    fn avatar(&self, d: f32) -> AnyElement {
        let name = self.account.profile.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        if let (Some(head), true) = (&self.portrait_head, self.signed_in()) {
            return div()
                .size(px(d))
                .rounded(px(d * 0.26))
                .flex_shrink_0()
                .bg(alpha(0xffffff, 0x14))
                .child(img(head.clone()).size_full().rounded(px(d * 0.26)))
                .into_any_element();
        }
        match (&self.account_face, self.signed_in()) {
            (Some(face), true) => img(face.clone())
                .w(px(d))
                .h(px(d))
                .rounded(px(d * 0.26))
                .flex_shrink_0()
                .into_any_element(),
            (_, true) => div()
                .w(px(d))
                .h(px(d))
                .rounded(px(d * 0.26))
                .flex_shrink_0()
                .bg(linear_gradient(135.0, linear_color_stop(rgb(SUNSET), 0.0), linear_color_stop(rgb(BLOOD), 1.0)))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(d * 0.45))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(0xffffff))
                .child(name.chars().next().unwrap_or('Z').to_uppercase().to_string())
                .into_any_element(),
            _ => div()
                .w(px(d))
                .h(px(d))
                .rounded(px(d * 0.26))
                .flex_shrink_0()
                .bg(alpha(0xffffff, 0x14))
                .border_1()
                .border_color(alpha(0xffffff, 0x24))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::User, d * 0.5, rgb(MUTED)))
                .into_any_element(),
        }
    }

    // ------------------------------------------------------------ backdrop

    fn view_backdrop(&self) -> Div {
        let anim = self.anim_on();
        let slides = self.slides();
        let mut layer = fill().overflow_hidden().bg(linear_gradient(
            160.0,
            linear_color_stop(rgb(CHOCOLATE), 0.0),
            linear_color_stop(rgb(INK), 1.0),
        ));

        if slides.is_empty() {
            layer = layer
                .child(orb(anim, "bg-orb-a", 720.0, SUNSET, 80, 300.0, -280.0, 90.0, 60.0, 24))
                .child(orb(anim, "bg-orb-b", 560.0, GOLD, 30, 760.0, 380.0, 70.0, 80.0, 30));
        } else {
            let cur = self.hero_slide.min(slides.len() - 1);
            if let Some(prev) = self.hero_prev.filter(|p| *p < slides.len() && *p != cur) {
                layer = layer.child(ken_burns(anim, slides[prev].path.clone(), ElementId::NamedInteger("kb".into(), prev as u64), prev % 2 == 1));
            }
            let current = div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(ken_burns(anim, slides[cur].path.clone(), ElementId::NamedInteger("kb".into(), cur as u64), cur % 2 == 1));
            layer = layer.child(once(anim, current, ElementId::NamedInteger("slide-fade".into(), self.hero_gen), 1400, |el, t| {
                el.opacity(ease_out_cubic(t))
            }));
        }

        // Legibility gradients: left for hero copy, bottom for cards, top for the bar.
        layer = layer
            .child(fill().bg(linear_gradient(
                90.0,
                linear_color_stop(alpha(INK, 0xe8), 0.0),
                linear_color_stop(alpha(INK, 0x10), 0.7),
            )))
            .child(fill().bg(linear_gradient(
                0.0,
                linear_color_stop(alpha(INK, 0x00), 0.45),
                linear_color_stop(alpha(INK, 0xf4), 1.0),
            )))
            .child(fill().bg(linear_gradient(
                180.0,
                linear_color_stop(alpha(INK, 0xb0), 0.0),
                linear_color_stop(alpha(INK, 0x00), 0.18),
            )));

        // Inner pages sit on a much darker, warm (chocolate) veil.
        let home = self.tab == NavTab::Home;
        let was_home = self.prev_tab == NavTab::Home;
        let (from, to) = match (was_home, home) {
            (true, false) => (0.0, 1.0),
            (false, true) => (1.0, 0.0),
            (_, true) => (0.0, 0.0),
            (_, false) => (1.0, 1.0),
        };
        let veil = fill().bg(linear_gradient(
            170.0,
            linear_color_stop(alpha(0x1c0c04, 0xe6), 0.0),
            linear_color_stop(alpha(INK, 0xf6), 0.7),
        ));
        layer = layer.child(once(anim, veil, ElementId::NamedInteger("veil".into(), self.nav_gen), 520, move |el, t| {
            el.opacity(from + (to - from) * ease_out_cubic(t))
        }));
        if !home {
            layer = layer
                .child(orb(anim, "page-orb-a", 640.0, BLOOD, 46, -160.0, -220.0, 60.0, 40.0, 26))
                .child(orb(anim, "page-orb-b", 520.0, GOLD, 18, 820.0, 420.0, 70.0, 50.0, 32));
        }
        layer
    }

    // ------------------------------------------------------------- top bar

    fn view_topbar(&self, width: Pixels, cx: &mut Context<Self>) -> Stateful<Div> {
        // six tabs, a long nick and the window buttons need about 1250 px; below it the extras go
        let roomy = width >= px(1250.);
        let anim = self.anim_on();

        let brand = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(img(logo()).w(px(logo_w(40.0))).h(px(40.0)).object_fit(ObjectFit::Contain))
            .when(roomy, |brand| brand.child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(16.0)).line_height(px(18.0)).font_weight(FontWeight::EXTRA_BOLD).text_color(rgb(TEXT)).child("ZAKOLAND"))
                    .child(div().text_size(px(10.0)).line_height(px(14.0)).font_weight(FontWeight::BOLD).text_color(rgb(GOLD)).child("SEZON 1 · ROLEPLAY")),
            ));

        // Tabs with a sliding highlight.
        let cur = tab_index(self.tab) as f32;
        let prev = tab_index(self.prev_tab) as f32;
        let highlight = div()
            .absolute()
            .top(px(0.0))
            .left(px(cur * TAB_W))
            .w(px(TAB_W))
            .h_full()
            .rounded(px(12.0))
            .bg(alpha(0xffffff, 0x12))
            .border_1()
            .border_color(alpha(0xffffff, 0x1a))
            .child(
                div()
                    .absolute()
                    .bottom(px(-1.0))
                    .left(px(TAB_W / 2.0 - 14.0))
                    .w(px(28.0))
                    .h(px(3.0))
                    .rounded_full()
                    .bg(gold_gradient())
                    .shadow(glow_shadow(GOLD, 0xc0, 12.0)),
            );
        let highlight = once(anim, highlight, ElementId::NamedInteger("tab-slide".into(), self.nav_gen), 420, move |el, t| {
            let e = ease_out_back(t);
            el.left(px((prev + (cur - prev) * e) * TAB_W))
        });
        let mut tabs = div().relative().flex().flex_row().h(px(40.0)).child(highlight);
        for (i, t) in TABS.into_iter().enumerate() {
            let active = self.tab == t;
            let group: SharedString = format!("tab-{i}").into();
            tabs = tabs.child(
                div()
                    .id(ElementId::NamedInteger("nav-tab".into(), i as u64))
                    .group(group.clone())
                    .cursor_pointer()
                    .w(px(TAB_W))
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .rounded(px(12.0))
                    .active(|s| s.opacity(0.7))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.set_tab(t);
                        cx.notify();
                    }))
                    .child(
                        icon(nav_icon(t), 15.0, if active { rgb(GOLD) } else { rgb(MUTED) })
                            .group_hover(group.clone(), |s| s.text_color(rgb(TEXT))),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(if active { FontWeight::BOLD } else { FontWeight::MEDIUM })
                            .text_color(if active { rgb(TEXT) } else { rgb(0xd3c5b5) })
                            .group_hover(group, |s| s.text_color(rgb(TEXT)))
                            .child(t.nav_label()),
                    )
                    .when(t == NavTab::Streams && matches!(self.stream_status, StreamStatus::Ready) && !self.channels.live.is_empty(), |tab| {
                        tab.relative().child(div().absolute().top(px(-5.)).right(px(-2.))
                            .flex().justify_center().items_center().rounded_full().min_w(px(18.)).px_1().h(px(18.))
                            .bg(rgb(0xc63546)).text_color(rgb(0xffffff)).text_xs().font_weight(FontWeight::BOLD)
                            .child(self.channels.live.len().to_string()))
                    }),
            );
        }

        // Right cluster: server chip + account.
        let online = self.server_info.as_ref().map(|s| s.online).unwrap_or(false);
        let server_label = match &self.server_info {
            Some(s) if s.online => format!("{} / {}", s.players, s.max_players),
            Some(_) => "Offline".to_string(),
            None => "…".to_string(),
        };
        let server_chip = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(34.0))
            .rounded(px(10.0))
            .bg(alpha(0x000000, 0x40))
            .border_1()
            .border_color(alpha(0xffffff, 0x14))
            .child(live_dot(anim, "top-dot", if online { GREEN } else { AMBER }))
            .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(server_label));

        let name = self.account.profile.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "Zaloguj się".to_string());
        let account = div()
            .id("btn-account")
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .pl(px(4.0))
            .pr_3()
            .h(px(40.0))
            .rounded(px(12.0))
            .bg(if self.account_menu_open { alpha(0xffffff, 0x1c) } else { alpha(0xffffff, 0x0e) })
            .border_1()
            .border_color(if self.account_menu_open { alpha(GOLD, 0x90) } else { alpha(0xffffff, 0x18) })
            .hover(|s| s.border_color(alpha(GOLD, 0x90)).bg(alpha(0xffffff, 0x18)))
            .active(|s| s.opacity(0.8))
            .on_click(cx.listener(|app, _, _, cx| {
                if app.account.profile.is_none() {
                    app.start_login();
                } else {
                    app.account_menu_open = !app.account_menu_open;
                }
                cx.notify();
            }))
            .child(self.avatar(32.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(13.0)).line_height(px(16.0)).font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(name))
                    .child(div().text_size(px(10.0)).line_height(px(13.0)).text_color(rgb(MUTED)).child(self.exp_label().unwrap_or_else(|| self.account_label().to_string()))),
            )
            .child(icon(if self.signed_in() { Icon::ChevronDown } else { Icon::LogOut }, 14.0, rgb(MUTED)));

        let mut right = div().flex().flex_row().items_center().gap_2().when(roomy, |right| right.child(server_chip)).child(account);
        #[cfg(not(target_os = "macos"))]
        {
            right = right.child(div().w(px(8.0))).child(self.window_controls());
        }
        #[cfg(target_os = "macos")]
        {
            right = right.child(div().w(px(2.0)));
        }

        div()
            .id("topbar")
            .relative()
            .flex_shrink_0()
            .h(px(TOPBAR_H))
            .w_full()
            .pl(px(20.0 + TRAFFIC_LIGHT_INSET))
            .pr(px(16.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .bg(linear_gradient(180.0, linear_color_stop(alpha(INK, 0xc0), 0.0), linear_color_stop(alpha(INK, 0x60), 1.0)))
            .border_b_1()
            .border_color(alpha(0xffffff, 0x0f))
            .gap_4()
            // Przeciąganie okna tylko na pustych polach paska. GPUI (Windows) bierze pierwszy pasujący obszar
            // sterowania w kolejności rysowania, a rodzic rysuje się przed dziećmi — obszar „Drag” na całym pasku
            // przykrywał przyciski minimalizuj/maksymalizuj/zamknij i nie dało się ich kliknąć.
            .child(drag_area("drag-brand").w(px(if roomy { 190.0 } else { 50.0 })).flex_shrink_0().child(brand))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(drag_area("drag-left").flex_1().h_full())
                    .child(tabs)
                    .child(drag_area("drag-right").flex_1().h_full()),
            )
            .child(div().flex_shrink_0().child(right))
    }

    #[cfg(not(target_os = "macos"))]
    fn window_controls(&self) -> Div {
        let ctl = |id: &'static str, ic: Icon, area: WindowControlArea, danger: bool| {
            div()
                .id(id)
                .w(px(34.0))
                .h(px(34.0))
                .rounded(px(9.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| if danger { s.bg(rgb(0xc42b3c)) } else { s.bg(alpha(0xffffff, 0x18)) })
                // Bez window_control_area: GPUI 0.2.2 na Windows obsługuje natywny przycisk tylko wtedy, gdy nikt nie
                // przejmie wciśnięcia, a fokus korzenia okna (track_focus) robi prevent_default przy każdym kliknięciu —
                // natywne „X” nic nie robiło. Zwykły przycisk w obszarze klienta działa jak każdy inny w launcherze.
                .on_click(move |_, window, cx| match area {
                    WindowControlArea::Min => window.minimize_window(),
                    WindowControlArea::Max => window.zoom_window(),
                    WindowControlArea::Close => cx.quit(),
                    WindowControlArea::Drag => {}
                })
                .child(icon(ic, 15.0, rgb(TEXT)))
        };
        div()
            .flex()
            .flex_row()
            .gap_1()
            .child(ctl("win-min", Icon::Minus, WindowControlArea::Min, false))
            .child(ctl("win-max", Icon::Square, WindowControlArea::Max, false))
            .child(ctl("win-close", Icon::Close, WindowControlArea::Close, true))
    }

    fn view_account_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let anim = self.anim_on();
        let name = self.account.profile.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        let row = |id: &'static str, ic: Icon, label: &'static str, color: u32| {
            div()
                .id(id)
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .px_3()
                .h(px(40.0))
                .rounded(px(10.0))
                .hover(|s| s.bg(alpha(0xffffff, 0x12)))
                .active(|s| s.opacity(0.7))
                .child(icon(ic, 16.0, rgb(color)))
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(rgb(color)).child(label))
        };
        let menu = panel()
            .absolute()
            .top(px(TOPBAR_H - 4.0))
            .right(px(16.0))
            .w(px(272.0))
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .occlude()
            .child(
                div()
                    .relative()
                    .overflow_hidden()
                    .h(px(84.0))
                    .rounded(px(14.0))
                    .mb_1()
                    .children(self.scene(Scene::Sunset).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover)))
                    .child(fill().bg(linear_gradient(90.0, linear_color_stop(alpha(INK, 0xe0), 0.0), linear_color_stop(alpha(INK, 0x40), 1.0))))
                    .child(
                        fill()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .px_3()
                            .child(self.avatar(48.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_base().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(name))
                                    .child(div().flex().flex_row().items_center().gap_1().child(icon(Icon::Check, 11.0, rgb(GREEN))).child(div().text_xs().text_color(rgb(0xc9f2d6)).child(self.account_label())))
                                    .children(self.exp_label().map(|exp| div().text_xs().font_weight(FontWeight::BOLD).text_color(rgb(GOLD)).child(exp))),
                            ),
                    ),
            )
            .child(row("menu-panel", Icon::External, "Konto i Minecraft", GOLD).on_click(cx.listener(|app, _, _, cx| {
                app.account_menu_open = false;
                open_url("https://zakoland.pl/panel/konto");
                cx.notify();
            })))
            .child(row("menu-settings", Icon::Settings, "Ustawienia", TEXT).on_click(cx.listener(|app, _, _, cx| {
                app.set_tab(NavTab::Settings);
                cx.notify();
            })))
            .child(div().h(px(1.0)).mx_2().my_1().bg(alpha(0xffffff, 0x10)))
            .child(row("btn-logout", Icon::LogOut, "Wyloguj", ROSE).on_click(cx.listener(|app, _, _, cx| {
                let cid = app.services.client_id.clone();
                app.account.logout(&cid);
                app.session_deferred = false;
                app.account_face = None;
                app.shop = Default::default();
                app.account_menu_open = false;
                app.status_text = "Wylogowano.".to_string();
                cx.notify();
            })));
        let menu = once(anim, menu, "account-menu", 260, |el, t| {
            let e = ease_out_cubic(t);
            el.opacity(e).top(px(TOPBAR_H - 4.0 - 10.0 * (1.0 - e)))
        });
        fill()
            .child(
                div()
                    .id("menu-scrim")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.account_menu_open = false;
                        cx.notify();
                    })),
            )
            .child(menu)
            .into_any_element()
    }

    // ---------------------------------------------------------------- home

    fn view_play_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let anim = self.anim_on();
        let running = self.is_game_running();
        let pct = (self.progress_val * 100.0).clamp(0.0, 100.0);

        let h = 68.0;

        let base = div()
            .id("btn-play-main")
            .relative()
            .overflow_hidden()
            .w_full()
            .h(px(h))
            .rounded(px(20.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap_3()
            .on_click(cx.listener(|app, _, _, cx| {
                app.start_play();
                cx.notify();
            }));

        let left = crate::community::remaining(self.opens_at);
        if left > 0 && !running && !self.busy {
            return base.bg(alpha(0x26190e, 0xf0)).border_1().border_color(alpha(GOLD, 0x90))
                .child(div().flex().flex_col().items_center()
                    .child(div().text_xs().text_color(rgb(GOLD)).child("KONSERWACJA · OTWARCIE ZA"))
                    .child(div().font_family(MONO).text_xl().font_weight(FontWeight::BOLD)
                        .text_color(rgb(TEXT)).child(crate::community::countdown(left))))
                .into_any_element();
        }
        if running {
            return base
                .bg(linear_gradient(100.0, linear_color_stop(alpha(0x1f6b45, 0xf0), 0.0), linear_color_stop(alpha(0x0f3a26, 0xf0), 1.0)))
                .border_1()
                .border_color(alpha(GREEN, 0x80))
                .shadow(glow_shadow(GREEN, 0x50, 30.0))
                .child(live_dot(anim, "play-live", GREEN))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(22.0)).line_height(px(26.0)).font_weight(FontWeight::EXTRA_BOLD).text_color(rgb(0xeafff2)).child("W GRZE"))
                        .child(div().text_xs().text_color(rgb(0xa8e8c2)).child("Minecraft działa")),
                )
                .into_any_element();
        }

        if self.busy {
            let fill_bar = div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                // GPUI przycina dzieci do prostokąta, nie do zaokrąglenia — pasek i połysk mają własne rogi przycisku.
                .w(relative((pct / 100.0).max(0.12)))
                .rounded(px(20.0))
                .bg(linear_gradient(90.0, linear_color_stop(alpha(GOLD_DEEP, 0x90), 0.0), linear_color_stop(alpha(GOLD, 0xd0), 1.0)));
            let shimmer = looping(
                anim,
                div().absolute().top_0().w(relative(0.52)).h_full().rounded(px(20.0)).bg(linear_gradient(
                    90.0,
                    linear_color_stop(alpha(0xffffff, 0x00), 0.0),
                    linear_color_stop(alpha(0xffffff, 0x40), 1.0),
                )),
                "play-shimmer-busy",
                1400,
                |t| t,
                0.0,
                // Tylko w obrębie przycisku: wystający połysk nie miałby zaokrąglonych rogów.
                move |el, t| el.left(relative(t * 0.48)).opacity(1.0 - (2.0 * t - 1.0).powi(4)),
            );
            return base
                .bg(alpha(0x221b15, 0xf0))
                .border_1()
                .border_color(alpha(GOLD, 0x60))
                .child(fill_bar)
                .child(shimmer)
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(looping(
                            anim,
                            icon(Icon::Download, 22.0, rgb(TEXT)),
                            "busy-icon",
                            1000,
                            pulsating_between(0.4, 1.0),
                            1.0,
                            |el, v| el.opacity(v),
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(20.0)).line_height(px(24.0)).font_weight(FontWeight::EXTRA_BOLD).text_color(rgb(TEXT)).child(format!("{pct:.0}%")))
                                .child(div().text_xs().text_color(rgb(0xe9dcc0)).child("Przygotowywanie gry…")),
                        ),
                )
                .into_any_element();
        }

        let (title, sub) = if self.signed_in() {
            ("GRAJ", "Zakoland RP")
        } else {
            ("ZALOGUJ I GRAJ", "Wybierz konto Minecraft")
        };
        let shine = looping(
            anim,
            div().absolute().top(px(-30.0)).w(px(70.0)).h(px(h + 60.0)).bg(linear_gradient(
                90.0,
                linear_color_stop(alpha(0xffffff, 0x00), 0.0),
                linear_color_stop(alpha(0xffffff, 0x70), 0.5),
            )),
            "play-shine",
            3600,
            |t| t,
            0.0,
            move |el, t| {
                let local = window_t(t, 0.0, 0.45);
                el.left(relative(-0.35 + local * 1.45)).opacity(if local >= 1.0 { 0.0 } else { 1.0 })
            },
        );
        let btn = base
            .cursor_pointer()
            .bg(gold_gradient())
            .hover(|s| s.opacity(0.95))
            .active(|s| s.opacity(0.82))
            .child(shine)
            .child(
                div()
                    .relative()
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded_full()
                    .bg(alpha(0x2a1a08, 0xe6))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Play, 20.0, rgb(GOLD_HI))),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(if self.signed_in() { 24.0 } else { 18.0 })).line_height(px(28.0)).font_weight(FontWeight::BLACK).text_color(rgb(0x2a1a08)).child(title))
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x5a3a14)).child(sub)),
            );
        looping(anim, btn, "play-pulse", 2400, pulsating_between(0.0, 1.0), 0.5, |el, v| {
            el.shadow(vec![
                BoxShadow {
                    color: Hsla::from(alpha(GOLD, 0x50)),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(9.0 + 9.0 * v),
                    spread_radius: px(0.0),
                },
                BoxShadow {
                    color: Hsla::from(alpha(0x000000, 0x80)),
                    offset: point(px(0.0), px(14.0)),
                    blur_radius: px(30.0),
                    spread_radius: px(-6.0),
                },
            ])
        })
    }

    fn view_home(&self, cx: &mut Context<Self>) -> Div {
        let anim = self.anim_on();
        let g = self.nav_gen;
        let slides = self.slides();
        let cur = self.hero_slide.min(slides.len().saturating_sub(1));

        // --- hero copy
        let slide_title = slides.get(cur).map(|s| s.title.clone()).unwrap_or_else(|| "Minecraft Roleplay".to_string());
        let slide_caption = slides.get(cur).map(|s| s.caption.clone()).unwrap_or_default();
        let caption = once(
            anim,
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(icon(Icon::Camera, 13.0, rgb(GOLD)))
                .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(rgb(GOLD_HI)).child(slide_title))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("· {slide_caption}"))),
            ElementId::NamedInteger("slide-cap".into(), self.hero_gen),
            700,
            |el, t| {
                let e = ease_out_cubic(t);
                el.opacity(e).ml(px(-12.0 * (1.0 - e)))
            },
        );

        let underline = once(
            anim,
            div().h(px(4.0)).w(px(120.0)).rounded_full().bg(gold_gradient()).shadow(glow_shadow(GOLD, 0xa0, 16.0)),
            ElementId::NamedInteger("hero-underline".into(), g),
            1100,
            |el, t| el.w(px(120.0 * ease_out_cubic(window_t(t, 0.3, 1.0)))),
        );

        let discord_btn = div()
            .id("btn-hero-discord")
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(38.0))
            .px_4()
            .rounded(px(11.0))
            .bg(alpha(DISCORD_BLURPLE, 0xd8))
            .hover(|s| s.bg(rgb(DISCORD_BLURPLE)).shadow(glow_shadow(DISCORD_BLURPLE, 0x90, 22.0)))
            .active(|s| s.opacity(0.8))
            .text_sm()
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(0xffffff))
            .on_click(cx.listener(|_, _, _, _| open_url(DISCORD)))
            .child(icon(Icon::Discord, 16.0, rgb(0xffffff)))
            .child("Discord");

        let hero = div()
            .flex()
            .flex_col()
            .gap_3()
            .max_w(px(560.0))
            .child(reveal(anim, div().child(eyebrow("SEZON 1    /    MINECRAFT ROLEPLAY")), g, 0))
            .child(reveal(
                anim,
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().font_family("Georgia").text_size(px(76.0)).line_height(px(84.0)).font_weight(FontWeight::BLACK).text_color(rgb(0xffffff)).child("Zakoland"))
                    .child(underline),
                g,
                1,
            ))
            .child(reveal(
                anim,
                div()
                    .max_w(px(460.0))
                    .text_size(px(16.0))
                    .line_height(px(24.0))
                    .text_color(rgb(0xf0dfc8))
                    .child("Dziki Zachód, magia i proch. Jaką historię napiszesz na pograniczu?"),
                g,
                2,
            ))
            .child(reveal(
                anim,
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .mt_2()
                    .child(ghost_button("btn-player-panel", Some(Icon::User), "Panel gracza").on_click(cx.listener(|_, _, _, _| open_url("https://zakoland.pl/panel"))))
                    .child(discord_btn)
                    .child(ghost_button("btn-discover-kingdom", Some(Icon::Globe), "zakoland.pl").on_click(cx.listener(|_, _, _, _| open_url(WEBSITE)))),
                g,
                3,
            ))
            .child(reveal(anim, div().mt_3().child(caption), g, 4))
            .child(reveal(anim, div().mt_2().w(px(286.0)).child(self.view_play_button(cx)), g, 10))
            .when(self.busy || (!self.status_text.is_empty()
                && !self.status_text.starts_with("Cześć, ")
                && !matches!(self.status_text.as_str(), "Zaloguj się, żeby zagrać." | "Gra zamknięta." | "Gra wystartowała.")),
                |d| d.child(div().max_w(px(455.0)).rounded_lg().px_3().py_2()
                    .bg(alpha(INK, 0xc0)).text_sm().text_color(rgb(TEXT)).child(self.status_text.clone())));

        // --- slide selector (right edge)
        let mut dots = div().flex().flex_col().items_end().gap_2();
        for i in 0..slides.len() {
            let active = i == cur;
            let bar = div()
                .id(ElementId::NamedInteger("slide-dot".into(), i as u64))
                .cursor_pointer()
                .h(px(6.0))
                .w(px(if active { 34.0 } else { 14.0 }))
                .rounded_full()
                .bg(if active { gold_gradient() } else { solid(alpha(0xffffff, 0x40)) })
                .hover(|s| s.bg(alpha(0xffffff, 0x80)))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.go_slide(i);
                    cx.notify();
                }));
            dots = dots.child(if active {
                once(anim, bar, ElementId::NamedInteger("dot-grow".into(), self.hero_gen), 500, |el, t| el.w(px(14.0 + 20.0 * ease_out_back(t))))
            } else {
                bar.into_any_element()
            });
        }
        let selector = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(MUTED))
                    .child(format!("{:02} / {:02}", cur + 1, slides.len().max(1))),
            )
            .child(dots)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(icon_button("slide-prev", Icon::ChevronLeft, 30.0).on_click(cx.listener(|app, _, _, cx| {
                        let n = app.hero_count();
                        app.go_slide((app.hero_slide + n - 1) % n);
                        cx.notify();
                    })))
                    .child(icon_button("slide-next", Icon::ChevronRight, 30.0).on_click(cx.listener(|app, _, _, cx| {
                        let n = app.hero_count();
                        app.go_slide(app.hero_slide + 1);
                        let _ = n;
                        cx.notify();
                    }))),
            );

        // --- cards
        let cards = div()
            .flex()
            .flex_row()
            .gap_4()
            .h(px(150.0))
            .flex_shrink_0()
            .child(reveal(anim, self.card_pack(cx), g, 5))
            .child(reveal(anim, self.card_gallery(cx), g, 6))
            .child(reveal(anim, self.card_discord(cx), g, 7))
            .child(reveal(anim, self.card_server(cx), g, 8));

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .px(px(44.0))
            .pt(px(22.0))
            .pb(px(22.0))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .child(hero)
                    .when_some(self.portrait.clone(), |row, portrait| {
                        row.child(reveal(anim, character_portrait(portrait), g, 9))
                    })
                    .child(div().flex().flex_col().justify_center().child(reveal_x(anim, selector, g, 3, 30.0))),
            )
            .child(div().h(px(68.0)).flex_shrink_0().overflow_hidden().when(anim, |d| d.child(prairie_wind())))
            .child(cards)
    }

    fn news_card(&self, id: &'static str, image: Option<PathBuf>, hover_border: Rgba) -> Stateful<Div> {
        let group: SharedString = id.into();
        let mut c = div()
            .id(id)
            .group(group.clone())
            .relative()
            .overflow_hidden()
            .h_full()
            .rounded(px(14.0))
            .bg(glass())
            .border_1()
            .border_color(alpha(0xffffff, 0x14))
            .shadow(drop_shadow())
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border).top(px(-4.0)))
            .active(|s| s.opacity(0.85));
        if let Some(p) = image {
            c = c
                .child(
                    img(p)
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(17.0)) // GPUI clips only to the rectangle: round the picture itself
                        .object_fit(ObjectFit::Cover)
                        .opacity(0.55)
                        .group_hover(group.clone(), |s| s.opacity(0.8)),
                )
                .child(fill().rounded(px(17.0)).bg(linear_gradient(
                    0.0,
                    linear_color_stop(alpha(0x0b0914, 0x30), 0.0),
                    linear_color_stop(alpha(0x0b0914, 0xf2), 0.62),
                )));
        }
        c
    }

    fn card_body(&self, tag: Icon, tag_text: impl Into<SharedString>, title: impl Into<SharedString>, body: impl Into<SharedString>) -> Div {
        fill()
            .p_4()
            .flex()
            .flex_col()
            .justify_end()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(icon(tag, 11.0, rgb(GOLD)))
                    .child(div().text_size(px(10.0)).font_weight(FontWeight::BOLD).text_color(rgb(GOLD)).child(tag_text.into())),
            )
            .child(div().text_base().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).truncate().child(title.into()))
            .child(div().text_xs().line_height(px(16.0)).text_color(rgb(MUTED)).line_clamp(2).child(body.into()))
    }

    fn card_pack(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let ver = self.manifest.as_ref().map(|m| m.version.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "AUTO".to_string());
        let title = if self.manifest.is_some() { "Paczka aktualna" } else { "Paczka modów" };
        let body = self
            .manifest
            .as_ref()
            .map(|m| m.changelog.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| self.changelog.iter().find(|e| e.active).map(|e| e.changelog.clone()))
            .unwrap_or_else(|| "Przed każdym startem sprawdzamy pliki i dociągamy, czego brakuje.".to_string());
        self.news_card("card-pack", self.scene(Scene::Sunset), alpha(GOLD, 0x90))
            .flex_1()
            .on_click(cx.listener(|app, _, _, cx| {
                app.changelog_modal_open = true;
                app.refresh_changelog();
                cx.notify();
            }))
            .child(self.card_body(Icon::Sparkles, format!("PACZKA · {ver}"), title, body))
            .child(
                div().absolute().top(px(12.0)).right(px(12.0)).child(
                    div()
                        .id("btn-repair-game")
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .h(px(26.0))
                        .rounded(px(8.0))
                        .bg(alpha(0x000000, 0x60))
                        .border_1()
                        .border_color(alpha(0xffffff, 0x20))
                        .hover(|s| s.border_color(rgb(GOLD)))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .on_click(cx.listener(|app, _, _, cx| {
                            cx.stop_propagation();
                            app.start_repair();
                            cx.notify();
                        }))
                        .child(icon(Icon::Wrench, 12.0, rgb(GOLD)))
                        .child("Napraw"),
                ),
            )
    }

    fn card_gallery(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = self.screenshots.len();
        let image = self.screenshots.first().and_then(|e| self.thumb_for(e)).or_else(|| self.scene(Scene::Ranch));
        let body = if count == 0 { "Pusto. Zrzut robisz w grze klawiszem F2.".to_string() } else { format!("Masz {count} zrzutów. Kliknij, żeby obejrzeć.") };
        self.news_card("card-gallery", image, alpha(GOLD, 0x90))
            .flex_1()
            .on_click(cx.listener(|app, _, _, cx| {
                app.set_tab(NavTab::Screenshots);
                cx.notify();
            }))
            .child(self.card_body(Icon::Camera, "GALERIA", "Zrzuty ekranu", body))
    }

    fn stream_avatar(&self, name: &str, url: Option<&String>) -> Div {
        let circle = div().flex_shrink_0().flex().items_center().justify_center()
            .rounded_full().size(px(44.)).bg(alpha(GOLD, 0x20));
        if let Some(Some(image)) = url.and_then(|key| self.stream_avatars.get(key)) {
            return circle.child(img(image.clone()).size(px(44.)).rounded_full().object_fit(ObjectFit::Cover));
        }
        circle.text_color(rgb(GOLD)).font_weight(FontWeight::BOLD)
            .child(name.chars().next().unwrap_or('?').to_uppercase().to_string())
    }

    /// Preview picture with the "live" badge; the caller sets its size.
    fn stream_preview(&self, stream: &crate::community::Stream) -> Div {
        let mut preview = div().relative().rounded(px(14.)).overflow_hidden().bg(rgb(INK));
        if let Some(image) = &stream.preview {
            preview = preview.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover).rounded(px(14.)));
        } else if let Some(path) = self.scene(Scene::Town) {
            preview = preview.child(img(path).size_full().object_fit(ObjectFit::Cover).rounded(px(14.)));
        }
        preview.child(div().absolute().left_3().top_3().rounded_md().px_3().py_1()
            .bg(rgb(0xc63546)).text_xs().font_weight(FontWeight::BOLD).text_color(rgb(0xffffff)).child("●  NA ŻYWO"))
    }

    fn view_player(&self, player: &Entity<crate::stream_player::Player>, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        let (login, chat) = (&player.read(cx).login, player.read(cx).chat_width());
        let stream = self.channels.live.iter().find(|s| &s.login == login);
        let name = stream.map_or(login, |s| &s.name);
        let about = div().flex_1().min_w_0().flex().flex_col()
            .child(div().truncate().font_weight(FontWeight::BOLD).text_color(rgb(GOLD_HI)).child(name.clone()))
            .child(div().truncate().text_sm().text_color(rgb(MUTED))
                .child(stream.map_or("Transmisja się zakończyła.".to_string(), |s| s.title.clone())));
        // the whole picture fits under the navigation bar and the row above it
        let video = ((width - chat) * 9. / 16.).min(height - 218.).max(200.);
        div().flex().flex_col().gap_4()
            .child(div().flex().items_center().gap_4()
                .child(ghost_button("player-back", Some(Icon::ChevronLeft), "Wszystkie streamy")
                    .on_click(cx.listener(|app, _, _, cx| { app.close_player(); cx.notify(); })))
                .child(self.stream_avatar(name, stream.and_then(|s| s.avatar.as_ref())))
                .child(about)
                .children(stream.map(|s| div().flex().gap_2().items_center().text_sm().text_color(rgb(MUTED))
                    .child(icon(Icon::Users, 16., rgb(GOLD))).child(match self.stream_status {
                        StreamStatus::Failed(_) => format!("{} (ostatni odczyt)", s.viewers),
                        _ => s.viewers.to_string(),
                    }))))
            .child(panel().w_full().h(px(video)).overflow_hidden().child(player.clone()))
    }

    /// One live channel gets a wide card, more of them a grid. `width` is the page's width.
    fn view_streams(&self, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        if let Some(player) = &self.player {
            return self.view_player(player, width, height, cx);
        }
        let allowed = self.settings.background_stream == Some(true);
        let toggle = panel().id("btn-toggle-background").flex_shrink_0().w(px(370.)).p_4().cursor_pointer()
            .flex().items_center().gap_4()
            .hover(|s| s.border_color(alpha(GOLD, 0x65)))
            .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                .child(div().text_sm().font_weight(FontWeight::BOLD).child("Stream w tle"))
                .child(div().text_xs().text_color(rgb(MUTED))
                    .child("Jeden live bez dźwięku i w najniższej jakości, dopóki launcher jest włączony. Zużywa łącze.")))
            .child(switch(self.anim_on(), "sw-background", allowed))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.allow_background_stream(!allowed);
                cx.notify();
            }));
        let mut page = div().flex().flex_col().gap_5().child(div().flex().items_end().justify_between().gap_6()
            .child(page_header(
                self.anim_on(), self.nav_gen, "TWITCH  /  ZAKOLAND", "Streamy twórców",
                "Wybierz kanał, żeby obejrzeć transmisję. Lista odświeża się co 30 sekund.",
            ))
            .when(crate::video::NATIVE, |header| header.child(toggle)));
        let message = match &self.stream_status {
            StreamStatus::Loading => Some("Sprawdzamy, kto teraz nadaje…".to_string()),
            StreamStatus::Failed(error) if !self.channels.live.is_empty() || !self.channels.offline.is_empty() => {
                Some(format!("{error} Poniżej widać dane z ostatniego udanego odświeżenia."))
            }
            StreamStatus::Failed(error) => Some(error.clone()),
            StreamStatus::Ready if self.channels.live.is_empty() => Some("Teraz nikt nie transmituje Zakolandu.".into()),
            StreamStatus::Ready => None,
        };
        if let Some(message) = message {
            page = page.child(panel().p_6().text_color(rgb(MUTED)).child(message));
        }
        if let [stream] = self.channels.live.as_slice() {
            let login = stream.login.clone();
            let preview = self.stream_preview(stream).h_full().w(relative(0.52));
            let (font, line, lines) = if stream.title.chars().count() > 85 {
                (19., 24., 4)
            } else {
                (26., 32., 3)
            };
            let details = div().flex_1().min_w_0().flex().flex_col().justify_center().items_start().px_8().gap_4()
                .child(div().flex().items_center().gap_3()
                    .child(self.stream_avatar(&stream.name, stream.avatar.as_ref()))
                    .child(div().text_lg().font_weight(FontWeight::BOLD).text_color(rgb(GOLD_HI)).child(stream.name.clone())))
                .child(div().w_full().text_size(px(font)).line_height(px(line)).font_weight(FontWeight::BOLD)
                    .line_clamp(lines).child(stream.title.clone()))
                .child(div().flex().gap_2().items_center().text_sm().text_color(rgb(MUTED))
                    .child(icon(Icon::Users, 16., rgb(GOLD))).child(format!("Widzowie: {}", stream.viewers)))
                .child(primary_button("watch-stream", Some(Icon::Play), "Oglądaj na żywo")
                    .on_click(cx.listener(move |app, _, _, cx| app.watch(&login, cx))));
            page = page.child(panel().h(px(310.)).flex_shrink_0().flex().child(preview).child(details));
        } else if !self.channels.live.is_empty() {
            const GAP: f32 = 16.;
            let columns = self.channels.live.len().min(3) as u16;
            let card_width = (width - GAP * f32::from(columns - 1)) / f32::from(columns);
            let mut grid = div().grid().grid_cols(columns).gap(px(GAP));
            for (i, stream) in self.channels.live.iter().enumerate() {
                let login = stream.login.clone();
                grid = grid.child(panel().id(("watch-stream", i)).cursor_pointer().min_w_0().flex().flex_col()
                    .hover(|s| s.border_color(alpha(GOLD, 0x90)))
                    .child(self.stream_preview(stream).w_full().h(px(card_width * 9. / 16.)).flex_shrink_0()
                        .child(div().absolute().right_3().top_3().rounded_md().px_2().py_1().bg(alpha(INK, 0xd0))
                            .flex().items_center().gap_1().text_xs().font_weight(FontWeight::BOLD)
                            .child(icon(Icon::Users, 13., rgb(GOLD))).child(stream.viewers.to_string())))
                    .child(div().p_4().flex().gap_3()
                        .child(self.stream_avatar(&stream.name, stream.avatar.as_ref()))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                            .child(div().w_full().truncate().font_weight(FontWeight::BOLD).text_color(rgb(GOLD_HI)).child(stream.name.clone()))
                            .child(div().w_full().text_sm().line_height(px(20.)).line_clamp(2).child(stream.title.clone()))))
                    .on_click(cx.listener(move |app, _, _, cx| app.watch(&login, cx))));
            }
            page = page.child(grid);
        }
        if !self.channels.offline.is_empty() {
            let mut grid = div().grid().grid_cols(4).gap_3();
            for (i, channel) in self.channels.offline.iter().enumerate() {
                let login = channel.login.clone();
                grid = grid.child(div().id(("channel", i)).cursor_pointer().flex().items_center().gap_3()
                    .rounded(px(12.)).p_3().bg(alpha(0xffffff, 0x09)).border_1().border_color(alpha(GOLD, 0x24))
                    .hover(|s| s.bg(alpha(GOLD, 0x14)).border_color(alpha(GOLD, 0x65)))
                    .child(self.stream_avatar(&channel.name, channel.avatar.as_ref()))
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::BOLD).child(channel.name.clone()))
                    .on_click(move |_, _, _| open_url(&crate::stream_player::channel_url(&login))));
            }
            page = page.child(section_title(Icon::Users, "Pozostałe kanały")).child(grid);
        }
        page
    }

    fn card_discord(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let anim = self.anim_on();
        let watermark = looping(
            anim,
            div().absolute().top(px(-10.0)).right(px(-14.0)).child(icon(Icon::Discord, 120.0, alpha(0xffffff, 0x22))),
            "discord-float",
            5000,
            pulsating_between(0.0, 1.0),
            0.5,
            |el, v| el.top(px(-16.0 + 12.0 * v)),
        );
        self.news_card("card-discord", None, alpha(0xffffff, 0x90))
            .flex_1()
            .bg(linear_gradient(135.0, linear_color_stop(rgb(0x6a74ff), 0.0), linear_color_stop(rgb(0x3a2a9e), 1.0)))
            .on_click(cx.listener(|_, _, _, _| open_url(DISCORD)))
            .child(watermark)
            .child(
                fill()
                    .p_4()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .gap_1()
                    .child(div().text_size(px(10.0)).font_weight(FontWeight::BOLD).text_color(rgb(0xd8dcff)).child("SPOŁECZNOŚĆ"))
                    .child(div().text_base().font_weight(FontWeight::BOLD).text_color(rgb(0xffffff)).child("Discord Zakolandu"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(rgb(0xe4e6ff))
                            .child("Ogłoszenia, whitelista, pomoc")
                            .child(icon(Icon::External, 11.0, rgb(0xe4e6ff))),
                    ),
            )
    }

    fn card_server(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let anim = self.anim_on();
        let info = self.server_info.clone();
        let online = info.as_ref().map(|s| s.online).unwrap_or(false);
        let (big, small) = match &info {
            Some(s) if s.online => (format!("{}", s.players), format!("/ {} graczy · {} ms", s.max_players, s.latency_ms)),
            Some(_) => ("Offline".to_string(), "Nie da się teraz połączyć".to_string()),
            None => ("…".to_string(), self.server_status_text.clone()),
        };
        let ratio = info.as_ref().filter(|s| s.online && s.max_players > 0).map(|s| s.players as f32 / s.max_players as f32).unwrap_or(0.0);
        let address = info.as_ref().map(|s| s.address.clone()).unwrap_or_else(|| "zakoland.pl".to_string());
        let names: Vec<String> = info.as_ref().map(|s| s.sample_players.iter().take(3).cloned().collect()).unwrap_or_default();
        let copy_addr = address.clone();
        let mut players = div().flex().flex_row().gap_1().overflow_hidden();
        for n in names {
            players = players.child(div().px_2().py(px(1.0)).rounded(px(6.0)).bg(alpha(0xffffff, 0x10)).text_size(px(10.0)).text_color(rgb(0xf3e7d8)).child(n));
        }
        let bar = div()
            .h(px(4.0))
            .w_full()
            .rounded_full()
            .bg(alpha(0xffffff, 0x14))
            .child(once(
                anim,
                div().h_full().rounded_full().bg(linear_gradient(90.0, linear_color_stop(rgb(TEAL), 0.0), linear_color_stop(rgb(GREEN), 1.0))),
                ElementId::NamedInteger("srv-bar".into(), (ratio * 1000.0) as u64),
                900,
                move |el, t| el.w(relative(ratio * ease_out_cubic(t))),
            ));
        self.news_card("card-server", None, alpha(GREEN, 0x90))
            .flex_shrink_0()
            .w(px(260.0))
            .on_click(cx.listener(move |app, _, _, cx| {
                copy_to_clipboard(cx, &copy_addr);
                app.notice_text = Some(format!("Skopiowano adres serwera: {copy_addr}"));
                cx.notify();
            }))
            .child(
                fill()
                    .p_4()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(live_dot(anim, "srv-dot", if online { GREEN } else { AMBER }))
                                    .child(div().text_size(px(10.0)).font_weight(FontWeight::BOLD).text_color(rgb(if online { GREEN } else { AMBER })).child(if online { "SERWER ONLINE" } else { "STATUS SERWERA" })),
                            )
                            .child(icon(Icon::Server, 14.0, rgb(DIM))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_end()
                                    .gap_2()
                                    .child(div().text_size(px(32.0)).line_height(px(34.0)).font_weight(FontWeight::BLACK).text_color(rgb(TEXT)).child(big))
                                    .child(div().pb(px(4.0)).text_xs().text_color(rgb(MUTED)).truncate().child(small)),
                            )
                            .child(bar)
                            .child(players),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(icon(Icon::Copy, 11.0, rgb(DIM)))
                            .child(div().text_xs().text_color(rgb(DIM)).child(address)),
                    ),
            )
    }

    // ---------------------------------------------------------- screenshots

    fn view_screenshots(&self, page_w: f32, cx: &mut Context<Self>) -> Div {
        let anim = self.anim_on();
        let g = self.nav_gen;
        let count = self.screenshots.len();
        let actions = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(ghost_button("btn-refresh-shots", Some(Icon::Refresh), "Odśwież").on_click(cx.listener(|app, _, _, cx| {
                app.reload_screenshots();
                cx.notify();
            })))
            .child(ghost_button("btn-open-shots-dir", Some(Icon::Folder), "Folder zrzutów").on_click(cx.listener(|app, _, _, _| {
                let dir = app.game_root.join("screenshots");
                let _ = fs::create_dir_all(&dir);
                open_path(&dir);
            })));

        let header = div()
            .flex()
            .flex_row()
            .justify_between()
            .items_end()
            .child(page_header(
                anim,
                g,
                "GALERIA",
                "Zrzuty ekranu",
                &if count == 0 { "Twoje zrzuty z gry.".to_string() } else { format!("Zrzutów w folderze: {count}") },
            ))
            .child(reveal(anim, actions, g, 1));

        let body: AnyElement = if self.screenshots.is_empty() {
            let cam = looping(
                anim,
                div()
                    .w(px(84.0))
                    .h(px(84.0))
                    .rounded(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(alpha(GOLD, 0x18))
                    .border_1()
                    .border_color(alpha(GOLD, 0x50))
                    .child(icon(Icon::Camera, 38.0, rgb(GOLD))),
                "cam-float",
                2800,
                pulsating_between(0.0, 1.0),
                0.5,
                |el, v| el.mt(px(-6.0 + 12.0 * v)).shadow(glow_shadow(GOLD, 0x50, 10.0 + 20.0 * v)),
            );
            reveal(
                anim,
                panel()
                    .relative()
                    .overflow_hidden()
                    .h(px(380.0))
                    .children(self.scene(Scene::Ranch).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover).opacity(0.3)))
                    .child(fill().bg(alpha(INK, 0x90)))
                    .child(
                        fill()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .child(cam)
                            .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child("Brak zrzutów"))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .text_sm()
                                    .text_color(rgb(MUTED))
                                    .child("Naciśnij")
                                    .child(div().px_2().py(px(2.0)).rounded(px(6.0)).bg(alpha(0xffffff, 0x18)).border_1().border_color(alpha(0xffffff, 0x30)).text_xs().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child("F2"))
                                    .child("w grze, żeby zrobić zrzut."),
                            ),
                    ),
                g,
                2,
            )
        } else {
            // The newest shot spans two of the three columns, the next two stack beside it.
            //
            // GPUI clips children only to the rectangle and rounds an image's *fitted* bounds, so a
            // picture cropped by its tile (`Cover`) shows square corners. Every thumbnail is therefore
            // 16:9 and so is every tile, with heights set from the page width (grid rows with
            // `aspect_ratio` items come out far too tall). `Fill` then puts the picture exactly on the
            // tile and its corners are rounded like the tile (18 px minus the 1 px border).
            let gap = 16.0;
            let col_w = (page_w - 2.0 * gap) / 3.0;
            let small_h = col_w / crate::visuals::THUMB_RATIO;
            let big_h = (2.0 * col_w + gap) / crate::visuals::THUMB_RATIO;
            let mut tiles: Vec<Stateful<Div>> = Vec::new();
            for (i, item) in self.screenshots.iter().take(60).enumerate() {
                let featured = i == 0;
                let group: SharedString = format!("shot-{i}").into();
                let radius = px(17.0);
                let inner: AnyElement = match self.thumb_for(item) {
                    Some(path) => img(path).absolute().size_full().rounded(radius).object_fit(ObjectFit::Fill).into_any_element(),
                    None => looping(
                        anim,
                        fill().rounded(radius).bg(alpha(0xffffff, 0x14)),
                        ElementId::NamedInteger("shot-skel".into(), i as u64),
                        1400,
                        pulsating_between(0.3, 1.0),
                        0.6,
                        |el, v| el.opacity(v),
                    ),
                };
                let mut tile = div()
                    .id(ElementId::NamedInteger("shot".into(), i as u64))
                    .group(group.clone())
                    .relative()
                    .overflow_hidden()
                    .w_full()
                    .h(px(if featured { big_h } else { small_h }))
                    .rounded(px(18.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(alpha(0xffffff, 0x14))
                    .shadow(drop_shadow())
                    .hover(|s| s.border_color(rgb(GOLD)).top(px(-3.0)))
                    .active(|s| s.opacity(0.85))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.lightbox = Some(i);
                        window.focus(&app.focus_handle);
                        cx.notify();
                    }))
                    .child(inner)
                    .child(fill().rounded(radius).bg(linear_gradient(0.0, linear_color_stop(alpha(0x08060f, 0x00), 0.5), linear_color_stop(alpha(0x08060f, 0xd8), 1.0))))
                    .child(
                        fill()
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(0.0)
                            .group_hover(group.clone(), |s| s.opacity(1.0))
                            .child(
                                div()
                                    .w(px(46.0))
                                    .h(px(46.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(alpha(0x000000, 0x80))
                                    .border_1()
                                    .border_color(alpha(GOLD, 0xc0))
                                    .child(icon(Icon::Maximize, 18.0, rgb(GOLD))),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(16.0))
                            .bottom(px(12.0))
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(0xffffff)).child(item.date_label()))
                            .child(div().text_size(px(11.0)).text_color(rgb(0xcfc8e6)).child(format!("{} · {}", item.resolution_label(), item.size_kb_label()))),
                    );
                if featured {
                    tile = tile.child(div().absolute().top(px(14.0)).left(px(14.0)).child(icon_pill(Icon::Sparkles, "Najnowsze", GOLD)));
                }
                tiles.push(tile);
            }
            let mut grid = div().w_full().grid().grid_cols(3).gap(px(gap));
            let mut rest = tiles.into_iter();
            if let Some(first) = rest.next() {
                grid = grid.child(first.col_span(2));
                // The two small tiles beside it end level with it: big_h - 2 · small_h apart.
                let side: Vec<Stateful<Div>> = rest.by_ref().take(2).collect();
                if !side.is_empty() {
                    grid = grid.child(div().flex().flex_col().gap(px(big_h - 2.0 * small_h)).children(side));
                }
            }
            grid = grid.children(rest);
            reveal(anim, grid, g, 2)
        };

        div().flex().flex_col().gap_6().child(header).child(body)
    }

    // ------------------------------------------------------------- settings

    /// Wiersz „Folder gry”: bieżąca ścieżka, zmiana przez okno wyboru i powrót do domyślnego.
    fn game_dir_row(&self, cx: &mut Context<Self>) -> Div {
        let custom = self.settings.game_dir.is_some();
        let locked = self.game_dir_locked();
        let path = self.game_root.display().to_string();
        let mut buttons = div().flex().flex_row().gap_2().flex_shrink_0().child(
            ghost_button("btn-game-dir-change", Some(Icon::Folder), "Zmień")
                .opacity(if locked { 0.5 } else { 1.0 })
                .on_click(cx.listener(|app, _, _, cx| {
                    app.choose_game_dir(cx);
                    cx.notify();
                })),
        );
        if custom {
            buttons = buttons.child(
                ghost_button("btn-game-dir-reset", None, "Domyślny")
                    .opacity(if locked { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.set_game_dir(None);
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .p_3()
            .child(
                div()
                    .w(px(36.0))
                    .h(px(36.0))
                    .flex_shrink_0()
                    .rounded(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(alpha(0xffffff, 0x0c))
                    .child(icon(Icon::Folder, 17.0, rgb(if custom { GOLD } else { MUTED }))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child("Folder gry"))
                    .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(path)),
            )
            .child(buttons)
    }

    fn view_settings(&self, cx: &mut Context<Self>) -> Div {
        let anim = self.anim_on();
        let g = self.nav_gen;
        let (installed, max_gb) = memory_limits();
        let mem_info = if let Some(inst) = installed {
            format!("Masz {inst} GB RAM. 2 GB zostaje dla systemu, więc maksymalnie {max_gb} GB.")
        } else {
            "Nie udało się odczytać pamięci komputera. Limit tymczasowy: 4 GB.".to_string()
        };
        let cur = self.settings.memory_gb;
        let min_gb = 2.min(max_gb);

        let mut steps = div().flex().flex_row().gap(px(4.0)).flex_1().h(px(34.0)).items_end();
        let span = (max_gb.saturating_sub(min_gb)).max(1) as f32;
        for v in min_gb..=max_gb {
            let on = v <= cur;
            let h = 14.0 + 20.0 * ((v - min_gb) as f32 / span);
            steps = steps.child(
                div()
                    .id(ElementId::NamedInteger("mem-step".into(), v as u64))
                    .cursor_pointer()
                    .flex_1()
                    .h(px(h))
                    .rounded(px(4.0))
                    .bg(if on { gold_gradient() } else { solid(alpha(0xffffff, 0x14)) })
                    .when(v == cur, |d| d.shadow(glow_shadow(GOLD, 0xa0, 14.0)))
                    .hover(|s| s.opacity(0.75))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.adjust_memory(v);
                        cx.notify();
                    })),
            );
        }
        let big_number = once(
            anim,
            div()
                .flex()
                .flex_row()
                .items_end()
                .gap_1()
                .child(div().text_size(px(46.0)).line_height(px(48.0)).font_weight(FontWeight::BLACK).text_color(rgb(GOLD)).child(format!("{cur}")))
                .child(div().pb(px(6.0)).text_base().font_weight(FontWeight::BOLD).text_color(rgb(GOLD_DEEP)).child("GB")),
            ElementId::NamedInteger("mem-num".into(), cur as u64),
            380,
            |el, t| {
                let e = ease_out_back(t);
                el.opacity(t).mt(px(8.0 * (1.0 - e)))
            },
        );
        let memory = card()
            .p_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_start()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(section_title(Icon::Cpu, "Pamięć dla gry"))
                            .child(div().max_w(px(300.0)).text_xs().line_height(px(17.0)).text_color(rgb(MUTED)).child(mem_info)),
                    )
                    .child(big_number),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap_3()
                    .child(icon_button("btn-mem-dec", Icon::Minus, 34.0).on_click(cx.listener(move |app, _, _, cx| {
                        app.adjust_memory(cur.saturating_sub(1));
                        cx.notify();
                    })))
                    .child(steps)
                    .child(icon_button("btn-mem-inc", Icon::Plus, 34.0).on_click(cx.listener(move |app, _, _, cx| {
                        app.adjust_memory(cur + 1);
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .text_size(px(10.0))
                    .text_color(rgb(DIM))
                    .child(format!("{min_gb} GB · minimum"))
                    .child(format!("{max_gb} GB · maksimum")),
            );

        let anim_on = self.settings.animations;
        let min_on = self.settings.minimize_on_play;
        let toggle_row = |id: &'static str, sw_id: &'static str, ic: Icon, title: &'static str, desc: &'static str, on: bool| {
            div()
                .id(id)
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .p_3()
                .rounded(px(14.0))
                .hover(|s| s.bg(alpha(0xffffff, 0x08)))
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded(px(10.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(alpha(0xffffff, 0x0c))
                        .child(icon(ic, 17.0, rgb(if on { GOLD } else { MUTED }))),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(title))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(desc)),
                )
                .child(switch(anim, sw_id, on))
        };
        let launcher = card()
            .p_6()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().mb_2().child(section_title(Icon::Sliders, "Launcher")))
            .child(
                toggle_row("btn-toggle-anim", "sw-anim", Icon::Sparkles, "Animacje", "Ruchome tło i efekty. Wyłącz na słabszym komputerze.", anim_on).on_click(cx.listener(|app, _, _, cx| {
                    app.settings.animations = !app.settings.animations;
                    let _ = save_settings(&app.base, &app.settings);
                    cx.notify();
                })),
            )
            .child(
                toggle_row(
                    "btn-toggle-minimize",
                    "sw-min",
                    Icon::Minus,
                    "Zminimalizuj po starcie gry",
                    "Chowa launcher po starcie Minecrafta.",
                    min_on,
                )
                .on_click(cx.listener(|app, _, _, cx| {
                    app.settings.minimize_on_play = !app.settings.minimize_on_play;
                    let _ = save_settings(&app.base, &app.settings);
                    cx.notify();
                })),
            )
            .child(self.game_dir_row(cx));

        let tile = |id: &'static str, ic: Icon, title: &'static str, desc: &'static str| {
            let group: SharedString = id.into();
            div()
                .id(id)
                .group(group.clone())
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded(px(16.0))
                .bg(alpha(0xffffff, 0x06))
                .border_1()
                .border_color(alpha(0xffffff, 0x10))
                .hover(|s| s.bg(alpha(0xffffff, 0x0e)).border_color(alpha(GOLD, 0x80)).top(px(-2.0)))
                .active(|s| s.opacity(0.75))
                .relative()
                .child(
                    div()
                        .w(px(38.0))
                        .h(px(38.0))
                        .rounded(px(11.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(alpha(GOLD, 0x18))
                        .child(icon(ic, 18.0, rgb(GOLD))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(title))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(desc)),
                )
        };
        let tools = card()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(section_title(Icon::Wrench, "Narzędzia"))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_3()
                    .child(tile("btn-show-logs", Icon::FileText, "Logi", "Gra i launcher").on_click(cx.listener(|app, _, _, cx| {
                        app.open_logs_modal();
                        cx.notify();
                    })))
                    .child(tile("btn-open-game-dir", Icon::Folder, "Folder gry", "Mody, światy, configi").on_click(cx.listener(|app, _, _, _| {
                        let _ = fs::create_dir_all(&app.game_root);
                        open_path(&app.game_root);
                    })))
                    .child(tile("btn-repair-tool", Icon::Wrench, "Napraw grę", "Pobierz pliki od nowa").on_click(cx.listener(|app, _, _, cx| {
                        app.start_repair();
                        cx.notify();
                    })))
                    .child(tile("btn-check-update", Icon::Refresh, "Aktualizacje", "Nowa wersja launchera").on_click(cx.listener(|app, _, _, cx| {
                        app.check_launcher_update();
                        cx.notify();
                    }))),
            );

        let about = panel()
            .relative()
            .overflow_hidden()
            .h(px(150.0))
            .children(self.scene(Scene::Sunset).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover).opacity(0.6)))
            .child(fill().bg(linear_gradient(90.0, linear_color_stop(alpha(INK, 0xf0), 0.0), linear_color_stop(alpha(INK, 0x30), 1.0))))
            .child(
                fill()
                    .p_6()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_4()
                            .child(img(logo()).w(px(logo_w(62.0))).h(px(62.0)).object_fit(ObjectFit::Contain))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_lg().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child("Zakoland Launcher"))
                                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Wersja {VERSION}"))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(ghost_button("btn-help-discord", Some(Icon::Discord), "Pomoc").on_click(cx.listener(|_, _, _, _| open_url(DISCORD))))
                            .child(ghost_button("btn-about-web", Some(Icon::Globe), "Strona").on_click(cx.listener(|_, _, _, _| open_url(WEBSITE)))),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(page_header(anim, g, "USTAWIENIA", "Ustawienia", "Pamięć, launcher i narzędzia."))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_5()
                    .child(div().flex_1().flex().flex_col().gap_5().child(reveal(anim, memory, g, 1)).child(reveal(anim, launcher, g, 2)))
                    .child(div().w(px(380.0)).flex_shrink_0().flex().flex_col().gap_5().child(reveal(anim, tools, g, 3))),
            )
            .child(reveal(anim, about, g, 4))
    }

    // ------------------------------------------------------------- custom mods

    fn view_custom_mods(&self, cx: &mut Context<Self>) -> Div {
        let anim = self.anim_on();
        let g = self.nav_gen;
        let enabled_ids = &self.settings.enabled_custom_mods;

        let actions_bar = card()
            .p_5()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(40.0))
                            .h(px(40.0))
                            .rounded(px(12.0))
                            .bg(alpha(GOLD, 0x1c))
                            .border_1()
                            .border_color(alpha(GOLD, 0x30))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Icon::Wrench, 18.0, rgb(GOLD))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(format!("Aktywne mody: {} / {}", enabled_ids.len(), self.custom_mods.len())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child("Włączone mody pobiorą się przy starcie gry."),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        primary_button("btn-open-submit-mod", Some(Icon::Plus), "Zgłoś moda")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.custom_mod_modal_open = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        ghost_button("btn-refresh-mods", Some(Icon::Refresh), "Odśwież")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.refresh_custom_mods();
                                app.check_mod_notifications();
                                cx.notify();
                            })),
                    )
                    .child(
                        ghost_button("btn-open-mods-folder", Some(Icon::Folder), "Folder mods")
                            .on_click(cx.listener(|app, _, _, _| {
                                let dir = app.game_root.join("mods");
                                let _ = std::fs::create_dir_all(&dir);
                                open_path(&dir);
                            })),
                    ),
            );

        let submissions_section = if !self.custom_mod_submissions.is_empty() {
            let mut list = div().flex().flex_col().gap_2();
            for sub in &self.custom_mod_submissions {
                let status_pill = match sub.status.as_str() {
                    "approved" => icon_pill(Icon::Check, "Zatwierdzony", GREEN),
                    "rejected" => icon_pill(Icon::Close, "Odrzucony", ROSE),
                    _ => icon_pill(Icon::Sparkles, "W trakcie weryfikacji", GOLD),
                };
                let mut row = div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .p_3()
                    .rounded(px(10.0))
                    .bg(alpha(0xffffff, 0x06))
                    .border_1()
                    .border_color(alpha(0xffffff, 0x10))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(sub.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(format!("Zgłoszono: {}", &sub.created_at[..10.min(sub.created_at.len())])),
                            ),
                    )
                    .child(status_pill);

                if let Some(reason) = &sub.rejection_reason {
                    if !reason.is_empty() {
                        row = row.child(
                            div()
                                .text_xs()
                                .text_color(rgb(ROSE))
                                .child(format!("Powód: {reason}")),
                        );
                    }
                }
                list = list.child(row);
            }

            Some(
                card()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(section_title(Icon::Upload, "Twoje zgłoszone mody"))
                    .child(list),
            )
        } else {
            None
        };

        let catalog_body = if self.custom_mods.is_empty() {
            card()
                .p_8()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    div()
                        .w(px(48.0))
                        .h(px(48.0))
                        .rounded_full()
                        .bg(alpha(0xffffff, 0x08))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::Wrench, 22.0, rgb(MUTED))),
                )
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child("Brak zweryfikowanych modów w katalogu"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .text_center()
                        .child("Brakuje Ci jakiegoś moda? Zgłoś go, a administracja go sprawdzi."),
                )
        } else {
            let mut grid = div().grid().grid_cols(2).gap_4();
            for m in &self.custom_mods {
                let mod_id = m.id.clone();
                let is_enabled = enabled_ids.contains(&mod_id);
                let toggle_id = format!("btn-mod-toggle-{}", m.id);
                let sw_id = format!("sw-mod-{}", m.id);

                let icon_box = div()
                    .w(px(52.0))
                    .h(px(52.0))
                    .flex_shrink_0()
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .bg(alpha(0x000000, 0x40))
                    .border_1()
                    .border_color(if is_enabled { alpha(GOLD, 0x70) } else { alpha(0xffffff, 0x14) });
                let icon_el = match self.mod_icons.get(&m.id) {
                    // `Contain` keeps the image inside the box, so its rounded corners stay visible.
                    Some(path) => icon_box.child(img(path.clone()).size_full().rounded(px(11.0)).object_fit(ObjectFit::Contain)),
                    None => icon_box
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::Wrench, 22.0, rgb(if is_enabled { GOLD } else { DIM }))),
                };

                let mut meta: Vec<String> = Vec::new();
                if !m.version.is_empty() {
                    meta.push(format!("v{}", m.version));
                }
                if !m.authors.is_empty() {
                    meta.push(m.authors.join(", "));
                }
                let heading = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_base().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).truncate().child(m.title.clone()))
                    .when(!meta.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(meta.join(" · "))));

                let description = m.description.trim();
                let desc_el = if description.is_empty() {
                    div().text_sm().italic().text_color(rgb(DIM)).child("Brak opisu.")
                } else {
                    div()
                        .text_sm()
                        .line_height(px(20.0))
                        .line_clamp(3)
                        .text_color(rgb(if is_enabled { 0xeee6d8 } else { MUTED }))
                        .child(description.to_string())
                };

                let submitted = if m.player_name.is_empty() { "Dodany przez administrację".to_string() } else { format!("Zgłosił: {}", m.player_name) };
                let mut footer = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(alpha(0xffffff, 0x0c))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child(icon(Icon::User, 12.0, rgb(DIM)))
                            .child(div().truncate().child(submitted)),
                    );
                if let Some(link) = m.link() {
                    let label = if link.starts_with("https://modrinth.com/") { "Modrinth" } else { "Strona moda" };
                    footer = footer.child(
                        div()
                            .id(SharedString::from(format!("mod-link-{}", m.id)))
                            .flex()
                            .flex_row()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .h(px(24.0))
                            .rounded(px(7.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MUTED))
                            .hover(|s| s.text_color(rgb(GOLD)).bg(alpha(0xffffff, 0x0a)))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation(); // the card itself toggles the mod
                                open_url(&link);
                            }))
                            .child(icon(Icon::External, 12.0, rgb(MUTED)))
                            .child(label),
                    );
                }

                let card_el = div()
                    .id(SharedString::from(toggle_id))
                    .cursor_pointer()
                    .p_5()
                    .rounded(px(18.0))
                    .bg(if is_enabled {
                        linear_gradient(150.0, linear_color_stop(alpha(GOLD, 0x18), 0.0), linear_color_stop(alpha(INK, 0xb0), 1.0))
                    } else {
                        glass()
                    })
                    .border_1()
                    .border_color(if is_enabled { alpha(GOLD, 0x66) } else { alpha(0xffffff, 0x12) })
                    .hover(move |s| s.border_color(if is_enabled { alpha(GOLD, 0xb0) } else { alpha(0xffffff, 0x30) }))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_click(cx.listener({
                        let id = mod_id.clone();
                        move |app, _, _, cx| {
                            app.toggle_custom_mod(&id);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(icon_el)
                            .child(heading)
                            .child(switch(anim, Box::leak(sw_id.into_boxed_str()), is_enabled)),
                    )
                    // three lines high either way, so neighbouring cards line up
                    .child(div().h(px(60.0)).child(desc_el))
                    .child(footer);

                grid = grid.child(card_el);
            }
            card().p_6().flex().flex_col().gap_4().child(section_title(Icon::Sliders, "Katalog dozwolonych modów")).child(grid)
        };

        let mut page = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(page_header(
                anim,
                g,
                "MODY SPOŁECZNOŚCI",
                "Modyfikacje graczy",
                "Mody, które wolno mieć na serwerze. Włącz te, których chcesz używać.",
            ))
            .child(reveal(anim, actions_bar, g, 1));

        if let Some(sub_sec) = submissions_section {
            page = page.child(reveal(anim, sub_sec, g, 2));
        }

        page.child(reveal(anim, catalog_body, g, 3))
    }

    fn view_custom_mod_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let anim = self.anim_on();
        let selected_file = self.custom_mod_submit_url.clone();
        let title = self.custom_mod_submit_title.clone();

        let panel_el = panel()
            .w(px(640.0))
            .p_6()
            .gap_5()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(section_title(Icon::Wrench, "Zgłoś modyfikację do weryfikacji"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child("Administracja sprawdzi, czy mod nie daje przewagi i nie psuje gry."),
                            ),
                    )
                    .child(
                        icon_button("btn-close-custom-mod-modal", Icon::Close, 36.0).on_click(cx.listener(|app, _, _, cx| {
                            app.custom_mod_modal_open = false;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                card()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(eyebrow("PLIK MODA"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(
                                primary_button("btn-choose-mod-jar", Some(Icon::Folder), "Wybierz plik .jar")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.choose_custom_mod_file(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(rgb(if selected_file.is_empty() { MUTED } else { GOLD }))
                                    .child(if selected_file.is_empty() {
                                        "Nie wybrano pliku".to_string()
                                    } else {
                                        selected_file.clone()
                                    }),
                            ),
                    ),
            )
            .child(
                card()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(eyebrow("INFORMACJE"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("Nazwa modu: {}", if title.is_empty() { "(odczytana z pliku .jar)" } else { &title })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child("Jeśli administracja go zatwierdzi, mod trafi na listę dla wszystkich."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_3()
                    .child(
                        ghost_button("btn-cancel-custom-mod", None, "Anuluj").on_click(cx.listener(|app, _, _, cx| {
                            app.custom_mod_modal_open = false;
                            cx.notify();
                        })),
                    )
                    .child(
                        primary_button("btn-submit-custom-mod-action", Some(Icon::Upload), "Wyślij do sprawdzenia")
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let f = app.custom_mod_submit_url.clone();
                                let t = if app.custom_mod_submit_title.is_empty() {
                                    "CustomMod".to_string()
                                } else {
                                    app.custom_mod_submit_title.clone()
                                };
                                let d = app.custom_mod_submit_desc.clone();
                                if !f.is_empty() {
                                    app.submit_custom_mod(t, f, d);
                                    app.custom_mod_modal_open = false;
                                } else {
                                    app.notice_text = Some("Najpierw wybierz plik .jar.".to_string());
                                }
                                cx.notify();
                            })),
                    ),
            );

        let panel_el = once(anim, panel_el, "custom-mod-panel", 380, |el, t| {
            let e = ease_out_back(t);
            el.opacity(t).mt(px((1.0 - e) * 24.0))
        });
        self.scrim().child(panel_el).into_any_element()
    }

    // ------------------------------------------------------------- overlays

    pub(crate) fn scrim(&self) -> Div {
        fill().occlude().flex().items_center().justify_center().bg(alpha(0x0c0907, 0xd0))
    }

    fn view_creator_modal(&self, prompt: &crate::creators::Prompt, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div().id("creators").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_2();
        let found = prompt.found();
        if found.is_empty() {
            list = list.child(div().py_8().text_center().text_sm().text_color(rgb(MUTED))
                .child("Nie ma takiego twórcy na liście. Popraw nazwę albo pomiń ten krok."));
        }
        for creator in found {
            let slug = creator.slug.clone();
            list = list.child(
                div().id(SharedString::from(format!("creator-{slug}"))).flex_shrink_0().flex().items_center().gap_3().p_3()
                    .rounded(px(12.0)).bg(alpha(0xffffff, 0x0b)).cursor_pointer()
                    .hover(|s| s.bg(alpha(GOLD, 0x24)))
                    .child(self.stream_avatar(&creator.name, creator.avatar.as_ref()))
                    .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT)).child(creator.name.clone()))
                    .child(div().text_sm().text_color(rgb(GOLD)).child("Wybierz"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.answer_creator(Some(slug.clone()));
                        cx.notify();
                    })),
            );
        }
        let dialog = panel().w(px(540.0)).h(px(580.0)).p_6().flex().flex_col().gap_4()
            .child(div().flex().items_center().justify_between()
                .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child("Od kogo do nas trafiasz?"))
                .child(icon_button("creator-close", Icon::Close, 36.0).on_click(cx.listener(|app, _, _, cx| {
                    app.answer_creator(None);
                    cx.notify();
                }))))
            .child(div().text_sm().text_color(rgb(MUTED))
                .child("Wybór jest stały dla tego konta Minecraft. W sklepie podpowiemy Ci kod rabatowy twórcy, jeśli jest dostępny."))
            .child(div().flex_shrink_0().h(px(42.0)).px_3().flex().items_center().overflow_hidden()
                .rounded(px(11.0)).bg(alpha(0xffffff, 0x0a)).border_1().border_color(alpha(GOLD, 0xc0)).text_sm()
                .child(div().text_color(rgb(TEXT)).child(prompt.search.clone()))
                .child(div().w(px(2.0)).h(px(18.0)).ml(px(1.0)).bg(rgb(GOLD)))
                .when(prompt.search.is_empty(), |el| el.child(div().ml_1().text_color(rgb(DIM)).child("Szukaj twórcy…"))))
            .child(list)
            .child(ghost_button("creator-skip", None, "Pomiń, nikt mnie nie polecił").on_click(cx.listener(|app, _, _, cx| {
                app.answer_creator(Some(String::new()));
                cx.notify();
            })));
        self.scrim().child(dialog).into_any_element()
    }

    fn view_background_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let dialog = panel().w(px(500.0)).p_6().flex().flex_col().gap_4()
            .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child("Odtwarzać streamy w tle?"))
            .child(div().text_sm().line_height(px(21.)).text_color(rgb(MUTED))
                .child("Launcher może odtwarzać w tle transmisję jednego z twórców Zakolandu: bez dźwięku, bez okna i w najniższej jakości. Działa, dopóki launcher jest włączony, także podczas gry i po zminimalizowaniu."))
            .child(div().text_sm().line_height(px(21.)).text_color(rgb(MUTED))
                .child("Zużywa to łącze internetowe i trochę mocy komputera. Zmienisz to w każdej chwili w zakładce Streamy."))
            .child(div().flex().justify_end().gap_3()
                .child(ghost_button("background-no", None, "Nie").on_click(cx.listener(|app, _, _, cx| {
                    app.allow_background_stream(false);
                    cx.notify();
                })))
                .child(primary_button("background-yes", None, "Tak, odtwarzaj").on_click(cx.listener(|app, _, _, cx| {
                    app.allow_background_stream(true);
                    cx.notify();
                }))));
        self.scrim().child(dialog).into_any_element()
    }

    fn view_login_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let anim = self.anim_on();
        let mut code_row = div().flex().flex_row().gap_2();
        match &self.login_code {
            Some(code) => {
                for (i, ch) in code.chars().enumerate() {
                    let delay = i as f32 * 60.0;
                    code_row = code_row.child(once(
                        anim,
                        div()
                            .w(px(40.0))
                            .h(px(54.0))
                            .rounded(px(11.0))
                            .bg(alpha(0xffffff, 0x0c))
                            .border_1()
                            .border_color(alpha(GOLD, 0x70))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(24.0))
                            .font_weight(FontWeight::BLACK)
                            .font_family(MONO)
                            .text_color(rgb(GOLD))
                            .child(ch.to_string()),
                        ElementId::NamedInteger("code-char".into(), i as u64),
                        (460.0 + delay) as u64,
                        move |el, t| {
                            let local = ease_out_back(((t * (460.0 + delay) - delay) / 460.0).clamp(0.0, 1.0));
                            el.opacity(local.min(1.0)).mt(px((1.0 - local) * 14.0))
                        },
                    ));
                }
            }
            None => {
                for i in 0..3u64 {
                    code_row = code_row.child(looping(
                        anim,
                        div().w(px(10.0)).h(px(10.0)).rounded_full().bg(rgb(GOLD)),
                        ElementId::NamedInteger("wait-dot".into(), i),
                        1200,
                        move |t| ((t + 1.0 - i as f32 * 0.18).fract() * std::f32::consts::PI).sin().max(0.15),
                        0.7,
                        |el, v| el.opacity(v).mt(px(-4.0 * v)),
                    ));
                }
            }
        }

        let art = div()
            .relative()
            .overflow_hidden()
            .w(px(260.0))
            .h_full()
            .flex_shrink_0()
            .bg(violet_gradient())
            .children(self.scene(Scene::Sunset).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover)))
            .child(fill().bg(linear_gradient(0.0, linear_color_stop(alpha(INK, 0x00), 0.3), linear_color_stop(alpha(INK, 0xe0), 1.0))))
            .child(fireflies(anim, 8, 260.0, 440.0, GOLD))
            .child(
                fill()
                    .p_6()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .gap_1()
                    .child(div().text_size(px(28.0)).font_weight(FontWeight::BLACK).text_color(rgb(0xffffff)).child("Zakoland"))
                    .child(div().text_xs().text_color(rgb(0xe8e0f8)).child("Logujesz się raz, launcher zapamięta sesję.")),
            );

        let content = div()
            .flex_1()
            .min_w_0()
            .p_8()
            .flex()
            .flex_col()
            .gap_4()
            .child(eyebrow("KONTO MICROSOFT"))
            .child(div().text_size(px(24.0)).line_height(px(30.0)).font_weight(FontWeight::EXTRA_BOLD).text_color(rgb(TEXT)).child("Zaloguj się w przeglądarce"))
            .child(subtitle("Zaloguj się na stronie Microsoft. Jeśli zapyta o kod, wpisz:"))
            .child(div().py_2().min_h(px(70.0)).flex().items_center().child(code_row))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(looping(anim, icon(Icon::Refresh, 13.0, rgb(GOLD)), "login-wait", 1000, pulsating_between(0.3, 1.0), 1.0, |el, v| el.opacity(v)))
                    .child(div().text_xs().line_height(px(17.0)).text_color(rgb(MUTED)).child(self.login_status.clone())),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("btn-login-offline")
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(GOLD))
                    .hover(|s| s.underline())
                    .child("Masz zgodę na konto non-premium? Zaloguj się →")
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.show_offline_login();
                        window.focus(&app.focus_handle);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(primary_button("btn-login-open-browser", Some(Icon::External), "Otwórz przeglądarkę").on_click(cx.listener(|app, _, _, _| {
                        if let Some(u) = &app.login_url {
                            open_url(u);
                        }
                    })))
                    .child(ghost_button("btn-login-copy-code", Some(Icon::Copy), "Kopiuj kod").on_click(cx.listener(|app, _, _, cx| {
                        if let Some(c) = &app.login_code {
                            copy_to_clipboard(cx, c);
                            app.notice_text = Some("Kod skopiowany do schowka.".to_string());
                            cx.notify();
                        }
                    })))
                    .child(danger_button("btn-login-cancel", None, "Anuluj").on_click(cx.listener(|app, _, _, cx| {
                        app.cancel_login();
                        cx.notify();
                    }))),
            );

        let content = if self.login_offline { self.view_offline_login(cx) } else { content };
        let modal = panel()
            .overflow_hidden()
            .w(px(800.0))
            .h(px(if self.login_offline { 590.0 } else { 440.0 }))
            .flex()
            .flex_row()
            .border_color(alpha(GOLD, 0x50))
            .child(art)
            .child(content);
        let modal = once(anim, modal, "login-panel", 420, |el, t| {
            let e = ease_out_back(t);
            el.opacity(t).mt(px((1.0 - e) * 30.0))
        });
        once(anim, self.scrim().child(modal), "login-scrim", 260, |el, t| el.opacity(t))
    }

    /// Formularz konta non-premium: nick, hasło, „Mam konto” / „Nowe konto”.
    fn view_offline_login(&self, cx: &mut Context<Self>) -> Div {
        let field = |id: &'static str, label: &'static str, value: String, focused: bool, which: crate::ui::OfflineField, placeholder: &'static str| {
            let shown = if value.is_empty() && !focused { placeholder.to_string() } else { value.clone() };
            let caret = self.offline_caret;
            let range = if focused { caret.range() } else { 0..0 };
            let bytes = byte(&value, range.start)..byte(&value, range.end);
            let text = StyledText::new(shown).with_highlights((!bytes.is_empty()).then(|| (bytes, HighlightStyle {
                background_color: Some(alpha(GOLD, 0x60).into()),
                ..Default::default()
            })));
            // Numer znaku pod myszą; poza tekstem — jego bliższy koniec.
            let layout = text.layout().clone();
            let hit = {
                let value = value.clone();
                move |position: Point<Pixels>| {
                    let height = layout.line_height();
                    let inside = point(position.x - layout.bounds().left(), height / 2.0);
                    let at = layout.line_layout_for_index(0).map_or(0, |line| {
                        let (Ok(at) | Err(at)) = line.closest_index_for_position(inside, height);
                        at
                    });
                    value.char_indices().take_while(|(i, _)| *i < at).count()
                }
            };
            let layout = text.layout().clone();
            let at = byte(&value, caret.at);
            let app = cx.entity();
            let drag = hit.clone();
            // shortcut: pole nie przewija się w bok, dołożyć, gdy hasła zaczną się nie mieścić (~50 znaków).
            let overlay = canvas(|_, _, _| (), move |bounds, _, window, _| {
                let x = layout.position_for_index(at).map_or(bounds.left(), |p| p.x);
                window.paint_quad(gpui::fill(Bounds::new(point(x, bounds.center().y - px(9.0)), size(px(2.0), px(18.0))), rgb(GOLD)));
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if !phase.bubble() || !app.read(cx).offline_drag { return; }
                    app.update(cx, |app, cx| {
                        if e.pressed_button == Some(MouseButton::Left) {
                            app.offline_caret.move_to(drag(e.position), true);
                        } else {
                            app.offline_drag = false;
                        }
                        cx.notify();
                    });
                });
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(eyebrow(label))
                .child(
                    div()
                        .id(id)
                        .cursor_text().overflow_hidden()
                        .relative()
                        .h(px(42.0))
                        .px_3()
                        .flex()
                        .flex_row()
                        .items_center()
                        .rounded(px(11.0))
                        .bg(alpha(0xffffff, 0x0a))
                        .border_1()
                        .border_color(if focused { alpha(GOLD, 0xc0) } else { alpha(0xffffff, 0x1c) })
                        .text_sm()
                        .whitespace_nowrap()
                        .text_color(rgb(if value.is_empty() { DIM } else { TEXT }))
                        .child(text)
                        .when(focused, |el| el.child(overlay.absolute().left_3().top_0().h_full().w(px(0.0))))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |app, e: &MouseDownEvent, window, cx| {
                            // Pierwsze kliknięcie trafia w tekst zastępczy, a nie w wartość.
                            let at = if value.is_empty() { 0 } else { hit(e.position) };
                            let same = app.offline_focus == Some(which);
                            app.offline_focus = Some(which);
                            app.offline_drag = true;
                            if e.click_count > 1 {
                                app.offline_caret = crate::text_edit::Caret::all(&value);
                                app.offline_drag = false;
                            } else {
                                app.offline_caret.move_to(at, same && e.modifiers.shift);
                            }
                            window.focus(&app.focus_handle);
                            cx.notify();
                        })),
                )
        };
        let masked: String = "•".repeat(self.offline_password.chars().count());
        let focus = self.offline_focus;
        let register = self.offline_register;
        let mode = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(chip("chip-offline-login", "Mam konto", !register).on_click(cx.listener(|app, _, _, cx| {
                if app.offline_checking { return; }
                app.offline_register = false;
                cx.notify();
            })))
            .child(chip("chip-offline-register", "Nowe konto", register).on_click(cx.listener(|app, _, _, cx| {
                if app.offline_checking { return; }
                app.offline_register = true;
                cx.notify();
            })));
        let hint = if register {
            "Użyj nicku zatwierdzonego przez administrację. Przy pierwszym wejściu serwer zarejestruje hasło i poprosi o weryfikację Discord."
        } else {
            "Kod znajdziesz w zakładce „Konto i Minecraft”. Hasło sprawdzi serwer przy wejściu do gry, a jeśli konta jeszcze nie ma, założy je."
        };
        let mut col = div()
            .flex_1()
            .min_w_0()
            .p_8()
            .flex()
            .flex_col()
            .gap_3()
            .child(eyebrow("KONTO NON-PREMIUM"))
            .child(div().text_size(px(24.0)).line_height(px(30.0)).font_weight(FontWeight::EXTRA_BOLD).text_color(rgb(TEXT)).child("Dostęp za zgodą administracji"))
            .child(mode)
            .child(field("offline-name", "NICK", self.offline_name.clone(), focus == Some(crate::ui::OfflineField::Name), crate::ui::OfflineField::Name, "np. Kowboj_Joe"))
            .child(field("offline-password", "HASŁO", masked, focus == Some(crate::ui::OfflineField::Password), crate::ui::OfflineField::Password, "co najmniej 8 znaków"))
            .child(field("offline-code", "KOD Z PANELU", "•".repeat(self.offline_code.chars().count()),
                focus == Some(crate::ui::OfflineField::Code), crate::ui::OfflineField::Code, "Wklej swój kod dostępu"))
            .child(div().text_xs().line_height(px(17.0)).text_color(rgb(MUTED)).child(hint))
            .child(div().id("offline-panel").cursor_pointer().text_sm().text_color(rgb(GOLD))
                .hover(|s| s.underline()).child("Otwórz Konto i Minecraft ↗")
                .on_click(cx.listener(|_, _, _, _| open_url("https://zakoland.pl/panel/konto"))));
        if let Some(err) = &self.offline_error {
            col = col.child(div().text_xs().text_color(rgb(ROSE)).child(err.clone()));
        }
        col.child(div().flex_1()).child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(
                    primary_button("btn-offline-submit", Some(Icon::Play), if self.offline_checking { "Sprawdzam…" } else if register { "Załóż i graj" } else { "Zaloguj" })
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.submit_offline_login();
                            cx.notify();
                        })),
                )
                .child(ghost_button("btn-offline-microsoft", None, "Konto Microsoft").on_click(cx.listener(|app, _, _, cx| {
                    app.show_microsoft_login();
                    cx.notify();
                })))
                .child(danger_button("btn-offline-cancel", None, "Anuluj").on_click(cx.listener(|app, _, _, cx| {
                    app.cancel_login();
                    cx.notify();
                }))),
        )
    }

    fn view_logs_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let anim = self.anim_on();
        let text = self
            .log_entries
            .get(self.selected_log_idx)
            .map(|e| e.text.clone())
            .unwrap_or_else(|| "Brak logów. Pojawią się po pierwszym uruchomieniu gry.".to_string());
        let tail_text: String = {
            let lines: Vec<&str> = text.lines().collect();
            let start = lines.len().saturating_sub(300);
            lines[start..].join("\n")
        };
        let tabs = div().flex().flex_row().flex_wrap().gap_2().children(self.log_entries.iter().enumerate().map(|(idx, entry)| {
            chip(ElementId::NamedInteger("log-tab".into(), idx as u64), entry.name.clone(), idx == self.selected_log_idx).on_click(cx.listener(move |app, _, _, cx| {
                app.selected_log_idx = idx;
                cx.notify();
            }))
        }));
        let panel_el = panel()
            .w(px(900.0))
            .h(px(580.0))
            .p_6()
            .gap_4()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(section_title(Icon::FileText, "Logi Minecrafta i launchera"))
                            .child(div().text_xs().text_color(rgb(MUTED)).child("Tokeny i wiadomości [CHAT] są ukryte.")),
                    )
                    .child(icon_button("btn-close-logs", Icon::Close, 36.0).on_click(cx.listener(|app, _, _, cx| {
                        app.logs_modal_open = false;
                        cx.notify();
                    }))),
            )
            .child(tabs)
            .child(
                div()
                    .id("log-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .rounded(px(14.0))
                    .bg(rgb(0x08070e))
                    .border_1()
                    .border_color(alpha(0xffffff, 0x10))
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(rgb(0xd5d6e0))
                    .child(tail_text),
            );
        let panel_el = once(anim, panel_el, "logs-panel", 380, |el, t| {
            let e = ease_out_back(t);
            el.opacity(t).mt(px((1.0 - e) * 24.0))
        });
        self.scrim().child(panel_el).into_any_element()
    }

    fn view_changelog_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let entries = self.changelog_entries();
        let mut list = div().id("changelog-scroll").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_3();
        if entries.is_empty() {
            list = list.child(
                div().text_sm().text_color(rgb(MUTED)).child("Brak listy zmian. Sprawdź połączenie z internetem i otwórz okno ponownie."),
            );
        }
        for entry in entries {
            let mut head = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(entry.version.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(entry.day()));
            if entry.active {
                head = head.child(div().text_size(px(10.0)).font_weight(FontWeight::BOLD).text_color(rgb(GOLD)).child("AKTUALNA"));
            }
            list = list.child(
                div()
                    .flex_shrink_0()
                    .p_4()
                    .rounded(px(14.0))
                    .bg(alpha(0xffffff, 0x0a))
                    .border_1()
                    .border_color(if entry.active { alpha(GOLD, 0x60) } else { alpha(0xffffff, 0x10) })
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(head)
                    .child(div().text_sm().line_height(px(20.0)).text_color(rgb(0xd5d6e0)).child(entry.changelog)),
            );
        }
        let panel_el = panel()
            .w(px(640.0))
            .h(px(520.0))
            .p_6()
            .gap_4()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .child(section_title(Icon::Sparkles, "Co nowego"))
                    .child(icon_button("btn-close-changelog", Icon::Close, 36.0).on_click(cx.listener(|app, _, _, cx| {
                        app.changelog_modal_open = false;
                        cx.notify();
                    }))),
            )
            .child(list);
        let panel_el = once(self.anim_on(), panel_el, "changelog-panel", 380, |el, t| {
            let e = ease_out_back(t);
            el.opacity(t).mt(px((1.0 - e) * 24.0))
        });
        self.scrim().child(panel_el).into_any_element()
    }

    fn view_lightbox(&self, idx: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let anim = self.anim_on();
        let item = self.screenshots.get(idx)?;
        let total = self.screenshots.len();
        let path = item.path.clone();
        let open_target = item.path.clone();

        let image = once(
            anim,
            div().size_full().overflow_hidden().rounded(px(18.0)).shadow(drop_shadow()).child(img(path).size_full().rounded(px(18.0)).object_fit(ObjectFit::Contain)),
            ElementId::NamedInteger("lightbox-img".into(), idx as u64),
            360,
            |el, t| el.opacity(ease_out_cubic(t)),
        );

        // filmstrip
        let start = idx.saturating_sub(4);
        let mut strip = div().flex().flex_row().gap_2().justify_center();
        for (i, e) in self.screenshots.iter().enumerate().skip(start).take(9) {
            let active = i == idx;
            let inner: AnyElement = match self.thumb_for(e) {
                Some(t) => img(t).size_full().rounded(px(7.0)).object_fit(ObjectFit::Fill).into_any_element(),
                None => div().size_full().rounded(px(7.0)).bg(alpha(0xffffff, 0x10)).into_any_element(),
            };
            strip = strip.child(
                div()
                    .id(ElementId::NamedInteger("film".into(), i as u64))
                    .cursor_pointer()
                    .overflow_hidden()
                    // thumbnails are 16:9, so they fill the box exactly and the corners stay round
                    .w(px(52.0 * crate::visuals::THUMB_RATIO))
                    .h(px(52.0))
                    .rounded(px(9.0))
                    .border_2()
                    .border_color(if active { rgb(GOLD) } else { alpha(0xffffff, 0x00) })
                    .opacity(if active { 1.0 } else { 0.55 })
                    .hover(|s| s.opacity(1.0))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.lightbox = Some(i);
                        cx.notify();
                    }))
                    .child(inner),
            );
        }

        let view = fill()
            .occlude()
            .flex()
            .flex_col()
            .bg(alpha(0x0c0907, 0xf0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .pl(px(28.0 + TRAFFIC_LIGHT_INSET))
                    .pr(px(28.0))
                    .h(px(TOPBAR_H))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(icon(Icon::Camera, 18.0, rgb(GOLD)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(item.name.clone()))
                                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                        "{} · {} · {} · {}/{}",
                                        item.date_label(),
                                        item.resolution_label(),
                                        item.size_kb_label(),
                                        idx + 1,
                                        total
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(ghost_button("lightbox-open", Some(Icon::External), "Otwórz").on_click(cx.listener(move |_, _, _, _| open_path(&open_target))))
                            .child(icon_button("lightbox-close", Icon::Close, 38.0).on_click(cx.listener(|app, _, _, cx| {
                                app.lightbox = None;
                                cx.notify();
                            }))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_6()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_4()
                    .child(icon_button("lightbox-prev", Icon::ChevronLeft, 48.0).on_click(cx.listener(|app, _, _, cx| {
                        app.step_lightbox(-1);
                        cx.notify();
                    })))
                    .child(div().flex_1().h_full().child(image))
                    .child(icon_button("lightbox-next", Icon::ChevronRight, 48.0).on_click(cx.listener(|app, _, _, cx| {
                        app.step_lightbox(1);
                        cx.notify();
                    }))),
            )
            .child(div().py_4().child(strip));
        Some(once(anim, view, "lightbox", 260, |el, t| el.opacity(t)))
    }

    fn view_toast(&self, notice: &str, cx: &mut Context<Self>) -> AnyElement {
        let anim = self.anim_on();
        let key = text_hash(notice);
        let toast = panel()
            .absolute()
            .bottom(px(24.0))
            .right(px(24.0))
            .w(px(380.0))
            .p_4()
            .flex()
            .flex_row()
            .items_start()
            .gap_3()
            .border_color(alpha(GOLD, 0x50))
            .occlude()
            .child(
                div()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(10.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(alpha(GOLD, 0x20))
                    .child(icon(Icon::Info, 16.0, rgb(GOLD))),
            )
            .child(div().flex_1().min_w_0().pt(px(5.0)).text_sm().line_height(px(20.0)).text_color(rgb(0xf3eefc)).child(notice.to_string()))
            .child(
                div()
                    .id("btn-dismiss-notice")
                    .cursor_pointer()
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(8.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(alpha(0xffffff, 0x14)))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.notice_text = None;
                        cx.notify();
                    }))
                    .child(icon(Icon::Close, 14.0, rgb(MUTED))),
            );
        once(anim, toast, ElementId::NamedInteger("toast".into(), key), 520, |el, t| {
            let e = ease_out_back(t);
            el.opacity(t).right(px(24.0 - 60.0 * (1.0 - e)))
        })
    }

    fn view_splash(&self) -> AnyElement {
        let splash_logo = img(logo()).flex_shrink_0().w(px(logo_w(150.0))).h(px(150.0)).object_fit(ObjectFit::Contain);
        let bar_track = div()
            .relative()
            .overflow_hidden()
            .w(px(180.0))
            .h(px(3.0))
            .rounded_full()
            .bg(alpha(0xffffff, 0x14))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(-60.0))
                    .h_full()
                    .w(px(60.0))
                    .rounded_full()
                    .bg(gold_gradient())
                    .with_animation("splash-bar", Animation::new(std::time::Duration::from_millis(900)).repeat(), |el, t| {
                        el.left(px(-60.0 + 240.0 * ease_out_cubic(t)))
                    }),
            );
        let splash = fill()
            .occlude()
            .bg(rgb(INK))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_5()
            .child(glow(520.0, SUNSET, 70).absolute().left(relative(0.5)).top(relative(0.5)).ml(px(-260.0)).mt(px(-300.0)))
            .child(splash_logo.with_animation("splash-logo", Animation::new(std::time::Duration::from_millis(900)), |el, t| {
                let e = ease_out_back(t);
                el.opacity(t).w(px(logo_w(150.0) * e)).h(px(150.0 * e))
            }))
            // Napis „ZAKOLAND RP” jest już na logo.
            .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(rgb(GOLD)).child("DZIKI ZACHÓD · MINECRAFT ROLEPLAY · SEZON 1"))
            .child(bar_track);
        splash
            .with_animation("splash", Animation::new(std::time::Duration::from_millis(2000)), |el, t| {
                let out = window_t(t, 0.78, 1.0);
                el.opacity(1.0 - ease_out_cubic(out))
            })
            .into_any_element()
    }
}

pub(crate) fn page_header(anim: bool, g: u64, eyebrow_text: &'static str, title: &'static str, sub: &str) -> AnyElement {
    reveal(
        anim,
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(eyebrow(eyebrow_text))
            .child(heading(title))
            .child(subtitle(sub.to_string())),
        g,
        0,
    )
}

impl Render for ZakolandApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus_requested {
            self.focus_requested = true;
            window.focus(&self.focus_handle);
        }
        if std::mem::take(&mut self.minimize_requested) {
            window.minimize_window();
        }
        let anim = self.anim_on();
        let home = self.tab == NavTab::Home;

        let page: AnyElement = match self.tab {
            NavTab::Home => self.view_home(cx).into_any_element(),
            other => {
                // the page's width: window minus the 44 px side padding, at most 1240 px
                let width = (f32::from(window.viewport_size().width) - 88.0).clamp(300.0, 1240.0);
                let inner = match other {
                    NavTab::Screenshots => self.view_screenshots(width, cx),
                    NavTab::Mods => self.view_custom_mods(cx),
                    NavTab::Streams => self.view_streams(width, window.viewport_size().height.into(), cx),
                    NavTab::Shop => self.view_shop(cx),
                    _ => self.view_settings(cx),
                };
                div()
                    .id("page-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .px(px(44.0))
                    .pt(px(34.0))
                    .pb(px(40.0))
                    .child(div().w_full().max_w(px(1240.0)).mx_auto().child(inner))
                    .into_any_element()
            }
        };

        let mut content = div().flex_1().min_h_0().flex().flex_col();
        if let Some(banner) = &self.update_banner_text {
            let mut bar = div()
                .mx(px(44.0))
                .mt_3()
                .px_4()
                .py_2()
                .rounded(px(14.0))
                .bg(alpha(0x6d44d6, 0x38))
                .border_1()
                .border_color(alpha(VIOLET, 0x70))
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(icon(Icon::Sparkles, 14.0, rgb(0xc8b6ff)))
                        .child(div().text_sm().text_color(rgb(0xe9e3fd)).child(banner.clone())),
                );
            if self.pending_update.is_some() {
                bar = bar.child(primary_button("btn-restart-update", Some(Icon::Refresh), "Uruchom ponownie").h(px(30.0)).on_click(cx.listener(|app, _, _, cx| {
                    if let Some(upd) = &app.pending_update {
                        if start_install(upd).is_ok() {
                            cx.quit();
                        } else {
                            app.notice_text = Some(
                                "Nie udało się uruchomić instalatora aktualizacji. Pobierz instalator ze strony Zakolandu.".to_string(),
                            );
                            cx.notify();
                        }
                    }
                })));
            }
            content = content.child(once(anim, bar, "update-banner", 400, |el, t| el.opacity(t)));
        }
        content = content.child(div().flex_1().min_h_0().child(page));

        let mut root = div()
            .id("root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|app, ev: &KeyDownEvent, window, cx| {
                if app.offline_key(&ev.keystroke, cx) || app.creator_key(&ev.keystroke, cx) || app.shop_key(&ev.keystroke, cx) {
                    cx.notify();
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        if app.creator_prompt.is_some() {
                            app.answer_creator(None);
                        } else if app.player.is_some() && window.is_fullscreen() {
                            window.toggle_fullscreen();
                        } else if app.lightbox.is_some() {
                            app.lightbox = None;
                        } else if app.logs_modal_open {
                            app.logs_modal_open = false;
                        } else if app.changelog_modal_open {
                            app.changelog_modal_open = false;
                        } else if app.custom_mod_modal_open {
                            app.custom_mod_modal_open = false;
                        } else if app.asks_background_stream() {
                            app.allow_background_stream(false);
                        } else {
                            app.account_menu_open = false;
                        }
                    }
                    "left" => {
                        if app.lightbox.is_some() {
                            app.step_lightbox(-1);
                        } else if app.tab == NavTab::Home {
                            let n = app.hero_count();
                            app.go_slide((app.hero_slide + n - 1) % n);
                        }
                    }
                    "right" => {
                        if app.lightbox.is_some() {
                            app.step_lightbox(1);
                        } else if app.tab == NavTab::Home {
                            app.go_slide(app.hero_slide + 1);
                        }
                    }
                    _ => return,
                }
                cx.notify();
            }))
            .relative()
            .overflow_hidden()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(INK))
            .text_color(rgb(TEXT))
            .child(self.view_backdrop());
        if home {
            root = root.child(fireflies(anim, 18, 1400.0, 900.0, GOLD));
        }
        // A full-screen launcher with a stream on shows nothing but the stream.
        root = match &self.player {
            Some(player) if window.is_fullscreen() => root.child(div().absolute().inset_0().child(player.clone())),
            _ => root.child(self.view_topbar(window.viewport_size().width, cx)).child(content),
        };

        if self.account_menu_open && self.signed_in() {
            root = root.child(self.view_account_menu(cx));
        }
        if let Some(notice) = self.notice_text.clone() {
            root = root.child(self.view_toast(&notice, cx));
        }
        if let Some(idx) = self.lightbox {
            if self.tab == NavTab::Screenshots {
                if let Some(lb) = self.view_lightbox(idx, cx) {
                    root = root.child(lb);
                }
            }
        }
        if let Some(prompt) = &self.creator_prompt {
            root = root.child(self.view_creator_modal(prompt, cx));
        } else if self.login_modal_open {
            root = root.child(self.view_login_modal(cx));
        } else if self.logs_modal_open {
            root = root.child(self.view_logs_modal(cx));
        } else if self.changelog_modal_open {
            root = root.child(self.view_changelog_modal(cx));
        } else if self.custom_mod_modal_open {
            root = root.child(self.view_custom_mod_modal(cx));
        } else if let Some(purchase) = self.view_purchase(cx) {
            root = root.child(purchase);
        } else if self.asks_background_stream() {
            root = root.child(self.view_background_modal(cx));
        }
        if self.splash_until.is_some() && anim {
            root = root.child(self.view_splash());
        }
        root
    }
}
