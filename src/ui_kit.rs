//! Shared look & feel: palette, motion helpers, icons and small building blocks.

use crate::assets::Icon;
use gpui::prelude::*;
use gpui::*;
use std::time::Duration;

// ---------------------------------------------------------------- palette

pub const INK: u32 = 0x100d0b;
pub const GOLD: u32 = 0xf3bd70;
pub const GOLD_HI: u32 = 0xffe2a3;
pub const GOLD_DEEP: u32 = 0xe08a3c;
pub const VIOLET: u32 = 0x8b5cf6;
pub const TEAL: u32 = 0x5ef2c4;
pub const TEXT: u32 = 0xfff5e4;
pub const MUTED: u32 = 0xc0b3a5;
pub const DIM: u32 = 0xa59486;
pub const GREEN: u32 = 0x5ee08a;
pub const AMBER: u32 = 0xf0a65e;
pub const ROSE: u32 = 0xf38ba0;
pub const DISCORD_BLURPLE: u32 = 0x5865f2;
// Kolory z press kitu (zakoland.pl/media).
pub const SUNSET: u32 = 0xe85b11;
pub const BLOOD: u32 = 0x7d0f0e;
pub const CHOCOLATE: u32 = 0x301300;

pub fn alpha(color: u32, a: u8) -> Rgba {
    rgba((color << 8) | a as u32)
}

pub fn solid(color: Rgba) -> Background {
    linear_gradient(0.0, linear_color_stop(color, 0.0), linear_color_stop(color, 1.0))
}

pub fn gold_gradient() -> Background {
    linear_gradient(100.0, linear_color_stop(rgb(GOLD_HI), 0.0), linear_color_stop(rgb(GOLD_DEEP), 1.0))
}

pub fn violet_gradient() -> Background {
    linear_gradient(135.0, linear_color_stop(rgb(0x9f7bff), 0.0), linear_color_stop(rgb(0x4a2aa0), 1.0))
}

pub fn glass() -> Background {
    linear_gradient(160.0, linear_color_stop(alpha(0x30251e, 0xf2), 0.0), linear_color_stop(alpha(0x151210, 0xf7), 1.0))
}

pub fn glow_shadow(color: u32, a: u8, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: Hsla::from(alpha(color, a)),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
    }]
}

pub fn drop_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: Hsla::from(alpha(0x000000, 0x80)),
        offset: point(px(0.0), px(18.0)),
        blur_radius: px(40.0),
        spread_radius: px(-8.0),
    }]
}

pub fn fill() -> Div {
    div().absolute().top_0().left_0().size_full()
}

// ------------------------------------------------------------------ motion

pub fn ease_out_back(t: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// Remaps a global `t` into a local 0..1 window `[from, to]`.
pub fn window_t(t: f32, from: f32, to: f32) -> f32 {
    ((t - from) / (to - from)).clamp(0.0, 1.0)
}

/// Plays `f(el, t)` once. When animations are disabled, jumps to the end state.
pub fn once<E>(on: bool, el: E, id: impl Into<ElementId>, ms: u64, f: impl Fn(E, f32) -> E + 'static) -> AnyElement
where
    E: IntoElement + 'static,
{
    if on {
        el.with_animation(id, Animation::new(Duration::from_millis(ms)), f).into_any_element()
    } else {
        f(el, 1.0).into_any_element()
    }
}

/// Loops `f(el, v)` where `v` follows `easing`. When disabled, renders at `rest`.
pub fn looping<E>(
    on: bool,
    el: E,
    id: impl Into<ElementId>,
    ms: u64,
    easing: impl Fn(f32) -> f32 + 'static,
    rest: f32,
    f: impl Fn(E, f32) -> E + 'static,
) -> AnyElement
where
    E: IntoElement + 'static,
{
    if on {
        el.with_animation(id, Animation::new(Duration::from_millis(ms)).repeat().with_easing(easing), f)
            .into_any_element()
    } else {
        f(el, rest).into_any_element()
    }
}

/// Staggered entrance: element `index` of page generation `gen` fades, rises and un-blurs in.
pub fn reveal<E: Styled + IntoElement + 'static>(on: bool, el: E, generation: u64, index: u64) -> AnyElement {
    let delay = index as f32 * 80.0;
    let total = 520.0 + delay;
    once(on, el, ElementId::NamedInteger("reveal".into(), generation * 64 + index), total as u64, move |el, t| {
        let local = ease_out_cubic(((t * total - delay) / 520.0).clamp(0.0, 1.0));
        el.opacity(local).mt(px((1.0 - local) * 26.0))
    })
}

/// Same as `reveal` but slides in from the side.
pub fn reveal_x<E: Styled + IntoElement + 'static>(on: bool, el: E, generation: u64, index: u64, from: f32) -> AnyElement {
    let delay = index as f32 * 80.0;
    let total = 560.0 + delay;
    once(on, el, ElementId::NamedInteger("reveal-x".into(), generation * 64 + index), total as u64, move |el, t| {
        let local = ease_out_cubic(((t * total - delay) / 560.0).clamp(0.0, 1.0));
        el.opacity(local).ml(px((1.0 - local) * from))
    })
}

// ------------------------------------------------------------- atmosphere

/// Soft radial glow faked with stacked translucent circles.
pub fn glow(d: f32, color: u32, peak: u8) -> Div {
    const RINGS: usize = 12;
    let mut el = div().w(px(d)).h(px(d));
    for i in 0..RINGS {
        let s = d * (1.0 - i as f32 / RINGS as f32);
        el = el.child(
            div()
                .absolute()
                .left(px((d - s) / 2.0))
                .top(px((d - s) / 2.0))
                .w(px(s))
                .h(px(s))
                .rounded_full()
                .bg(alpha(color, (peak as usize / RINGS).max(1) as u8)),
        );
    }
    el
}

#[allow(clippy::too_many_arguments)]
pub fn orb(on: bool, id: &'static str, d: f32, color: u32, peak: u8, x: f32, y: f32, dx: f32, dy: f32, secs: u64) -> AnyElement {
    let el = glow(d, color, peak).absolute().left(px(x)).top(px(y));
    looping(on, el, id, secs * 1000, |t| t, 0.0, move |el, t| {
        let a = t * std::f32::consts::TAU;
        el.left(px(x + a.sin() * dx)).top(px(y + a.cos() * dy))
    })
}

/// A rising, swaying firefly / ember.
pub fn mote(on: bool, i: u64, x: f32, height: f32, size: f32, secs: u64, color: u32) -> AnyElement {
    let el = div()
        .absolute()
        .left(px(x))
        .top(px(height))
        .w(px(size))
        .h(px(size))
        .rounded(px(1.0))
        .bg(alpha(color, 230))
        .shadow(glow_shadow(color, 0xb0, size * 3.0));
    looping(on, el, ElementId::NamedInteger("mote".into(), i), secs * 1000, |t| t, 0.35, move |el, t| {
        let phase = (t + i as f32 * 0.137).fract();
        let sway = (phase * std::f32::consts::TAU * 2.0 + i as f32).sin() * 14.0;
        el.top(px(height * (1.02 - phase * 1.05)))
            .left(px(x + sway))
            .opacity((phase * std::f32::consts::PI).sin().max(0.0) * 0.95)
    })
}

/// Field of fireflies covering an area.
pub fn fireflies(on: bool, count: u64, width: f32, height: f32, color: u32) -> Div {
    let mut layer = fill();
    for i in 0..count {
        let x = 20.0 + ((i as f32 * 97.31) % (width - 40.0).max(1.0));
        let size = 2.0 + (i % 3) as f32;
        layer = layer.child(mote(on, i, x, height, size, 9 + (i % 7), if i % 4 == 0 { TEAL } else { color }));
    }
    layer
}

// ------------------------------------------------------------- components

pub fn icon(i: Icon, size: f32, color: impl Into<Hsla>) -> Svg {
    svg().path(i.path()).w(px(size)).h(px(size)).flex_shrink_0().text_color(color)
}

fn button_base(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .h(px(38.0))
        .px_4()
        .rounded(px(11.0))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
}

pub fn ghost_button(id: impl Into<ElementId>, ic: Option<Icon>, label: impl Into<SharedString>) -> Stateful<Div> {
    let mut b = button_base(id)
        .bg(alpha(0xffffff, 0x10))
        .border_1()
        .border_color(alpha(0xffffff, 0x1c))
        .hover(|s| s.bg(alpha(0xffffff, 0x1f)).border_color(alpha(GOLD, 0x80)))
        .active(|s| s.opacity(0.7))
        .text_color(rgb(0xece8f8));
    if let Some(i) = ic {
        b = b.child(icon(i, 15.0, rgb(0xd9d4ec)));
    }
    b.child(label.into())
}

pub fn primary_button(id: impl Into<ElementId>, ic: Option<Icon>, label: impl Into<SharedString>) -> Stateful<Div> {
    let mut b = button_base(id)
        .bg(gold_gradient())
        .shadow(glow_shadow(GOLD, 0x50, 18.0))
        .hover(|s| s.shadow(glow_shadow(GOLD, 0x90, 26.0)))
        .active(|s| s.opacity(0.8))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(0x2a1a08));
    if let Some(i) = ic {
        b = b.child(icon(i, 15.0, rgb(0x2a1a08)));
    }
    b.child(label.into())
}

pub fn danger_button(id: impl Into<ElementId>, ic: Option<Icon>, label: impl Into<SharedString>) -> Stateful<Div> {
    let mut b = button_base(id)
        .bg(alpha(ROSE, 0x1a))
        .border_1()
        .border_color(alpha(ROSE, 0x40))
        .hover(|s| s.bg(alpha(ROSE, 0x2c)).border_color(alpha(ROSE, 0x80)))
        .active(|s| s.opacity(0.7))
        .text_color(rgb(0xffd3dc));
    if let Some(i) = ic {
        b = b.child(icon(i, 15.0, rgb(0xffd3dc)));
    }
    b.child(label.into())
}

/// Round icon-only button.
pub fn icon_button(id: impl Into<ElementId>, ic: Icon, d: f32) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .w(px(d))
        .h(px(d))
        .flex_shrink_0()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(alpha(0xffffff, 0x12))
        .border_1()
        .border_color(alpha(0xffffff, 0x22))
        .hover(|s| s.bg(alpha(GOLD, 0x30)).border_color(rgb(GOLD)))
        .active(|s| s.opacity(0.7))
        .child(icon(ic, d * 0.42, rgb(TEXT)))
}

pub fn panel() -> Div {
    div()
        .rounded(px(15.0))
        .bg(glass())
        .border_1()
        .border_color(alpha(0xffffff, 0x14))
        .shadow(drop_shadow())
}

pub fn card() -> Div {
    panel().p_5()
}

/// Eyebrow label: small uppercase-ish caption with a gold tick.
pub fn eyebrow(text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(div().w(px(14.0)).h(px(2.0)).rounded_full().bg(gold_gradient()))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(GOLD))
                .child(text.into()),
        )
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(34.0))
        .line_height(px(40.0))
        .font_weight(FontWeight::EXTRA_BOLD)
        .text_color(rgb(TEXT))
        .child(text.into())
}

pub fn subtitle(text: impl Into<SharedString>) -> Div {
    div().text_sm().line_height(px(20.0)).text_color(rgb(MUTED)).child(text.into())
}

pub fn section_title(ic: Icon, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(9.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(alpha(GOLD, 0x1c))
                .border_1()
                .border_color(alpha(GOLD, 0x30))
                .child(icon(ic, 15.0, rgb(GOLD))),
        )
        .child(div().text_base().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(text.into()))
}

/// Segmented option chip (selected / not selected).
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .px_4()
        .h(px(36.0))
        .flex()
        .items_center()
        .rounded(px(10.0))
        .border_1()
        .border_color(if selected { alpha(GOLD, 0xc0) } else { alpha(0xffffff, 0x18) })
        .bg(if selected { alpha(GOLD, 0x22) } else { alpha(0xffffff, 0x0a) })
        .hover(|s| s.bg(alpha(0xffffff, 0x1a)))
        .active(|s| s.opacity(0.7))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .text_color(if selected { rgb(GOLD) } else { rgb(0xc9c5dc) })
        .child(label.into())
}

/// Animated on/off switch.
pub fn switch(animate: bool, id: &'static str, on: bool) -> AnyElement {
    let track_w = 48.0;
    let knob = 20.0;
    let travel = track_w - knob - 8.0;
    let knob_el = div()
        .absolute()
        .top(px(4.0))
        .left(px(if on { 4.0 + travel } else { 4.0 }))
        .w(px(knob))
        .h(px(knob))
        .rounded_full()
        .bg(rgb(if on { 0x2a1a08 } else { 0xcfcce0 }))
        .shadow(drop_shadow());
    let knob_el = once(animate, knob_el, ElementId::NamedInteger(id.into(), on as u64), 320, move |el, t| {
        let e = ease_out_back(t);
        let pos = if on { e } else { 1.0 - e };
        el.left(px(4.0 + travel * pos))
    });
    div()
        .relative()
        .flex_shrink_0()
        .w(px(track_w))
        .h(px(28.0))
        .rounded_full()
        .bg(if on { gold_gradient() } else { solid(alpha(0xffffff, 0x1c)) })
        .when(on, |d| d.shadow(glow_shadow(GOLD, 0x40, 14.0)))
        .child(knob_el)
        .into_any_element()
}

pub fn pill(text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .px_3()
        .h(px(26.0))
        .rounded_full()
        .bg(alpha(0x0a0812, 0xa0))
        .border_1()
        .border_color(alpha(0xffffff, 0x22))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xf0dcae))
        .whitespace_nowrap()
        .child(text.into())
}

pub fn icon_pill(ic: Icon, text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px_3()
        .h(px(28.0))
        .rounded_full()
        .bg(alpha(0x18120d, 0xb8))
        .border_1()
        .border_color(alpha(0xffffff, 0x22))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xf0e6cf))
        .whitespace_nowrap()
        .child(icon(ic, 12.0, rgb(color)))
        .child(text.into())
}

/// Pulsing live dot.
pub fn live_dot(on: bool, id: impl Into<ElementId>, color: u32) -> AnyElement {
    let core = div().w(px(8.0)).h(px(8.0)).rounded_full().bg(rgb(color));
    let halo = looping(
        on,
        div().absolute().w(px(8.0)).h(px(8.0)).rounded_full().bg(alpha(color, 0x90)),
        id,
        1800,
        |t| t,
        0.0,
        |el, t| {
            let s = 8.0 + 12.0 * t;
            el.w(px(s)).h(px(s)).left(px(4.0 - s / 2.0)).top(px(4.0 - s / 2.0)).opacity(1.0 - t)
        },
    );
    div().relative().w(px(8.0)).h(px(8.0)).flex_shrink_0().child(halo).child(core).into_any_element()
}
