use crate::art::ensure_scenes;
use crate::core::{Manifest, Settings, data_dir, fetch_manifest, load_settings, save_settings, sync_pack};
use crate::diagnostics::{
    LogEntry, ServerStatusInfo, collect_logs, queue_crash, record_failure, redact, server_status_detailed, tail, upload_pending,
};
use crate::discord_presence::spawn_discord_presence;
use crate::distribution::{Distribution, load_distribution};
use crate::microsoft::{AccountManager, DeviceCode, MinecraftProfile, begin_device_login, complete_device_login, is_service_unreachable, is_session_expired, wait_for_authorization};
use crate::minecraft::{RunningGame, install_game, launch_game, upload_skin, validate_skin_bytes};
use crate::repair::repair_game;
use crate::screenshots::{ScreenshotEntry, screenshot_files};
use crate::self_update::{PreparedUpdate, is_packaged_install, prepare_update};
use crate::system_info::memory_limits;
use crate::visuals::{build_thumbnails, fetch_account_skin, render_skin};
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
    Characters,
    Skin,
    Screenshots,
    Mods,
    Settings,
}

impl NavTab {
    pub fn title(self) -> &'static str {
        match self {
            NavTab::Home => "Graj",
            NavTab::Characters => "Postacie",
            NavTab::Skin => "Skin",
            NavTab::Screenshots => "Zrzuty ekranu",
            NavTab::Mods => "Mody",
            NavTab::Settings => "Ustawienia",
        }
    }

    pub fn nav_label(self) -> &'static str {
        match self {
            NavTab::Home => "Graj",
            NavTab::Characters => "Postacie",
            NavTab::Skin => "Skin",
            NavTab::Screenshots => "Zrzuty",
            NavTab::Mods => "Mody",
            NavTab::Settings => "Ustawienia",
        }
    }
}

pub enum UiEvent {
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
    SkinUploaded,
    ThumbsReady,
    AccountSkin(Vec<u8>, bool),
    LauncherUpdateReady(Option<PreparedUpdate>),
    LauncherUpdateStatus(String),
    CustomModsLoaded(Vec<crate::custom_mods::CustomMod>),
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
    pub server_info: Option<ServerStatusInfo>,
    // Scenery & hero carousel
    pub art: Vec<PathBuf>,
    pub hero_slide: usize,
    pub hero_prev: Option<usize>,
    pub hero_gen: u64,
    pub hero_ticks: u64,
    pub splash_until: Option<Instant>,
    pub notice_text: Option<String>,
    pub busy: bool,
    pub progress_val: f32,
    pub launch_pending: bool,
    /// A Microsoft session is stored but could not be refreshed at startup (no network); "Graj" retries it.
    pub session_deferred: bool,
    pub account_menu_open: bool,
    // Device login modal
    pub login_modal_open: bool,
    pub login_code: Option<String>,
    pub login_url: Option<String>,
    pub login_status: String,
    pub login_cancel_flag: Option<Arc<AtomicBool>>,
    /// Okno logowania w trybie konta non-premium (nick + hasło zamiast Microsoft).
    pub login_offline: bool,
    pub offline_name: String,
    pub offline_password: String,
    pub offline_register: bool,
    pub offline_focus: Option<OfflineField>,
    pub offline_error: Option<String>,
    // Logs modal
    pub logs_modal_open: bool,
    pub log_entries: Vec<LogEntry>,
    pub selected_log_idx: usize,
    // Skin state
    pub skin_path: Option<PathBuf>,
    pub skin_info: String,
    pub skin_variant: String,
    pub skin_bytes: Option<Vec<u8>>,
    pub skin_preview: Option<PathBuf>,
    pub account_front: Option<PathBuf>,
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
            server_info: None,
            art: Vec::new(),
            hero_slide: 0,
            hero_prev: None,
            hero_gen: 0,
            hero_ticks: 0,
            splash_until: None,
            notice_text: None,
            busy: false,
            progress_val: 0.0,
            launch_pending: false,
            session_deferred: false,
            account_menu_open: false,
            login_modal_open: false,
            login_code: None,
            login_url: None,
            login_status: String::new(),
            login_cancel_flag: None,
            login_offline: false,
            offline_name: String::new(),
            offline_password: String::new(),
            offline_register: false,
            offline_focus: None,
            offline_error: None,
            logs_modal_open: false,
            log_entries: Vec::new(),
            selected_log_idx: 0,
            skin_path: None,
            skin_info: "Wybierz swój skin".to_string(),
            skin_variant: "classic".to_string(),
            skin_bytes: None,
            skin_preview: None,
            account_front: None,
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
                    if tick_count % 20 == 0 {
                        app.check_running_game(cx);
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

    pub fn refresh_services(&self) {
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
        let mut check_notifications = false;
        if let Ok(rx) = self.rx.lock() {
            while let Ok(ev) = rx.try_recv() {
                changed = true;
                match ev {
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
                    UiEvent::SkinUploaded => {
                        self.busy = false;
                        self.progress_val = 0.0;
                        self.status_text = "Skin zapisany. Zobaczysz go przy kolejnym wejściu do gry.".to_string();
                        self.notice_text = Some("Skin zapisany na koncie Minecraft.".to_string());
                    }
                    UiEvent::ThumbsReady => {
                        self.thumbs_busy = false;
                        self.thumbs_gen += 1;
                        rebuild_thumbs = true;
                    }
                    UiEvent::AccountSkin(bytes, slim) => {
                        if let Ok(r) = render_skin(&self.base, &bytes, slim) {
                            self.account_front = Some(r.front);
                            self.account_face = Some(r.face);
                        }
                    }
                    UiEvent::LauncherUpdateStatus(msg) => {
                        self.update_banner_text = Some(msg);
                    }
                    UiEvent::CustomModsLoaded(mods) => {
                        self.spawn_fetch_mod_icons(&mods);
                        self.custom_mods = mods;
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
        if rebuild_thumbs {
            self.rebuild_thumb_map();
        }
        if check_notifications {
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
    }

    /// Powrót z formularza non-premium do logowania Microsoft.
    pub fn show_microsoft_login(&mut self) {
        self.login_offline = false;
        self.offline_focus = None;
        self.login_modal_open = false;
        self.start_login();
    }

    /// Zapisuje konto non-premium. Hasło sprawdza proxy przy wejściu do gry (a przy nowym koncie zakłada konto).
    pub fn submit_offline_login(&mut self) {
        let name = self.offline_name.trim().to_string();
        if let Err(e) = crate::microsoft::validate_offline_login(&name, &self.offline_password) {
            self.offline_error = Some(e.to_string());
            return;
        }
        let profile = crate::microsoft::offline_profile(&name, &self.offline_password, self.offline_register);
        self.account.set_profile(&self.services.client_id, profile);
        self.session_deferred = false;
        self.offline_password.clear();
        self.offline_error = None;
        self.offline_focus = None;
        self.login_offline = false;
        self.login_modal_open = false;
        self.account_face = None;
        self.status_text = format!("Cześć, {name}!");
        if self.launch_pending {
            self.launch_pending = false;
            self.start_play();
        }
    }

    /// Klawiatura w formularzu non-premium: litery, Backspace, Tab, Enter, wklejanie (Cmd/Ctrl+V).
    pub fn offline_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.offline_focus.filter(|_| self.login_modal_open && self.login_offline) else {
            return false;
        };
        let paste = (ks.modifiers.platform || ks.modifiers.control) && ks.key == "v";
        let text = match field {
            OfflineField::Name => &mut self.offline_name,
            OfflineField::Password => &mut self.offline_password,
        };
        let limit = if field == OfflineField::Name { 16 } else { 128 };
        match ks.key.as_str() {
            "backspace" => {
                text.pop();
            }
            "tab" => {
                self.offline_focus = Some(if field == OfflineField::Name { OfflineField::Password } else { OfflineField::Name });
            }
            "enter" => {
                self.submit_offline_login();
                return true;
            }
            "escape" => {
                self.cancel_login();
                return true;
            }
            _ if paste => {
                if let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    for ch in clip.chars().filter(|c| !c.is_control()) {
                        if text.chars().count() < limit {
                            text.push(ch);
                        }
                    }
                }
            }
            _ => {
                if ks.modifiers.platform || ks.modifiers.control {
                    return true;
                }
                if let Some(ch) = ks.key_char.as_deref() {
                    for c in ch.chars().filter(|c| !c.is_control()) {
                        let ok = field == OfflineField::Password || c.is_ascii_alphanumeric() || c == '_';
                        if ok && text.chars().count() < limit {
                            text.push(c);
                        }
                    }
                }
            }
        }
        self.offline_error = None;
        true
    }

    pub fn cancel_login(&mut self) {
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

    pub fn start_play(&mut self) {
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
        let memory_gb = self.settings.memory_gb;
        let enabled_custom_mods = self.settings.enabled_custom_mods.clone();
        let current_custom_mods = self.custom_mods.clone();
        let base = self.base.clone();
        let tx = self.tx.clone();
        let mut acct = self.account.clone();

        std::thread::spawn(move || {
            let res = (|| -> anyhow::Result<(Manifest, usize, RunningGame)> {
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
                let running = launch_game(&manifest, &game_root, &version_id, &java, &profile, memory_gb)?;
                Ok((manifest, count, running))
            })();
            crate::fastio::flush();
            match res {
                Ok((m, c, r)) => {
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

    /// Ask for a skin file with the native dialog. It is asynchronous, so the
    /// window keeps painting while the dialog is open, and it exists on every
    /// platform (the old AppleScript picker made this a macOS-only feature).
    pub fn choose_skin(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Wybierz skin".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                app.apply_skin_file(path);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn apply_skin_file(&mut self, path: PathBuf) {
        {
            match fs::read(&path).and_then(|bytes| {
                validate_skin_bytes(&bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            }) {
                Ok((w, h)) => {
                    if let Ok(bytes) = fs::read(&path) {
                        self.skin_bytes = Some(bytes);
                        self.refresh_skin_preview();
                    }
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("skin.png");
                    self.skin_info = format!("{name} ({w} × {h} px)");
                    self.skin_path = Some(path);
                }
                Err(e) => {
                    self.notice_text = Some(e.to_string());
                }
            }
        }
    }

    pub fn start_upload_skin(&mut self) {
        if self.busy {
            return;
        }
        if self.account.profile.is_none() {
            self.notice_text = Some("Zaloguj się do swojego konta, aby zmienić skin.".to_string());
            return;
        }
        if self.account.profile.as_ref().is_some_and(|p| p.offline.is_some()) {
            self.notice_text = Some("Skin Minecrafta zmienia się tylko na koncie premium. Wygląd postaci ustawisz na serwerze.".to_string());
            return;
        }
        let Some(path) = self.skin_path.clone().filter(|p| p.is_file()) else {
            self.notice_text = Some("Najpierw wybierz plik ze swoim skinem.".to_string());
            return;
        };
        self.busy = true;
        self.status_text = "Zapisywanie skina…".to_string();
        let cid = self.services.client_id.clone();
        let variant = self.skin_variant.clone();
        let tx = self.tx.clone();
        let mut acct = self.account.clone();
        std::thread::spawn(move || {
            let res = (|| -> anyhow::Result<()> {
                let prof = acct.refresh(&cid)?;
                upload_skin(&prof.access_token, &path, &variant)?;
                Ok(())
            })();
            match res {
                Ok(()) => {
                    let _ = tx.send(UiEvent::SkinUploaded);
                }
                Err(e) => {
                    let _ = tx.send(UiEvent::JobFailed(e.to_string()));
                }
            }
        });
    }

    pub fn refresh_skin_preview(&mut self) {
        if let Some(bytes) = &self.skin_bytes {
            let slim = self.skin_variant == "slim";
            self.skin_preview = render_skin(&self.base, bytes, slim).ok().map(|r| r.front);
        }
    }

    pub fn set_skin_variant(&mut self, variant: &str) {
        self.skin_variant = variant.to_string();
        self.refresh_skin_preview();
    }

    pub fn request_account_skin(&self) {
        let Some(profile) = &self.account.profile else { return };
        let id = profile.id.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Ok((bytes, slim)) = fetch_account_skin(&id) {
                let _ = tx.send(UiEvent::AccountSkin(bytes, slim));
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

    pub fn set_tab(&mut self, tab: NavTab) {
        if self.tab != tab {
            self.prev_tab = self.tab;
            self.tab = tab;
            self.account_menu_open = false;
            self.nav_gen += 1;
            self.lightbox = None;
            if tab == NavTab::Screenshots {
                self.reload_screenshots();
            }
        }
    }

    /// Splash expiry and hero carousel auto-advance (called every 100 ms).
    pub fn tick_ui(&mut self, cx: &mut Context<Self>) {
        if let Some(until) = self.splash_until {
            if Instant::now() >= until {
                self.splash_until = None;
                cx.notify();
            }
        }
        let idle = self.tab == NavTab::Home && !self.login_modal_open && !self.logs_modal_open && self.splash_until.is_none();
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
