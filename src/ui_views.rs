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
use crate::ui::{DISCORD, NavTab, WEBSITE, ZakolandApp, copy_to_clipboard, open_path, open_url};
use crate::ui_kit::*;
use crate::ui_kit::fill;
use crate::version::VERSION;
use gpui::prelude::*;
use gpui::*;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// Herb Zakolandu (SVG wbudowany w program) — renderowany w pełnych kolorach jako obraz.
fn crest() -> Arc<Image> {
    static CREST: OnceLock<Arc<Image>> = OnceLock::new();
    CREST
        .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Svg, include_bytes!("../assets/brand/zakoland-crest.svg").to_vec())))
        .clone()
}

#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
const MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MONO: &str = "monospace";

const TOPBAR_H: f32 = 64.0;
const TAB_W: f32 = 108.0;
const TABS: [NavTab; 6] = [NavTab::Home, NavTab::Characters, NavTab::Skin, NavTab::Screenshots, NavTab::Mods, NavTab::Settings];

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
        NavTab::Characters => Icon::Users,
        NavTab::Skin => Icon::Shirt,
        NavTab::Screenshots => Icon::Images,
        NavTab::Mods => Icon::Wrench,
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

    fn signed_in(&self) -> bool {
        self.account.profile.is_some()
    }

    fn avatar(&self, d: f32) -> AnyElement {
        let name = self.account.profile.as_ref().map(|p| p.name.clone()).unwrap_or_default();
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
                .bg(violet_gradient())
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
            linear_color_stop(rgb(0x1a1230), 0.0),
            linear_color_stop(rgb(INK), 1.0),
        ));

        if slides.is_empty() {
            layer = layer
                .child(orb(anim, "bg-orb-a", 720.0, 0x6d44d6, 80, 300.0, -280.0, 90.0, 60.0, 24))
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

        // Inner pages sit on a much darker, violet-tinted veil.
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
            linear_color_stop(alpha(0x120c22, 0xe6), 0.0),
            linear_color_stop(alpha(INK, 0xf6), 0.7),
        ));
        layer = layer.child(once(anim, veil, ElementId::NamedInteger("veil".into(), self.nav_gen), 520, move |el, t| {
            el.opacity(from + (to - from) * ease_out_cubic(t))
        }));
        if !home {
            layer = layer
                .child(orb(anim, "page-orb-a", 640.0, VIOLET, 46, -160.0, -220.0, 60.0, 40.0, 26))
                .child(orb(anim, "page-orb-b", 520.0, GOLD, 18, 820.0, 420.0, 70.0, 50.0, 32));
        }
        layer
    }

    // ------------------------------------------------------------- top bar

    fn view_topbar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let anim = self.anim_on();

        let brand = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(img(crest()).w(px(34.0)).h(px(37.0)).object_fit(ObjectFit::Contain))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(16.0)).line_height(px(18.0)).font_weight(FontWeight::EXTRA_BOLD).text_color(rgb(TEXT)).child("ZAKOLAND"))
                    .child(div().text_size(px(10.0)).line_height(px(14.0)).font_weight(FontWeight::BOLD).text_color(rgb(GOLD)).child("SEZON 1 · ROLEPLAY")),
            );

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
                            .text_color(if active { rgb(TEXT) } else { rgb(0xb9b4cf) })
                            .group_hover(group, |s| s.text_color(rgb(TEXT)))
                            .child(t.nav_label()),
                    ),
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
                    .child(div().text_size(px(10.0)).line_height(px(13.0)).text_color(rgb(MUTED)).child("Konto Microsoft")),
            )
            .child(icon(if self.signed_in() { Icon::ChevronDown } else { Icon::LogOut }, 14.0, rgb(MUTED)));

        let mut right = div().flex().flex_row().items_center().gap_2().child(server_chip).child(account);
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
            .child(drag_area("drag-brand").w(px(190.0)).flex_shrink_0().child(brand))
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
                // Windows: natywne przyciski (przywracanie po maksymalizacji, Snap Layouts) — kliknięcie nie
                // dochodzi wtedy do on_click. Linux nie ma obszarów sterowania, więc tam działa on_click.
                .window_control_area(area)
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
                    .children(self.scene(Scene::Dusk).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover)))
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
                                    .child(div().flex().flex_row().items_center().gap_1().child(icon(Icon::Check, 11.0, rgb(GREEN))).child(div().text_xs().text_color(rgb(0xc9f2d6)).child("Konto Microsoft"))),
                            ),
                    ),
            )
            .child(row("menu-skin", Icon::Shirt, "Zmień skin", TEXT).on_click(cx.listener(|app, _, _, cx| {
                app.set_tab(NavTab::Skin);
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
                app.account_front = None;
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
        let w = 360.0;
        let h = 76.0;

        let base = div()
            .id("btn-play-main")
            .relative()
            .overflow_hidden()
            .w(px(w))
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
                div().absolute().top_0().w(px(120.0)).h_full().rounded(px(20.0)).bg(linear_gradient(
                    90.0,
                    linear_color_stop(alpha(0xffffff, 0x00), 0.0),
                    linear_color_stop(alpha(0xffffff, 0x40), 1.0),
                )),
                "play-shimmer-busy",
                1400,
                |t| t,
                0.0,
                // Tylko w obrębie przycisku: wystający połysk nie miałby zaokrąglonych rogów.
                move |el, t| el.left(px(t * (w - 120.0))).opacity(1.0 - (2.0 * t - 1.0).powi(4)),
            );
            return base
                .bg(alpha(0x15121f, 0xf0))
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
                                .child(div().text_xs().text_color(rgb(0xe9dcc0)).child("Pobieranie plików…")),
                        ),
                )
                .into_any_element();
        }

        let (title, sub) = if self.signed_in() {
            ("GRAJ", "Zakoland RP")
        } else {
            ("ZALOGUJ I GRAJ", "Potrzebne konto Microsoft")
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
                el.left(px(-120.0 + local * (w + 200.0))).opacity(if local >= 1.0 { 0.0 } else { 1.0 })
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
                    .child(div().text_size(px(24.0)).line_height(px(28.0)).font_weight(FontWeight::BLACK).text_color(rgb(0x2a1a08)).child(title))
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x5a3a14)).child(sub)),
            );
        looping(anim, btn, "play-pulse", 2400, pulsating_between(0.0, 1.0), 0.5, |el, v| {
            el.shadow(vec![
                BoxShadow {
                    color: Hsla::from(alpha(GOLD, 0x90)),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(16.0 + 30.0 * v),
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
            .child(reveal(anim, div().child(eyebrow("SEZON 1 · MINECRAFT ROLEPLAY")), g, 0))
            .child(reveal(
                anim,
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_size(px(80.0)).line_height(px(82.0)).font_weight(FontWeight::BLACK).text_color(rgb(0xffffff)).child("Zakoland"))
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
                    .text_color(rgb(0xddd7ef))
                    .child("Dziki Zachód, magia i proch. Paczkę i mody aktualizujemy za Ciebie."),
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
                    .child(discord_btn)
                    .child(ghost_button("btn-discover-kingdom", Some(Icon::Globe), "zakoland.pl").on_click(cx.listener(|_, _, _, _| open_url(WEBSITE)))),
                g,
                3,
            ))
            .child(reveal(anim, div().mt_3().child(caption), g, 4));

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

        // --- launch dock
        let pack_mc = self.manifest.as_ref().map(|m| format!("Minecraft {}", m.minecraft_version)).unwrap_or_else(|| "Minecraft Java".to_string());
        let pack_ver = self
            .manifest
            .as_ref()
            .map(|m| m.version.clone())
            .filter(|s| !s.is_empty())
            .map(|v| format!("Paczka {v}"))
            .unwrap_or_else(|| "Paczka auto".to_string());
        let mem_chip = div()
            .id("chip-memory")
            .cursor_pointer()
            .hover(|s| s.opacity(0.8))
            .on_click(cx.listener(|app, _, _, cx| {
                app.set_tab(NavTab::Settings);
                cx.notify();
            }))
            .child(icon_pill(Icon::Cpu, format!("{} GB RAM", self.settings.memory_gb), GOLD));
        let status_line = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .max_w(px(520.0))
            .child(if self.busy {
                looping(anim, icon(Icon::Refresh, 13.0, rgb(GOLD)), "status-spin", 900, pulsating_between(0.3, 1.0), 1.0, |el, v| el.opacity(v))
            } else {
                icon(Icon::Info, 13.0, rgb(MUTED)).into_any_element()
            })
            .child(div().text_sm().text_color(rgb(0xd6d0e8)).truncate().child(self.status_text.clone()));
        let dock = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(self.view_play_button(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(icon_pill(Icon::Zap, pack_mc, GOLD))
                    .child(icon_pill(Icon::Download, pack_ver, GOLD))
                    .child(mem_chip),
            )
            .child(once(anim, status_line, ElementId::NamedInteger("status".into(), text_hash(&self.status_text)), 400, |el, t| el.opacity(t)));

        // --- cards
        let cards = div()
            .flex()
            .flex_row()
            .gap_4()
            .h(px(168.0))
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
            .pt(px(36.0))
            .pb(px(24.0))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .child(hero)
                    .child(div().flex().flex_col().justify_center().child(reveal_x(anim, selector, g, 3, 30.0))),
            )
            .child(div().pb_5().flex().justify_center().child(reveal(anim, dock, g, 4)))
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
            .rounded(px(18.0))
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
                        .object_fit(ObjectFit::Cover)
                        .opacity(0.55)
                        .group_hover(group.clone(), |s| s.opacity(0.8)),
                )
                .child(fill().bg(linear_gradient(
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
            .unwrap_or_else(|| "Przed każdym startem sprawdzamy pliki i dociągamy, czego brakuje.".to_string());
        self.news_card("card-pack", self.scene(Scene::Dusk), alpha(GOLD, 0x90))
            .flex_1()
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
        let image = self.screenshots.first().and_then(|e| self.thumb_for(e)).or_else(|| self.scene(Scene::Meadow));
        let body = if count == 0 { "Pusto. Zrzut robisz w grze klawiszem F2.".to_string() } else { format!("Masz {count} zrzutów. Kliknij, żeby obejrzeć.") };
        self.news_card("card-gallery", image, alpha(GOLD, 0x90))
            .flex_1()
            .on_click(cx.listener(|app, _, _, cx| {
                app.set_tab(NavTab::Screenshots);
                cx.notify();
            }))
            .child(self.card_body(Icon::Camera, "GALERIA", "Zrzuty ekranu", body))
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
            players = players.child(div().px_2().py(px(1.0)).rounded(px(6.0)).bg(alpha(0xffffff, 0x10)).text_size(px(10.0)).text_color(rgb(0xd6d0e8)).child(n));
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

    // ----------------------------------------------------------- characters

    fn view_characters(&self) -> Div {
        let anim = self.anim_on();
        let g = self.nav_gen;
        let scenes = [Scene::Dusk, Scene::Aurora, Scene::Meadow];
        let mut row = div().flex().flex_row().gap_5();
        for (k, scene) in scenes.into_iter().enumerate() {
            let idx = k as u64 + 1;
            let group: SharedString = format!("char-{idx}").into();
            let block = |w: f32, h: f32, a: u8| div().w(px(w)).h(px(h)).rounded(px(3.0)).bg(alpha(0x0c0a14, a)).border_1().border_color(alpha(GOLD, 0x40));
            let figure = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.0))
                .child(block(44.0, 44.0, 0xe0))
                .child(div().flex().flex_row().gap(px(3.0)).child(block(16.0, 56.0, 0xc8)).child(block(44.0, 56.0, 0xe0)).child(block(16.0, 56.0, 0xc8)))
                .child(div().flex().flex_row().gap(px(3.0)).child(block(20.0, 56.0, 0xc8)).child(block(20.0, 56.0, 0xc8)));
            let figure = looping(anim, figure, ElementId::NamedInteger("char-bob".into(), idx), 3000 + idx * 400, pulsating_between(0.0, 1.0), 0.5, |el, v| {
                el.mt(px(-6.0 + 12.0 * v))
            });
            let shadow = looping(
                anim,
                div().h(px(10.0)).w(px(110.0)).rounded_full().bg(alpha(0x000000, 0x80)),
                ElementId::NamedInteger("char-shadow".into(), idx),
                3000 + idx * 400,
                pulsating_between(0.0, 1.0),
                0.5,
                |el, v| el.w(px(120.0 - 24.0 * v)).opacity(0.9 - 0.4 * v),
            );
            let card = div()
                .id(ElementId::NamedInteger("char-card".into(), idx))
                .group(group.clone())
                .relative()
                .overflow_hidden()
                .flex_1()
                .h(px(440.0))
                .rounded(px(24.0))
                .bg(glass())
                .border_1()
                .border_color(alpha(0xffffff, 0x14))
                .shadow(drop_shadow())
                .hover(|s| s.border_color(alpha(GOLD, 0x90)).top(px(-6.0)))
                .children(self.scene(scene).map(|p| {
                    img(p)
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(300.0))
                        .object_fit(ObjectFit::Cover)
                        .opacity(0.65)
                        .group_hover(group.clone(), |s| s.opacity(0.95))
                }))
                .child(fill().bg(linear_gradient(180.0, linear_color_stop(alpha(INK, 0x00), 0.25), linear_color_stop(alpha(0x0d0b16, 0xff), 0.7))))
                .child(
                    fill()
                        .p_5()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_between()
                        .child(div().w_full().flex().flex_row().justify_between().child(pill(format!("SLOT 0{idx}"))).child(icon_pill(Icon::Lock, "Wkrótce", GOLD)))
                        .child(div().flex().flex_col().items_center().gap_2().child(figure).child(shadow))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_1()
                                .child(div().text_lg().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(format!("Postać 0{idx}")))
                                .child(div().text_xs().text_color(rgb(MUTED)).child("Pusty slot"))
                                .child(
                                    div()
                                        .mt_3()
                                        .w_full()
                                        .h(px(38.0))
                                        .rounded(px(11.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap_2()
                                        .bg(alpha(0xffffff, 0x08))
                                        .border_1()
                                        .border_color(alpha(0xffffff, 0x14))
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(DIM))
                                        .child(icon(Icon::Lock, 13.0, rgb(DIM)))
                                        .child("Stwórz postać"),
                                ),
                        ),
                );
            row = row.child(reveal(anim, div().flex_1().child(card), g, 1 + idx));
        }
        let info = panel()
            .px_5()
            .py_4()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(icon(Icon::Sparkles, 18.0, rgb(GOLD)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child("Tworzenie postaci będzie w następnej wersji"))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Ustawisz tu imię, historię, wygląd i frakcję postaci.")),
            );
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(page_header(anim, g, "POSTACIE", "Twoje postacie", "Do trzech postaci na jednym koncie."))
            .child(row)
            .child(reveal(anim, info, g, 5))
    }

    // ----------------------------------------------------------------- skin

    fn view_skin(&self, cx: &mut Context<Self>) -> Div {
        let anim = self.anim_on();
        let g = self.nav_gen;
        let is_classic = self.skin_variant == "classic";

        let preview = self.skin_preview.clone().or_else(|| self.account_front.clone());
        let caption = if self.skin_preview.is_some() {
            "Podgląd wybranego pliku"
        } else if self.account_front.is_some() {
            "Twój obecny skin"
        } else {
            "Brak podglądu"
        };

        let figure: AnyElement = match preview {
            Some(path) => looping(
                anim,
                div().child(img(path).w(px(160.0)).h(px(320.0))),
                "skin-bob",
                3400,
                pulsating_between(0.0, 1.0),
                0.5,
                |el, v| el.mt(px(-10.0 + 20.0 * v)),
            ),
            None => div()
                .w(px(160.0))
                .h(px(320.0))
                .rounded(px(18.0))
                .border_1()
                .border_dashed()
                .border_color(alpha(0xffffff, 0x30))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .px_4()
                .child(icon(Icon::Shirt, 30.0, rgb(DIM)))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Wybierz plik PNG, żeby zobaczyć podgląd."))
                .into_any_element(),
        };
        let pedestal_glow = looping(
            anim,
            glow(260.0, GOLD, 90).absolute().left(px(60.0)).bottom(px(-60.0)),
            "pedestal-glow",
            3400,
            pulsating_between(0.0, 1.0),
            0.5,
            |el, v| el.opacity(0.5 + 0.5 * v),
        );
        let ring = looping(
            anim,
            div().h(px(18.0)).w(px(200.0)).rounded_full().border_2().border_color(alpha(GOLD, 0x90)).bg(alpha(0x000000, 0x50)),
            "pedestal-ring",
            3400,
            pulsating_between(0.0, 1.0),
            0.5,
            |el, v| el.w(px(210.0 - 30.0 * v)),
        );

        let stage = div()
            .relative()
            .overflow_hidden()
            .w(px(380.0))
            .h(px(540.0))
            .flex_shrink_0()
            .rounded(px(28.0))
            .bg(linear_gradient(180.0, linear_color_stop(rgb(0x1d1640), 0.0), linear_color_stop(rgb(0x0b0914), 1.0)))
            .border_1()
            .border_color(alpha(0xffffff, 0x18))
            .shadow(drop_shadow())
            .children(self.scene(Scene::Aurora).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover).opacity(0.7)))
            .child(fill().bg(linear_gradient(180.0, linear_color_stop(alpha(INK, 0x00), 0.3), linear_color_stop(alpha(INK, 0xf0), 1.0))))
            .child(pedestal_glow)
            .child(fireflies(anim, 10, 380.0, 540.0, GOLD))
            .child(
                fill()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .py_6()
                    .child(icon_pill(Icon::Camera, caption, GOLD))
                    .child(div().flex().flex_col().items_center().gap_3().child(figure).child(ring))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(if is_classic { "Model: Klasyczny (Steve)" } else { "Model: Smukły (Alex)" })),
            );

        let step = |n: u32, title: &'static str, desc: &'static str, done: bool| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .w(px(30.0))
                        .h(px(30.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if done { gold_gradient() } else { solid(alpha(0xffffff, 0x10)) })
                        .border_1()
                        .border_color(if done { alpha(GOLD, 0xff) } else { alpha(0xffffff, 0x24) })
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(if done { rgb(0x2a1a08) } else { rgb(TEXT) })
                        .child(if done { icon(Icon::Check, 15.0, rgb(0x2a1a08)).into_any_element() } else { n.to_string().into_any_element() }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_base().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(title))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(desc)),
                )
        };

        let has_file = self.skin_path.is_some();
        let dropzone = div()
            .id("btn-choose-skin")
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap_4()
            .p_4()
            .rounded(px(16.0))
            .border_1()
            .border_dashed()
            .border_color(if has_file { alpha(GOLD, 0x90) } else { alpha(0xffffff, 0x30) })
            .bg(if has_file { alpha(GOLD, 0x10) } else { alpha(0xffffff, 0x06) })
            .hover(|s| s.border_color(rgb(GOLD)).bg(alpha(GOLD, 0x14)))
            .active(|s| s.opacity(0.8))
            .on_click(cx.listener(|app, _, _, cx| {
                app.choose_skin(cx);
            }))
            .child(
                div()
                    .w(px(48.0))
                    .h(px(48.0))
                    .rounded(px(14.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(alpha(GOLD, 0x20))
                    .child(icon(if has_file { Icon::FileText } else { Icon::Upload }, 22.0, rgb(GOLD))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(self.skin_info.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("PNG 64 × 64 albo 64 × 32 px, do 2 MB")),
            );

        let controls = card()
            .flex_1()
            .p_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(step(1, "Wybierz plik", "Plik PNG ze skinem.", has_file))
            .child(dropzone)
            .child(div().h(px(1.0)).bg(alpha(0xffffff, 0x0f)))
            .child(step(2, "Wybierz model", "Grube albo cienkie ręce.", has_file))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(chip("btn-variant-classic", "Klasyczny (Steve)", is_classic).on_click(cx.listener(|app, _, _, cx| {
                        app.set_skin_variant("classic");
                        cx.notify();
                    })))
                    .child(chip("btn-variant-slim", "Smukły (Alex)", !is_classic).on_click(cx.listener(|app, _, _, cx| {
                        app.set_skin_variant("slim");
                        cx.notify();
                    }))),
            )
            .child(div().h(px(1.0)).bg(alpha(0xffffff, 0x0f)))
            .child(step(3, "Zapisz na koncie", "Nowy skin będzie widać po ponownym wejściu na serwer.", false))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(primary_button("btn-save-skin", Some(Icon::Upload), "Zapisz skin").on_click(cx.listener(|app, _, _, cx| {
                        app.start_upload_skin();
                        cx.notify();
                    })))
                    .child(div().text_xs().text_color(rgb(DIM)).child("Zmienia skin na koncie Minecraft.")),
            );

        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(page_header(anim, g, "SKIN", "Zmień skin", "Wgraj nowy skin na swoje konto Minecraft."))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_5()
                    .child(reveal_x(anim, stage, g, 1, -30.0))
                    .child(reveal(anim, div().flex_1().flex().child(controls), g, 2)),
            )
    }

    // ---------------------------------------------------------- screenshots

    fn view_screenshots(&self, cx: &mut Context<Self>) -> Div {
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
                    .children(self.scene(Scene::Meadow).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover).opacity(0.3)))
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
            let tile_h = 176.0;
            let gap = 16.0;
            let mut grid = div().w_full().grid().grid_cols(3).gap_4();
            for (i, item) in self.screenshots.iter().take(60).enumerate() {
                let featured = i == 0;
                let group: SharedString = format!("shot-{i}").into();
                let inner: AnyElement = match self.thumb_for(item) {
                    Some(path) => img(path).absolute().size_full().object_fit(ObjectFit::Cover).into_any_element(),
                    None => looping(
                        anim,
                        fill().bg(alpha(0xffffff, 0x14)),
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
                    .h(px(if featured { tile_h * 2.0 + gap } else { tile_h }))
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
                    .child(fill().bg(linear_gradient(0.0, linear_color_stop(alpha(0x08060f, 0x00), 0.5), linear_color_stop(alpha(0x08060f, 0xd8), 1.0))))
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
                    tile = tile.col_span(2).row_span(2).child(div().absolute().top(px(14.0)).left(px(14.0)).child(icon_pill(Icon::Sparkles, "Najnowsze", GOLD)));
                }
                grid = grid.child(tile);
            }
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
            .children(self.scene(Scene::Dusk).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover).opacity(0.6)))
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
                            .child(img(crest()).w(px(56.0)).h(px(62.0)).object_fit(ObjectFit::Contain))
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
                let title = m.title.clone();
                let file_name = m.file_name.clone();
                let desc = m.description.clone();
                let version = m.version.clone();

                let maybe_icon_path = self.mod_icons.get(&m.id).cloned();
                let icon_el = if let Some(path) = maybe_icon_path {
                    div()
                        .w(px(56.0))
                        .h(px(56.0))
                        .rounded(px(14.0))
                        .bg(alpha(0x000000, 0x50))
                        .border_1()
                        .border_color(if is_enabled { alpha(GREEN, 0x70) } else { alpha(ROSE, 0x45) })
                        .overflow_hidden()
                        .flex_shrink_0()
                        .child(img(path).size_full().object_fit(ObjectFit::Cover))
                } else {
                    div()
                        .w(px(56.0))
                        .h(px(56.0))
                        .rounded(px(14.0))
                        .bg(alpha(if is_enabled { GREEN } else { ROSE }, 0x12))
                        .border_1()
                        .border_color(if is_enabled { alpha(GREEN, 0x50) } else { alpha(ROSE, 0x30) })
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(icon(Icon::Sparkles, 24.0, if is_enabled { rgb(GREEN) } else { rgb(MUTED) }))
                };

                let card_bg = if is_enabled {
                    linear_gradient(
                        140.0,
                        linear_color_stop(alpha(0x133822, 0x95), 0.0),
                        linear_color_stop(alpha(0x0e1d16, 0xcc), 1.0),
                    )
                } else {
                    linear_gradient(
                        140.0,
                        linear_color_stop(alpha(0x36151a, 0x80), 0.0),
                        linear_color_stop(alpha(0x181016, 0xc4), 1.0),
                    )
                };

                let card_hover_bg = if is_enabled {
                    linear_gradient(
                        140.0,
                        linear_color_stop(alpha(0x1a4a2e, 0xb0), 0.0),
                        linear_color_stop(alpha(0x12261d, 0xdb), 1.0),
                    )
                } else {
                    linear_gradient(
                        140.0,
                        linear_color_stop(alpha(0x441920, 0x95), 0.0),
                        linear_color_stop(alpha(0x1e131b, 0xd0), 1.0),
                    )
                };

                let card_border = if is_enabled {
                    alpha(GREEN, 0x45)
                } else {
                    alpha(ROSE, 0x2e)
                };

                let card_hover_border = if is_enabled {
                    alpha(GREEN, 0x95)
                } else {
                    alpha(ROSE, 0x75)
                };

                let card_el = div()
                    .id(SharedString::from(toggle_id))
                    .cursor_pointer()
                    .p_5()
                    .rounded(px(18.0))
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_border)
                    .hover(move |s| {
                        s.border_color(card_hover_border)
                            .bg(card_hover_bg)
                    })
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
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_3()
                                    .child(icon_el)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_base()
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(rgb(if is_enabled { TEXT } else { 0xe0dcfa }))
                                                            .child(title),
                                                    )
                                                    .when(!version.is_empty(), |d| d.child(pill(format!("v{}", version)))),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(MUTED))
                                                    .child(format!("Plik: {file_name}")),
                                            ),
                                    ),
                            )
                            .child(switch(anim, Box::leak(sw_id.into_boxed_str()), is_enabled)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(px(19.0))
                            .text_color(rgb(if is_enabled { 0xe8e4fc } else { 0xaaa5c5 }))
                            .child(desc),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(icon_pill(Icon::Check, "Zweryfikowany", GREEN))
                            .child(pill(m.mod_id.clone()))
                            .when(is_enabled, |d| d.child(icon_pill(Icon::Sliders, "Aktywny", GREEN)))
                            .when(!is_enabled, |d| d.child(icon_pill(Icon::Close, "Wyłączony", ROSE))),
                    );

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

    fn scrim(&self) -> Div {
        fill().occlude().flex().items_center().justify_center().bg(alpha(0x05040a, 0xd0))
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
            .children(self.scene(Scene::Dusk).map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Cover)))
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
                    .child("Nie masz Minecrafta premium? Graj nickiem i hasłem →")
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
            .h(px(if self.login_offline { 500.0 } else { 440.0 }))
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
            let empty = value.is_empty();
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(eyebrow(label))
                .child(
                    div()
                        .id(id)
                        .cursor_text()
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
                        .text_color(rgb(if empty { DIM } else { TEXT }))
                        .child(if empty && !focused { placeholder.to_string() } else { value })
                        .when(focused, |el| el.child(div().w(px(2.0)).h(px(18.0)).ml(px(1.0)).bg(rgb(GOLD))))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.offline_focus = Some(which);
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
                app.offline_register = false;
                cx.notify();
            })))
            .child(chip("chip-offline-register", "Nowe konto", register).on_click(cx.listener(|app, _, _, cx| {
                app.offline_register = true;
                cx.notify();
            })));
        let hint = if register {
            "Konto założy się przy pierwszym wejściu do gry. Nick nie może należeć do konta premium ani do innego gracza; za pierwszym razem serwer poprosi też o weryfikację na Discordzie."
        } else {
            "Hasło sprawdzi serwer przy wejściu do gry. Launcher zapamięta konto do wylogowania."
        };
        let mut col = div()
            .flex_1()
            .min_w_0()
            .p_8()
            .flex()
            .flex_col()
            .gap_3()
            .child(eyebrow("KONTO NON-PREMIUM"))
            .child(div().text_size(px(24.0)).line_height(px(30.0)).font_weight(FontWeight::EXTRA_BOLD).text_color(rgb(TEXT)).child("Graj nickiem i hasłem"))
            .child(mode)
            .child(field("offline-name", "NICK", self.offline_name.clone(), focus == Some(crate::ui::OfflineField::Name), crate::ui::OfflineField::Name, "np. Kowboj_Joe"))
            .child(field("offline-password", "HASŁO", masked, focus == Some(crate::ui::OfflineField::Password), crate::ui::OfflineField::Password, "co najmniej 8 znaków"))
            .child(div().text_xs().line_height(px(17.0)).text_color(rgb(MUTED)).child(hint));
        if let Some(err) = &self.offline_error {
            col = col.child(div().text_xs().text_color(rgb(ROSE)).child(err.clone()));
        }
        col.child(div().flex_1()).child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(
                    primary_button("btn-offline-submit", Some(Icon::Play), if register { "Załóż i graj" } else { "Zaloguj" })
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

    fn view_lightbox(&self, idx: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let anim = self.anim_on();
        let item = self.screenshots.get(idx)?;
        let total = self.screenshots.len();
        let path = item.path.clone();
        let open_target = item.path.clone();

        let image = once(
            anim,
            div().size_full().overflow_hidden().rounded(px(18.0)).shadow(drop_shadow()).child(img(path).size_full().object_fit(ObjectFit::Contain)),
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
                Some(t) => img(t).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                None => div().size_full().bg(alpha(0xffffff, 0x10)).into_any_element(),
            };
            strip = strip.child(
                div()
                    .id(ElementId::NamedInteger("film".into(), i as u64))
                    .cursor_pointer()
                    .overflow_hidden()
                    .w(px(84.0))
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
            .bg(alpha(0x05040a, 0xf0))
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
            .child(div().flex_1().pt(px(5.0)).text_sm().line_height(px(20.0)).text_color(rgb(0xf3eefc)).child(notice.to_string()))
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
        let logo = img(crest()).flex_shrink_0().w(px(96.0)).h(px(106.0)).object_fit(ObjectFit::Contain);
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
            .child(glow(520.0, VIOLET, 70).absolute().left(relative(0.5)).top(relative(0.5)).ml(px(-260.0)).mt(px(-300.0)))
            .child(logo.with_animation("splash-logo", Animation::new(std::time::Duration::from_millis(900)), |el, t| {
                let e = ease_out_back(t);
                el.opacity(t).w(px(96.0 * e)).h(px(106.0 * e))
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(div().text_size(px(30.0)).font_weight(FontWeight::BLACK).text_color(rgb(TEXT)).child("ZAKOLAND"))
                    .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(rgb(GOLD)).child("MINECRAFT ROLEPLAY · SEZON 1")),
            )
            .child(bar_track);
        splash
            .with_animation("splash", Animation::new(std::time::Duration::from_millis(2000)), |el, t| {
                let out = window_t(t, 0.78, 1.0);
                el.opacity(1.0 - ease_out_cubic(out))
            })
            .into_any_element()
    }
}

fn page_header(anim: bool, g: u64, eyebrow_text: &'static str, title: &'static str, sub: &str) -> AnyElement {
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
                let inner = match other {
                    NavTab::Characters => self.view_characters(),
                    NavTab::Skin => self.view_skin(cx),
                    NavTab::Screenshots => self.view_screenshots(cx),
                    NavTab::Mods => self.view_custom_mods(cx),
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
            .on_key_down(cx.listener(|app, ev: &KeyDownEvent, _, cx| {
                if app.offline_key(&ev.keystroke, cx) {
                    cx.notify();
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        if app.lightbox.is_some() {
                            app.lightbox = None;
                        } else if app.logs_modal_open {
                            app.logs_modal_open = false;
                        } else if app.custom_mod_modal_open {
                            app.custom_mod_modal_open = false;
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
        root = root.child(self.view_topbar(cx)).child(content);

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
        if self.login_modal_open {
            root = root.child(self.view_login_modal(cx));
        } else if self.logs_modal_open {
            root = root.child(self.view_logs_modal(cx));
        } else if self.custom_mod_modal_open {
            root = root.child(self.view_custom_mod_modal(cx));
        }
        if self.splash_until.is_some() && anim {
            root = root.child(self.view_splash());
        }
        root
    }
}
