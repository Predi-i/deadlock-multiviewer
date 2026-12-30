//! Non-blocking GitHub Releases update checker and one-click updater.
//!
//! - Runs one lightweight check on startup (skipped in `--benchmark` or `DM_NO_UPDATE_CHECK=1`).
//! - On Inno Setup installs (`unins000.exe` beside the executable), downloads the release
//!   installer with live progress, verifies SHA-256 against `SHA256SUMS.txt` when published,
//!   launches the installer silently with `/CLOSEAPPLICATIONS /RESTARTAPPLICATIONS`, and exits.
//! - On portable/dev builds, opens the GitHub Release page in the default browser while
//!   preserving all user settings and hotkeys in `%LOCALAPPDATA%\DeadlockMultiviewer`.

use anyhow::{Context, Result, bail, ensure};
use bevy::prelude::Resource;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    process::Command,
    sync::{
        Mutex,
        mpsc::{self, Receiver},
    },
    thread,
    time::Duration,
};

pub(crate) const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Predi-i/deadlock-multiviewer/releases/latest";
const ALLOWED_HTML_PREFIX: &str = "https://github.com/Predi-i/deadlock-multiviewer/";
const ALLOWED_DOWNLOAD_PREFIX: &str =
    "https://github.com/Predi-i/deadlock-multiviewer/releases/download/";
const MAX_INSTALLER_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB safety cap
const MAX_CHECKSUMS_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstallKind {
    Installer,
    Portable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReleaseInfo {
    pub(crate) version: String,
    pub(crate) html_url: String,
    pub(crate) setup_url: Option<String>,
    pub(crate) setup_name: Option<String>,
    pub(crate) checksums_url: Option<String>,
}

#[derive(Clone, Debug)]
enum UpdateEvent {
    Checked {
        manual: bool,
        result: Result<Option<ReleaseInfo>, String>,
    },
    Progress {
        received: u64,
        total: Option<u64>,
    },
    Launching(String),
    DownloadError {
        release: ReleaseInfo,
        message: String,
    },
}

#[derive(Clone, Debug)]
enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
        received: u64,
        total: Option<u64>,
    },
    Launching(String),
    Error {
        release: Option<ReleaseInfo>,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateStatusTone {
    Normal,
    Accent,
    Warn,
}

#[derive(Resource)]
pub(crate) struct AppUpdater {
    install_kind: InstallKind,
    state: UpdateState,
    rx: Option<Mutex<Receiver<UpdateEvent>>>,
    pub(crate) dismissed_header: bool,
    pub(crate) exit_requested: bool,
}

impl AppUpdater {
    pub(crate) fn spawn_startup(enable_auto_check: bool) -> Self {
        let install_kind = detect_install_kind();
        let mut updater = Self {
            install_kind,
            state: UpdateState::Idle,
            rx: None,
            dismissed_header: false,
            exit_requested: false,
        };
        let disabled_env = std::env::var("DM_NO_UPDATE_CHECK")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        if enable_auto_check && !disabled_env {
            updater.spawn_check(false);
        }
        updater
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(
            self.state,
            UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Launching(_)
        )
    }

    pub(crate) fn available_release(&self) -> Option<&ReleaseInfo> {
        match &self.state {
            UpdateState::Available(r) | UpdateState::Downloading { release: r, .. } => Some(r),
            UpdateState::Error {
                release: Some(r), ..
            } => Some(r),
            _ => None,
        }
    }

    /// Returns a short header pill label (`Update vX.Y.Z` / `Downloading 45%...` / `Restarting...`).
    pub(crate) fn header_pill(&self) -> Option<String> {
        match &self.state {
            UpdateState::Available(r) if !self.dismissed_header => {
                Some(format!("Update v{}", r.version))
            }
            UpdateState::Downloading {
                received, total, ..
            } => Some(match total.filter(|&t| t > 0) {
                Some(t) => {
                    let pct = ((*received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                    format!("Updating {pct:.0}%...")
                }
                None => format!("Updating {:.1} MB...", *received as f64 / 1_048_576.0),
            }),
            UpdateState::Launching(_) => Some("Restarting...".to_owned()),
            _ => None,
        }
    }

    pub(crate) fn action_button_label(&self) -> &'static str {
        match &self.state {
            UpdateState::Checking => "Checking...",
            UpdateState::Downloading { .. } => "Downloading...",
            UpdateState::Launching(_) => "Restarting...",
            UpdateState::Available(r)
            | UpdateState::Error {
                release: Some(r), ..
            } => {
                if self.install_kind == InstallKind::Installer && r.setup_url.is_some() {
                    "Update Now"
                } else {
                    "Download"
                }
            }
            _ => "Check",
        }
    }

    pub(crate) fn status_display(&self) -> (String, UpdateStatusTone) {
        match &self.state {
            UpdateState::Idle => (
                format!("v{CURRENT_VERSION} · GitHub Releases"),
                UpdateStatusTone::Normal,
            ),
            UpdateState::Checking => (
                format!("v{CURRENT_VERSION} · Checking GitHub Releases..."),
                UpdateStatusTone::Normal,
            ),
            UpdateState::UpToDate => (
                format!("v{CURRENT_VERSION} · Up to date"),
                UpdateStatusTone::Accent,
            ),
            UpdateState::Available(r) => {
                let mode = if self.install_kind == InstallKind::Installer && r.setup_url.is_some() {
                    "ready to install"
                } else {
                    "open GitHub Release"
                };
                (
                    format!("v{} available (current v{CURRENT_VERSION}) — {mode}", r.version),
                    UpdateStatusTone::Accent,
                )
            }
            UpdateState::Downloading {
                release,
                received,
                total,
            } => {
                let progress = match total.filter(|&t| t > 0) {
                    Some(t) => {
                        let pct = ((*received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                        format!("{pct:.0}% ({:.1}/{:.1} MB)", *received as f64 / 1_048_576.0, t as f64 / 1_048_576.0)
                    }
                    None => format!("{:.1} MB", *received as f64 / 1_048_576.0),
                };
                (
                    format!("Downloading v{} · {progress}", release.version),
                    UpdateStatusTone::Accent,
                )
            }
            UpdateState::Launching(ver) => (
                format!("Launching v{ver} installer..."),
                UpdateStatusTone::Accent,
            ),
            UpdateState::Error { message, .. } => (message.clone(), UpdateStatusTone::Warn),
        }
    }

    pub(crate) fn trigger_primary_action(&mut self) {
        if self.is_busy() {
            return;
        }
        if let Some(release) = self.available_release().cloned() {
            if self.install_kind == InstallKind::Installer
                && let Some(setup_url) = release.setup_url.clone()
                && let Some(setup_name) = release.setup_name.clone()
            {
                self.spawn_download_and_install(release, setup_url, setup_name);
            } else {
                crate::session_log::info("UPDATE", &format!("opening release page {}", release.html_url));
                let _ = crate::platform::open_url(&release.html_url);
            }
        } else {
            self.spawn_check(true);
        }
    }

    fn spawn_check(&mut self, manual: bool) {
        if manual {
            self.state = UpdateState::Checking;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(Mutex::new(rx));
        let _ = thread::Builder::new()
            .name("app-update-check".to_owned())
            .spawn(move || {
                let result = fetch_latest_release().map_err(|e| format_short_err(&e));
                let _ = tx.send(UpdateEvent::Checked { manual, result });
            });
    }

    fn spawn_download_and_install(
        &mut self,
        release: ReleaseInfo,
        setup_url: String,
        setup_name: String,
    ) {
        self.state = UpdateState::Downloading {
            release: release.clone(),
            received: 0,
            total: None,
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(Mutex::new(rx));
        let _ = thread::Builder::new()
            .name("app-update-download".to_owned())
            .spawn(move || {
                match download_and_launch_installer(&release, &setup_url, &setup_name, &tx) {
                    Ok(()) => {
                        let _ = tx.send(UpdateEvent::Launching(release.version.clone()));
                    }
                    Err(err) => {
                        crate::session_log::warn("UPDATE", &format!("update install failed: {err:#}"));
                        let _ = tx.send(UpdateEvent::DownloadError {
                            release,
                            message: format_short_err(&err),
                        });
                    }
                }
            });
    }

    pub(crate) fn poll(&mut self) {
        let Some(rx_mutex) = &self.rx else {
            return;
        };
        let mut events = Vec::new();
        if let Ok(rx) = rx_mutex.lock() {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        let mut clear_rx = false;
        for ev in events {
            match ev {
                UpdateEvent::Checked { manual, result } => {
                    clear_rx = true;
                    match result {
                        Ok(Some(release)) => {
                            crate::session_log::info(
                                "UPDATE",
                                &format!("new version available: v{} (current v{CURRENT_VERSION})", release.version),
                            );
                            self.dismissed_header = false;
                            self.state = UpdateState::Available(release);
                        }
                        Ok(None) => {
                            if manual {
                                self.state = UpdateState::UpToDate;
                            } else {
                                self.state = UpdateState::Idle;
                            }
                        }
                        Err(msg) => {
                            if manual {
                                crate::session_log::warn("UPDATE", &format!("manual check failed: {msg}"));
                                self.state = UpdateState::Error {
                                    release: None,
                                    message: msg,
                                };
                            } else {
                                self.state = UpdateState::Idle;
                            }
                        }
                    }
                }
                UpdateEvent::Progress { received, total } => {
                    if let UpdateState::Downloading {
                        received: r,
                        total: t,
                        ..
                    } = &mut self.state
                    {
                        *r = received;
                        *t = total;
                    }
                }
                UpdateEvent::Launching(ver) => {
                    clear_rx = true;
                    crate::session_log::info("UPDATE", &format!("installer launched for v{ver}, exiting app"));
                    self.state = UpdateState::Launching(ver);
                    self.exit_requested = true;
                }
                UpdateEvent::DownloadError { release, message } => {
                    clear_rx = true;
                    self.state = UpdateState::Error {
                        release: Some(release),
                        message,
                    };
                }
            }
        }
        if clear_rx {
            self.rx = None;
        }
    }
}

fn detect_install_kind() -> InstallKind {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
        && dir.join("unins000.exe").is_file()
    {
        return InstallKind::Installer;
    }
    InstallKind::Portable
}

fn build_http_client(read_timeout_secs: u64) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(read_timeout_secs))
        .user_agent(format!("Deadlock-Multiviewer/{CURRENT_VERSION}"))
        .build()
        .context("Failed to initialize HTTP client")
}

fn fetch_latest_release() -> Result<Option<ReleaseInfo>> {
    let client = build_http_client(10)?;
    let resp = client
        .get(GITHUB_LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .context("Could not reach GitHub Releases")?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    ensure!(
        resp.status().is_success(),
        "GitHub Releases returned HTTP {}",
        resp.status().as_u16()
    );
    let body = resp.text().context("Failed to read GitHub Releases response")?;
    Ok(parse_release_json(&body, CURRENT_VERSION))
}

fn download_and_launch_installer(
    release: &ReleaseInfo,
    setup_url: &str,
    setup_name: &str,
    tx: &mpsc::Sender<UpdateEvent>,
) -> Result<()> {
    ensure!(
        setup_url.starts_with(ALLOWED_DOWNLOAD_PREFIX),
        "Refused unexpected installer URL"
    );
    let safe_name = Path::new(setup_name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.to_ascii_lowercase().ends_with(".exe") && !n.contains(".."))
        .context("Invalid installer filename")?;

    let client = build_http_client(600)?;

    // Fetch SHA256SUMS.txt first when published so we verify integrity before executing anything.
    let expected_sha256 = if let Some(cs_url) = release.checksums_url.as_deref() {
        ensure!(
            cs_url.starts_with(ALLOWED_DOWNLOAD_PREFIX),
            "Refused unexpected checksums URL"
        );
        let resp = client
            .get(cs_url)
            .send()
            .context("Failed to download SHA256SUMS.txt")?;
        ensure!(resp.status().is_success(), "Could not fetch SHA256SUMS.txt");
        let mut buf = Vec::new();
        resp.take(MAX_CHECKSUMS_BYTES + 1)
            .read_to_end(&mut buf)
            .context("Failed to read SHA256SUMS.txt")?;
        let text = String::from_utf8_lossy(&buf);
        parse_sha256sums(&text, safe_name)
    } else {
        None
    };

    let mut resp = client
        .get(setup_url)
        .send()
        .context("Failed to download installer")?;
    ensure!(
        resp.status().is_success(),
        "Installer download returned HTTP {}",
        resp.status().as_u16()
    );
    let total = resp.content_length();
    if let Some(len) = total {
        ensure!(len <= MAX_INSTALLER_BYTES, "Installer exceeds size safety limit");
    }

    let update_dir = std::env::temp_dir().join("DeadlockMultiviewer-Update");
    fs::create_dir_all(&update_dir).context("Could not create temp update folder")?;
    let dest_path = update_dir.join(safe_name);
    let part_path = update_dir.join(format!("{safe_name}.part"));
    let _ = fs::remove_file(&part_path);

    let mut file = File::create(&part_path).context("Could not create temp installer file")?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut received = 0u64;
    let mut last_reported = 0u64;
    loop {
        let n = resp.read(&mut buf).context("Installer download interrupted")?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > MAX_INSTALLER_BYTES {
            drop(file);
            let _ = fs::remove_file(&part_path);
            bail!("Installer exceeds size safety limit");
        }
        file.write_all(&buf[..n])
            .context("Could not write installer to disk")?;
        hasher.update(&buf[..n]);
        if received - last_reported >= 256 * 1024 || total.is_some_and(|t| received >= t) {
            last_reported = received;
            let _ = tx.send(UpdateEvent::Progress { received, total });
        }
    }
    file.flush()?;
    drop(file);

    let actual_sha = hasher.finalize_hex();
    if let Some(expected) = expected_sha256
        && !actual_sha.eq_ignore_ascii_case(&expected)
    {
        let _ = fs::remove_file(&part_path);
        bail!("Installer SHA-256 checksum mismatch");
    }

    let _ = fs::remove_file(&dest_path);
    fs::rename(&part_path, &dest_path).context("Could not finalize downloaded installer")?;

    Command::new(&dest_path)
        .args(["/SP-", "/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
        .spawn()
        .context("Could not launch downloaded installer")?;
    Ok(())
}

fn format_short_err(err: &anyhow::Error) -> String {
    let msg = err.to_string();
    if msg.len() > 88 {
        let mut cut = 85;
        while cut > 0 && !msg.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}...", &msg[..cut])
    } else {
        msg
    }
}

/// Parses GitHub `/releases/latest` JSON and returns `Some(ReleaseInfo)` only if
/// the release is non-draft, non-prerelease, strictly newer than `current_version`,
/// and points to the official repository.
pub(crate) fn parse_release_json(json_str: &str, current_version: &str) -> Option<ReleaseInfo> {
    let parsed: serde_json::Value = serde_json::from_str(json_str).ok()?;
    if parsed.get("draft").and_then(|v| v.as_bool()).unwrap_or(false)
        || parsed
            .get("prerelease")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    {
        return None;
    }
    let tag = parsed.get("tag_name")?.as_str()?.trim();
    let version = tag.strip_prefix('v').or_else(|| tag.strip_prefix('V')).unwrap_or(tag);
    if !is_newer_version(current_version, version) {
        return None;
    }
    let html_url = parsed
        .get("html_url")
        .and_then(|v| v.as_str())
        .filter(|u| u.starts_with(ALLOWED_HTML_PREFIX))?
        .to_owned();

    let mut setup_url = None;
    let mut setup_name = None;
    let mut checksums_url = None;
    if let Some(assets) = parsed.get("assets").and_then(|a| a.as_array()) {
        for asset in assets {
            let Some(name) = asset.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(url) = asset.get("browser_download_url").and_then(|v| v.as_str()) else {
                continue;
            };
            if !url.starts_with(ALLOWED_DOWNLOAD_PREFIX) {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if setup_url.is_none()
                && lower.ends_with(".exe")
                && (lower.contains("setup") || lower.contains("installer"))
            {
                setup_url = Some(url.to_owned());
                setup_name = Some(name.to_owned());
            } else if checksums_url.is_none() && lower == "sha256sums.txt" {
                checksums_url = Some(url.to_owned());
            }
        }
    }

    Some(ReleaseInfo {
        version: version.to_owned(),
        html_url,
        setup_url,
        setup_name,
        checksums_url,
    })
}

fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let trimmed = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim());
    // Reject pre-release tags like `0.2.0-beta.1` for stable auto-updates.
    if trimmed.contains('-') {
        return None;
    }
    let core = trimmed.split('+').next()?;
    let mut parts = core.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch: u32 = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub(crate) fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub(crate) fn parse_sha256sums(content: &str, file_name: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim().trim_start_matches('*');
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && rest.eq_ignore_ascii_case(file_name)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Minimal pure-Rust SHA-256 (FIPS 180-4) — avoids adding any Cargo dependency.
// ---------------------------------------------------------------------------

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize_hex()
}

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.total_len = self.total_len.wrapping_add(input.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(input.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&input[..take]);
            self.buf_len += take;
            input = &input[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        for chunk in input.chunks_exact(64) {
            let block: [u8; 64] = chunk.try_into().unwrap();
            self.compress(&block);
        }
        let rem = input.chunks_exact(64).remainder();
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        let pad_zeros = if self.buf_len <= 56 {
            56 - self.buf_len
        } else {
            120 - self.buf_len
        };
        let zeros = [0u8; 64];
        let mut rem = pad_zeros;
        while rem > 0 {
            let chunk = rem.min(64);
            self.update(&zeros[..chunk]);
            rem -= chunk;
        }
        self.update(&bit_len.to_be_bytes());

        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write as _;
            let _ = write!(out, "{word:08x}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn semver_comparison_handles_v_prefix_multi_digit_and_prerelease() {
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.2.0", "0.10.0"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
        assert!(!is_newer_version("0.1.0", "0.2.0-beta.1"));
    }

    #[test]
    fn parse_release_json_validates_repo_urls_and_extracts_installer_and_checksums() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/Predi-i/deadlock-multiviewer/releases/tag/v0.2.0",
            "assets": [
                {
                    "name": "Deadlock-Multiviewer-0.2.0-win64-portable.zip",
                    "browser_download_url": "https://github.com/Predi-i/deadlock-multiviewer/releases/download/v0.2.0/Deadlock-Multiviewer-0.2.0-win64-portable.zip"
                },
                {
                    "name": "Deadlock-Multiviewer-0.2.0-Setup.exe",
                    "browser_download_url": "https://github.com/Predi-i/deadlock-multiviewer/releases/download/v0.2.0/Deadlock-Multiviewer-0.2.0-Setup.exe"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/Predi-i/deadlock-multiviewer/releases/download/v0.2.0/SHA256SUMS.txt"
                }
            ]
        }"#;
        let info = parse_release_json(json, "0.1.0").expect("newer release");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(
            info.setup_name.as_deref(),
            Some("Deadlock-Multiviewer-0.2.0-Setup.exe")
        );
        assert!(info.checksums_url.is_some());
        assert!(parse_release_json(json, "0.2.0").is_none());

        // Reject untrusted origins
        let evil = json.replace("Predi-i/deadlock-multiviewer", "evil/repo");
        assert!(parse_release_json(&evil, "0.1.0").is_none());
    }

    #[test]
    fn parse_sha256sums_supports_standard_and_binary_star_formats() {
        let content = "\
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  Deadlock-Multiviewer-0.2.0-Setup.exe
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 *multiviewer_bridge.vpk
";
        assert_eq!(
            parse_sha256sums(content, "Deadlock-Multiviewer-0.2.0-Setup.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(
            parse_sha256sums(content, "multiviewer_bridge.vpk").as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert!(parse_sha256sums(content, "missing.exe").is_none());
    }
}
