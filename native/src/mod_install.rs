//! One-click installer for the Deadlock Panorama bridge mod (`Deadlock-Mod`).
//!
//! Locates Deadlock via Steam (`vpk::find_deadlock_root`), installs or updates the compiled
//! bridge `.vpk` in `game/citadel/addons/pakXX_dir.vpk` (from a local bundled VPK or GitHub
//! Releases), validates the archive contains `panorama/scripts/multiviewer_bridge.vjs_c`
//! before touching `addons/`, and ensures `game/citadel/gameinfo.gi` mounts `citadel/addons`.

use anyhow::{Context, Result, bail, ensure};
use bevy::prelude::Resource;
use source2_model::vpk_extract::VpkArchive;
use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) const BRIDGE_VPK_ENTRY: &str = "panorama/scripts/multiviewer_bridge.vjs_c";
const DEFAULT_MOD_DOWNLOAD_URL: &str =
    "https://github.com/Predi-i/deadlock-multiviewer/releases/latest/download/multiviewer_bridge.vpk";
const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Predi-i/deadlock-multiviewer/releases/latest";
const MAX_MOD_VPK_BYTES: u64 = 16 * 1024 * 1024;
const USER_AGENT: &str = "Deadlock-Multiviewer";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModStatusTone {
    Normal,
    Accent,
    Warn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstallOutcome {
    pub(crate) file_name: String,
    pub(crate) updated_existing: bool,
    pub(crate) patched_gameinfo: bool,
}

#[derive(Clone, Debug)]
enum ModJobResult {
    Scanned {
        deadlock_found: bool,
        installed: Option<String>,
        gameinfo_mounted: bool,
        needs_update: bool,
    },
    Installed {
        result: Result<InstallOutcome, String>,
        deadlock_running: bool,
    },
    Repaired {
        result: Result<String, String>,
        deadlock_running: bool,
    },
    Uninstalled {
        result: Result<Vec<String>, String>,
        deadlock_running: bool,
    },
}

#[derive(Clone, Debug)]
enum ModState {
    Scanning,
    DeadlockNotFound,
    NotInstalled,
    NeedsGameInfoPatch(String),
    NeedsUpdate(String),
    Installed(String),
    Busy {
        installed: Option<String>,
        label: String,
    },
    Done {
        installed: Option<String>,
        needs_restart: bool,
        message: String,
    },
    Error {
        installed: Option<String>,
        message: String,
    },
}

#[derive(Resource)]
pub(crate) struct ModInstaller {
    state: ModState,
    rx: Option<Mutex<Receiver<ModJobResult>>>,
    next_restart_check: Option<Instant>,
}

impl ModInstaller {
    pub(crate) fn spawn_initial_scan() -> Self {
        let mut installer = Self {
            state: ModState::Scanning,
            rx: None,
            next_restart_check: None,
        };
        installer.spawn_scan_thread();
        installer
    }

    pub(crate) fn refresh_scan(&mut self) {
        if self.is_busy() {
            return;
        }
        self.spawn_scan_thread();
    }

    fn spawn_scan_thread(&mut self) {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let (tx, rx) = mpsc::channel();
        self.rx = Some(Mutex::new(rx));
        let _ = thread::Builder::new()
            .name("mod-scan".to_owned())
            .spawn(move || {
                let res = match crate::vpk::find_deadlock_root() {
                    Ok(root) => {
                        let citadel = root.join("game/citadel");
                        let addons = citadel.join("addons");
                        let installed_path = detect_installed_slots(&addons).into_iter().next();
                        let installed = installed_path
                            .as_ref()
                            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
                        let gameinfo_mounted = is_gameinfo_addons_enabled(&citadel);
                        let needs_update = if let Some(path) = installed_path.as_deref()
                            && let Some(bundled) = find_local_bundled_vpk(exe_dir.as_deref())
                        {
                            is_installed_bridge_outdated(path, &bundled)
                        } else {
                            false
                        };
                        crate::session_log::info(
                            "MOD",
                            &format!(
                                "scan root={} installed={:?} gameinfo_mounted={gameinfo_mounted} needs_update={needs_update}",
                                root.display(),
                                installed
                            ),
                        );
                        ModJobResult::Scanned {
                            deadlock_found: true,
                            installed,
                            gameinfo_mounted,
                            needs_update,
                        }
                    }
                    Err(err) => {
                        crate::session_log::warn("MOD", &format!("scan failed: {err}"));
                        ModJobResult::Scanned {
                            deadlock_found: false,
                            installed: None,
                            gameinfo_mounted: false,
                            needs_update: false,
                        }
                    }
                };
                let _ = tx.send(res);
            });
    }

    pub(crate) fn poll(&mut self) {
        if let ModState::Done {
            installed: Some(name),
            needs_restart: true,
            ..
        } = &self.state
        {
            let now = Instant::now();
            if self.next_restart_check.is_none_or(|t| now >= t) {
                self.next_restart_check = Some(now + Duration::from_secs(2));
                if !crate::platform::is_deadlock_running() {
                    let name = name.clone();
                    self.state = ModState::Installed(name);
                    self.next_restart_check = None;
                }
            }
        } else if let ModState::Error {
            installed: Some(name),
            message,
        } = &self.state
            && message.contains("Close Deadlock")
        {
            let now = Instant::now();
            if self.next_restart_check.is_none_or(|t| now >= t) {
                self.next_restart_check = Some(now + Duration::from_secs(2));
                if !crate::platform::is_deadlock_running() {
                    let name = name.clone();
                    self.state = ModState::NeedsUpdate(name);
                    self.next_restart_check = None;
                }
            }
        }

        let Some(rx) = &self.rx else {
            return;
        };
        let Ok(result) = rx.lock().ok().and_then(|r| r.try_recv().ok()).ok_or(()) else {
            return;
        };
        self.rx = None;
        self.next_restart_check = None;
        let prev_installed = self.installed_name().map(str::to_owned);
        self.state = match result {
            ModJobResult::Scanned {
                deadlock_found: false,
                ..
            } => ModState::DeadlockNotFound,
            ModJobResult::Scanned {
                deadlock_found: true,
                installed: Some(name),
                gameinfo_mounted: false,
                ..
            } => ModState::NeedsGameInfoPatch(name),
            ModJobResult::Scanned {
                deadlock_found: true,
                installed: Some(name),
                gameinfo_mounted: true,
                needs_update: true,
            } => ModState::NeedsUpdate(name),
            ModJobResult::Scanned {
                deadlock_found: true,
                installed: Some(name),
                gameinfo_mounted: true,
                needs_update: false,
            } => ModState::Installed(name),
            ModJobResult::Scanned {
                deadlock_found: true,
                installed: None,
                ..
            } => ModState::NotInstalled,
            ModJobResult::Installed {
                result: Ok(out),
                deadlock_running,
            } => {
                let verb = if out.updated_existing {
                    "Updated"
                } else {
                    "Installed"
                };
                let gi = if out.patched_gameinfo {
                    " + gameinfo.gi"
                } else {
                    ""
                };
                let suffix = if deadlock_running {
                    " — restart Deadlock"
                } else {
                    " — ready for Deadlock"
                };
                crate::session_log::info(
                    "MOD",
                    &format!(
                        "{verb} {} (patched_gameinfo={}, deadlock_running={deadlock_running})",
                        out.file_name, out.patched_gameinfo
                    ),
                );
                ModState::Done {
                    installed: Some(out.file_name.clone()),
                    needs_restart: deadlock_running,
                    message: format!("{verb} ({}{gi}){suffix}", out.file_name),
                }
            }
            ModJobResult::Installed {
                result: Err(err), ..
            } => {
                crate::session_log::warn("MOD", &format!("install failed: {err}"));
                ModState::Error {
                    installed: prev_installed,
                    message: err,
                }
            }
            ModJobResult::Repaired {
                result: Ok(name),
                deadlock_running,
            } => {
                let suffix = if deadlock_running {
                    " — restart Deadlock"
                } else {
                    " — ready for Deadlock"
                };
                crate::session_log::info(
                    "MOD",
                    &format!("repaired gameinfo.gi for {name} (deadlock_running={deadlock_running})"),
                );
                ModState::Done {
                    installed: Some(name.clone()),
                    needs_restart: deadlock_running,
                    message: format!("Repaired gameinfo.gi ({name}){suffix}"),
                }
            }
            ModJobResult::Repaired {
                result: Err(err), ..
            } => {
                crate::session_log::warn("MOD", &format!("repair failed: {err}"));
                ModState::Error {
                    installed: prev_installed,
                    message: err,
                }
            }
            ModJobResult::Uninstalled {
                result: Ok(removed),
                deadlock_running,
            } => {
                crate::session_log::info("MOD", &format!("removed {:?}", removed));
                let msg = if removed.is_empty() {
                    "Mod was not installed".to_owned()
                } else if deadlock_running {
                    format!("Removed {} — restart Deadlock", removed.join(", "))
                } else {
                    format!("Removed {}", removed.join(", "))
                };
                ModState::Done {
                    installed: None,
                    needs_restart: false,
                    message: msg,
                }
            }
            ModJobResult::Uninstalled {
                result: Err(err), ..
            } => {
                crate::session_log::warn("MOD", &format!("remove failed: {err}"));
                ModState::Error {
                    installed: prev_installed,
                    message: err,
                }
            }
        };
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(self.state, ModState::Busy { .. } | ModState::Scanning)
    }

    pub(crate) fn needs_repair(&self) -> bool {
        matches!(self.state, ModState::NeedsGameInfoPatch(_))
    }

    pub(crate) fn needs_update(&self) -> bool {
        matches!(self.state, ModState::NeedsUpdate(_))
    }

    /// Returns a clickable header pill (`Setup Bridge` / `Repair Bridge` / `Update Bridge` / `Restart Deadlock`).
    pub(crate) fn header_pill(
        &self,
        bridge_connected: bool,
        in_synced_live_match: bool,
    ) -> Option<(&'static str, ModStatusTone)> {
        if let ModState::NeedsUpdate(_) = &self.state {
            return (!in_synced_live_match).then_some(("Update Bridge", ModStatusTone::Accent));
        }
        if let ModState::Busy { .. } = &self.state {
            return Some(("Updating Bridge...", ModStatusTone::Accent));
        }
        if let ModState::Done {
            installed: Some(_),
            needs_restart: true,
            ..
        } = &self.state
        {
            return Some(("Restart Deadlock", ModStatusTone::Accent));
        }
        if let ModState::Error { message, .. } = &self.state {
            let label = if message.contains("Close Deadlock") {
                "Close Deadlock to Update"
            } else {
                "Bridge Setup Error"
            };
            return Some((label, ModStatusTone::Warn));
        }
        if bridge_connected {
            return None;
        }
        match &self.state {
            ModState::NotInstalled | ModState::DeadlockNotFound => {
                Some(("Setup Bridge", ModStatusTone::Warn))
            }
            ModState::NeedsGameInfoPatch(_) => Some(("Repair Bridge", ModStatusTone::Warn)),
            ModState::Error { .. }
            | ModState::Scanning
            | ModState::Installed(_)
            | ModState::NeedsUpdate(_)
            | ModState::Busy { .. }
            | ModState::Done { .. } => None,
        }
    }

    pub(crate) fn installed_name(&self) -> Option<&str> {
        match &self.state {
            ModState::Installed(name)
            | ModState::NeedsGameInfoPatch(name)
            | ModState::NeedsUpdate(name) => Some(name.as_str()),
            ModState::Busy { installed, .. }
            | ModState::Done { installed, .. }
            | ModState::Error { installed, .. } => installed.as_deref(),
            ModState::Scanning | ModState::DeadlockNotFound | ModState::NotInstalled => None,
        }
    }

    pub(crate) fn action_button_label(&self) -> &'static str {
        match &self.state {
            ModState::Busy { .. } => "Working...",
            ModState::Scanning => "Checking...",
            ModState::NeedsGameInfoPatch(_) => "Repair",
            _ if self.installed_name().is_some() => "Update",
            _ => "Install",
        }
    }

    pub(crate) fn status_display(&self, bridge_connected: bool) -> (String, ModStatusTone) {
        if let ModState::NeedsUpdate(name) = &self.state {
            return (
                format!("Bridge update available ({name}) — click Update"),
                ModStatusTone::Warn,
            );
        }
        if let ModState::Error { message, .. } = &self.state {
            return (message.clone(), ModStatusTone::Warn);
        }
        if let ModState::Done { message, .. } = &self.state {
            return (message.clone(), ModStatusTone::Accent);
        }
        if bridge_connected && let Some(name) = self.installed_name() && !self.is_busy() {
            return (
                format!("Connected to Deadlock ({name})"),
                ModStatusTone::Accent,
            );
        }
        match &self.state {
            ModState::Scanning => ("Checking Deadlock addons...".to_owned(), ModStatusTone::Normal),
            ModState::DeadlockNotFound => (
                "Deadlock not found in Steam — install Deadlock first".to_owned(),
                ModStatusTone::Warn,
            ),
            ModState::NotInstalled => (
                "Not installed — needed to switch cameras in Deadlock".to_owned(),
                ModStatusTone::Warn,
            ),
            ModState::NeedsGameInfoPatch(name) => (
                format!("gameinfo.gi reset by Deadlock update ({name}) — click Repair"),
                ModStatusTone::Warn,
            ),
            ModState::NeedsUpdate(name) => (
                format!("Bridge update available ({name}) — click Update"),
                ModStatusTone::Warn,
            ),
            ModState::Installed(name) => (
                format!("Installed in addons ({name})"),
                ModStatusTone::Accent,
            ),
            ModState::Busy { label, .. } => (label.clone(), ModStatusTone::Accent),
            ModState::Done { message, .. } => (message.clone(), ModStatusTone::Accent),
            ModState::Error { message, .. } => (message.clone(), ModStatusTone::Warn),
        }
    }

    pub(crate) fn start_primary_action(&mut self) {
        if self.needs_repair() {
            self.start_repair();
        } else {
            self.start_install();
        }
    }

    pub(crate) fn start_repair(&mut self) {
        if self.is_busy() {
            return;
        }
        let installed = self.installed_name().map(str::to_owned);
        let name = installed.clone().unwrap_or_else(|| "pak01_dir.vpk".to_owned());
        self.state = ModState::Busy {
            installed,
            label: "Repairing gameinfo.gi...".to_owned(),
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(Mutex::new(rx));
        let _ = thread::Builder::new()
            .name("mod-repair".to_owned())
            .spawn(move || {
                let result = crate::vpk::find_deadlock_root()
                    .and_then(|root| ensure_gameinfo_addons(&root.join("game/citadel")))
                    .map(|_| name)
                    .map_err(|e| format_user_error(&e));
                let deadlock_running = crate::platform::is_deadlock_running();
                let _ = tx.send(ModJobResult::Repaired {
                    result,
                    deadlock_running,
                });
            });
    }

    pub(crate) fn start_install(&mut self) {
        if self.is_busy() {
            return;
        }
        let installed = self.installed_name().map(str::to_owned);
        let prefer_remote = installed.is_some();
        let label = if prefer_remote {
            "Downloading Deadlock-Mod update...".to_owned()
        } else {
            "Installing Deadlock-Mod...".to_owned()
        };
        self.state = ModState::Busy { installed, label };
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let (tx, rx) = mpsc::channel();
        self.rx = Some(Mutex::new(rx));
        let _ = thread::Builder::new()
            .name("mod-install".to_owned())
            .spawn(move || {
                let result = install_or_update(exe_dir.as_deref(), prefer_remote)
                    .map_err(|e| format_user_error(&e));
                let deadlock_running = crate::platform::is_deadlock_running();
                let _ = tx.send(ModJobResult::Installed {
                    result,
                    deadlock_running,
                });
            });
    }

    pub(crate) fn start_uninstall(&mut self) {
        if self.is_busy() || self.installed_name().is_none() {
            return;
        }
        let installed = self.installed_name().map(str::to_owned);
        self.state = ModState::Busy {
            installed,
            label: "Removing Deadlock-Mod...".to_owned(),
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(Mutex::new(rx));
        let _ = thread::Builder::new()
            .name("mod-uninstall".to_owned())
            .spawn(move || {
                let result = crate::vpk::find_deadlock_root()
                    .and_then(|root| uninstall_from_root(&root))
                    .map_err(|e| format_user_error(&e));
                let deadlock_running = crate::platform::is_deadlock_running();
                let _ = tx.send(ModJobResult::Uninstalled {
                    result,
                    deadlock_running,
                });
            });
    }
}

fn format_user_error(err: &anyhow::Error) -> String {
    let msg = err.to_string();
    if msg.len() > 96 {
        let mut cut = 93;
        while cut > 0 && !msg.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}...", &msg[..cut])
    } else {
        msg
    }
}

fn install_or_update(exe_dir: Option<&Path>, prefer_remote: bool) -> Result<InstallOutcome> {
    let root = crate::vpk::find_deadlock_root()
        .context("Deadlock not found in Steam. Install Deadlock or set DEADLOCK_DIR.")?;
    let addons = root.join("game/citadel/addons");
    let installed_hash = detect_installed_slots(&addons)
        .into_iter()
        .next()
        .and_then(|p| read_bridge_script_hash(&p));
    let (bytes, from_remote) = acquire_vpk_bytes(exe_dir, prefer_remote, installed_hash.as_deref())?;
    let out = install_vpk_bytes(&root, &bytes)?;
    let new_hash = read_bridge_script_hash(&addons.join(&out.file_name));
    let bundled_hash = find_local_bundled_vpk(exe_dir).and_then(|p| read_bridge_script_hash(&p));
    if from_remote && new_hash.is_some() && new_hash != bundled_hash {
        save_remote_bridge_hash(new_hash.as_deref());
    } else {
        save_remote_bridge_hash(None);
    }
    Ok(out)
}

fn acquire_vpk_bytes(
    exe_dir: Option<&Path>,
    prefer_remote: bool,
    installed_script_hash: Option<&str>,
) -> Result<(Vec<u8>, bool)> {
    let custom_url = std::env::var("DM_MOD_URL")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    if let Some(url) = custom_url {
        return Ok((download_from_explicit_url(&url)?, true));
    }

    let local_vpk = find_local_bundled_vpk(exe_dir);
    let local_hash = local_vpk.as_deref().and_then(read_bridge_script_hash);
    if !prefer_remote && let Some(path) = &local_vpk {
        return Ok((
            fs::read(path).with_context(|| format!("Reading {}", path.display()))?,
            false,
        ));
    }

    match download_from_github_release() {
        Ok(bytes) => {
            // If GitHub Release still serves the same older bridge that's already installed,
            // prefer a newer locally bundled VPK (e.g. from a freshly upgraded app package).
            if let Some(installed) = installed_script_hash
                && let Some(path) = &local_vpk
                && local_hash.as_deref() != Some(installed)
                && vpk_bytes_script_hash(&bytes).as_deref() == Some(installed)
            {
                return Ok((
                    fs::read(path).with_context(|| format!("Reading {}", path.display()))?,
                    false,
                ));
            }
            Ok((bytes, true))
        }
        Err(remote_err) => {
            if let Some(path) = local_vpk {
                Ok((
                    fs::read(&path).with_context(|| format!("Reading {}", path.display()))?,
                    false,
                ))
            } else {
                Err(remote_err)
            }
        }
    }
}

fn remote_bridge_hash_path() -> PathBuf {
    crate::platform::user_data_dir().join("bridge-remote.sha256")
}

fn load_remote_bridge_hash() -> Option<String> {
    fs::read_to_string(remote_bridge_hash_path())
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64)
}

fn save_remote_bridge_hash(hash: Option<&str>) {
    let path = remote_bridge_hash_path();
    match hash {
        Some(h) => {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&path, h);
        }
        None => {
            let _ = fs::remove_file(&path);
        }
    }
}

fn read_bridge_script_hash(vpk_path: &Path) -> Option<String> {
    let archive = VpkArchive::open(vpk_path).ok()?;
    let bytes = archive.extract_entry(BRIDGE_VPK_ENTRY).ok()?;
    Some(crate::app_update::sha256_hex(&bytes))
}

fn vpk_bytes_script_hash(bytes: &[u8]) -> Option<String> {
    let tmp = std::env::temp_dir().join(format!("dmv_vpk_hash_{}.vpk", std::process::id()));
    fs::write(&tmp, bytes).ok()?;
    let hash = read_bridge_script_hash(&tmp);
    let _ = fs::remove_file(&tmp);
    hash
}

fn is_installed_bridge_outdated(installed_vpk: &Path, bundled_vpk: &Path) -> bool {
    let (Some(inst), Some(bundled)) = (
        read_bridge_script_hash(installed_vpk),
        read_bridge_script_hash(bundled_vpk),
    ) else {
        return false;
    };
    if inst == bundled {
        return false;
    }
    // Never flag a newer GitHub-downloaded bridge as outdated relative to an older bundled copy.
    load_remote_bridge_hash().as_deref() != Some(inst.as_str())
}

fn find_local_bundled_vpk(exe_dir: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = exe_dir?;
    let mut dirs = vec![exe_dir.join("Deadlock-Mod")];
    if let Some(repo_root) = exe_dir.parent().and_then(Path::parent).and_then(Path::parent) {
        dirs.push(repo_root.join("Deadlock-Mod"));
        dirs.push(repo_root.join("Deadlock-Mod/build_mod/builds"));
    }
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        for preferred in ["multiviewer_bridge.vpk", "Deadlock-Mod.vpk"] {
            let candidate = dir.join(preferred);
            if candidate.is_file() && is_bridge_vpk(&candidate) {
                return Some(candidate);
            }
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file()
                    && path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("vpk"))
                    && is_bridge_vpk(&path)
                {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn build_http_client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .user_agent(USER_AGENT)
        .build()
        .context("Could not initialize HTTPS client")
}

fn download_from_explicit_url(url: &str) -> Result<Vec<u8>> {
    ensure!(
        url.starts_with("https://") || url.starts_with("http://"),
        "DM_MOD_URL must start with https:// or http://"
    );
    let client = build_http_client()?;
    fetch_bounded(&client, url)
}

fn download_from_github_release() -> Result<Vec<u8>> {
    let client = build_http_client()?;
    match fetch_bounded(&client, DEFAULT_MOD_DOWNLOAD_URL) {
        Ok(bytes) => return Ok(bytes),
        Err(direct_err) => {
            // Fall back to GitHub Releases API in case the release asset has a different .vpk name.
            let api_resp = client
                .get(GITHUB_LATEST_RELEASE_API)
                .header("Accept", "application/vnd.github+json")
                .send()
                .map_err(|_| direct_err)?;
            if !api_resp.status().is_success() {
                bail!("No Deadlock-Mod .vpk found in GitHub Releases yet");
            }
            let body = api_resp
                .text()
                .context("Could not read GitHub release metadata")?;
            let Some(asset_url) = extract_release_vpk_url(&body) else {
                bail!("Latest GitHub Release has no .vpk asset attached");
            };
            fetch_bounded(&client, &asset_url)
        }
    }
}

fn fetch_bounded(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>> {
    let resp = client
        .get(url)
        .send()
        .context("Download failed — check internet connection")?;
    let status = resp.status();
    if status.as_u16() == 404 {
        bail!("No Deadlock-Mod .vpk found in GitHub Releases yet");
    }
    ensure!(status.is_success(), "Download failed (HTTP {status})");
    if let Some(len) = resp.content_length() {
        ensure!(
            len <= MAX_MOD_VPK_BYTES,
            "Mod archive exceeds 16 MiB safety limit"
        );
    }
    let mut bytes = Vec::new();
    resp.take(MAX_MOD_VPK_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("Download interrupted")?;
    ensure!(
        (bytes.len() as u64) <= MAX_MOD_VPK_BYTES,
        "Mod archive exceeds 16 MiB safety limit"
    );
    ensure!(
        has_vpk_magic(&bytes),
        "Downloaded file is not a valid Source 2 VPK"
    );
    Ok(bytes)
}

fn has_vpk_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == 0x55AA_1234
}

fn extract_release_vpk_url(release_json: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(release_json).ok()?;
    let assets = parsed.get("assets")?.as_array()?;
    let mut fallback = None;
    for asset in assets {
        let name = asset.get("name")?.as_str()?;
        let url = asset.get("browser_download_url")?.as_str()?;
        if !url.starts_with("https://") {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".vpk") {
            continue;
        }
        if lower.contains("bridge") || lower.contains("multiviewer") {
            return Some(url.to_owned());
        }
        if fallback.is_none() {
            fallback = Some(url.to_owned());
        }
    }
    fallback
}

/// Parses `pakNN_dir.vpk` (`is_dir = true`) or `pakNN_NNN.vpk` (`is_dir = false`)
/// for slot numbers `01..=99`.
fn parse_pak_slot(file_name: &str) -> Option<(u8, bool)> {
    let lower = file_name.to_ascii_lowercase();
    let rest = lower.strip_prefix("pak")?.strip_suffix(".vpk")?;
    let (slot_str, suffix) = rest.split_once('_')?;
    if slot_str.len() != 2 || !slot_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let slot: u8 = slot_str.parse().ok()?;
    if !(1..=99).contains(&slot) {
        return None;
    }
    if suffix == "dir" {
        Some((slot, true))
    } else if suffix.len() == 3 && suffix.bytes().all(|b| b.is_ascii_digit()) {
        Some((slot, false))
    } else {
        None
    }
}

fn next_free_pak_name<'a>(existing_names: impl IntoIterator<Item = &'a str>) -> Result<String> {
    let mut occupied = [false; 100];
    for name in existing_names {
        if let Some((slot, _)) = parse_pak_slot(name) {
            occupied[usize::from(slot)] = true;
        }
    }
    for slot in 1..=99u8 {
        if !occupied[usize::from(slot)] {
            return Ok(format!("pak{slot:02}_dir.vpk"));
        }
    }
    bail!("All addon slots pak01..pak99 are occupied")
}

pub(crate) fn is_bridge_vpk(path: &Path) -> bool {
    VpkArchive::open(path)
        .ok()
        .is_some_and(|vpk| vpk.contains_entry(BRIDGE_VPK_ENTRY))
}

pub(crate) fn detect_installed_slots(addons_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(addons_dir) else {
        return Vec::new();
    };
    let mut matches: Vec<(u8, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some((slot, true)) = parse_pak_slot(name)
            && is_bridge_vpk(&path)
        {
            matches.push((slot, path));
        }
    }
    matches.sort_by_key(|(slot, _)| *slot);
    matches.into_iter().map(|(_, p)| p).collect()
}

pub(crate) fn find_free_pak_slot(addons_dir: &Path) -> Result<PathBuf> {
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir(addons_dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                names.push(name.to_owned());
            }
        }
    }
    let next = next_free_pak_name(names.iter().map(String::as_str))?;
    Ok(addons_dir.join(next))
}

fn is_sharing_or_lock_error(err: &std::io::Error) -> bool {
    err.kind() == ErrorKind::PermissionDenied || matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

pub(crate) fn install_vpk_bytes(deadlock_root: &Path, bytes: &[u8]) -> Result<InstallOutcome> {
    ensure!(has_vpk_magic(bytes), "File is not a valid Source 2 VPK");
    let citadel_dir = deadlock_root.join("game/citadel");
    ensure!(
        citadel_dir.is_dir(),
        "Missing game/citadel folder in Deadlock install"
    );
    let addons_dir = citadel_dir.join("addons");
    fs::create_dir_all(&addons_dir).context("Could not create game/citadel/addons folder")?;

    // Write and validate in a temporary file before touching any real addon slot.
    let tmp_path = addons_dir.join(".dmv_bridge_install.tmp");
    fs::write(&tmp_path, bytes).context("Could not write temporary mod file")?;
    let valid = is_bridge_vpk(&tmp_path);
    if !valid {
        let _ = fs::remove_file(&tmp_path);
        bail!("VPK does not contain Deadlock-Mod bridge script");
    }

    let existing = detect_installed_slots(&addons_dir);
    let updated_existing = !existing.is_empty();
    let target_path = if let Some(first) = existing.first() {
        first.clone()
    } else {
        match find_free_pak_slot(&addons_dir) {
            Ok(p) => p,
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        }
    };

    if target_path.exists() {
        let backup_path = addons_dir.join(".dmv_bridge_prev.tmp");
        let _ = fs::remove_file(&backup_path);
        if let Err(err) = fs::rename(&target_path, &backup_path) {
            let _ = fs::remove_file(&tmp_path);
            if is_sharing_or_lock_error(&err) {
                bail!("Close Deadlock first, then click Update");
            }
            return Err(err).context("Could not replace existing mod VPK");
        }
        if let Err(err) = fs::rename(&tmp_path, &target_path) {
            let _ = fs::rename(&backup_path, &target_path);
            let _ = fs::remove_file(&tmp_path);
            return Err(err).context("Could not install updated mod VPK");
        }
        let _ = fs::remove_file(&backup_path);
    } else if let Err(err) = fs::rename(&tmp_path, &target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).context("Could not install mod VPK");
    }

    // Remove any duplicate older copies of our own bridge mod in higher slots.
    for dup in existing.iter().skip(1) {
        let _ = fs::remove_file(dup);
    }

    let patched_gameinfo = ensure_gameinfo_addons(&citadel_dir)?;
    let file_name = target_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "pak01_dir.vpk".to_owned());

    Ok(InstallOutcome {
        file_name,
        updated_existing,
        patched_gameinfo,
    })
}

pub(crate) fn uninstall_from_root(deadlock_root: &Path) -> Result<Vec<String>> {
    let addons_dir = deadlock_root.join("game/citadel/addons");
    if !addons_dir.is_dir() {
        return Ok(Vec::new());
    }
    let slots = detect_installed_slots(&addons_dir);
    let mut removed = Vec::new();
    for path in slots {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Err(err) = fs::remove_file(&path) {
            if is_sharing_or_lock_error(&err) {
                bail!("Close Deadlock first, then click Remove");
            }
            return Err(err).with_context(|| format!("Could not delete {name}"));
        }
        removed.push(name);
    }
    Ok(removed)
}

/// Returns true if `gameinfo.gi` already mounts `citadel/addons` inside `SearchPaths`.
pub(crate) fn is_gameinfo_addons_enabled(citadel_dir: &Path) -> bool {
    let gi_path = citadel_dir.join("gameinfo.gi");
    let Ok(raw) = fs::read_to_string(&gi_path) else {
        return false;
    };
    matches!(patch_gameinfo_text(&raw), Ok(None))
}

/// Ensures `gameinfo.gi` mounts `citadel/addons` inside `SearchPaths`.
/// Creates a one-time `gameinfo.gi.dmv.bak` backup before modifying.
/// Returns `Ok(true)` if `gameinfo.gi` was updated, `Ok(false)` if already configured.
pub(crate) fn ensure_gameinfo_addons(citadel_dir: &Path) -> Result<bool> {
    let gi_path = citadel_dir.join("gameinfo.gi");
    if !gi_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(&gi_path).context("Could not read gameinfo.gi")?;
    let Some(patched) = patch_gameinfo_text(&raw)? else {
        return Ok(false);
    };

    let backup = citadel_dir.join("gameinfo.gi.dmv.bak");
    if !backup.exists() {
        let _ = fs::write(&backup, &raw);
    }

    let tmp = citadel_dir.join("gameinfo.gi.dmv.tmp");
    fs::write(&tmp, &patched).context("Could not write temporary gameinfo.gi")?;
    if fs::rename(&tmp, &gi_path).is_err() {
        let write_res = fs::write(&gi_path, &patched);
        let _ = fs::remove_file(&tmp);
        write_res.context("Could not update gameinfo.gi")?;
    }
    Ok(true)
}

/// Pure string transformation for `gameinfo.gi`.
///
/// Source 2 `FileSystem` rules (documented directly in Valve's `gameinfo.gi`):
/// - When no `Mod` key is present, the first `Game` path becomes `MOD`.
/// - When no `Write` key is present, the first `Game` path becomes `DEFAULT_WRITE_PATH`
///   (where Deadlock writes `console.log`, configs, and screenshots).
///
/// Therefore inserting `Game citadel/addons` above `Game citadel` on a vanilla `gameinfo.gi`
/// MUST also declare `Mod citadel` and `Write citadel` so `MOD` and `DEFAULT_WRITE_PATH`
/// stay pointed at `citadel` (matching Deadlock Mod Manager's safe layout).
///
/// Returns `Ok(None)` without modifying a single byte when `citadel/addons` is already
/// mounted before `Game citadel` and both `Mod` and `Write` search paths are declared.
fn patch_gameinfo_text(raw: &str) -> Result<Option<String>> {
    let newline = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = raw.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();

    let mut in_filesystem = false;
    let mut awaiting_fs_brace = false;
    let mut fs_depth = 0i32;

    let mut search_paths_header: Option<usize> = None;
    let mut open_brace_line: Option<usize> = None;
    let mut close_brace_line: Option<usize> = None;
    let mut sp_depth = 0i32;

    for (idx, line) in lines.iter().enumerate() {
        let code = strip_line_comment(line);
        let trimmed = code.trim();
        let key_token = trimmed.split_whitespace().next().map(|k| k.trim_matches('"'));

        if !in_filesystem {
            if awaiting_fs_brace {
                if code.contains('{') {
                    in_filesystem = true;
                    awaiting_fs_brace = false;
                    fs_depth = count_brace_delta(code);
                    if fs_depth <= 0 {
                        in_filesystem = false;
                    }
                }
                continue;
            }
            if key_token.is_some_and(|k| k.eq_ignore_ascii_case("FileSystem")) {
                if code.contains('{') {
                    in_filesystem = true;
                    fs_depth = count_brace_delta(code);
                    if fs_depth <= 0 {
                        in_filesystem = false;
                    }
                } else {
                    awaiting_fs_brace = true;
                }
            }
            continue;
        }

        let delta = count_brace_delta(code);
        if search_paths_header.is_none() {
            if key_token.is_some_and(|k| {
                k.eq_ignore_ascii_case("SearchPaths")
                    || k.to_ascii_lowercase().starts_with("searchpaths{")
            }) {
                search_paths_header = Some(idx);
                if code.contains('{') {
                    open_brace_line = Some(idx);
                    sp_depth = delta;
                    if sp_depth <= 0 {
                        close_brace_line = Some(idx);
                        break;
                    }
                }
            }
            fs_depth += delta;
            if fs_depth <= 0 {
                in_filesystem = false;
            }
            continue;
        }

        if open_brace_line.is_none() {
            if code.contains('{') {
                open_brace_line = Some(idx);
                sp_depth = delta;
                if sp_depth <= 0 {
                    close_brace_line = Some(idx);
                    break;
                }
            }
            fs_depth += delta;
            if fs_depth <= 0 {
                break;
            }
            continue;
        }

        sp_depth += delta;
        if sp_depth <= 0 {
            close_brace_line = Some(idx);
            break;
        }
    }

    let (Some(open_idx), Some(close_idx)) = (open_brace_line, close_brace_line) else {
        bail!("Could not locate FileSystem SearchPaths block in gameinfo.gi");
    };
    ensure!(
        close_idx > open_idx,
        "Unsupported single-line SearchPaths block in gameinfo.gi"
    );

    let mut addons_idx: Option<usize> = None;
    let mut citadel_idx: Option<usize> = None;
    let mut has_mod = false;
    let mut has_write = false;

    for (rel, line) in lines[open_idx..=close_idx].iter().enumerate() {
        let idx = open_idx + rel;
        let code = strip_line_comment(line);
        if let Some((key, val)) = parse_search_path_entry(code) {
            if key.eq_ignore_ascii_case("Game") {
                if val.eq_ignore_ascii_case("citadel/addons") && addons_idx.is_none() {
                    addons_idx = Some(idx);
                } else if val.eq_ignore_ascii_case("citadel") && citadel_idx.is_none() {
                    citadel_idx = Some(idx);
                }
            } else if key.eq_ignore_ascii_case("Mod") {
                has_mod = true;
            } else if key.eq_ignore_ascii_case("Write") {
                has_write = true;
            }
        }
    }

    let addons_mounted_first = match (addons_idx, citadel_idx) {
        (Some(a), Some(c)) => a < c,
        (Some(_), None) => true,
        _ => false,
    };

    if addons_mounted_first && has_mod && has_write {
        return Ok(None);
    }

    // Match indentation of the first non-empty entry line inside SearchPaths, falling back to 3 tabs.
    let indent = lines[open_idx + 1..close_idx]
        .iter()
        .find_map(|l| {
            let trimmed = l.trim();
            if trimmed.is_empty() || trimmed.starts_with("//") {
                None
            } else {
                let ws_len = l.len() - l.trim_start().len();
                Some(&l[..ws_len])
            }
        })
        .unwrap_or("\t\t\t");

    let addons_line = format!("{indent}Game\t\tcitadel/addons");
    let mod_line = format!("{indent}Mod\t\t\tcitadel");
    let write_line = format!("{indent}Write\t\tcitadel");

    let mut out = Vec::with_capacity(lines.len() + 3);
    out.extend_from_slice(&lines[..=open_idx]);
    if !addons_mounted_first {
        out.push(addons_line.as_str());
    }
    out.extend_from_slice(&lines[open_idx + 1..close_idx]);
    if !has_mod {
        out.push(mod_line.as_str());
    }
    if !has_write {
        out.push(write_line.as_str());
    }
    out.extend_from_slice(&lines[close_idx..]);
    Ok(Some(out.join(newline)))
}

fn strip_line_comment(line: &str) -> &str {
    match line.find("//") {
        Some(pos) => &line[..pos],
        None => line,
    }
}

fn count_brace_delta(code: &str) -> i32 {
    let mut delta = 0i32;
    for ch in code.chars() {
        match ch {
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn parse_search_path_entry(code: &str) -> Option<(&str, String)> {
    let mut parts = code.split_whitespace();
    let key = parts.next()?.trim_matches('"');
    let val = parts.next()?.trim_matches('"').replace('\\', "/");
    if key.is_empty() || val.is_empty() || key == "{" || key == "}" {
        return None;
    }
    Some((key, val))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pak_slot_parser_accepts_dir_and_shards_only() {
        assert_eq!(parse_pak_slot("pak01_dir.vpk"), Some((1, true)));
        assert_eq!(parse_pak_slot("PAK99_DIR.VPK"), Some((99, true)));
        assert_eq!(parse_pak_slot("pak07_000.vpk"), Some((7, false)));
        assert_eq!(parse_pak_slot("pak00_dir.vpk"), None);
        assert_eq!(parse_pak_slot("pak100_dir.vpk"), None);
        assert_eq!(parse_pak_slot("multiviewer_bridge.vpk"), None);
        assert_eq!(parse_pak_slot("pak01_dir.vpk.bak"), None);
    }

    #[test]
    fn next_free_pak_slot_skips_dir_and_orphaned_shards() {
        let name = next_free_pak_name(["pak01_dir.vpk", "pak02_000.vpk", "other.txt"]).unwrap();
        assert_eq!(name, "pak03_dir.vpk");

        let first = next_free_pak_name(["pak02_dir.vpk"]).unwrap();
        assert_eq!(first, "pak01_dir.vpk");
    }

    #[test]
    fn patch_gameinfo_inserts_addons_plus_mod_write_and_is_idempotent() {
        let vanilla = "\"GameInfo\"\r\n{\r\n\tFileSystem\r\n\t{\r\n\t\tSearchPaths\r\n\t\t{\r\n\t\t\t// Game\t\tcitadel/addons\r\n\t\t\tGame_UILanguage\t\tcitadel_*LANGUAGE*\r\n\t\t\tGame\t\t\t\tcitadel\r\n\t\t\tGame\t\t\t\tcore\r\n\t\t}\r\n\t}\r\n}\r\n";
        let patched = patch_gameinfo_text(vanilla)
            .unwrap()
            .expect("should patch vanilla gameinfo");
        assert!(patched.contains("\t\t\tGame\t\tcitadel/addons\r\n"));
        assert!(patched.contains("\t\t\tMod\t\t\tcitadel\r\n"));
        assert!(patched.contains("\t\t\tWrite\t\tcitadel\r\n"));
        // addons must come before `Game citadel`
        assert!(
            patched.find("citadel/addons").unwrap() < patched.find("Game\t\t\t\tcitadel").unwrap()
        );
        // Preserves CRLF endings.
        assert!(patched.contains("\r\n"));
        // Second pass must be a no-op.
        assert_eq!(patch_gameinfo_text(&patched).unwrap(), None);
    }

    #[test]
    fn patch_gameinfo_leaves_mod_manager_config_untouched() {
        // Real Deadlock Mod Manager + Grimoire layout must not be modified by a single byte.
        let dmm = "\"GameInfo\"\r\n{\r\n\tFileSystem\r\n\t{\r\n\t\tSearchPaths\r\n\t\t{\r\n\t\t\tGame\t\tcitadel/grimoire\r\n\t\t\tGame\t\tcitadel/addons\r\n\t\t\tGame_UILanguage\t\tcitadel_*LANGUAGE*\r\n\t\t\tGame_LowViolence\tcitadel_lv\r\n\t\t\tGame\t\t\t\tcitadel\r\n\t\t\tGame\t\t\t\tcore\r\n\t\t\tMod\t\tcitadel\r\n\t\t\tWrite\t\tcitadel\r\n\t\t\tMod\t\tcore\r\n\t\t\tWrite\t\tcore\r\n\t\t}\r\n\t}\r\n}\r\n";
        assert_eq!(patch_gameinfo_text(dmm).unwrap(), None);
    }

    #[test]
    fn patch_gameinfo_repairs_missing_mod_write_or_misordered_addons() {
        let missing_mod_write = "\"GameInfo\"\n{\n\tFileSystem\n\t{\n\t\tSearchPaths\n\t\t{\n\t\t\t\"Game\" \"citadel\\addons\"\n\t\t\tGame citadel\n\t\t}\n\t}\n}\n";
        let repaired = patch_gameinfo_text(missing_mod_write)
            .unwrap()
            .expect("must add missing Mod/Write so DEFAULT_WRITE_PATH stays citadel");
        assert!(repaired.contains("Mod\t\t\tcitadel"));
        assert!(repaired.contains("Write\t\tcitadel"));
        // Must not duplicate citadel/addons since it was already mounted first.
        assert_eq!(repaired.matches("addons").count(), 1);
        assert_eq!(patch_gameinfo_text(&repaired).unwrap(), None);

        let after_citadel = "FileSystem\n{\n\tSearchPaths\n\t{\n\t\tGame\tcitadel\n\t\tGame\tcitadel/addons\n\t\tMod\tcitadel\n\t\tWrite\tcitadel\n\t}\n}\n";
        let fixed_order = patch_gameinfo_text(after_citadel)
            .unwrap()
            .expect("addons after Game citadel must be mounted before Game citadel");
        assert!(fixed_order.find("citadel/addons").unwrap() < fixed_order.find("Game\tcitadel\n").unwrap());
        assert_eq!(patch_gameinfo_text(&fixed_order).unwrap(), None);
    }

    #[test]
    fn ensure_gameinfo_addons_creates_backup_once_in_temp_dir() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("dmv_gi_test_{unique}"));
        fs::create_dir_all(&dir).unwrap();
        let vanilla = "FileSystem\n{\n\tSearchPaths\n\t{\n\t\tGame\tcitadel\n\t}\n}\n";
        fs::write(dir.join("gameinfo.gi"), vanilla).unwrap();

        assert!(ensure_gameinfo_addons(&dir).unwrap());
        assert!(is_gameinfo_addons_enabled(&dir));
        assert_eq!(fs::read_to_string(dir.join("gameinfo.gi.dmv.bak")).unwrap(), vanilla);
        let updated = fs::read_to_string(dir.join("gameinfo.gi")).unwrap();
        assert!(updated.contains("Game\t\tcitadel/addons"));
        assert!(updated.contains("Mod\t\t\tcitadel"));
        assert!(updated.contains("Write\t\tcitadel"));
        assert!(!ensure_gameinfo_addons(&dir).unwrap());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundled_bridge_vpk_if_present_is_valid() {
        let vpk = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("Deadlock-Mod/multiviewer_bridge.vpk");
        if vpk.is_file() {
            assert!(is_bridge_vpk(&vpk), "bundled VPK must contain {BRIDGE_VPK_ENTRY}");
        }
    }

    #[test]
    fn vpk_magic_rejects_html_and_short_payloads() {
        assert!(!has_vpk_magic(b"<html>404 Not Found</html>"));
        assert!(!has_vpk_magic(&[0x34, 0x12, 0xAA, 0x55]));
        assert!(has_vpk_magic(&[
            0x34, 0x12, 0xAA, 0x55, 2, 0, 0, 0, 0, 0, 0, 0
        ]));
    }

    #[test]
    fn extract_release_vpk_url_prefers_bridge_named_asset() {
        let json = r#"{
            "assets": [
                {"name": "Deadlock-Multiviewer.zip", "browser_download_url": "https://example.com/app.zip"},
                {"name": "pak01_dir.vpk", "browser_download_url": "https://example.com/pak01_dir.vpk"},
                {"name": "multiviewer_bridge.vpk", "browser_download_url": "https://example.com/multiviewer_bridge.vpk"}
            ]
        }"#;
        assert_eq!(
            extract_release_vpk_url(json).as_deref(),
            Some("https://example.com/multiviewer_bridge.vpk")
        );
    }

    #[test]
    fn locked_update_error_stays_visible_while_bridge_is_connected() {
        let installer = ModInstaller {
            state: ModState::Error {
                installed: Some("pak02_dir.vpk".to_owned()),
                message: "Close Deadlock first, then click Update".to_owned(),
            },
            rx: None,
            next_restart_check: None,
        };
        assert_eq!(
            installer.header_pill(true, false),
            Some(("Close Deadlock to Update", ModStatusTone::Warn))
        );
        let (status, tone) = installer.status_display(true);
        assert_eq!(status, "Close Deadlock first, then click Update");
        assert_eq!(tone, ModStatusTone::Warn);
    }
}
