use crate::art::ensure_scenes;
use crate::core::{Manifest, Settings, data_dir, fetch_manifest, load_settings, save_settings, sync_pack};
use crate::diagnostics::{
    LogEntry, ServerStatusInfo, collect_logs, queue_crash, record_failure, redact, server_status_detailed, tail, upload_pending,
};
use crate::discord_presence::spawn_discord_presence;
use crate::distribution::{Distribution, load_distribution};
use crate::microsoft::{AccountManager, DeviceCode, MinecraftProfile, begin_device_login, complete_device_login, is_service_unreachable, is_session_expired, wait_for_authorization};
use crate::minecraft::{RunningGame, install_game, launch_game};
use crate::repair::repair_game;
use crate::screenshots::{ScreenshotEntry, screenshot_files};
use crate::self_update::{PreparedUpdate, is_packaged_install, prepare_update};
use crate::system_info::memory_limits;
use crate::text_edit::Caret;
use crate::visuals::{build_thumbnails, cached_account_head, fetch_account_head};
use gpui::prelude::*;
use gpui::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

pub const WEBSITE: &str = "https://zakoland.pl";
pub const DISCORD: &str = "https://discord.com/invite/BzfeDm7bH7";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavTab {
    Home,
    Screenshots,
    Mods,
    Streams,
    Shop,
    Settings,
}

impl NavTab {
    pub fn title(self) -> &'static str {
        match self {
            NavTab::Home => "Graj",
            NavTab::Screenshots => "Zrzuty ekranu",
            NavTab::Mods => "Mody",
            NavTab::Streams => "Streamy",
            NavTab::Shop => "Sklep",
            NavTab::Settings => "Ustawienia",
        }
    }

    pub fn nav_label(self) -> &'static str {
        match self {
            NavTab::Home => "Graj",
            NavTab::Screenshots => "Zrzuty",
            NavTab::Mods => "Mody",
            NavTab::Streams => "Streamy",
            NavTab::Shop => "Sklep",
            NavTab::Settings => "Ustawienia",
        }
    }
}

pub enum StreamStatus {
    Loading,
    Ready,
    Failed(String),
}

pub enum UiEvent {
    Opening(u64),
    Live(Result<crate::community::Directory, String>),
    StreamPreview(String, Arc<Image>),
    StreamAvatar(String, Option<Arc<Image>>),
    Membership(String, crate::community::Membership),
    Shop(crate::shop::ShopEvent),
    CreatorPrompt(crate::creators::Prompt),
    OfflineChecked(u64, Result<MinecraftProfile, String>),
    Status(String),
    Progress(u32, u32),
    ServerStatus(String),
    ServerInfo(Option<ServerStatusInfo>),
    ArtReady(Vec<PathBuf>),
    CrashReportsUploaded(Vec<String>),
    CrashReportsFailed,
    SessionRestored(Option<MinecraftProfile>),
    /// Restoring failed for a reason other than an expired session; the stored session is kept.
    SessionRestoreDeferred,
    /// A worker refreshed the session (new access token); the UI copy should use it.
    ProfileRefreshed(MinecraftProfile),
    /// A worker found the stored session expired and cleared it.
    SessionExpired,
    /// The deferred session failed for a reason other than the network: the next "Graj" logs in again.
    SessionRejected,
    DeviceCodeReady(DeviceCode),
    LoginSuccess(MinecraftProfile),
    LoginCancelled,
    PackUpdated(Manifest, usize, bool),
    GameStarted(Manifest, usize, Arc<Mutex<RunningGame>>),
    ThumbsReady,
    AccountHead(PathBuf),
    LauncherUpdateReady(Option<PreparedUpdate>),
    LauncherUpdateStatus(String),
    CustomModsLoaded(Vec<crate::custom_mods::CustomMod>),
    ChangelogLoaded(Vec<crate::changelog::ChangelogEntry>),
    CustomModIconReady(String, PathBuf),
    ModNotificationsReceived(Vec<crate::custom_mods::CustomModNotification>, Vec<crate::custom_mods::CustomModSubmission>),
    CustomModSubmissionResult(Result<String, String>),
    JobFailed(String),
    Notice(String),
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = crate::process::command("/usr/bin/open").arg(url).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = crate::process::command("xdg-open").arg(url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = crate::process::command("cmd").args(["/C", "start", "", url]).spawn();
    }
}

pub fn open_path(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = crate::process::command("/usr/bin/open").arg(path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = crate::process::command("xdg-open").arg(path).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = crate::process::command("explorer").arg(path).spawn();
    }
}

/// Copy text with the windowing toolkit's clipboard, which works on every platform
/// (the previous `pbcopy` helper silently did nothing on Windows and Linux).
pub fn copy_to_clipboard(cx: &App, text: &str) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
}

pub struct ZakolandApp {
    pub base: PathBuf,
    pub game_root: PathBuf,
    pub settings: Settings,
    pub services: Distribution,
    pub account: AccountManager,
    pub manifest: Option<Manifest>,
    pub tab: NavTab,
    pub prev_tab: NavTab,
    pub status_text: String,
    pub server_status_text: String,
    pub opens_at: u64,
    pub channels: crate::community::Directory,
    pub stream_status: StreamStatus,
    pub stream_avatars: std::collections::HashMap<String, Option<Arc<Image>>>,
    pub server_info: Option<ServerStatusInfo>,
    // Scenery & hero carousel
    pub art: Vec<PathBuf>,
    pub hero_slide: usize,
    pub hero_prev: Option<usize>,
    pub hero_gen: u64,
    pub hero_ticks: u64,
    portrait_source: Option<(PathBuf, bool)>,
    pub portrait: Option<Arc<Image>>,
    pub portrait_head: Option<Arc<Image>>,
    /// Profile id and its EXP points.
    pub account_exp: Option<(String, u64)>,
    pub shop: crate::shop::ShopState,
    pub splash_until: Option<Instant>,
    pub notice_text: Option<String>,
    pub busy: bool,
    pub progress_val: f32,
    pub launch_pending: bool,
    /// A Microsoft session is stored but could not be refreshed at startup (no network); "Graj" retries it.
    pub session_deferred: bool,
    pub account_menu_open: bool,
    // Device login modal
    pub creator_prompt: Option<crate::creators::Prompt>,
    pub login_modal_open: bool,
    pub login_code: Option<String>,
    pub login_url: Option<String>,
    pub login_status: String,
    pub login_cancel_flag: Option<Arc<AtomicBool>>,
    /// Okno logowania w trybie konta non-premium (nick + hasło zamiast Microsoft).
    pub login_offline: bool,
    pub offline_name: String,
    pub offline_password: String,
    pub offline_code: String,
    pub offline_checking: bool,
    offline_attempt: u64,
    pub offline_register: bool,
    pub offline_focus: Option<OfflineField>,
    /// Kursor i zaznaczenie w polu z `offline_focus`.
    pub offline_caret: Caret,
    /// Trwa zaznaczanie myszą.
    pub offline_drag: bool,
    pub offline_error: Option<String>,
    // Logs modal
    pub logs_modal_open: bool,
    pub changelog_modal_open: bool,
    pub changelog: Vec<crate::changelog::ChangelogEntry>,
    pub log_entries: Vec<LogEntry>,
    pub selected_log_idx: usize,
    pub account_face: Option<PathBuf>,
    // Screenshots
    pub screenshots: Vec<ScreenshotEntry>,
    pub thumbs_busy: bool,
    pub thumbs_gen: u64,
    pub thumb_map: std::collections::HashMap<PathBuf, PathBuf>,
    pub lightbox: Option<usize>,
    // Navigation / chrome
    pub nav_gen: u64,
    pub focus_handle: FocusHandle,
    pub focus_requested: bool,
    // Self update
    pub update_banner_text: Option<String>,
    pub pending_update: Option<PreparedUpdate>,
    // Custom mods state
    pub custom_mods: Vec<crate::custom_mods::CustomMod>,
    pub custom_mods_query: String,
    pub custom_mod_modal_open: bool,
    pub custom_mod_submit_title: String,
    pub custom_mod_submit_url: String,
    pub custom_mod_submit_desc: String,
    pub custom_mod_submit_path: Option<PathBuf>,
    pub custom_mod_submissions: Vec<crate::custom_mods::CustomModSubmission>,
    pub mod_notification_modal_open: bool,
    pub pending_mod_notifications: Vec<crate::custom_mods::CustomModNotification>,
    pub mod_icons: std::collections::HashMap<String, PathBuf>,
    // Running game
    pub running_game: Option<Arc<Mutex<RunningGame>>>,
    pub discord_running: Option<Arc<AtomicBool>>,
    /// Channel the player is watching in the Streamy tab.
    pub(crate) player: Option<Entity<crate::stream_player::Player>>,
    /// The launcher owns at most one background stream, including when minimized.
    pub(crate) background_stream: Option<crate::stream_player::BackgroundStream>,
    /// Set when the game starts and the player asked for the launcher to get out of the way.
    pub minimize_requested: bool,
    /// The "report saved, will retry" toast is shown once, not on every 30 s retry.
    pub crash_retry_noticed: bool,
    // Event channel
    pub tx: mpsc::Sender<UiEvent>,
    pub rx: Arc<Mutex<mpsc::Receiver<UiEvent>>>,
}

/// Pole formularza konta non-premium.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfflineField {
    Name,
    Password,
    Code,
}

impl ZakolandApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let base = data_dir();
        crate::fastio::load(&base.join("hash-cache.json"));
        let settings = load_settings(&base);
        let game_root = crate::core::game_root(&base, &settings);
        // RAM is detected once (PowerShell on Windows); warm the cache off the UI thread.
        std::thread::spawn(|| {
            let _ = crate::system_info::physical_memory_bytes();
        });
        let services = load_distribution();
        let (tx, rx) = mpsc::channel();
        let screenshots = screenshot_files(&game_root.join("screenshots"));

        let start_tab = match std::env::var("ZAKOLAND_START_TAB").as_deref() {
            Ok("mods") => NavTab::Mods,
            Ok("streams") => NavTab::Streams,
            Ok("shop") => NavTab::Shop,
            _ => NavTab::Home,
        };
        let preview_mods = if std::env::var("ZAKOLAND_START_TAB").as_deref() == Ok("mods") {
            vec![
                crate::custom_mods::CustomMod {
                    id: "okzoomer".to_string(),
                    title: "Ok Zoomer".to_string(),
                    mod_id: "okzoomer".to_string(),
                    version: "5.0.0".to_string(),
                    file_name: "okzoomer-5.0.0-fabric.jar".to_string(),
                    download_url: "".to_string(),
                    sha256: "a1b2c3d4".to_string(),
                    description: "Zoom jak w OptiFine.".to_string(),
                    icon_url: Some("https://cdn.modrinth.com/data/w7ThoJFB/e2de67a0bfb9e8aa2347982ab3ec5463f26cca31_96.webp".to_string()),
                    player_name: "Gracz".to_string(),
                    ..Default::default()
                },
                crate::custom_mods::CustomMod {
                    id: "bobby".to_string(),
                    title: "Bobby".to_string(),
                    mod_id: "bobby".to_string(),
                    version: "5.2.4".to_string(),
                    file_name: "bobby-5.2.4.jar".to_string(),
                    download_url: "".to_string(),
                    sha256: "e5f6a7b8".to_string(),
                    description: "Widzisz dalej, niż pozwala serwer.".to_string(),
                    icon_url: Some("https://cdn.modrinth.com/data/M08ruV16/icon.png".to_string()),
                    player_name: "Gracz".to_string(),
                    ..Default::default()
                },
                crate::custom_mods::CustomMod {
                    id: "dynamic_fps".to_string(),
                    title: "Dynamic FPS".to_string(),
                    mod_id: "dynamic_fps".to_string(),
                    version: "3.7.8".to_string(),
                    file_name: "dynamic-fps-3.7.8.jar".to_string(),
                    download_url: "".to_string(),
                    sha256: "12345678".to_string(),
                    description: "Zminimalizowana gra nie obciąża komputera.".to_string(),
                    icon_url: Some("https://cdn.modrinth.com/data/LQ3K71Q1/5056368d0d87c1a9f3efead0cb48ab39a4ea87bf_96.webp".to_string()),
                    player_name: "Gracz".to_string(),
                    ..Default::default()
                },
                crate::custom_mods::CustomMod {
                    id: "xaeros_minimap_fairplay".to_string(),
                    title: "Xaero's Minimap (FairPlay)".to_string(),
                    mod_id: "xaerominimapfairplay".to_string(),
                    version: "24.7.1".to_string(),
                    file_name: "Xaeros_Minimap_FP_24.7.1.jar".to_string(),
                    download_url: "".to_string(),
                    sha256: "98765432".to_string(),
                    description: "Minimapa bez jaskiń i radaru — wersja dozwolona na serwerze.".to_string(),
                    icon_url: Some("https://cdn.modrinth.com/data/1bokaNcj/354080f65407e49f486fcf9c4580e82c45ae63b8_96.webp".to_string()),
                    player_name: "Gracz".to_string(),
                    ..Default::default()
                },
                crate::custom_mods::CustomMod {
                    id: "voicechat".to_string(),
                    title: "Simple Voice Chat".to_string(),
                    mod_id: "voicechat".to_string(),
                    version: "2.5.21".to_string(),
                    file_name: "voicechat-fabric-1.21.1-2.5.21.jar".to_string(),
                    download_url: "".to_string(),
                    sha256: "voice123".to_string(),
                    description: "Czat głosowy — słyszysz tych, którzy stoją obok.".to_string(),
                    icon_url: Some("https://cdn.modrinth.com/data/9eGKb6K1/icon.png".to_string()),
                    player_name: "Gracz".to_string(),
                    ..Default::default()
                },
                crate::custom_mods::CustomMod {
                    id: "sodium".to_string(),
                    title: "Sodium".to_string(),
                    mod_id: "sodium".to_string(),
                    version: "0.6.0".to_string(),
                    file_name: "sodium-fabric-0.6.0.jar".to_string(),
                    download_url: "".to_string(),
                    sha256: "sod123".to_string(),
                    description: "Więcej FPS, mniej przycięć.".to_string(),
                    icon_url: Some("https://cdn.modrinth.com/data/AANobbMI/icon.png".to_string()),
                    player_name: "Gracz".to_string(),
                    ..Default::default()
                },
            ]
        } else {
            Vec::new()
        };
        let preview_subs = if std::env::var("ZAKOLAND_START_TAB").as_deref() == Ok("mods") {
            vec![crate::custom_mods::CustomModSubmission {
                id: "sub-1".to_string(),
                title: "Replay Mod 1.21.1".to_string(),
                mod_id: "replaymod".to_string(),
                version: Some("2.6.20".to_string()),
                source_type: "file".to_string(),
                file_name: Some("replaymod-1.21.1-2.6.20.jar".to_string()),
                status: "pending".to_string(),
                rejection_reason: None,
                created_at: "2026-11-10 10:15:00".to_string(),
                updated_at: "2026-11-10 10:15:00".to_string(),
            }]
        } else {
            Vec::new()
        };

        let mut app = Self {
            base,
            game_root,
            settings,
            services,
            account: AccountManager::new(),
            manifest: None,
            tab: start_tab,
            prev_tab: start_tab,
            status_text: "Zaloguj się, żeby zagrać.".to_string(),
            server_status_text: "Sprawdzanie statusu serwera…".to_string(),
            opens_at: 0,
            channels: Default::default(),
            stream_status: StreamStatus::Loading,
            stream_avatars: Default::default(),
            server_info: None,
            art: Vec::new(),
            hero_slide: 0,
            hero_prev: None,
            hero_gen: 0,
            hero_ticks: 0,
            portrait_source: None,
            portrait: None,
            portrait_head: None,
            account_exp: None,
            shop: Default::default(),
            splash_until: None,
            notice_text: None,
            busy: false,
            progress_val: 0.0,
            launch_pending: false,
            session_deferred: false,
            account_menu_open: false,
            creator_prompt: None,
            login_modal_open: false,
            login_code: None,
            login_url: None,
            login_status: String::new(),
            login_cancel_flag: None,
            login_offline: false,
            offline_name: String::new(),
            offline_password: String::new(),
            offline_code: String::new(),
            offline_checking: false,
            offline_attempt: 0,
            offline_register: false,
            offline_focus: None,
            offline_caret: Caret::default(),
            offline_drag: false,
            offline_error: None,
            logs_modal_open: false,
            changelog_modal_open: false,
            changelog: Vec::new(),
            log_entries: Vec::new(),
            selected_log_idx: 0,
            account_face: None,
            screenshots,
            thumbs_busy: false,
            thumbs_gen: 0,
            thumb_map: std::collections::HashMap::new(),
            lightbox: None,
            nav_gen: 0,
            focus_handle: cx.focus_handle(),
            focus_requested: false,
            update_banner_text: None,
            pending_update: None,
            custom_mods: preview_mods,
            custom_mods_query: String::new(),
            custom_mod_modal_open: false,
            custom_mod_submit_title: String::new(),
            custom_mod_submit_url: String::new(),
            custom_mod_submit_desc: String::new(),
            custom_mod_submit_path: None,
            custom_mod_submissions: preview_subs,
            mod_notification_modal_open: false,
            pending_mod_notifications: Vec::new(),
            mod_icons: std::collections::HashMap::new(),
            running_game: None,
            discord_running: None,
            player: None,
            background_stream: None,
            minimize_requested: false,
            crash_retry_noticed: false,
            tx,
            rx: Arc::new(Mutex::new(rx)),
        };

        if !app.custom_mods.is_empty() {
            app.spawn_fetch_mod_icons(&app.custom_mods.clone());
        }

        // Restore session on startup (konto Microsoft albo non-premium)
        {
            let cid = app.services.client_id.clone();
            let tx = app.tx.clone();
            app.busy = true;
            app.status_text = "Przywracanie sesji…".to_string();
            std::thread::spawn(move || {
                let mut mgr = AccountManager::new();
                match mgr.restore(&cid) {
                    Ok(prof) => {
                        let _ = tx.send(UiEvent::SessionRestored(prof));
                    }
                    // Only an unreachable service keeps the session for later; any other failure
                    // (expired token, no Java profile, Xbox account problem) asks for a new login.
                    Err(e) if is_service_unreachable(&e) => {
                        let _ = tx.send(UiEvent::SessionRestoreDeferred);
                    }
                    Err(_) => {
                        let _ = tx.send(UiEvent::SessionRestored(None));
                    }
                }
            });
        }

        if app.settings.animations {
            app.splash_until = Some(Instant::now() + Duration::from_millis(2100));
        }
        {
            let base = app.base.clone();
            let tx = app.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(UiEvent::ArtReady(ensure_scenes(&base)));
            });
        }

        app.request_thumbs();
        app.refresh_services();
        app.refresh_custom_mods();
        app.refresh_changelog();
        app.check_mod_notifications();
        if is_packaged_install() && !app.services.launcher_api_url.is_empty() {
            app.check_launcher_update();
        }

        // Background tick loop for UI events & game process monitoring
        cx.spawn(async move |this, cx| {
            let mut tick_count: u64 = 0;
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                tick_count += 1;
                let should_continue = this.update(cx, |app, cx| {
                    app.drain_events(cx);
                    app.tick_ui(cx);
                    app.quote_when_still();
                    if tick_count % 10 == 0 {
                        let stream_changed = app.background_stream.as_mut().is_some_and(|stream| stream.update(cx));
                        if app.opens_at != 0 || stream_changed {
                            if crate::community::remaining(app.opens_at) == 0 { app.opens_at = 0; }
                            cx.notify();
                        }
                    }
                    if tick_count % 20 == 0 {
                        app.check_running_game(cx);
                    }
                    if tick_count % 50 == 0 {
                        app.poll_order();
                    }
                    if tick_count % 300 == 0 {
                        app.refresh_services();
                    }
                });
                if should_continue.is_err() {
                    break;
                }
            }
        })
        .detach();

        app
    }

    fn check_membership(&self) {
        let Some(profile) = self.account.profile.clone() else { return };
        let api = crate::custom_mods::extract_api_base(&self.services.manifest_url);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Some(membership) = crate::community::membership(&api, &profile) {
                let _ = tx.send(UiEvent::Membership(profile.id, membership));
            }
        });
    }

    pub fn refresh_services(&self) {
        self.check_membership();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Some(end) = crate::community::opening() {
                let _ = tx.send(UiEvent::Opening(end));
            }
            let _ = tx.send(UiEvent::Live(crate::community::directory()));
        });
        if !self.services.server_status_url.is_empty() {
            let url = self.services.server_status_url.clone();
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                match server_status_detailed(&url) {
                    Ok(info) => {
                        let _ = tx.send(UiEvent::ServerStatus(info.formatted.clone()));
                        let _ = tx.send(UiEvent::ServerInfo(Some(info)));
                    }
                    Err(_) => {
                        let _ = tx.send(UiEvent::ServerStatus(
                            "Status serwera chwilowo niedostępny".to_string(),
                        ));
                        let _ = tx.send(UiEvent::ServerInfo(None));
                    }
                }
            });
        }
        if !self.services.launcher_api_url.is_empty() {
            let outbox = self.base.join("crash-outbox");
            let has_pending = fs::read_dir(&outbox)
                .ok()
                .map(|entries| {
                    entries
                        .flatten()
                        .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
                })
                .unwrap_or(false);
            if has_pending {
                let base = self.base.clone();
                let api = self.services.launcher_api_url.clone();
                let tx = self.tx.clone();
                std::thread::spawn(move || match upload_pending(&base, &api) {
                    Ok(ids) => {
                        let _ = tx.send(UiEvent::CrashReportsUploaded(ids));
                    }
                    Err(_) => {
                        let _ = tx.send(UiEvent::CrashReportsFailed);
                    }
                });
            }
        }
    }

    pub fn check_launcher_update(&mut self) {
        if !is_packaged_install() || self.services.launcher_api_url.is_empty() || self.pending_update.is_some() {
            return;
        }
        let api = self.services.launcher_api_url.clone();
        let tx = self.tx.clone();
        self.update_banner_text = Some("Sprawdzanie aktualizacji launchera…".to_string());
        std::thread::spawn(move || {
            let res = prepare_update(&api, |status| {
                let _ = tx.send(UiEvent::LauncherUpdateStatus(status.to_string()));
            });
            match res {
                Ok(upd) => {
                    let _ = tx.send(UiEvent::LauncherUpdateReady(upd));
                }
                Err(_) => {
                    let _ = tx.send(UiEvent::LauncherUpdateStatus(
                        "Nie udało się pobrać aktualizacji launchera. Możesz spróbować ponownie w ustawieniach.".to_string(),
                    ));
                }
            }
        });
    }

    pub fn is_game_running(&self) -> bool {
        if let Some(game_arc) = &self.running_game {
            if let Ok(mut g) = game_arc.lock() {
                return matches!(g.child.try_wait(), Ok(None));
            }
        }
        false
    }

    pub fn check_running_game(&mut self, cx: &mut Context<Self>) {
        let mut exited_code: Option<(i32, f64, Vec<String>)> = None;
        if let Some(game_arc) = &self.running_game {
            if let Ok(mut g) = game_arc.lock() {
                if let Ok(Some(status)) = g.child.try_wait() {
                    let code = status.code().unwrap_or(1);
                    exited_code = Some((code, g.started_secs, g.secrets.clone()));
                }
            }
        }
        if let Some((code, started_secs, secrets)) = exited_code {
            self.running_game = None;
            if let Some(flag) = self.discord_running.take() {
                flag.store(false, Ordering::SeqCst);
            }
            if code != 0 {
                let pack_ver = self
                    .manifest
                    .as_ref()
                    .map(|m| m.version.as_str())
                    .unwrap_or("");
                if queue_crash(&self.base, &self.game_root, code, started_secs, pack_ver, &secrets).is_ok() {
                    self.refresh_services();
                } else {
                    self.notice_text = Some(
                        "Nie udało się zapisać raportu awarii. Logi znajdziesz w ustawieniach.".to_string(),
                    );
                }
                self.status_text = "Gra została przerwana. Spróbuj naprawić pliki paczki.".to_string();
            } else {
                self.status_text = "Gra zamknięta.".to_string();
            }
            cx.notify();
        }
    }

    pub fn drain_events(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        let mut trigger_play = false;
        let mut rebuild_thumbs = false;
        let mut creator_avatars = Vec::new();
        let mut refresh_stream_images = false;
        let mut check_notifications = false;
        let mut shop_events = Vec::new();
        if let Ok(rx) = self.rx.lock() {
            while let Ok(ev) = rx.try_recv() {
                changed = true;
                match ev {
                    UiEvent::Opening(end) => self.opens_at = end,
                    UiEvent::Live(Err(message)) => self.stream_status = StreamStatus::Failed(message),
                    UiEvent::Live(Ok(mut feed)) => {
                        self.stream_status = StreamStatus::Ready;
                        for channel in &mut feed.live {
                            if let Some(old) = self.channels.live.iter().find(|c| c.login == channel.login) {
                                channel.preview = old.preview.clone();
                            }
                        }
                        let prompt = self.creator_prompt.as_ref();
                        self.stream_avatars.retain(|url, _| feed.avatars().any(|current| current == url)
                            || prompt.is_some_and(|p| p.choices.iter().any(|c| c.avatar.as_ref() == Some(url))));
                        self.channels = feed;
                        refresh_stream_images = true;
                    }
                    UiEvent::StreamAvatar(url, image) => {
                        if let Some(slot) = self.stream_avatars.get_mut(&url) {
                            if image.is_some() {
                                *slot = image;
                            } else {
                                self.stream_avatars.remove(&url);
                            }
                        }
                    }
                    UiEvent::StreamPreview(login, image) => {
                        if let Some(s) = self.channels.live.iter_mut().find(|s| s.login == login) {
                            s.preview = Some(image);
                        }
                    }
                    UiEvent::Shop(event) => shop_events.push(event),
                    UiEvent::Membership(id, crate::community::Membership { entry, exp }) => {
                        if let Some(exp) = exp {
                            self.account_exp = Some((id.clone(), exp));
                        }
                        if let Some(profile) = self.account.profile.as_ref().filter(|p| p.id == id && entry > 0) {
                            let path = self.base.join(format!("whitelist-{}.txt", crate::microsoft::offline_uuid(&id)));
                            let value = entry.to_string();
                            if fs::read_to_string(&path).ok().as_ref() != Some(&value) {
                                self.notice_text = Some(format!("{} jest na whiteliście Zakolandu! Twój dostęp został zatwierdzony.", profile.name));
                                let _ = fs::write(path, value);
                            }
                        }
                    }
                    UiEvent::OfflineChecked(attempt, result) => {
                        if !self.offline_checking || self.offline_attempt != attempt { continue; }
                        self.offline_checking = false;
                        match result {
                            Err(error) => {
                                self.offline_error = Some(error);
                                self.offline_code.clear();
                                self.offline_focus = Some(OfflineField::Code);
                                self.offline_caret = Caret::default();
                            }
                            Ok(profile) => {
                                self.status_text = format!("Cześć, {}!", profile.name);
                                self.account.set_profile(&self.services.client_id, profile);
                                self.account_face = None;
                                self.session_deferred = false;
                                self.offline_code.clear();
                                self.offline_password.clear();
                                self.offline_focus = None;
                                self.login_offline = false;
                                self.login_modal_open = false;
                                check_notifications = true;
                                trigger_play = std::mem::take(&mut self.launch_pending);
                            }
                        }
                    }
                    UiEvent::CreatorPrompt(prompt) => {
                        creator_avatars = prompt.choices.iter().filter_map(|c| c.avatar.clone()).collect();
                        self.creator_prompt = Some(prompt);
                        self.status_text = "Wybierz twórcę lub pomiń ten krok.".into();
                    }
                    UiEvent::Status(msg) => {
                        self.status_text = msg;
                    }
                    UiEvent::Notice(msg) => {
                        self.notice_text = Some(msg);
                    }
                    UiEvent::Progress(cur, total) => {
                        if total == 0 {
                            self.progress_val = 0.25;
                        } else {
                            self.progress_val = (cur as f32 / total as f32).clamp(0.0, 1.0);
                        }
                    }
                    UiEvent::ServerStatus(s) => {
                        self.server_status_text = s;
                    }
                    UiEvent::ServerInfo(info) => {
                        self.server_info = info;
                    }
                    UiEvent::ArtReady(paths) => {
                        self.art = paths;
                    }
                    UiEvent::CrashReportsUploaded(ids) => {
                        self.crash_retry_noticed = false;
                        if !ids.is_empty() {
                            self.notice_text = Some("Raport awarii wysłany do administracji.".to_string());
                        }
                    }
                    UiEvent::CrashReportsFailed => {
                        if !self.crash_retry_noticed {
                            self.crash_retry_noticed = true;
                            self.notice_text = Some(
                                "Raport zapisany. Ponowimy wysyłkę po odzyskaniu połączenia.".to_string(),
                            );
                        }
                    }
                    UiEvent::SessionRestored(prof) => {
                        self.busy = false;
                        self.progress_val = 0.0;
                        if let Some(p) = prof {
                            self.status_text = format!("Cześć, {}!", p.name);
                            // Already stored by the restoring thread; only take it over here.
                            self.account.adopt_profile(p);
                            self.request_account_skin();
                            check_notifications = true;
                        } else {
                            self.status_text = "Zaloguj się, żeby zagrać.".to_string();
                        }
                    }
                    UiEvent::SessionRestoreDeferred => {
                        self.busy = false;
                        self.progress_val = 0.0;
                        self.session_deferred = true;
                        self.status_text =
                            "Brak połączenia z Microsoft. Sesję odświeżymy przy uruchomieniu gry.".to_string();
                    }
                    UiEvent::ProfileRefreshed(p) => {
                        let first = self.account.profile.is_none();
                        self.session_deferred = false;
                        self.account.adopt_profile(p);
                        if first {
                            self.request_account_skin();
                            check_notifications = true;
                        }
                    }
                    UiEvent::SessionExpired => {
                        self.session_deferred = false;
                        self.account.forget();
                    }
                    UiEvent::SessionRejected => {
                        self.session_deferred = false;
                    }
                    UiEvent::DeviceCodeReady(dc) => {
                        let url = dc.browser_url();
                        self.login_code = Some(dc.user_code.clone());
                        self.login_url = Some(url.clone());
                        self.login_status = "Oczekiwanie na potwierdzenie w przeglądarce. Po zalogowaniu launcher przejdzie dalej automatycznie.".to_string();
                        open_url(&url);
                    }
                    UiEvent::LoginSuccess(prof) => {
                        self.busy = false;
                        self.progress_val = 0.0;
                        self.login_modal_open = false;
                        self.status_text = format!("Cześć, {}!", prof.name);
                        self.session_deferred = false;
                        self.account.set_profile(&self.services.client_id, prof);
                        self.request_account_skin();
                        check_notifications = true;
                        if self.launch_pending {
                            self.launch_pending = false;
                            trigger_play = true;
                        }
                    }
                    UiEvent::LoginCancelled if self.login_offline => {
                        // Logowanie Microsoft przerwane przejściem na konto non-premium — okno zostaje.
                    }
                    UiEvent::LoginCancelled => {
                        self.busy = false;
                        self.progress_val = 0.0;
                        self.login_modal_open = false;
                        self.launch_pending = false;
                        self.status_text = "Logowanie przerwane. Możesz spróbować ponownie.".to_string();
                    }
                    UiEvent::PackUpdated(manifest, count, is_repair) => {
                        self.busy = false;
                        self.progress_val = 0.0;
                        self.manifest = Some(manifest);
                        if is_repair {
                            self.status_text = "Naprawa zakończona. Minecraft i paczka są gotowe do gry.".to_string();
                            self.notice_text = Some("Odtworzono pliki gry i sprawdzono paczkę. Twoje ustawienia, światy i zrzuty ekranu zostały zachowane.".to_string());
                        } else if count > 0 {
                            self.status_text = format!("Paczka gotowa. Zaktualizowano {count} plików.");
                        } else {
                            self.status_text = "Paczka aktualna. Możesz grać.".to_string();
                        }
                    }
                    UiEvent::GameStarted(manifest, _count, game_arc) => {
                        self.busy = false;
                        self.progress_val = 0.0;
                        let server = manifest.server.clone();
                        self.manifest = Some(manifest);
                        self.status_text = "Gra wystartowała.".to_string();
                        self.minimize_requested = self.settings.minimize_on_play;
                        if self.minimize_requested {
                            self.player = None; // resume muted playback after draining events
                        }
                        if !self.services.discord_application_id.is_empty() {
                            if let Ok(g) = game_arc.lock() {
                                let pid = g.child.id();
                                let flag = Arc::new(AtomicBool::new(true));
                                spawn_discord_presence(
                                    self.services.discord_application_id.clone(),
                                    pid,
                                    server,
                                    flag.clone(),
                                );
                                self.discord_running = Some(flag);
                            }
                        }
                        self.running_game = Some(game_arc);
                    }
                    UiEvent::ThumbsReady => {
                        self.thumbs_busy = false;
                        self.thumbs_gen += 1;
                        rebuild_thumbs = true;
                    }
                    UiEvent::AccountHead(path) => {
                        // only if that account is still signed in
                        if self.account.profile.is_some() {
                            self.account_face = Some(path);
                        }
                    }
                    UiEvent::LauncherUpdateStatus(msg) => {
                        self.update_banner_text = Some(msg);
                    }
                    UiEvent::CustomModsLoaded(mods) => {
                        self.spawn_fetch_mod_icons(&mods);
                        self.custom_mods = mods;
                    }
                    UiEvent::ChangelogLoaded(entries) => {
                        self.changelog = entries;
                    }
                    UiEvent::CustomModIconReady(mod_id, path) => {
                        self.mod_icons.insert(mod_id, path);
                    }
                    UiEvent::ModNotificationsReceived(notifs, subs) => {
                        self.custom_mod_submissions = subs;
                        if !notifs.is_empty() {
                            let unack_ids: Vec<String> = notifs.iter().map(|n| n.id.clone()).collect();
                            let api_base = crate::custom_mods::extract_api_base(&self.services.manifest_url);
                            let token = self.account.profile.as_ref().map(|p| p.access_token.clone()).unwrap_or_default();

                            let mut summary = Vec::new();
                            for n in &notifs {
                                if n.status == "APPROVED" {
                                    summary.push(format!("Administracja zatwierdziła Twój mod: {}.", n.title));
                                } else {
                                    let reason = n.rejection_reason.as_deref().unwrap_or("Brak podanego powodu");
                                    summary.push(format!("Mod {} odrzucony. Powód: {}", n.title, reason));
                                }
                            }
                            self.notice_text = Some(summary.join("\n"));
                            self.pending_mod_notifications = notifs;
                            self.mod_notification_modal_open = true;

                            if crate::custom_mods::can_use_player_api(&token) {
                                std::thread::spawn(move || {
                                    let _ = crate::custom_mods::ack_notifications(&api_base, &token, &unack_ids);
                                });
                            }
                        }
                    }
                    UiEvent::CustomModSubmissionResult(res) => {
                        match res {
                            Ok(msg) => {
                                self.notice_text = Some(msg);
                                self.custom_mod_modal_open = false;
                                self.custom_mod_submit_title.clear();
                                self.custom_mod_submit_url.clear();
                                self.custom_mod_submit_desc.clear();
                                self.custom_mod_submit_path = None;
                            }
                            Err(err) => {
                                self.notice_text = Some(err);
                            }
                        }
                    }
                    UiEvent::LauncherUpdateReady(upd) => {
                        if let Some(u) = upd {
                            self.update_banner_text = Some(format!(
                                "Launcher {} jest gotowy. Uruchom ponownie, aby zainstalować.",
                                u.version
                            ));
                            self.pending_update = Some(u);
                        } else {
                            self.update_banner_text = Some("Masz najnowszą wersję launchera.".to_string());
                        }
                    }
                    UiEvent::JobFailed(err) => {
                        self.busy = false;
                        self.progress_val = 0.0;
                        self.launch_pending = false;
                        self.login_modal_open = false;
                        let clean = record_failure(&err);
                        self.status_text = "Nie udało się dokończyć operacji.".to_string();
                        self.notice_text = Some(clean);
                    }
                }
            }
        }
        for event in shop_events { self.on_shop_event(event, cx); }
        if refresh_stream_images { self.load_stream_previews(); }
        if changed { self.sync_background_stream(); }
        if !creator_avatars.is_empty() { self.load_avatars(creator_avatars); }
        if rebuild_thumbs {
            self.rebuild_thumb_map();
        }
        if check_notifications {
            if self.tab == NavTab::Shop { self.load_shop(); }
            self.check_membership();
            self.check_mod_notifications();
        }
        if trigger_play {
            self.start_play();
        }
        if changed {
            cx.notify();
        }
    }

    pub fn start_login(&mut self) {
        if self.busy {
            return;
        }
        if self.services.client_id.trim().is_empty() {
            // Bez logowania Microsoft w tej wersji zostaje konto non-premium.
            self.show_offline_login();
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.login_cancel_flag = Some(cancel.clone());
        self.login_modal_open = true;
        self.login_code = None;
        self.login_url = None;
        self.login_status = "Łączenie z Microsoft…".to_string();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let dc = match begin_device_login() {
                Ok(d) => d,
                Err(e) => {
                    if !cancel.load(Ordering::SeqCst) {
                        let _ = tx.send(UiEvent::JobFailed(e.to_string()));
                    }
                    return;
                }
            };
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            let _ = tx.send(UiEvent::DeviceCodeReady(dc.clone()));
            match wait_for_authorization(&dc, &cancel) {
                Ok(Some((access, refresh))) => {
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    match complete_device_login(&access, &refresh) {
                        Ok(prof) => {
                            let _ = tx.send(UiEvent::LoginSuccess(prof));
                        }
                        Err(e) => {
                            let _ = tx.send(UiEvent::JobFailed(e.to_string()));
                        }
                    }
                }
                Ok(None) => {
                    let _ = tx.send(UiEvent::LoginCancelled);
                }
                Err(e) => {
                    if !cancel.load(Ordering::SeqCst) {
                        let _ = tx.send(UiEvent::JobFailed(e.to_string()));
                    }
                }
            }
        });
    }

    /// Przełącza okno logowania na konto non-premium (przerywa czekanie na Microsoft).
    pub fn show_offline_login(&mut self) {
        if let Some(flag) = self.login_cancel_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        self.login_modal_open = true;
        self.login_offline = true;
        self.offline_error = None;
        self.offline_focus = Some(OfflineField::Name);
        self.offline_caret = Caret::all(&self.offline_name);
    }

    /// Powrót z formularza non-premium do logowania Microsoft.
    pub fn show_microsoft_login(&mut self) {
        self.offline_checking = false;
        self.offline_code.clear();
        self.offline_password.clear();
        self.login_offline = false;
        self.offline_focus = None;
        self.login_modal_open = false;
        self.start_login();
    }

    /// Zapisuje konto non-premium. Hasło sprawdza proxy przy wejściu do gry (a przy nowym koncie zakłada konto).
    pub fn submit_offline_login(&mut self) {
        if self.offline_checking { return; }
        let name = self.offline_name.trim().to_string();
        if let Err(e) = crate::microsoft::validate_offline_login(&name, &self.offline_password) {
            self.offline_error = Some(e.to_string());
            return;
        }
        let code = self.offline_code.trim().to_ascii_lowercase();
        if code.len() != 32 || !code.bytes().all(|c| c.is_ascii_hexdigit()) {
            self.offline_error = Some("Wklej 32-znakowy kod z zakładki Konto i Minecraft.".into());
            return;
        }
        let mut profile = crate::microsoft::offline_profile(&name, &self.offline_password, self.offline_register);
        self.offline_attempt += 1;
        self.offline_checking = true;
        self.offline_error = None;
        let attempt = self.offline_attempt;
        let api = crate::custom_mods::extract_api_base(&self.services.manifest_url);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = crate::session::check_offline(&api, &name, &code).map(|_| {
                if let Some(credentials) = profile.offline.as_mut() { credentials.panel_code = code; }
                profile
            }).map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::OfflineChecked(attempt, result));
        });
    }

    pub fn offline_text(&mut self, field: OfflineField) -> &mut String {
        match field {
            OfflineField::Name => &mut self.offline_name,
            OfflineField::Password => &mut self.offline_password,
            OfflineField::Code => &mut self.offline_code,
        }
    }

    /// Klawiatura w formularzu non-premium: pisanie, zaznaczanie, schowek, Tab, Enter i Esc.
    pub fn offline_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.offline_focus.filter(|_| self.login_modal_open && self.login_offline) else {
            return false;
        };
        if self.offline_checking && ks.key != "escape" { return true; }
        // Prawy Alt na Windowsie to Ctrl+Alt i pisze polskie znaki, więc nie jest skrótem.
        let command = ks.modifiers.platform || (ks.modifiers.control && !ks.modifiers.alt);
        let limit = if field == OfflineField::Name { 16 } else { 128 };
        let mut caret = self.offline_caret;
        let text = self.offline_text(field);
        let typed = match ks.key.as_str() {
            "tab" => {
                let next = match (field, ks.modifiers.shift) {
                    (OfflineField::Name, false) | (OfflineField::Code, true) => OfflineField::Password,
                    (OfflineField::Password, false) | (OfflineField::Name, true) => OfflineField::Code,
                    (OfflineField::Code, false) | (OfflineField::Password, true) => OfflineField::Name,
                };
                self.offline_caret = Caret::all(self.offline_text(next));
                self.offline_focus = Some(next);
                return true;
            }
            "enter" => {
                self.submit_offline_login();
                return true;
            }
            "escape" => {
                self.cancel_login();
                return true;
            }
            "a" if command => {
                self.offline_caret = Caret::all(text);
                return true;
            }
            key @ ("c" | "x") if command => {
                // Hasło i kod są zasłonięte, więc nie trafiają do schowka.
                let range = caret.range();
                if field == OfflineField::Name && !range.is_empty() {
                    let picked: String = text.chars().skip(range.start).take(range.len()).collect();
                    cx.write_to_clipboard(ClipboardItem::new_string(picked));
                    if key == "x" { caret.key(text, "delete", false, false); }
                }
                self.offline_caret = caret;
                return true;
            }
            "v" if command => cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default(),
            key if caret.key(text, key, ks.modifiers.shift, command) => String::new(),
            _ if command => return true,
            _ => ks.key_char.clone().unwrap_or_default(),
        };
        let typed: String = typed.chars()
            .filter(|c| !c.is_control() && (field == OfflineField::Password || c.is_ascii_alphanumeric() || *c == '_'))
            .collect();
        if !typed.is_empty() { caret.insert(text, &typed, limit); }
        self.offline_caret = caret;
        self.offline_error = None;
        true
    }

    pub fn cancel_login(&mut self) {
        self.offline_checking = false;
        self.offline_code.clear();
        if let Some(flag) = self.login_cancel_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        self.login_offline = false;
        self.offline_focus = None;
        self.offline_password.clear();
        self.login_modal_open = false;
        self.launch_pending = false;
        self.status_text = "Logowanie przerwane. Możesz spróbować ponownie.".to_string();
    }

    /// Typing anywhere in the creator window goes to its search field.
    pub fn creator_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(prompt) = &mut self.creator_prompt else { return false };
        let command = ks.modifiers.platform || ks.modifiers.control;
        let typed = match ks.key.as_str() {
            "escape" => return false,
            "backspace" => {
                prompt.search.pop();
                String::new()
            }
            "v" if command => cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default(),
            _ if command => return false,
            _ => ks.key_char.clone().unwrap_or_default(),
        };
        let free = 40usize.saturating_sub(prompt.search.chars().count());
        prompt.search.extend(typed.chars().filter(|c| !c.is_control()).take(free));
        true
    }

    pub fn answer_creator(&mut self, choice: Option<String>) {
        let Some(prompt) = self.creator_prompt.take() else { return };
        if let Some(slug) = choice {
            self.settings.creators.insert(prompt.uuid, slug.clone());
            if let Err(e) = save_settings(&self.base, &self.settings) {
                self.notice_text = Some(format!("Nie udało się zapisać ustawień: {e}"));
            }
            let _ = prompt.reply.send(slug);
        } else {
            // Dropping the sender stops the waiting launch without recording a skip.
            self.busy = false;
            self.progress_val = 0.0;
            self.status_text = "Anulowano uruchamianie gry.".into();
        }
    }

    pub fn start_play(&mut self) {
        if crate::community::remaining(self.opens_at) > 0 { return; }
        if self.busy || self.is_game_running() {
            return;
        }
        if self.account.profile.is_none() && !self.session_deferred {
            self.launch_pending = true;
            self.start_login();
            return;
        }
        self.busy = true;
        self.progress_val = 0.08;
        self.status_text = "Przygotowywanie gry…".to_string();
        let cid = self.services.client_id.clone();
        let manifest_url = self.services.manifest_url.clone();
        let game_root = self.game_root.clone();
        let creators = self.settings.creators.clone();
        let memory_gb = self.settings.memory_gb;
        let enabled_custom_mods = self.settings.enabled_custom_mods.clone();
        let current_custom_mods = self.custom_mods.clone();
        let base = self.base.clone();
        let tx = self.tx.clone();
        let mut acct = self.account.clone();

        std::thread::spawn(move || {
            let res = (|| -> anyhow::Result<Option<(Manifest, usize, RunningGame)>> {
                let _ = tx.send(UiEvent::Status("Odświeżanie sesji Microsoft…".to_string()));
                let profile = match acct.refresh(&cid) {
                    Ok(p) => {
                        let _ = tx.send(UiEvent::ProfileRefreshed(p.clone()));
                        p
                    }
                    Err(e) => {
                        if is_session_expired(&e) {
                            let _ = tx.send(UiEvent::SessionExpired);
                        } else if !is_service_unreachable(&e) {
                            let _ = tx.send(UiEvent::SessionRejected);
                        }
                        return Err(e);
                    }
                };
                let uuid = profile.id.replace('-', "").to_ascii_lowercase();
                let mut creator = creators.get(&uuid).cloned();
                if creator.is_none() {
                    let _ = tx.send(UiEvent::Status("Pobieranie listy twórców…".into()));
                    let choices = crate::creators::fetch(WEBSITE);
                    if !choices.is_empty() {
                        let (reply, answer) = std::sync::mpsc::channel();
                        let prompt = crate::creators::Prompt { uuid, choices, reply, search: String::new() };
                        if tx.send(UiEvent::CreatorPrompt(prompt)).is_err() {
                            return Ok(None);
                        }
                        let Ok(slug) = answer.recv() else { return Ok(None) };
                        creator = Some(slug);
                    }
                }
                let _ = tx.send(UiEvent::Status("Pobieranie manifestu paczki…".to_string()));
                let manifest = fetch_manifest(&manifest_url)?;
                let total_files = manifest.files.len() as u32;
                let count = sync_pack(
                    &manifest,
                    &game_root,
                    |path, idx, total| {
                        let label = if path.is_empty() { "Pobieranie plików paczki" } else { "Sprawdzanie plików paczki" };
                        let _ = tx.send(UiEvent::Status(format!("{label} · {idx} z {total}")));
                        let _ = tx.send(UiEvent::Progress(idx as u32, total as u32));
                    },
                    false,
                )?;

                // Weryfikacja i synchronizacja dozwolonych custom modów oraz usuwanie niedozwolonych
                let _ = tx.send(UiEvent::Status("Sprawdzam mody…".to_string()));
                let api_base = crate::custom_mods::extract_api_base(&manifest_url);
                let approved_mods = crate::custom_mods::fetch_custom_mods_cached(&api_base, &base)
                    .unwrap_or(current_custom_mods);
                let mods = crate::custom_mods::sync_and_enforce_mods(
                    &game_root,
                    &manifest.files,
                    &approved_mods,
                    &enabled_custom_mods,
                )?;
                if !mods.removed.is_empty() {
                    let _ = tx.send(UiEvent::Status(format!(
                        "Usunięto {} modów spoza listy dozwolonych",
                        mods.removed.len()
                    )));
                }
                if !mods.failed.is_empty() {
                    let _ = tx.send(UiEvent::Notice(format!(
                        "Nie udało się pobrać modów: {}. Gra uruchomi się bez nich.",
                        mods.failed.join(", ")
                    )));
                }
                let _ = tx.send(UiEvent::Status(
                    "Przygotowywanie Minecrafta. Pierwsze uruchomienie może potrwać dłużej…".to_string(),
                ));
                let _ = tx.send(UiEvent::Progress(total_files.max(1), total_files.max(1)));
                let (version_id, java) = install_game(&manifest, &game_root, |msg| {
                    // „Pobieranie zasobów gry · 1301/5059” — pasek idzie za tym licznikiem, a nie stoi na 100% po paczce.
                    if let Some((cur, total)) = status_fraction(msg) {
                        let _ = tx.send(UiEvent::Progress(cur, total));
                    }
                    let _ = tx.send(UiEvent::Status(msg.to_string()));
                })?;
                let _ = tx.send(UiEvent::Status("Łączenie z serwerem Zakoland…".to_string()));
                let session = crate::session::SessionRequest {
                    creator,
                    name: profile.name.clone(),
                    hwid: crate::hwid::collect(),
                    pack: manifest.version.clone(),
                    mods: crate::session::mod_hashes(&game_root)?,
                };
                let launcher_token = crate::session::request_token(&api_base, &profile, &session)?;
                let running =
                    launch_game(&manifest, &game_root, &version_id, &java, &profile, memory_gb, &launcher_token)?;
                Ok(Some((manifest, count, running)))
            })();
            crate::fastio::flush();
            match res {
                Ok(None) => return,
                Ok(Some((m, c, r))) => {
                    let _ = tx.send(UiEvent::GameStarted(m, c, Arc::new(Mutex::new(r))));
                }
                Err(e) => {
                    let _ = tx.send(UiEvent::JobFailed(e.to_string()));
                }
            }
        });
    }

    pub fn start_repair(&mut self) {
        if self.busy {
            return;
        }
        if self.is_game_running() {
            self.status_text = "Zamknij Minecrafta, aby naprawić grę.".to_string();
            return;
        }
        self.busy = true;
        self.progress_val = 0.1;
        self.status_text = "Naprawianie gry…".to_string();
        let manifest_url = self.services.manifest_url.clone();
        let game_root = self.game_root.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = (|| -> anyhow::Result<(Manifest, usize)> {
                let manifest = fetch_manifest(&manifest_url)?;
                let count = repair_game(&manifest, &game_root, |msg| {
                    let _ = tx.send(UiEvent::Status(msg.to_string()));
                })?;
                Ok((manifest, count))
            })();
            crate::fastio::flush();
            match res {
                Ok((m, c)) => {
                    let _ = tx.send(UiEvent::PackUpdated(m, c, true));
                }
                Err(e) => {
                    let _ = tx.send(UiEvent::JobFailed(e.to_string()));
                }
            }
        });
    }

    pub fn open_logs_modal(&mut self) {
        let secrets: Vec<String> = self
            .account
            .profile
            .as_ref()
            .map(|p| vec![p.access_token.clone()])
            .unwrap_or_default();
        let mut entries = collect_logs(&self.game_root, 0.0, &secrets);
        let launcher_log = self.base.join("logs/launcher.log");
        if launcher_log.is_file() {
            entries.insert(
                0,
                LogEntry {
                    name: "launcher.log".to_string(),
                    text: redact(&tail(&launcher_log), &secrets),
                },
            );
        }
        self.log_entries = entries;
        self.selected_log_idx = 0;
        self.logs_modal_open = true;
    }

    /// Shows the head saved last time at once, then fetches the current one from mc-heads.net.
    pub fn request_account_skin(&self) {
        let Some(profile) = &self.account.profile else { return };
        let id = profile.id.clone();
        let base = self.base.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Some(path) = cached_account_head(&base, &id) {
                let _ = tx.send(UiEvent::AccountHead(path));
            }
            match fetch_account_head(&base, &id) {
                Ok(path) => {
                    let _ = tx.send(UiEvent::AccountHead(path));
                }
                Err(e) => eprintln!("Awatar z mc-heads.net: {e:#}"),
            }
        });
    }

    pub fn request_thumbs(&mut self) {
        if self.thumbs_busy || self.screenshots.is_empty() {
            return;
        }
        self.thumbs_busy = true;
        let base = self.base.clone();
        let entries = self.screenshots.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            build_thumbnails(&base, &entries);
            let _ = tx.send(UiEvent::ThumbsReady);
        });
    }

    pub fn rebuild_thumb_map(&mut self) {
        self.thumb_map = self
            .screenshots
            .iter()
            .filter_map(|e| {
                let t = crate::visuals::thumb_path(&self.base, e);
                t.is_file().then(|| (e.path.clone(), t))
            })
            .collect();
    }

    pub fn step_lightbox(&mut self, delta: isize) {
        if let Some(i) = self.lightbox {
            let n = self.screenshots.len() as isize;
            if n > 0 {
                self.lightbox = Some((i as isize + delta).rem_euclid(n) as usize);
            }
        }
    }

    pub fn reload_screenshots(&mut self) {
        self.screenshots = screenshot_files(&self.game_root.join("screenshots"));
        self.request_thumbs();
    }

    fn load_avatars(&mut self, urls: Vec<String>) {
        // A pending entry prevents duplicate requests during refresh and tab changes.
        let mut missing = Vec::new();
        for url in urls {
            if crate::community::avatar_url(&url) && !self.stream_avatars.contains_key(&url) {
                self.stream_avatars.insert(url.clone(), None);
                missing.push(url);
            }
        }
        if !missing.is_empty() {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                for url in missing {
                    let image = crate::community::avatar(&url);
                    if tx.send(UiEvent::StreamAvatar(url, image)).is_err() { break; }
                }
            });
        }
    }

    fn load_stream_previews(&mut self) {
        if self.tab != NavTab::Streams { return; }
        self.load_avatars(self.channels.avatars().cloned().collect());
        if self.channels.live.is_empty() { return; }
        let tx = self.tx.clone();
        let logins: Vec<_> = self.channels.live.iter().map(|s| s.login.clone()).collect();
        std::thread::spawn(move || {
            for login in logins {
                if let Some(image) = crate::community::preview(&login) {
                    if tx.send(UiEvent::StreamPreview(login, image)).is_err() { break; }
                }
            }
        });
    }

    fn sync_background_stream(&mut self) {
        if crate::video::NATIVE && self.player.is_none() {
            // Without the player's consent there is nothing to choose from, which also stops a running stream.
            let live = if self.settings.background_stream == Some(true) { self.channels.live.as_slice() } else { &[] };
            crate::stream_player::BackgroundStream::sync(&mut self.background_stream, live);
        }
    }

    /// The one-time question about background playback waits until nothing else needs the player.
    pub(crate) fn asks_background_stream(&self) -> bool {
        crate::video::NATIVE
            && self.settings.background_stream.is_none()
            && self.signed_in()
            && self.splash_until.is_none()
            && self.running_game.is_none()
            && self.player.is_none()
            && self.lightbox.is_none()
    }

    pub(crate) fn allow_background_stream(&mut self, allow: bool) {
        self.settings.background_stream = Some(allow);
        if crate::core::save_settings(&self.base, &self.settings).is_err() {
            self.notice_text = Some("Nie udało się zapisać ustawień.".into());
        }
        self.sync_background_stream();
    }

    /// Manual playback takes priority over background playback.
    pub(crate) fn watch(&mut self, login: &str, cx: &mut Context<Self>) {
        if !crate::video::NATIVE {
            open_url(&crate::stream_player::channel_url(login));
            return;
        }
        self.background_stream = None;
        self.player = Some(cx.new(|cx| crate::stream_player::Player::new(login, cx)));
        cx.notify();
    }

    pub(crate) fn close_player(&mut self) {
        self.player = None;
        self.sync_background_stream();
    }

    pub fn set_tab(&mut self, tab: NavTab) {
        if self.tab != tab {
            self.prev_tab = self.tab;
            self.tab = tab;
            self.load_stream_previews();
            self.account_menu_open = false;
            self.nav_gen += 1;
            self.lightbox = None;
            self.close_player();
            if tab == NavTab::Shop { self.load_shop(); }
            if tab == NavTab::Screenshots {
                self.reload_screenshots();
            }
        }
    }

    /// Splash expiry and hero carousel auto-advance (called every 100 ms).
    pub fn tick_ui(&mut self, cx: &mut Context<Self>) {
        // Reload on account/directory changes and after Minecraft exits, bypassing GPUI's path cache.
        let source = self.account.profile.as_ref()
            .and_then(|p| crate::visuals::portrait_path(&self.game_root, &p.id))
            .map(|path| (path, self.running_game.is_some()));
        if source != self.portrait_source {
            let png = source.as_ref().and_then(|(path, _)| crate::visuals::read_portrait(path));
            let image = |png| Arc::new(Image::from_bytes(ImageFormat::Png, png));
            self.portrait_head = png.as_deref().and_then(crate::visuals::portrait_head).map(image);
            self.portrait = png.map(image);
            self.portrait_source = source;
            cx.notify();
        }
        if let Some(until) = self.splash_until {
            if Instant::now() >= until {
                self.splash_until = None;
                cx.notify();
            }
        }
        let idle = self.tab == NavTab::Home && !self.login_modal_open && !self.logs_modal_open && !self.changelog_modal_open && self.splash_until.is_none();
        if idle && self.hero_count() > 1 {
            self.hero_ticks += 1;
            if self.hero_ticks >= 90 {
                let next = (self.hero_slide + 1) % self.hero_count();
                self.go_slide(next);
                cx.notify();
            }
        }
    }

    /// Number of hero slides: painted scenes plus up to two latest screenshots.
    pub fn hero_count(&self) -> usize {
        let shots = self
            .screenshots
            .iter()
            .take(2)
            .filter(|e| self.thumb_map.contains_key(&e.path))
            .count();
        (self.art.len() + shots).max(1)
    }

    pub fn go_slide(&mut self, idx: usize) {
        let n = self.hero_count();
        let idx = idx % n;
        if idx != self.hero_slide {
            self.hero_prev = Some(self.hero_slide);
            self.hero_slide = idx;
            self.hero_gen += 1;
        }
        self.hero_ticks = 0;
    }

    pub fn anim_on(&self) -> bool {
        self.settings.animations
    }

    pub fn adjust_memory(&mut self, new_gb: u32) {
        let (_, max_gb) = memory_limits();
        let min_gb = 2.min(max_gb);
        self.settings.memory_gb = new_gb.clamp(min_gb, max_gb);
        let _ = save_settings(&self.base, &self.settings);
    }

    pub fn refresh_custom_mods(&mut self) {
        let tx = self.tx.clone();
        let api_base = crate::custom_mods::extract_api_base(&self.services.manifest_url);
        let base = self.base.clone();
        std::thread::spawn(move || {
            if let Ok(mods) = crate::custom_mods::fetch_custom_mods_cached(&api_base, &base) {
                let _ = tx.send(UiEvent::CustomModsLoaded(mods));
            }
        });
    }

    pub fn refresh_changelog(&self) {
        let tx = self.tx.clone();
        let api_base = crate::custom_mods::extract_api_base(&self.services.manifest_url);
        std::thread::spawn(move || {
            if let Ok(entries) = crate::changelog::fetch_changelog(&api_base) {
                let _ = tx.send(UiEvent::ChangelogLoaded(entries));
            }
        });
    }

    /// Fetched release notes, or only the installed pack's own when the API could not be reached.
    pub fn changelog_entries(&self) -> Vec<crate::changelog::ChangelogEntry> {
        if !self.changelog.is_empty() {
            return self.changelog.clone();
        }
        self.manifest
            .iter()
            .filter(|m| !m.changelog.is_empty())
            .map(|m| crate::changelog::ChangelogEntry {
                version: m.version.clone(),
                date: String::new(),
                changelog: m.changelog.clone(),
                active: true,
            })
            .collect()
    }

    pub fn check_mod_notifications(&mut self) {
        let tx = self.tx.clone();
        let api_base = crate::custom_mods::extract_api_base(&self.services.manifest_url);
        let token = self.account.profile.as_ref().map(|p| p.access_token.clone()).unwrap_or_default();
        if crate::custom_mods::can_use_player_api(&token) {
            std::thread::spawn(move || {
                if let Ok((notifs, subs)) = crate::custom_mods::fetch_notifications(&api_base, &token) {
                    let _ = tx.send(UiEvent::ModNotificationsReceived(notifs, subs));
                }
            });
        }
    }

    pub fn toggle_custom_mod(&mut self, mod_id: &str) {
        if let Some(pos) = self.settings.enabled_custom_mods.iter().position(|id| id == mod_id) {
            self.settings.enabled_custom_mods.remove(pos);
        } else {
            self.settings.enabled_custom_mods.push(mod_id.to_string());
        }
        let _ = save_settings(&self.base, &self.settings);
    }

    pub fn submit_custom_mod(&mut self, title: String, url_or_path: String, desc: String) {
        let tx = self.tx.clone();
        let api_base = crate::custom_mods::extract_api_base(&self.services.manifest_url);
        let Some(profile) = self.account.profile.as_ref() else {
            self.notice_text = Some("Zaloguj się, aby zgłosić mod.".to_string());
            return;
        };
        if profile.offline.is_some() {
            self.notice_text =
                Some("Zgłaszanie modów wymaga konta Microsoft (premium) — tylko ono potwierdza, kto wysyła mod.".to_string());
            return;
        }
        let cid = self.services.client_id.clone();
        let mut acct = self.account.clone();

        self.notice_text = Some("Wysyłam mod do administracji…".to_string());
        std::thread::spawn(move || {
            let path = PathBuf::from(&url_or_path);
            let res = acct.refresh(&cid).and_then(|p| {
                let _ = tx.send(UiEvent::ProfileRefreshed(p.clone()));
                let token = p.access_token;
                if path.is_file() {
                    crate::custom_mods::submit_custom_mod_file(&api_base, &token, &title, &desc, &path)
                } else {
                    crate::custom_mods::submit_custom_mod_link(&api_base, &token, &title, &url_or_path, &desc)
                }
                .map(|_| token)
            });
            match res {
                Ok(token) => {
                    let _ = tx.send(UiEvent::CustomModSubmissionResult(Ok("Mod wysłany do sprawdzenia.".to_string())));
                    if let Ok((notifs, subs)) = crate::custom_mods::fetch_notifications(&api_base, &token) {
                        let _ = tx.send(UiEvent::ModNotificationsReceived(notifs, subs));
                    }
                }
                Err(e) => {
                    let _ = tx.send(UiEvent::CustomModSubmissionResult(Err(format!("Błąd zgłoszenia: {e}"))));
                }
            }
        });
    }

    /// Folder gry da się zmienić tylko, gdy nic się nie pobiera i gra nie działa.
    pub fn game_dir_locked(&self) -> bool {
        self.busy || self.launch_pending || self.running_game.is_some()
    }

    /// Okno wyboru folderu, do którego ma się pobierać gra.
    pub fn choose_game_dir(&mut self, cx: &mut Context<Self>) {
        if self.game_dir_locked() {
            self.notice_text = Some("Folder gry zmienisz, gdy gra jest zamknięta i nic się nie pobiera.".to_string());
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Wybierz folder gry".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                match crate::core::choose_game_dir(&path) {
                    Ok(dir) => app.set_game_dir(Some(dir)),
                    Err(e) => app.notice_text = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ustawia folder gry (None — domyślny). Stare pliki zostają na miejscu; brakujące pobiorą się przy grze.
    pub fn set_game_dir(&mut self, dir: Option<PathBuf>) {
        if self.game_dir_locked() {
            self.notice_text = Some("Folder gry zmienisz, gdy gra jest zamknięta i nic się nie pobiera.".to_string());
            return;
        }
        let old = self.game_root.clone();
        self.settings.game_dir = dir;
        self.game_root = crate::core::game_root(&self.base, &self.settings);
        if let Err(e) = save_settings(&self.base, &self.settings) {
            self.notice_text = Some(format!("Nie udało się zapisać ustawień: {e}"));
            return;
        }
        if self.game_root != old {
            self.notice_text = Some(format!(
                "Gra będzie w {}. Brakujące pliki pobiorą się przy następnym „Graj”; poprzedni folder ({}) zostaje — światy, zrzuty i ustawienia możesz przenieść ręcznie.",
                self.game_root.display(),
                old.display()
            ));
            self.reload_screenshots();
        }
    }

    pub fn choose_custom_mod_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Wybierz plik moda .jar".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                app.custom_mod_submit_path = Some(path.clone());
                app.custom_mod_submit_url = path.to_string_lossy().to_string();
                if app.custom_mod_submit_title.is_empty() {
                    if let Some(stem) = path.file_stem() {
                        app.custom_mod_submit_title = stem.to_string_lossy().to_string();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn spawn_fetch_mod_icons(&self, mods: &[crate::custom_mods::CustomMod]) {
        let base = self.base.clone();
        let tx = self.tx.clone();
        let targets: Vec<(String, String)> = mods
            .iter()
            .filter_map(|m| m.icon_url.as_ref().map(|url| (m.id.clone(), url.clone())))
            .collect();

        if targets.is_empty() {
            return;
        }

        std::thread::spawn(move || {
            for (mod_id, url) in targets {
                if let Ok(path) = crate::visuals::cache_mod_icon(&base, &mod_id, &url) {
                    let _ = tx.send(UiEvent::CustomModIconReady(mod_id, path));
                }
            }
        });
    }
}

/// Licznik „x/y” na końcu komunikatu instalatora (np. „Pobieranie zasobów gry · 1301/5059”).
fn status_fraction(msg: &str) -> Option<(u32, u32)> {
    let tail = msg.rsplit(' ').next()?;
    let (cur, total) = tail.split_once('/')?;
    let (cur, total) = (cur.parse::<u32>().ok()?, total.parse::<u32>().ok()?);
    (total > 0).then_some((cur, total))
}

#[cfg(test)]
mod status_fraction_tests {
    use super::status_fraction;

    #[test]
    fn reads_trailing_counter() {
        assert_eq!(status_fraction("Pobieranie zasobów gry · 1301/5059"), Some((1301, 5059)));
        assert_eq!(status_fraction("Sprawdzanie bibliotek Minecrafta…"), None);
        assert_eq!(status_fraction("Pobieranie manifestu Minecraft 1.21.1…"), None);
        assert_eq!(status_fraction("x 0/0"), None);
    }
}
