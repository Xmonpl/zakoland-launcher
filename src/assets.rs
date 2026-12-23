//! Embedded SVG icon set served to GPUI through an `AssetSource`.
//!
//! Icons are drawn on a 24×24 grid with 2px round strokes; GPUI renders them
//! as a mask, so their colour comes from `text_color` at the call site.

use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

const OPEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#;
const OPEN_FILL: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="white" stroke="none">"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Home,
    Users,
    Shirt,
    Images,
    Settings,
    Play,
    Discord,
    Globe,
    Wrench,
    Folder,
    Refresh,
    LogOut,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    Close,
    Minus,
    Square,
    Copy,
    External,
    FileText,
    Upload,
    Check,
    Lock,
    Sparkles,
    Cpu,
    Download,
    Server,
    Camera,
    Zap,
    User,
    Info,
    Maximize,
    Crown,
    Sliders,
    Plus,
    Pause,
    Volume,
    VolumeOff,
    Cart,
}

impl Icon {
    pub fn path(self) -> &'static str {
        match self {
            Icon::Home => "icons/home.svg",
            Icon::Users => "icons/users.svg",
            Icon::Shirt => "icons/shirt.svg",
            Icon::Images => "icons/images.svg",
            Icon::Settings => "icons/settings.svg",
            Icon::Play => "icons/play.svg",
            Icon::Discord => "icons/discord.svg",
            Icon::Globe => "icons/globe.svg",
            Icon::Wrench => "icons/wrench.svg",
            Icon::Folder => "icons/folder.svg",
            Icon::Refresh => "icons/refresh.svg",
            Icon::LogOut => "icons/logout.svg",
            Icon::ChevronDown => "icons/chevron-down.svg",
            Icon::ChevronLeft => "icons/chevron-left.svg",
            Icon::ChevronRight => "icons/chevron-right.svg",
            Icon::Close => "icons/close.svg",
            Icon::Minus => "icons/minus.svg",
            Icon::Square => "icons/square.svg",
            Icon::Copy => "icons/copy.svg",
            Icon::External => "icons/external.svg",
            Icon::FileText => "icons/file-text.svg",
            Icon::Upload => "icons/upload.svg",
            Icon::Check => "icons/check.svg",
            Icon::Lock => "icons/lock.svg",
            Icon::Sparkles => "icons/sparkles.svg",
            Icon::Cpu => "icons/cpu.svg",
            Icon::Download => "icons/download.svg",
            Icon::Server => "icons/server.svg",
            Icon::Camera => "icons/camera.svg",
            Icon::Zap => "icons/zap.svg",
            Icon::User => "icons/user.svg",
            Icon::Info => "icons/info.svg",
            Icon::Maximize => "icons/maximize.svg",
            Icon::Crown => "icons/crown.svg",
            Icon::Sliders => "icons/sliders.svg",
            Icon::Plus => "icons/plus.svg",
            Icon::Pause => "icons/pause.svg",
            Icon::Volume => "icons/volume.svg",
            Icon::VolumeOff => "icons/volume-off.svg",
            Icon::Cart => "icons/cart.svg",
        }
    }
}

fn body(name: &str) -> Option<(bool, &'static str)> {
    // (filled?, inner svg markup)
    Some(match name {
        "home" => (false, r#"<path d="M3 10.5 12 3l9 7.5"/><path d="M5 9.5V20a1 1 0 0 0 1 1h4v-6h4v6h4a1 1 0 0 0 1-1V9.5"/>"#),
        "users" => (false, r#"<circle cx="9" cy="8" r="4"/><path d="M2 21v-1a6 6 0 0 1 6-6h2a6 6 0 0 1 6 6v1"/><path d="M16 3.5a4 4 0 0 1 0 8"/><path d="M19 14.5a6 6 0 0 1 3 5.5v1"/>"#),
        "shirt" => (false, r#"<path d="M8 3 3 6l2 5 3-1v11h8V10l3 1 2-5-5-3a4 4 0 0 1-8 0Z"/>"#),
        "images" => (false, r#"<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="10" r="2"/><path d="m21 16-5-5-9 9"/>"#),
        "settings" => (false, r#"<path d="M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z"/>"#),
        "play" => (true, r#"<path d="M7 4.2v15.6a1 1 0 0 0 1.5.86l12.6-7.8a1 1 0 0 0 0-1.72L8.5 3.34A1 1 0 0 0 7 4.2Z"/>"#),
        "discord" => (true, r#"<path d="M19.6 5.3A17 17 0 0 0 15.4 4l-.5 1.1a15.6 15.6 0 0 0-5.8 0L8.6 4a17 17 0 0 0-4.2 1.3C1.7 9.3 1 13.2 1.3 17a17 17 0 0 0 5.2 2.6l1.1-1.8c-.6-.2-1.2-.5-1.8-.9l.4-.3a12.2 12.2 0 0 0 11.6 0l.4.3c-.6.4-1.2.7-1.8.9l1.1 1.8a17 17 0 0 0 5.2-2.6c.4-4.4-.7-8.3-3.1-11.7ZM8.5 14.7c-1 0-1.9-1-1.9-2.2s.8-2.2 1.9-2.2 1.9 1 1.9 2.2-.8 2.2-1.9 2.2Zm7 0c-1 0-1.9-1-1.9-2.2s.8-2.2 1.9-2.2 1.9 1 1.9 2.2-.8 2.2-1.9 2.2Z"/>"#),
        "globe" => (false, r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18"/><path d="M12 3a14 14 0 0 1 0 18a14 14 0 0 1 0-18Z"/>"#),
        "wrench" => (false, r#"<path d="M14.7 6.3a4 4 0 0 0 5 5L21 13a6 6 0 0 1-7.7 1.6L6 22l-4-4 7.4-7.3A6 6 0 0 1 11 3l1.7 1.3a4 4 0 0 0 2 2Z"/>"#),
        "folder" => (false, r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>"#),
        "refresh" => (false, r#"<path d="M21 12a9 9 0 0 1-15.5 6.2L3 16"/><path d="M3 21v-5h5"/><path d="M3 12a9 9 0 0 1 15.5-6.2L21 8"/><path d="M21 3v5h-5"/>"#),
        "logout" => (false, r#"<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><path d="m16 17 5-5-5-5"/><path d="M21 12H9"/>"#),
        "chevron-down" => (false, r#"<path d="m6 9 6 6 6-6"/>"#),
        "chevron-left" => (false, r#"<path d="m15 18-6-6 6-6"/>"#),
        "chevron-right" => (false, r#"<path d="m9 18 6-6-6-6"/>"#),
        "close" => (false, r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#),
        "minus" => (false, r#"<path d="M5 12h14"/>"#),
        "plus" => (false, r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#),
        "square" => (false, r#"<rect x="5" y="5" width="14" height="14" rx="1.5"/>"#),
        "copy" => (false, r#"<rect x="9" y="9" width="12" height="12" rx="2"/><path d="M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1"/>"#),
        "external" => (false, r#"<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>"#),
        "file-text" => (false, r#"<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9Z"/><path d="M14 3v6h6"/><path d="M8 13h8"/><path d="M8 17h5"/>"#),
        "upload" => (false, r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m17 8-5-5-5 5"/><path d="M12 3v12"/>"#),
        "check" => (false, r#"<path d="M20 6 9 17l-5-5"/>"#),
        "lock" => (false, r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#),
        "sparkles" => (true, r#"<path d="M10 2.5 11.8 8a3 3 0 0 0 2.2 2.2l5.5 1.8-5.5 1.8a3 3 0 0 0-2.2 2.2L10 21.5 8.2 16a3 3 0 0 0-2.2-2.2L.5 12 6 10.2A3 3 0 0 0 8.2 8Z"/><path d="M19.5 1.5l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8Z"/>"#),
        "cpu" => (false, r#"<rect x="5" y="5" width="14" height="14" rx="2"/><rect x="9" y="9" width="6" height="6"/><path d="M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"/>"#),
        "download" => (false, r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/><path d="M12 15V3"/>"#),
        "server" => (false, r#"<rect x="3" y="3" width="18" height="8" rx="2"/><rect x="3" y="13" width="18" height="8" rx="2"/><path d="M7 7h.01M7 17h.01"/>"#),
        "camera" => (false, r#"<path d="M3 8a2 2 0 0 1 2-2h2.5L9 4h6l1.5 2H19a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/><circle cx="12" cy="13" r="3.5"/>"#),
        "zap" => (true, r#"<path d="M13 2 4 14h7l-1 8 9-12h-7Z"/>"#),
        "user" => (false, r#"<circle cx="12" cy="8" r="4"/><path d="M4 21v-1a7 7 0 0 1 7-7h2a7 7 0 0 1 7 7v1"/>"#),
        "info" => (false, r#"<circle cx="12" cy="12" r="9"/><path d="M12 16v-5"/><path d="M12 8h.01"/>"#),
        "maximize" => (false, r#"<path d="M15 3h6v6"/><path d="M9 21H3v-6"/><path d="m21 3-7 7"/><path d="m3 21 7-7"/>"#),
        "crown" => (true, r#"<path d="M2.5 7.5 7 11l5-7 5 7 4.5-3.5L19.5 18h-15Z"/><rect x="4.5" y="19.5" width="15" height="2" rx="1"/>"#),
        "sliders" => (false, r#"<path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12M20 18h0"/><circle cx="16" cy="6" r="2"/><circle cx="10" cy="12" r="2"/><circle cx="18" cy="18" r="2"/>"#),
        "pause" => (true, r#"<rect x="6" y="4" width="4.5" height="16" rx="1"/><rect x="13.5" y="4" width="4.5" height="16" rx="1"/>"#),
        "volume" => (false, r#"<path d="M11 5 6.5 9H3v6h3.5L11 19Z"/><path d="M15 9a4.2 4.2 0 0 1 0 6"/><path d="M18 6a8.5 8.5 0 0 1 0 12"/>"#),
        "volume-off" => (false, r#"<path d="M11 5 6.5 9H3v6h3.5L11 19Z"/><path d="m16 9.5 5 5"/><path d="m21 9.5-5 5"/>"#),
        "cart" => (false, r#"<path d="M2 3h3l2.6 12.4a1.5 1.5 0 0 0 1.5 1.2h8.8a1.5 1.5 0 0 0 1.5-1.2L21 7H6"/><circle cx="9.5" cy="20.5" r="1"/><circle cx="17.5" cy="20.5" r="1"/>"#),
        _ => return None,
    })
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let Some(name) = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg")) else {
            return Ok(None);
        };
        Ok(body(name).map(|(filled, inner)| {
            let open = if filled { OPEN_FILL } else { OPEN };
            Cow::Owned(format!("{open}{inner}</svg>").into_bytes())
        }))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.trim_end_matches('/') == "icons" || path.is_empty() {
            return Ok(ICON_NAMES.iter().map(|n| SharedString::from(format!("icons/{n}.svg"))).collect());
        }
        Ok(Vec::new())
    }
}

const ICON_NAMES: &[&str] = &[
    "home", "users", "shirt", "images", "settings", "play", "discord", "globe", "wrench", "folder", "refresh", "logout",
    "chevron-down", "chevron-left", "chevron-right", "close", "minus", "square", "copy", "external", "file-text", "upload",
    "check", "lock", "sparkles", "cpu", "download", "server", "camera", "zap", "user", "info", "maximize", "crown", "sliders", "plus",
    "pause", "volume", "volume-off", "cart",
];
