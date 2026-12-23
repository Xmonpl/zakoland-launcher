//! The website's shop inside the launcher. Orders are made by the site (through the Zakoland API, which checks
//! the Minecraft account); the payment gateway's page opens in its own window ([`crate::payment`]).
use crate::assets::Icon;
use crate::community::authorization;
use crate::microsoft::MinecraftProfile;
use crate::net::api_agent;
use crate::payment::{Page, open};
use crate::ui::{UiEvent, WEBSITE, ZakolandApp, open_url};
use crate::ui_kit::*;
use anyhow::{Context as _, Result};
use gpui::prelude::*;
use gpui::*;
use serde::{Deserialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Product {
    id: i64,
    name: String,
    #[serde(default)]
    description: Option<String>,
    kind: String,
    amount: u32,
    days: Option<u32>,
    price_grosze: u32,
    max_steps: u32,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gateway {
    id: String,
    label: String,
    methods: String,
    min_grosze: u32,
}

#[derive(Deserialize)]
struct Order {
    id: String,
    product: String,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shop {
    enabled: bool,
    open: bool,
    products: Vec<Product>,
    gateways: Vec<Gateway>,
    suggested_codes: Vec<String>,
    orders: Vec<Order>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    code: String,
    discount_grosze: u32,
    price_grosze: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkout {
    order_id: String,
    redirect_url: String,
}

pub enum ShopEvent {
    /// Profile id and its shop.
    Loaded(String, Result<Shop, String>),
    /// The purchase it belongs to; None = no suggested code fits.
    Quoted(u64, Result<Option<Quote>, String>),
    Ordered(u64, Result<Checkout, String>),
}

/// The open purchase dialog.
struct Purchase {
    /// Changes with every change of the offer, so a late answer to an old one is dropped.
    seq: u64,
    product: Product,
    steps: u32,
    code: String,
    code_focused: bool,
    quote: Option<Quote>,
    /// The code comes from the creator the player chose, not from the player.
    suggested: bool,
    consent: bool,
    busy: bool,
    /// The order is being made, so the offer must not change any more.
    paying: bool,
    error: Option<String>,
}

#[derive(Default)]
pub struct ShopState {
    view: Option<Result<Shop, String>>,
    purchase: Option<Purchase>,
    /// Amount chosen with the slider, by product id.
    steps: HashMap<i64, u32>,
    seq: u64,
    /// When to ask for the suggested code: a moment after the slider stops.
    quote_at: Option<Instant>,
    /// Order being paid for and until when to ask about it.
    waiting: Option<(String, Instant)>,
}

fn pln(grosze: u32) -> String {
    format!("{},{:02} zł", grosze / 100, grosze % 100)
}

fn plural(n: u32, one: &'static str, few: &'static str, many: &'static str) -> &'static str {
    match (n, n % 10, n % 100) {
        (1, _, _) => one,
        (_, 2..=4, h) if !(12..=14).contains(&h) => few,
        _ => many,
    }
}

/// Same wording as `productGives` on the website.
fn gives(p: &Product, steps: u32) -> String {
    let n = p.amount * steps;
    let points = plural(n, "punkt", "punkty", "punktów");
    match (p.kind.as_str(), p.days) {
        ("ranga", Some(days)) => format!("Ranga na {days} {}", plural(days, "dzień", "dni", "dni")),
        ("ranga", None) => "Ranga na stałe".into(),
        ("exp", _) => format!("{n} {points} EXP na konto"),
        // zakoland-proxy: 5 queue points per second, so a minute of waiting is 300 points
        ("kolejka", _) if n >= 300 => format!("{n} {points} priorytetu na stałe. Zaczynasz kolejkę, jakbyś czekał już {} min", n / 300),
        ("kolejka", _) => format!("{n} {points} priorytetu na stałe"),
        _ => format!("{n} {points} priorytetu na najbliższe wejście"),
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "ranga" => "RANGA",
        "exp" => "PUNKTY EXP",
        "kolejka" => "PRIORYTET W KOLEJCE",
        _ => "BILET NA WEJŚCIE",
    }
}

/// The website's product renders (`frontier/store` there).
fn render_of(kind: &str) -> Arc<Image> {
    static RENDERS: OnceLock<[Arc<Image>; 4]> = OnceLock::new();
    let renders = RENDERS.get_or_init(|| {
        [
            &include_bytes!("../assets/store/exp.webp")[..],
            include_bytes!("../assets/store/kolejka.webp"),
            include_bytes!("../assets/store/ranga.webp"),
            include_bytes!("../assets/store/bilet.webp"),
        ]
        .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Webp, bytes.to_vec())))
    });
    renders[match kind {
        "exp" => 0,
        "kolejka" => 1,
        "ranga" => 2,
        _ => 3,
    }]
    .clone()
}

fn call<T: DeserializeOwned>(api: &str, profile: &MinecraftProfile, path: &str, order: serde_json::Value) -> Result<T, String> {
    let auth = authorization(profile);
    // the API waits up to 25 s for the site and the payment gateway
    let agent = api_agent(35);
    crate::shield::send(|| {
        agent
            .post(&format!("{api}/api/v1/shop{path}"))
            .set("Authorization", &auth)
            .send_json(serde_json::json!({"name": profile.name, "order": order}))
    })
    .map_err(|e| crate::custom_mods::api_error(e, "Sklep chwilowo nie odpowiada. Spróbuj ponownie później."))
    .and_then(|r| r.into_json().context("Sklep odpowiedział w nieznany sposób. Zaktualizuj launcher."))
    .map_err(|e| e.to_string())
}

impl Purchase {
    fn price(&self) -> u32 {
        self.quote.as_ref().map_or(self.product.price_grosze * self.steps, |q| q.price_grosze)
    }

    fn unapplied_code(&self) -> bool {
        self.quote.is_none() && !self.code.is_empty()
    }
}

impl ZakolandApp {
    fn shop_call(&self, work: impl FnOnce(&str, &MinecraftProfile) -> ShopEvent + Send + 'static) {
        let Some(profile) = self.account.profile.clone() else { return };
        let api = crate::custom_mods::extract_api_base(&self.services.manifest_url);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(UiEvent::Shop(work(&api, &profile)));
        });
    }

    pub fn load_shop(&self) {
        self.shop_call(|api, profile| ShopEvent::Loaded(profile.id.clone(), call(api, profile, "", serde_json::Value::Null)));
    }

    /// Asks about the order being paid for (every 5 s from the tick loop).
    pub fn poll_order(&mut self) {
        match &self.shop.waiting {
            Some((_, until)) if Instant::now() < *until => self.load_shop(),
            _ => self.shop.waiting = None,
        }
    }

    pub fn on_shop_event(&mut self, event: ShopEvent, cx: &mut Context<Self>) {
        match event {
            ShopEvent::Loaded(id, view) => {
                if self.account.profile.as_ref().is_none_or(|p| p.id != id) {
                    return;
                }
                if let (Ok(shop), Some((waiting, _))) = (&view, &self.shop.waiting) {
                    if let Some(order) = shop.orders.iter().find(|o| &o.id == waiting) {
                        let notice = match order.status.as_str() {
                            "nowe" | "oczekuje" => None,
                            "oplacone" | "wydane" => Some(format!("Opłacone, dziękujemy! {} trafi zaraz na Twoje konto w grze.", order.product)),
                            "nieudane" => Some("Płatność się nie udała. Pieniądze nie zostały pobrane.".to_string()),
                            "wygasle" => Some("Płatność wygasła. Możesz złożyć zamówienie od nowa.".to_string()),
                            _ => Some("Płatność wymaga wyjaśnienia. Administracja sprawdzi zamówienie.".to_string()),
                        };
                        if notice.is_some() {
                            self.notice_text = notice;
                            self.shop.waiting = None;
                        }
                    }
                }
                // a failed refresh while waiting for the payment keeps the shelf on screen
                if view.is_ok() || !matches!(self.shop.view, Some(Ok(_))) {
                    self.shop.view = Some(view);
                }
            }
            ShopEvent::Quoted(seq, result) => {
                let Some(buy) = self.shop.purchase.as_mut().filter(|p| p.seq == seq) else { return };
                buy.busy = false;
                match result {
                    Ok(Some(quote)) => {
                        buy.code = quote.code.clone();
                        buy.quote = Some(quote);
                    }
                    Ok(None) => buy.suggested = false,
                    Err(e) => buy.error = Some(e),
                }
            }
            ShopEvent::Ordered(seq, result) => match result {
                // the order exists even if the dialog was closed meanwhile, so its payment opens anyway
                Ok(checkout) => {
                    self.shop.purchase = None;
                    self.shop.waiting = Some((checkout.order_id, Instant::now() + Duration::from_secs(1800)));
                    open(Page::Payment, &checkout.redirect_url, &self.base, cx);
                }
                Err(e) => {
                    if let Some(buy) = self.shop.purchase.as_mut().filter(|p| p.seq == seq) {
                        buy.busy = false;
                        buy.paying = false;
                        buy.error = Some(e);
                    }
                }
            },
        }
    }

    fn steps_of(&self, product: &Product) -> u32 {
        self.shop.steps.get(&product.id).map_or(1, |n| (*n).clamp(1, product.max_steps.max(1)))
    }

    fn set_steps(&mut self, product: i64, steps: u32) {
        if let Some(buy) = &mut self.shop.purchase {
            if buy.paying || buy.steps == steps {
                return;
            }
            buy.steps = steps;
            self.offer_changed();
        }
        self.shop.steps.insert(product, steps);
    }

    fn start_purchase(&mut self, product: Product) {
        self.shop.purchase = Some(Purchase {
            seq: 0,
            steps: self.steps_of(&product),
            product,
            code: String::new(),
            code_focused: false,
            quote: None,
            suggested: true,
            consent: false,
            busy: false,
            paying: false,
            error: None,
        });
        self.offer_changed();
    }

    /// A new amount or code: the old price no longer holds and the consent has to be given again.
    fn offer_changed(&mut self) {
        self.shop.seq += 1;
        self.shop.quote_at = None;
        let suggests = !self.suggested_codes().is_empty();
        let Some(buy) = &mut self.shop.purchase else { return };
        buy.seq = self.shop.seq;
        buy.quote = None;
        buy.consent = false;
        buy.busy = false;
        buy.error = None;
        if buy.suggested {
            buy.code.clear();
            if suggests {
                buy.busy = true;
                self.shop.quote_at = Some(Instant::now() + Duration::from_millis(250));
            }
        }
    }

    fn suggested_codes(&self) -> &[String] {
        match &self.shop.view {
            Some(Ok(shop)) => &shop.suggested_codes,
            _ => &[],
        }
    }

    /// From the tick loop, so that dragging the slider asks once and not on every step.
    pub fn quote_when_still(&mut self) {
        if self.shop.quote_at.is_some_and(|at| Instant::now() >= at) {
            self.shop.quote_at = None;
            self.request_quote(self.suggested_codes().to_vec(), true);
        }
    }

    /// The first code that fits the offer. `quiet`: codes suggested by us fail without a message.
    fn request_quote(&mut self, codes: Vec<String>, quiet: bool) {
        let Some(buy) = &mut self.shop.purchase else { return };
        buy.busy = true;
        let (seq, id, steps) = (buy.seq, buy.product.id, buy.steps);
        self.shop_call(move |api, profile| {
            let mut result = Ok(None);
            for code in codes {
                let order = serde_json::json!({"productId": id, "quantity": steps, "discountCode": code});
                match call::<Quote>(api, profile, "/quote", order) {
                    Ok(quote) => return ShopEvent::Quoted(seq, Ok(Some(quote))),
                    Err(e) if !quiet => result = Err(e),
                    Err(_) => {}
                }
            }
            ShopEvent::Quoted(seq, result)
        });
    }

    fn apply_code(&mut self) {
        if let Some(code) = self.shop.purchase.as_ref().filter(|p| p.unapplied_code() && !p.busy).map(|p| p.code.clone()) {
            self.offer_changed();
            self.request_quote(vec![code], false);
        }
    }

    fn pay(&mut self, gateway: &str) {
        let Some(buy) = self.shop.purchase.as_mut().filter(|p| p.consent && !p.busy && !p.unapplied_code()) else { return };
        buy.busy = true;
        buy.paying = true;
        buy.error = None;
        let seq = buy.seq;
        let order = serde_json::json!({
            "productId": buy.product.id, "quantity": buy.steps, "gateway": gateway, "consent": true,
            "discountCode": buy.quote.as_ref().map(|q| &q.code), "expectedPriceGrosze": buy.price(),
        });
        self.shop_call(move |api, profile| ShopEvent::Ordered(seq, call(api, profile, "/orders", order)));
    }

    /// Typing in the discount code field and Escape; true = the key was used here.
    pub fn shop_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(buy) = &mut self.shop.purchase else { return false };
        if ks.key == "escape" {
            self.shop.purchase = None;
            return true;
        }
        if !buy.code_focused || buy.busy || buy.quote.is_some() {
            return false;
        }
        let command = ks.modifiers.platform || ks.modifiers.control;
        let typed = match ks.key.as_str() {
            "enter" => {
                self.apply_code();
                return true;
            }
            "backspace" => {
                buy.code.pop();
                String::new()
            }
            "v" if command => cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default(),
            _ if command => return false,
            _ => ks.key_char.clone().unwrap_or_default(),
        };
        buy.code.extend(typed.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).map(|c| c.to_ascii_uppercase()));
        buy.code.truncate(32);
        buy.suggested = false;
        buy.error = None;
        true
    }

    /// Steps instead of one track, like the player's volume: a step knows its amount, a track would have to measure itself.
    fn amount_slider(&self, product: &Product, steps: u32, cx: &mut Context<Self>) -> Div {
        let (id, max) = (product.id, product.max_steps);
        let at = (steps - 1) as f32 / (max - 1).max(1) as f32;
        let track = || div().absolute().left_0().top(px(12.)).h(px(6.)).rounded_full();
        div().relative().w_full().h(px(30.)).cursor_pointer()
            .child(track().w_full().bg(alpha(0xffffff, 0x22)))
            .child(track().w(relative(at)).bg(gold_gradient()))
            .child(div().absolute().left(relative(at)).top(px(6.)).ml(px(-18. * at)).size(px(18.)).rounded_full()
                .bg(rgb(GOLD_HI)).border_2().border_color(rgb(INK)))
            .child(div().absolute().size_full().flex().children((1..=max).map(|n| {
                div().flex_1().h_full()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |app, _, _, cx| {
                        app.set_steps(id, n);
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(move |app, e: &MouseMoveEvent, _, cx| {
                        if e.dragging() {
                            app.set_steps(id, n);
                            cx.notify();
                        }
                    }))
            })))
    }

    fn toggle_consent(&mut self, cx: &mut Context<Self>) {
        if let Some(buy) = self.shop.purchase.as_mut().filter(|b| !b.busy) {
            buy.consent = !buy.consent;
        }
        cx.notify();
    }

    fn open_terms(&self, cx: &mut Context<Self>) {
        open(Page::Terms, &format!("{WEBSITE}/regulamin-sklepu"), &self.base, cx);
    }

    pub fn view_shop(&self, cx: &mut Context<Self>) -> Div {
        let header = div().flex().items_end().justify_between().gap_6()
            .child(crate::ui_views::page_header(
                self.anim_on(), self.nav_gen, "SKLEP KOLONIALNY", "Sklep",
                "Każdy zakup wspiera utrzymanie i rozwój Zakolandu.",
            ))
            .children(self.exp_label().map(|exp| icon_pill(Icon::Sparkles, format!("Masz {exp}"), GOLD)));
        let page = div().flex().flex_col().gap_5().child(header);
        let message = |text: &str| panel().p_6().text_color(rgb(MUTED)).child(text.to_string());
        if self.account.profile.is_none() {
            return page.child(message("Zaloguj się, żeby kupować. Zakupy trafiają na Twoje konto w grze."));
        }
        let shop = match &self.shop.view {
            None => return page.child(message("Otwieramy sklep…")),
            Some(Err(error)) => {
                return page.child(message(error).flex().flex_col().items_start().gap_4().child(
                    div().flex().gap_3()
                        .child(primary_button("shop-retry", Some(Icon::Refresh), "Spróbuj ponownie").on_click(cx.listener(|app, _, _, cx| {
                            app.shop.view = None;
                            app.load_shop();
                            cx.notify();
                        })))
                        .child(ghost_button("shop-account", Some(Icon::External), "Konto i Minecraft")
                            .on_click(|_, _, _| open_url(&format!("{WEBSITE}/panel/konto")))),
                ));
            }
            Some(Ok(shop)) => shop,
        };
        if !shop.enabled || !shop.open {
            return page.child(message("Sklep jest chwilowo zamknięty. Zajrzyj później."));
        }
        if shop.products.is_empty() {
            return page.child(message("Na razie nic tu nie ma. Produkty pojawią się wkrótce."));
        }
        let mut grid = div().grid().grid_cols(3).gap_4();
        for (i, product) in shop.products.iter().enumerate() {
            let chosen = product.clone();
            let steps = self.steps_of(product);
            let shelf = div().h(px(170.)).pt_3().flex().items_center().justify_center().rounded_t(px(14.))
                .bg(linear_gradient(180., linear_color_stop(alpha(GOLD, 0x04), 0.), linear_color_stop(alpha(GOLD, 0x38), 1.)))
                .child(img(render_of(&product.kind)).w(px(205.)).h(px(150.)).object_fit(ObjectFit::Contain));
            grid = grid.child(panel().min_w_0().flex().flex_col().child(shelf).child(div().flex_1().p_5().flex().flex_col().gap_3()
                .child(eyebrow(kind_label(&product.kind)))
                .child(div().w_full().text_xl().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(product.name.clone()))
                .children(product.description.clone().filter(|d| !d.is_empty())
                    .map(|d| div().w_full().text_sm().line_height(px(20.)).text_color(rgb(MUTED)).child(d)))
                .child(div().w_full().text_sm().line_height(px(20.)).text_color(rgb(GOLD_HI)).child(gives(product, steps)))
                .child(div().flex_1())
                .when(product.max_steps > 1, |card| card.child(self.amount_slider(product, steps, cx)))
                .child(div().flex().items_center().justify_between()
                    .child(div().text_lg().font_weight(FontWeight::BOLD).child(pln(product.price_grosze * steps)))
                    .child(primary_button(("shop-buy", i), Some(Icon::Cart), "Kup").on_click(cx.listener(move |app, _, _, cx| {
                        app.start_purchase(chosen.clone());
                        cx.notify();
                    }))))));
        }
        page.children(self.shop.waiting.is_some().then(|| message("Czekamy na potwierdzenie płatności. To zwykle trwa kilka sekund od zapłaty.")))
            .child(grid)
    }

    pub fn view_purchase(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let buy = self.shop.purchase.as_ref()?;
        let Some(Ok(shop)) = &self.shop.view else { return None };
        let product = &buy.product;
        let price = buy.price();

        let amount = div().flex().flex_col().gap_2()
            .child(div().w_full().text_sm().line_height(px(20.)).text_color(rgb(GOLD_HI)).child(gives(product, buy.steps)))
            .when(product.max_steps > 1, |amount| amount.child(self.amount_slider(product, buy.steps, cx)));

        let applied = buy.quote.is_some();
        let code = div().flex().items_center().gap_2()
            .child(div().id("shop-code").flex_1().min_w_0().h(px(40.)).px_3().flex().items_center().rounded(px(10.)).cursor_text()
                .bg(alpha(0x000000, 0x50)).border_1()
                .border_color(if buy.code_focused && !applied { alpha(GOLD, 0x90) } else { alpha(0xffffff, 0x1c) })
                .text_sm().text_color(rgb(if buy.code.is_empty() { DIM } else { TEXT }))
                .child(if buy.code.is_empty() && !buy.code_focused { "Kod rabatowy".to_string() }
                    else if buy.code_focused && !applied { format!("{}|", buy.code) } else { buy.code.clone() })
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(buy) = &mut app.shop.purchase {
                        buy.code_focused = true;
                    }
                    cx.notify();
                })))
            .child(ghost_button("shop-apply", None, if applied { "Usuń" } else { "Zastosuj" }).on_click(cx.listener(move |app, _, _, cx| {
                if app.shop.purchase.as_ref().is_some_and(|b| b.paying) {
                    return;
                }
                if applied {
                    if let Some(buy) = &mut app.shop.purchase {
                        buy.suggested = false;
                        buy.code.clear();
                    }
                    app.offer_changed();
                } else {
                    app.apply_code();
                }
                cx.notify();
            })));

        let total = div().flex().items_center().justify_between()
            .child(div().text_sm().text_color(rgb(MUTED)).child(match &buy.quote {
                Some(q) => format!("{}Oszczędzasz {}.", if buy.suggested { "Kod Twojego twórcy. " } else { "" }, pln(q.discount_grosze)),
                None => "Do zapłaty".to_string(),
            }))
            .child(div().text_size(px(26.)).font_weight(FontWeight::EXTRA_BOLD).text_color(rgb(GOLD)).child(pln(price)));

        const BEFORE: &str = "Zapoznałem się z ";
        const TERMS: &str = "regulaminem sklepu";
        const AFTER: &str = " i go akceptuję. Chcę otrzymać zakup od razu po zapłacie i wiem, że po wydaniu treści cyfrowej tracę prawo do odstąpienia od umowy.";
        let (from, to, end) = (BEFORE.len(), BEFORE.len() + TERMS.len(), BEFORE.len() + TERMS.len() + AFTER.len());
        let link = HighlightStyle { color: Some(rgb(GOLD).into()), underline: Some(UnderlineStyle { thickness: px(1.), ..Default::default() }), ..Default::default() };
        let clicked = cx.listener(|app, part: &usize, _, cx| {
            if *part == 1 { app.open_terms(cx) } else { app.toggle_consent(cx) }
        });
        let consent = div().flex().items_start().gap_3()
            .child(div().id("shop-consent").size(px(20.)).flex_shrink_0().cursor_pointer().rounded(px(6.)).border_1().border_color(alpha(GOLD, 0x90))
                .flex().items_center().justify_center()
                .when(buy.consent, |b| b.bg(gold_gradient()).child(icon(Icon::Check, 13., rgb(INK))))
                .on_click(cx.listener(|app, _, _, cx| app.toggle_consent(cx))))
            .child(div().flex_1().min_w_0().text_xs().line_height(px(17.)).text_color(rgb(0xd3c5b5)).child(
                InteractiveText::new("shop-terms", StyledText::new(format!("{BEFORE}{TERMS}{AFTER}")).with_highlights([(from..to, link)]))
                    .on_click(vec![0..from, from..to, to..end], move |part, window, cx| clicked(&part, window, cx))));

        let ready = buy.consent && !buy.busy && !buy.unapplied_code();
        let mut methods = div().flex().flex_col().gap_2();
        let mut usable = 0;
        for (i, gateway) in shop.gateways.iter().filter(|g| price >= g.min_grosze).enumerate() {
            usable += 1;
            let id = gateway.id.clone();
            methods = methods.child(div().id(("shop-pay", i)).p_3().rounded(px(12.)).flex().items_center().gap_3()
                .bg(alpha(GOLD, 0x16)).border_1().border_color(alpha(GOLD, 0x55))
                .when(!ready, |b| b.opacity(0.45))
                .when(ready, |b| b.cursor_pointer().hover(|s| s.bg(alpha(GOLD, 0x30)).border_color(rgb(GOLD)))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.pay(&id);
                        cx.notify();
                    })))
                .child(div().flex_1().min_w_0().flex().flex_col()
                    .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(gateway.label.clone()))
                    .child(div().w_full().text_xs().text_color(rgb(MUTED)).child(gateway.methods.clone())))
                .child(icon(Icon::ChevronRight, 16., rgb(GOLD))));
        }
        let hint = if usable == 0 {
            "Brak dostępnej metody płatności dla tej kwoty."
        } else if buy.busy {
            "Chwila, łączymy się ze sklepem…"
        } else if buy.unapplied_code() {
            "Zastosuj kod albo wyczyść pole."
        } else if !buy.consent {
            "Zaznacz zgodę, żeby wybrać płatność."
        } else {
            "Wybierz płatność. Otworzy się w nowym oknie."
        };

        let dialog = panel().w(px(520.)).p_6().flex().flex_col().gap_4()
            .child(div().flex().items_center().justify_between().gap_3()
                .child(div().flex_1().min_w_0().text_xl().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(product.name.clone()))
                .child(icon_button("shop-close", Icon::Close, 36.).on_click(cx.listener(|app, _, _, cx| {
                    app.shop.purchase = None;
                    cx.notify();
                }))))
            .child(amount)
            .child(code)
            .child(total)
            .child(consent)
            .child(methods)
            .children(buy.error.clone().map(|e| div().w_full().text_sm().text_color(rgb(ROSE)).child(e)))
            .child(div().w_full().text_xs().text_color(rgb(MUTED)).child(hint));
        Some(self.scrim().child(dialog).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{Shop, gives, plural, pln};

    #[test]
    fn reads_the_sites_shop_and_names_what_it_gives() {
        let shop: Shop = serde_json::from_value(serde_json::json!({
            "enabled": true, "mailEnabled": false, "open": true, "suggestedCodes": ["JAN"],
            "products": [
                {"id": 1, "name": "EXP", "description": "", "kind": "exp", "amount": 25, "rank": null, "days": null,
                 "priceGrosze": 200, "active": true, "position": 0, "maxSteps": 20},
                {"id": 2, "name": "Kolejka", "description": "x", "kind": "kolejka", "amount": 1500, "rank": null, "days": null,
                 "priceGrosze": 300, "active": true, "position": 1, "maxSteps": 12},
                {"id": 3, "name": "Wspierający", "description": "x", "kind": "ranga", "amount": 0, "rank": "w", "days": 30,
                 "priceGrosze": 1377, "active": true, "position": 2, "maxSteps": 1}],
            "gateways": [{"id": "simpay", "label": "BLIK", "methods": "BLIK", "minGrosze": 100}],
            "orders": [{"id": "a", "product": "EXP", "kind": "exp", "status": "oczekuje", "priceGrosze": 200}]
        })).unwrap();
        assert_eq!(gives(&shop.products[0], 1), "25 punktów EXP na konto");
        assert_eq!(gives(&shop.products[0], 20), "500 punktów EXP na konto");
        assert_eq!(gives(&shop.products[1], 2), "3000 punktów priorytetu na stałe. Zaczynasz kolejkę, jakbyś czekał już 10 min");
        assert_eq!(gives(&shop.products[2], 1), "Ranga na 30 dni");
        assert_eq!((pln(1377), pln(205)), ("13,77 zł".into(), "2,05 zł".into()));
        assert_eq!([plural(1, "a", "b", "c"), plural(22, "a", "b", "c"), plural(112, "a", "b", "c")], ["a", "b", "c"]);
    }
}
