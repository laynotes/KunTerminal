//! One release check and download per process, shared by all desktop windows.
mod install;
mod mirror_form;
mod mirror_list;
mod notes;
mod view;

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use gpui_kit::{App, Context, Global, WeakEntity};
use kun_core::update::{
    self, DownloadProgress, DownloadResume, Update,
    mirrors::{GITHUB_ID, Mirror, Sources},
};
use serde::{Deserialize, Serialize};

use super::KunTerminalApp;
use crate::persistence::DesktopRuntime;
pub(crate) use view::{render, render_popup};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PUBLIC_KEY: &str = env!("KUN_UPDATE_PUBLIC_KEY");
const RELEASES: &str = "https://github.com/laynotes/KunTerminal/releases";
// Frequent and daily checks share one scheduler across all windows.
const CHECK_INTERVAL: u64 = 2 * 60 * 60;
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(60);
const DAILY_INTERVAL: u64 = 24 * 60 * 60;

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
    // A failed automatic request also counts for daily pacing, without
    // misrepresenting the timestamp of the last successful check in the UI.
    last_auto_failure: u64,
    /// `None` follows the UI language (mirrors on for Chinese, off otherwise);
    /// an explicit choice persists across language switches.
    use_mirrors: Option<bool>,
    /// Ordered source IDs, including GitHub once the user moves a source.
    mirror_order: Vec<String>,
    removed_mirrors: Vec<String>,
    custom_mirrors: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            auto_check: true,
            auto_download: false,
            skipped: None,
            last_check: 0,
            last_auto_failure: 0,
            use_mirrors: None,
            mirror_order: Vec::new(),
            removed_mirrors: Vec::new(),
            custom_mirrors: Vec::new(),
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

    fn ordered_sources(&self, order: &[String]) -> Sources {
        Sources::resolve(order, &self.custom_mirrors, &self.removed_mirrors)
    }

    fn sources(&self) -> Sources {
        self.ordered_sources(&self.mirror_order)
    }

    fn move_source(&mut self, index: usize, delta: isize) -> bool {
        let mut ids: Vec<_> = self
            .sources()
            .iter()
            .map(|mirror| mirror.map_or(GITHUB_ID, |m| m.id.as_ref()).to_owned())
            .collect();
        let Some(target) = index.checked_add_signed(delta) else {
            return false;
        };
        if index >= ids.len() || target >= ids.len() || target == index {
            return false;
        }
        ids.swap(index, target);
        self.mirror_order = ids;
        true
    }

    fn normalize_mirrors(&mut self) {
        self.custom_mirrors = self
            .ordered_sources(&[])
            .iter()
            .flatten()
            .filter(|m| m.is_custom())
            .map(|m| m.base.to_string())
            .collect();
        self.removed_mirrors
            .retain(|id| update::mirrors::builtin().iter().any(|m| m.id == *id));
    }

    fn daily_delay(&self, now: u64) -> Duration {
        let last = if self.last_auto_failure == 0 {
            self.last_check
        } else {
            self.last_auto_failure
        };
        // A clock correction must not prevent a check until a future date.
        if last == 0 || last > now {
            return Duration::ZERO;
        }
        Duration::from_secs(DAILY_INTERVAL.saturating_sub(now - last))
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
        progress: DownloadProgress,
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
    probes: HashMap<String, Probe>,
    next_probe: u64,
    activity: Activity,
    offer: Option<Update>,
    // Unverified bytes for this offer only. The worker owns them while downloading.
    resume: DownloadResume,
    package: Option<Arc<Package>>,
    problem: Option<String>,
    checked: bool,
    in_place: bool,
    timer: Option<gpui_kit::Task<()>>,
}

enum Probe {
    Running(u64),
    Finished(Result<Duration, String>),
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
        let mut prefs: Preferences = fs::read(&path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        prefs.normalize_mirrors();
        Self {
            windows: Vec::new(),
            path,
            prefs,
            probes: HashMap::new(),
            next_probe: 0,
            activity: Activity::Idle,
            offer: None,
            resume: DownloadResume::default(),
            package: None,
            problem: None,
            checked: false,
            in_place: can_install(),
            timer: None,
        }
    }

    fn busy(&self) -> bool {
        !matches!(self.activity, Activity::Idle)
    }

    // Keep the original failure so an already visible message follows a
    // language change in both the settings page and the update popup.
    fn localized_problem(&self) -> Option<String> {
        let mut message = crate::i18n::error(self.problem.as_deref()?);
        if !self.resume.is_empty()
            && let Some(offer) = &self.offer
        {
            let percent = (self.resume.len() as u64).saturating_mul(100) / offer.size.max(1);
            if crate::i18n::english() {
                message.push_str(&format!(" You can resume from {percent}%."));
            } else {
                message.push_str(&format!(" 可从 {percent}% 继续下载。"));
            }
        }
        Some(message)
    }

    fn active_sources(&self) -> Sources {
        if self.prefs.mirrors_enabled() {
            self.prefs.sources()
        } else {
            Sources::github_first(&[])
        }
    }

    fn save_mirror(&mut self, replacing: Option<&str>, input: &str) -> Result<(), String> {
        let mirror = Mirror::custom(input)?;
        if self
            .prefs
            .custom_mirrors
            .iter()
            .any(|url| url == &mirror.base)
        {
            return if replacing == Some(mirror.id.as_ref()) {
                Ok(())
            } else {
                Err("该镜像已添加。".into())
            };
        }
        let index = if let Some(id) = replacing {
            let index = self
                .prefs
                .custom_mirrors
                .iter()
                .position(|url| Mirror::custom(url).is_ok_and(|m| m.id == id))
                .ok_or("该镜像已被移除，请重新添加。")?;
            Some(index)
        } else {
            if self.prefs.custom_mirrors.len() >= update::mirrors::MAX_CUSTOM {
                return Err("最多可添加 8 个自定义镜像。".into());
            }
            None
        };
        if !self.configure(|p| {
            if let Some(index) = index {
                p.custom_mirrors[index] = mirror.base.into_owned();
                for id in &mut p.mirror_order {
                    if Some(id.as_str()) == replacing {
                        *id = mirror.id.to_string();
                    }
                }
            } else {
                p.custom_mirrors.push(mirror.base.into_owned());
            }
        }) {
            return Err(self.problem.clone().unwrap_or_default());
        }
        if let Some(id) = replacing {
            self.probes.remove(id);
        }
        Ok(())
    }

    fn remove_mirror(&mut self, id: &str) -> bool {
        let sources = self.prefs.sources();
        let Some(mirror) = sources.iter().flatten().find(|m| m.id == id) else {
            return false;
        };
        if !self.configure(|p| {
            p.mirror_order.retain(|entry| entry != id);
            if mirror.is_custom() {
                p.custom_mirrors.retain(|url| url != &mirror.base);
            } else {
                p.removed_mirrors.push(id.to_owned());
            }
        }) {
            return false;
        }
        self.probes.remove(id);
        true
    }

    fn test_source(mirror: Option<Mirror>, cx: &mut App) {
        let id = mirror
            .as_ref()
            .map_or(GITHUB_ID, |m| m.id.as_ref())
            .to_owned();
        let state = cx.global_mut::<Self>();
        if matches!(state.probes.get(&id), Some(Probe::Running(_))) {
            return;
        }
        state.next_probe += 1;
        let token = state.next_probe;
        state.probes.insert(id.clone(), Probe::Running(token));
        let task = cx
            .background_executor()
            .spawn(async move { update::test_source(PUBLIC_KEY, mirror.as_ref()) });
        cx.spawn(async move |cx| {
            let result = task.await;
            cx.update(|cx| cx.global_mut::<Self>().finish_probe(&id, token, result));
        })
        .detach();
    }

    fn finish_probe(&mut self, id: &str, token: u64, result: Result<Duration, String>) {
        // A source may have been edited, removed or added back while testing.
        if let Some(probe) = self.probes.get_mut(id)
            && matches!(probe, Probe::Running(active) if *active == token)
        {
            *probe = Probe::Finished(result);
        }
    }

    fn configure(&mut self, change: impl FnOnce(&mut Preferences)) -> bool {
        let mut prefs = self.prefs.clone();
        change(&mut prefs);
        if let Err(error) = prefs.save(&self.path) {
            self.problem = Some(format!("无法保存更新设置：{error}"));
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
            self.resume = DownloadResume::default();
            self.package = None;
            self.problem = None;
        }
    }

    fn finish_check(&mut self, result: Result<Option<Update>, String>, manual: bool) -> bool {
        self.activity = Activity::Idle;
        match result {
            Err(message) => {
                if !manual && !self.prefs.auto_check {
                    self.prefs.last_auto_failure = now();
                    let _ = self.prefs.save(&self.path);
                }
                self.problem = Some(message);
                false
            }
            Ok(update) => {
                self.checked = true;
                self.problem = None;
                // Keep the in-memory deadline even if preferences cannot be persisted.
                self.prefs.last_check = now();
                self.prefs.last_auto_failure = 0;
                self.configure(|prefs| {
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
                        old.version == new.version
                            && old.sha256 == new.sha256
                            && old.size == new.size
                    });
                if !unchanged {
                    self.resume = DownloadResume::default();
                    self.package = None;
                }
                self.offer = next;
                self.offer.is_some() && self.package.is_none() && self.prefs.auto_download
            }
        }
    }

    fn next_delay(&self, now: u64, frequent_delay: Duration) -> Option<Duration> {
        if self.prefs.auto_check {
            return Some(frequent_delay);
        }
        // A resident tray/Dock process resumes when a window reopens.
        if !self.windows.iter().any(|window| window.is_upgradable()) {
            return None;
        }
        let delay = self.prefs.daily_delay(now);
        if delay.is_zero() && (self.busy() || self.package.is_some()) {
            return Some(FIRST_CHECK_DELAY);
        }
        Some(delay)
    }

    fn start_check(manual: bool, cx: &mut App) {
        let state = cx.global::<Self>();
        if state.busy()
            || (!manual
                && (state.package.is_some()
                    || state.next_delay(now(), Duration::ZERO) != Some(Duration::ZERO)))
        {
            return;
        }
        Self::run_check(manual, cx);
    }

    /// Replace the one process-wide timer when the frequency changes. A
    /// completed manual check can postpone the daily deadline as well.
    fn schedule(cx: &mut App, frequent_delay: Duration) {
        if cx.is_test() || !update::valid_public_key(PUBLIC_KEY) {
            return;
        }
        let Some(delay) = cx.global::<Self>().next_delay(now(), frequent_delay) else {
            cx.global_mut::<Self>().timer = None;
            return;
        };
        let timer = cx.spawn(async move |cx| {
            cx.background_executor().timer(delay).await;
            cx.update(|cx| {
                // Detach this completed timer before replacing its slot.
                if let Some(timer) = cx.global_mut::<Self>().timer.take() {
                    timer.detach();
                }
                Self::start_check(false, cx);
                // The daily timestamp advances when the request finishes.
                // Retry a due check later if a download or install blocked it.
                if cx.global::<Self>().prefs.auto_check {
                    Self::schedule(cx, Duration::from_secs(CHECK_INTERVAL));
                } else if !matches!(cx.global::<Self>().activity, Activity::Checking) {
                    Self::schedule(cx, FIRST_CHECK_DELAY);
                }
            });
        });
        cx.global_mut::<Self>().timer = Some(timer);
    }

    fn set_auto_check(enabled: bool, cx: &mut App) {
        if cx
            .global_mut::<Self>()
            .configure(|prefs| prefs.auto_check = enabled)
        {
            Self::schedule(cx, FIRST_CHECK_DELAY);
        }
    }

    fn run_check(manual: bool, cx: &mut App) {
        if !update::valid_public_key(PUBLIC_KEY) {
            if manual {
                cx.global_mut::<Self>().problem =
                    Some("当前构建没有有效的更新公钥，请使用 GitHub 发布版。".into());
            }
            return;
        }
        let sources = cx.global::<Self>().active_sources();
        let state = cx.global_mut::<Self>();
        state.activity = Activity::Checking;
        state.problem = None;
        let check = cx
            .background_executor()
            .spawn(async move { update::check_with_sources(VERSION, PUBLIC_KEY, &sources) });
        cx.spawn(async move |cx| {
            let result = check.await;
            cx.update(|cx| {
                let auto = cx.global_mut::<Self>().finish_check(result, manual);
                if auto {
                    Self::start_download(cx);
                }
                if !cx.global::<Self>().prefs.auto_check {
                    Self::schedule(cx, FIRST_CHECK_DELAY);
                }
            });
        })
        .detach();
    }

    fn start_download(cx: &mut App) {
        let sources = cx.global::<Self>().active_sources();
        let state = cx.global_mut::<Self>();
        if !state.in_place || state.busy() || state.package.is_some() {
            return;
        }
        let Some(offer) = state.offer.clone() else {
            return;
        };
        let mut resume = std::mem::take(&mut state.resume);
        let cancel = Arc::new(AtomicBool::new(false));
        state.activity = Activity::Downloading {
            progress: DownloadProgress {
                source: sources
                    .iter()
                    .next()
                    .flatten()
                    .map_or("GitHub".into(), |mirror| mirror.name.clone()),
                bytes: resume.len() as u64,
                attempt: 1,
            },
            cancel: cancel.clone(),
        };
        state.problem = None;
        let (tx, rx) = async_channel::bounded(1);
        let worker = cx.background_executor().spawn(async move {
            let result = tempfile::Builder::new()
                .prefix("KunTerminal-update-")
                .tempdir()
                .map_err(|e| format!("无法创建更新临时目录：{e}"))
                .and_then(|dir| {
                    let path = update::download_resumable(
                        &offer,
                        PUBLIC_KEY,
                        dir.path(),
                        &cancel,
                        &sources,
                        &mut resume,
                        |progress| {
                            let _ = tx.force_send(progress);
                        },
                    )?;
                    Ok(Package {
                        _directory: dir,
                        path,
                    })
                });
            (result, resume)
        });
        cx.spawn(async move |cx| {
            while let Ok(latest) = rx.recv().await {
                cx.update(|cx| {
                    if let Activity::Downloading { progress, .. } =
                        &mut cx.global_mut::<Self>().activity
                    {
                        *progress = latest;
                    }
                });
            }
            let (result, resume) = worker.await;
            cx.update(|cx| cx.global_mut::<Self>().finish_download(result, resume));
        })
        .detach();
    }

    fn finish_download(&mut self, result: Result<Package, String>, resume: DownloadResume) {
        let Activity::Downloading { cancel, .. } = &self.activity else {
            return;
        };
        let cancelled = cancel.load(Ordering::Acquire);
        self.activity = Activity::Idle;
        if cancelled {
            return;
        }
        match result {
            Ok(package) => self.package = Some(Arc::new(package)),
            Err(error) => {
                self.resume = resume;
                self.problem = Some(error);
            }
        }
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
}

pub(super) fn register_window(window: &mut gpui_kit::Window, cx: &mut Context<KunTerminalApp>) {
    init(cx);
    let app = cx.weak_entity();
    let center = cx.global_mut::<Center>();
    center.windows.retain(|w| w.is_upgradable());
    center.windows.push(app);
    if center.timer.is_none() {
        Center::schedule(cx, FIRST_CHECK_DELAY);
    }
    // A machine may have slept through the scheduled wall-clock deadline.
    cx.observe_window_activation(window, |_, window, cx| {
        if window.is_window_active() && !cx.global::<Center>().prefs.auto_check {
            Center::schedule(cx, FIRST_CHECK_DELAY);
        }
    })
    .detach();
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
