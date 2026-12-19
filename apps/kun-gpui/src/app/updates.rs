//! One release check and download per process, shared by all desktop windows.
mod install;
mod notes;
mod view;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gpui_kit::{App, Context, Global, WeakEntity};
use kun_core::update::{self, Update, mirrors::Mirror};
use serde::{Deserialize, Serialize};

use super::KunTerminalApp;
use crate::persistence::DesktopRuntime;
pub(crate) use view::{render, render_popup};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PUBLIC_KEY: &str = env!("KUN_UPDATE_PUBLIC_KEY");
const RELEASES: &str = "https://github.com/laynotes/KunTerminal/releases";
/// Automatic checks run one minute after launch, then every two hours.
const CHECK_INTERVAL: u64 = 2 * 60 * 60;
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(60);
const CHECK_PERIOD: Duration = Duration::from_secs(CHECK_INTERVAL);

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    auto_check: bool,
    auto_download: bool,
    skipped: Option<String>,
    last_check: u64,
    /// `None` follows the UI language (mirrors on for Chinese, off otherwise);
    /// an explicit choice persists across language switches.
    use_mirrors: Option<bool>,
    /// Built-in mirror ids in the user's preferred order; empty means default.
    mirror_order: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            auto_check: true,
            auto_download: false,
            skipped: None,
            last_check: 0,
            use_mirrors: None,
            mirror_order: Vec::new(),
        }
    }
}

impl Preferences {
    fn mirrors_enabled_for(&self, english: bool) -> bool {
        self.use_mirrors.unwrap_or(!english)
    }

    fn mirrors_enabled(&self) -> bool {
        self.mirrors_enabled_for(crate::i18n::english())
    }

    fn move_mirror(&mut self, index: usize, delta: isize) -> bool {
        let mut order = update::mirrors::resolve_order(&self.mirror_order);
        let target = index as isize + delta;
        if index >= order.len() || target < 0 || target as usize >= order.len() {
            return false;
        }
        order.swap(index, target as usize);
        self.mirror_order = order.iter().map(|mirror| mirror.id.to_owned()).collect();
        true
    }
    fn due(&self, now: u64) -> bool {
        self.auto_check
            && (self.last_check == 0
                || now < self.last_check
                || now - self.last_check >= CHECK_INTERVAL)
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        let dir = path.parent().expect("updates.json has a parent");
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut temp, self)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// Do not auto-download a package that the installed edition cannot use.
fn can_install() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("APPIMAGE").is_some() && std::env::var_os("APPDIR").is_some()
    }
    #[cfg(windows)]
    {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("uninstall.exe").is_file()))
            .unwrap_or(false)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        cfg!(target_os = "macos")
    }
}

struct Package {
    _directory: tempfile::TempDir,
    path: PathBuf,
}

#[derive(Default)]
enum Activity {
    #[default]
    Idle,
    Checking,
    Downloading {
        bytes: u64,
        cancel: Arc<AtomicBool>,
    },
    Confirming,
    Preparing,
    Restarting,
}

struct Center {
    windows: Vec<WeakEntity<KunTerminalApp>>,
    path: PathBuf,
    prefs: Preferences,
    activity: Activity,
    offer: Option<Update>,
    package: Option<Arc<Package>>,
    problem: Option<String>,
    checked: bool,
    in_place: bool,
}

impl Global for Center {}

pub(crate) fn check_now(cx: &mut App) {
    if cx.has_global::<Center>() {
        Center::start_check(true, cx);
    }
}

impl Drop for Center {
    fn drop(&mut self) {
        if let Activity::Downloading { cancel, .. } = &self.activity {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl Center {
    fn new(root: &Path) -> Self {
        // Keep update options outside config.json. Updating them never reads
        // or rewrites SSH credentials or requires a saved connection.
        let path = root.join("updates.json");
        let prefs = fs::read(&path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        Self {
            windows: Vec::new(),
            path,
            prefs,
            activity: Activity::Idle,
            offer: None,
            package: None,
            problem: None,
            checked: false,
            in_place: can_install(),
        }
    }

    fn busy(&self) -> bool {
        !matches!(self.activity, Activity::Idle)
    }

    fn active_mirrors(&self) -> Vec<Mirror> {
        if self.prefs.mirrors_enabled() {
            update::mirrors::resolve_order(&self.prefs.mirror_order)
        } else {
            Vec::new()
        }
    }

    fn configure(&mut self, change: impl FnOnce(&mut Preferences)) -> bool {
        let mut prefs = self.prefs.clone();
        change(&mut prefs);
        if let Err(error) = prefs.save(&self.path) {
            self.problem = Some(format!(
                "{} {error}",
                t("无法保存更新设置。", "Could not save update settings.")
            ));
            return false;
        }
        self.prefs = prefs;
        true
    }

    fn skip(&mut self) {
        if self.busy() {
            return;
        }
        if let Some(version) = self.offer.as_ref().map(|offer| offer.version.clone())
            && self.configure(|prefs| prefs.skipped = Some(version))
        {
            self.offer = None;
            self.package = None;
            self.problem = None;
        }
    }

    fn finish_check(&mut self, result: Result<Option<Update>, String>, manual: bool) -> bool {
        self.activity = Activity::Idle;
        match result {
            Err(message) => {
                self.problem = Some(message);
                false
            }
            Ok(update) => {
                self.checked = true;
                self.problem = None;
                self.configure(|prefs| {
                    prefs.last_check = now();
                    if manual {
                        prefs.skipped = None;
                    }
                });
                let next = update.filter(|release| {
                    manual || self.prefs.skipped.as_ref() != Some(&release.version)
                });
                let unchanged = self
                    .offer
                    .as_ref()
                    .zip(next.as_ref())
                    .is_some_and(|(old, new)| {
                        old.version == new.version && old.sha256 == new.sha256
                    });
                if !unchanged {
                    self.package = None;
                }
                self.offer = next;
                self.offer.is_some() && self.package.is_none() && self.prefs.auto_download
            }
        }
    }

    fn start_check(manual: bool, cx: &mut App) {
        let state = cx.global::<Self>();
        if state.busy()
            || (!manual
                && (!state.prefs.due(now())
                    || !state.prefs.auto_check
                    || state.package.is_some()))
        {
            return;
        }
        Self::run_check(manual, cx);
    }

    /// The launch/every-two-hours timer already paces automatic checks, so it
    /// only skips while a check, download or staged package is in flight.
    fn start_scheduled_check(cx: &mut App) {
        let state = cx.global::<Self>();
        if state.busy() || state.package.is_some() {
            return;
        }
        if !state.prefs.auto_check {
            return;
        }
        Self::run_check(false, cx);
    }

    fn run_check(manual: bool, cx: &mut App) {
        if !update::valid_public_key(PUBLIC_KEY) {
            if manual {
                cx.global_mut::<Self>().problem = Some(
                    t(
                        "当前构建没有有效的更新公钥，请使用 GitHub 发布版。",
                        "Missing update verification key. Use a GitHub release build.",
                    )
                    .into(),
                );
            }
            return;
        }
        let mirrors = cx.global::<Self>().active_mirrors();
        let state = cx.global_mut::<Self>();
        state.activity = Activity::Checking;
        state.problem = None;
        let check = cx.background_executor().spawn(async move {
            update::check_with_mirrors(VERSION, PUBLIC_KEY, &mirrors)
        });
        cx.spawn(async move |cx| {
            let result = check.await;
            cx.update(|cx| {
                let auto = cx.global_mut::<Self>().finish_check(result, manual);
                if auto {
                    Self::start_download(cx);
                }
            });
        })
        .detach();
    }

    fn start_download(cx: &mut App) {
        let mirrors = cx.global::<Self>().active_mirrors();
        let state = cx.global_mut::<Self>();
        if !state.in_place || state.busy() || state.package.is_some() {
            return;
        }
        let Some(offer) = state.offer.clone() else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        state.activity = Activity::Downloading {
            bytes: 0,
            cancel: cancel.clone(),
        };
        state.problem = None;
        let (tx, rx) = async_channel::bounded::<u64>(1);
        let worker_cancel = cancel.clone();
        let worker = cx.background_executor().spawn(async move {
            let dir = tempfile::Builder::new()
                .prefix("KunTerminal-update-")
                .tempdir()
                .map_err(|e| e.to_string())?;
            let path = update::download_with_mirrors(
                &offer,
                PUBLIC_KEY,
                dir.path(),
                &worker_cancel,
                &mirrors,
                |bytes| {
                    let _ = tx.try_send(bytes);
                },
            )?;
            Ok::<_, String>(Package {
                _directory: dir,
                path,
            })
        });
        cx.spawn(async move |cx| {
            let mut last = None;
            while let Ok(progress) = rx.recv().await {
                if last.is_some_and(|at: Instant| at.elapsed() < Duration::from_millis(100)) {
                    continue;
                }
                last = Some(Instant::now());
                cx.update(|cx| {
                    if let Activity::Downloading { bytes, .. } =
                        &mut cx.global_mut::<Self>().activity
                    {
                        *bytes = progress;
                    }
                });
            }
            let result = worker.await;
            cx.update(|cx| {
                let center = cx.global_mut::<Self>();
                center.activity = Activity::Idle;
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                match result {
                    Ok(package) => center.package = Some(Arc::new(package)),
                    Err(error) => center.problem = Some(error),
                }
            });
        })
        .detach();
    }

    fn cancel(&self) {
        if let Activity::Downloading { cancel, .. } = &self.activity {
            cancel.store(true, Ordering::Release);
        }
    }
}

fn init(cx: &mut App) {
    if cx.has_global::<Center>() {
        return;
    }
    let root = cx.global::<DesktopRuntime>().config.config_dir();
    let center = Center::new(root);
    cx.set_global(center);
    if !cx.is_test() {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(FIRST_CHECK_DELAY).await;
            loop {
                cx.update(|cx| Center::start_scheduled_check(cx));
                // First launch checks after one minute, then every two hours.
                // Never block window creation.
                cx.background_executor().timer(CHECK_PERIOD).await;
            }
        })
        .detach();
    }
}

pub(super) fn register_window(cx: &mut Context<KunTerminalApp>) {
    init(cx);
    let app = cx.weak_entity();
    let center = cx.global_mut::<Center>();
    center.windows.retain(|w| w.is_upgradable());
    center.windows.push(app);
    cx.observe_global::<Center>(|_, cx| cx.notify()).detach();
}

pub(super) fn has_badge(cx: &App) -> bool {
    cx.try_global::<Center>()
        .is_some_and(|state| state.offer.is_some())
}

impl KunTerminalApp {
    /// Opens the bottom-right update notification and starts a manual check.
    /// Background checks surface the same notification once an offer arrives.
    pub(super) fn open_update_popup(&mut self, cx: &mut Context<Self>) {
        self.update_popup_open = true;
        self.update_popup_dismissed = None;
        check_now(cx);
        cx.notify();
    }

    pub(super) fn close_update_popup(&mut self, cx: &mut Context<Self>) {
        self.update_popup_open = false;
        if let Some(version) = cx
            .try_global::<Center>()
            .and_then(|state| state.offer.as_ref())
            .map(|offer| offer.version.clone())
        {
            self.update_popup_dismissed = Some(version);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
