#![cfg_attr(windows, windows_subsystem = "windows")]

use gpui::prelude::*;
use gpui::{App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};
use zakoland_launcher::assets::Assets;
use zakoland_launcher::ui::ZakolandApp;

fn main() {
    Application::new().with_assets(Assets).run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Zakoland".into()),
                    appears_transparent: true,
                    // macOS: przyciski muszą zostać w natywnym pasku tytułu (~28 px). GPUI liczy y od góry,
                    // więc y > ~12 przesuwa je poza widok paska — rysują się, ale kliknięcia do nich nie docierają.
                    traffic_light_position: Some(point(px(20.0), px(10.0))),
                }),
                window_min_size: Some(size(px(1100.0), px(740.0))),
                ..Default::default()
            },
            |_window, cx| cx.new(ZakolandApp::new),
        );
        // macOS (i każdy system): zamknięcie ostatniego okna kończy program — inaczej czerwony przycisk chował
        // okno, a launcher zostawał w Docku bez okna i bez możliwości powrotu.
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
