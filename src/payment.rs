//! The payment gateway's page and the shop's terms in their own launcher windows. Linux and a missing WebView use the browser.
use crate::ui::open_url;
use gpui::App;
use std::path::Path;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Page {
    Payment,
    Terms,
}

pub(crate) fn open(_page: Page, address: &str, _base: &Path, _cx: &mut App) {
    if !secure(address) {
        return;
    }
    #[cfg(target_os = "macos")]
    match native::show(_page, address, _base, _cx) {
        Ok(()) => return,
        Err(e) => eprintln!("Okno strony: {e:#}"),
    }
    #[cfg(target_os = "windows")]
    native::show(_page, address, _base);
    #[cfg(not(target_os = "windows"))]
    open_url(address);
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Payment => "Zakoland · Płatność",
            Page::Terms => "Zakoland · Regulamin sklepu",
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn host_of(address: &str) -> String {
    url::Url::parse(address).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
}

/// The page without its window. `done`: the player is back from the payment; `host`: another page is on screen.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn web_page<'a>(
    context: &'a mut wry::WebContext, page: Page, address: &str, done: impl Fn() + 'static, host: impl Fn(String) + 'static,
) -> wry::WebViewBuilder<'a> {
    wry::WebViewBuilder::new_with_web_context(context)
        .with_url(address)
        // the terms keep the site's check for bots, so it does not run every time
        .with_incognito(page == Page::Payment)
        // banks and card checks live on many addresses, so any secure page may follow
        .with_navigation_handler(move |to| {
            if page == Page::Payment && finished(&to) {
                done();
                return false;
            }
            secure(&to) || to == "about:blank" || to == "about:srcdoc"
        })
        .with_on_page_load_handler(move |_, at| host(host_of(&at)))
        .with_new_window_req_handler(|to, _| {
            if secure(&to) {
                open_url(&to);
            }
            wry::NewWindowResponse::Deny
        })
}

fn secure(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| url.scheme() == "https")
}

/// The gateway sends the player back to the site's panel when it is done. The launcher has its own shop, so the window closes.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn finished(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| url.host_str() == Some("zakoland.pl") && url.path().starts_with("/panel"))
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use crate::{assets::Icon, ui_kit::ghost_button};
    use gpui::{
        Bounds, Context, SharedString, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions, div, prelude::*, px, rgb, size,
    };
    use std::{cell::Cell, cell::RefCell, rc::Rc, time::Duration};
    use wry::{
        WebContext, WebView,
        dpi::{LogicalPosition, LogicalSize},
    };

    const BAR: f32 = 52.0;

    gpui::actions!(payment, [Cut, Copy, Paste, SelectAll]);

    struct Browser {
        page: Page,
        web: Option<WebView>,
        _context: WebContext,
        address: String,
        /// Host of the page on screen: a window without an address bar has to say where it is.
        host: Rc<RefCell<SharedString>>,
    }

    fn bounds(window: &Window) -> wry::Rect {
        let size = window.viewport_size();
        wry::Rect {
            position: LogicalPosition::new(0.0, BAR).into(),
            size: LogicalSize::new(f32::from(size.width), (f32::from(size.height) - BAR).max(1.0)).into(),
        }
    }

    /// macOS sends Cmd+V and friends to a web page only through the application's menu.
    fn edit_menu(cx: &mut App) {
        use gpui::{KeyBinding, Menu, MenuItem, OsAction};
        cx.bind_keys([
            KeyBinding::new("cmd-x", Cut, None),
            KeyBinding::new("cmd-c", Copy, None),
            KeyBinding::new("cmd-v", Paste, None),
            KeyBinding::new("cmd-a", SelectAll, None),
        ]);
        cx.set_menus(vec![
            Menu { name: "Zakoland".into(), items: vec![] },
            Menu {
                name: "Edycja".into(),
                items: vec![
                    MenuItem::os_action("Wytnij", Cut, OsAction::Cut),
                    MenuItem::os_action("Kopiuj", Copy, OsAction::Copy),
                    MenuItem::os_action("Wklej", Paste, OsAction::Paste),
                    MenuItem::os_action("Zaznacz wszystko", SelectAll, OsAction::SelectAll),
                ],
            },
        ]);
    }

    pub(super) fn show(page: Page, address: &str, base: &Path, cx: &mut App) -> anyhow::Result<()> {
        // one window of each kind: a new payment replaces the old one, the terms leave it open
        let windows: Vec<WindowHandle<Browser>> = cx.windows().iter().filter_map(|w| w.downcast()).collect();
        let old = windows.into_iter().find(|w| w.read(cx).is_ok_and(|open| open.page == page));
        if let Some(old) = old {
            let _ = old.update(cx, |_, window, _| window.remove_window());
        }
        edit_menu(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1000.), px(760.)), cx))),
            window_min_size: Some(size(px(480.), px(560.))),
            titlebar: Some(TitlebarOptions { title: Some(page.title().into()), ..Default::default() }),
            ..Default::default()
        };
        let (host, done) = (Rc::new(RefCell::new(SharedString::from(host_of(address)))), Rc::new(Cell::new(false)));
        let handle = cx.open_window(options, |window, cx| {
            cx.new(|cx: &mut Context<Browser>| {
                cx.observe_window_bounds(window, |payment, window, _| {
                    if let Some(web) = &payment.web {
                        let _ = web.set_bounds(bounds(window));
                    }
                })
                .detach();
                Browser {
                    page,
                    web: None,
                    _context: WebContext::new(Some(base.join("cache").join("webview"))),
                    address: address.into(),
                    host: host.clone(),
                }
            })
        })?;
        let (page_host, page_done) = (host, done.clone());
        handle.update(cx, |payment, window, cx| {
            let result = web_page(&mut payment._context, page, address, move || page_done.set(true), move |at| *page_host.borrow_mut() = at.into())
                .with_bounds(bounds(window))
                .build_as_child(window);
            match result {
                Ok(web) => payment.web = Some(web),
                Err(e) => {
                    window.remove_window();
                    return Err(anyhow::Error::from(e));
                }
            }
            // The page's callbacks cannot reach the window themselves.
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                    let open = this.update_in(cx, |_, window, cx| {
                        if done.get() {
                            window.remove_window();
                        }
                        cx.notify();
                    });
                    if open.is_err() || done.get() {
                        break;
                    }
                }
            })
            .detach();
            Ok(())
        })?
    }

    impl Render for Browser {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let address = self.address.clone();
            div().size_full().bg(rgb(0x17100c)).text_color(rgb(0xffdb94)).child(
                div().flex().items_center().justify_between().px_4().h(px(BAR))
                    .child(div().flex().items_center().gap_2()
                        .child(crate::ui_kit::icon(Icon::Lock, 14., rgb(0xffdb94)))
                        .child(self.host.borrow().clone()))
                    .child(ghost_button("payment-browser", Some(Icon::External), "Otwórz w przeglądarce").on_click(move |_, window, _| {
                        window.remove_window();
                        open_url(&address);
                    })),
            )
        }
    }
}

/// GPUI paints over child windows on Windows, so the page gets a plain window. It lives on its own thread: creating
/// a WebView2 handles window messages meanwhile, and GPUI must not get them in the middle of an update.
#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use std::num::NonZeroIsize;
    use windows::Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::CreateSolidBrush,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*},
    };
    use windows::core::{HSTRING, PCWSTR, w};
    use wry::raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};

    struct Parent(HWND);

    impl HasWindowHandle for Parent {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let hwnd = NonZeroIsize::new(self.0.0 as isize).ok_or(HandleError::Unavailable)?;
            // SAFETY: `run` destroys the window only after the page that borrows it is gone.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))) })
        }
    }

    extern "system" fn on_message(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            if message == WM_CLOSE {
                // ends the loop in `run`, which closes the page before its window
                PostQuitMessage(0);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, message, w, l)
        }
    }

    fn close(hwnd: HWND) {
        let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }

    pub(super) fn show(page: Page, address: &str, base: &Path) {
        let (address, data) = (address.to_string(), base.join("cache").join("webview"));
        std::thread::spawn(move || {
            if let Err(e) = run(page, &address, wry::WebContext::new(Some(data))) {
                eprintln!("Okno strony: {e:#}");
                open_url(&address);
            }
        });
    }

    fn run(page: Page, address: &str, mut context: wry::WebContext) -> anyhow::Result<()> {
        let class = match page {
            Page::Payment => w!("ZakolandPayment"),
            Page::Terms => w!("ZakolandTerms"),
        };
        // SAFETY: plain Win32 calls; the window is used only on this thread.
        unsafe {
            // one window of each kind: a new payment replaces the old one, the terms leave it open
            if let Ok(old) = FindWindowW(class, None) {
                close(old);
            }
            let instance = GetModuleHandleW(None)?.into();
            // registering the class again fails and changes nothing
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(on_message),
                hInstance: instance,
                // the icon build.rs puts in the program
                hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: CreateSolidBrush(COLORREF(0x0c1017)),
                lpszClassName: class,
                ..Default::default()
            });
            let scaled = |size: i32| size * GetDpiForSystem() as i32 / 96;
            // a window without an address bar has to say where it is
            let title = move |host: String| HSTRING::from(format!("{} · {host}", page.title()));
            let hwnd = CreateWindowExW(
                Default::default(), class, &title(host_of(address)), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT, CW_USEDEFAULT, scaled(1000), scaled(800), None, None, Some(instance), None,
            )?;
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
            let shown = web_page(&mut context, page, address, move || close(hwnd), move |host| {
                let _ = SetWindowTextW(hwnd, &title(host));
            })
            .build(&Parent(hwnd));
            if shown.is_ok() {
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            let result = shown.map(drop);
            let _ = DestroyWindow(hwnd);
            Ok(result?)
        }
    }
}

#[test]
fn stays_on_secure_pages_until_the_site_takes_over() {
    assert!(secure("https://pay.simpay.pl/abc") && !secure("http://pay.simpay.pl") && !secure("file:///tmp"));
    assert!(finished("https://zakoland.pl/panel/sklep?zamowienie=a&wynik=ok"));
    assert!(!finished("https://zakoland.pl.evil.example/panel/sklep") && !finished("https://pay.simpay.pl/panel"));
}
