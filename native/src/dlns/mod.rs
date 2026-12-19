//! Opt-in local rehearsal. No input from the operator's future camera path,
//! no external commands, no changes to the live alert director.
mod approach;
mod geometry;
mod guardian;
mod ingest;
pub(crate) mod live;
#[cfg(test)]
mod parity;
mod planner;
mod policy;
#[cfg(test)]
mod policy_alerts;
mod policy_context;
mod runtime;
pub(crate) use runtime::on_air::{LiveScenes, Notice};
#[cfg(windows)]
pub(crate) mod selection;
mod stats;
mod window;
pub(crate) use stats::StatsReply;

use crate::{SLOT_COUNT, match_state::Frame};
use anyhow::{Context, Result, ensure};
pub(crate) use planner::Mode;
pub(crate) use policy_context::{Context as SceneContext, Scene};
pub(crate) use runtime::{Desk, Indication, Phase, update};
use std::{
    collections::VecDeque,
    fs::File,
    path::{Path, PathBuf},
};

impl Mode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Alerts => "Alerts",
            Self::Window => "Window",
            Self::Mix => "Mix",
            Self::Scenes => "Scenes",
            Self::Muted => "Muted",
        }
    }
}

#[derive(Default)]
pub(crate) struct Options {
    window: Option<(i32, i32)>,
    pov: Option<usize>,
    mode: Option<Mode>,
    lead: Option<i32>,
    log: Option<PathBuf>,
}

pub(crate) struct Config {
    match_id: Option<u64>,
    pov: Option<usize>,
    mode: Mode,
    lead: i32,
    log: Option<File>,
    events: ingest::Events,
}

impl Options {
    pub(crate) fn requested(&self) -> bool {
        self.window.is_some()
            || self.mode.is_some()
            || self.pov.is_some()
            || self.log.is_some()
            || self.lead.is_some()
    }

    pub(crate) fn parse(&mut self, flag: &str, value: Option<String>) -> Result<()> {
        let v = value.with_context(|| format!("Missing {flag} value"))?;
        match flag {
            "--dlns-window" => {
                let (a, b) = v
                    .split_once(':')
                    .context("--dlns-window requires START:END ticks")?;
                self.window = Some((a.parse()?, b.parse()?));
            }
            "--dlns-mode" => {
                self.mode = Some(match v.to_ascii_lowercase().as_str() {
                    "alerts" => Mode::Alerts,
                    "window" => Mode::Window,
                    "mix" => Mode::Mix,
                    "scenes" => Mode::Scenes,
                    "muted" => Mode::Muted,
                    _ => anyhow::bail!("Use --dlns-mode alerts, window, mix, scenes or muted"),
                });
            }
            "--dlns-pov" => {
                let slot: usize = v.parse()?;
                ensure!((1..=SLOT_COUNT).contains(&slot), "--dlns-pov must be 1..12");
                self.pov = Some(slot - 1);
            }
            "--dlns-lead" => {
                let lead: f64 = v.parse()?;
                ensure!(
                    (0.0..=120.0).contains(&lead),
                    "--dlns-lead must be 0..120 seconds"
                );
                self.lead = Some((lead * 64.).floor() as i32);
            }
            "--dlns-log" => self.log = Some(v.into()),
            _ => anyhow::bail!("Unknown argument {flag}"),
        }
        Ok(())
    }

    pub(crate) fn load(self, path: Option<&Path>) -> Result<(Vec<Frame>, Config)> {
        let path = path.context("DLNS requires --replay-file <match-id.dem>")?;
        let match_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&id| id != 0)
            .context("Use a numbered replay file, e.g. 123456789.dem")?;
        self.load_recording(path, Some(match_id), None, None)
    }

    #[cfg(windows)]
    pub(crate) fn load_local(
        path: &Path,
        span: selection::Span,
        pov: Option<usize>,
        control: crate::ingest::DemoReadControl,
    ) -> Result<(Vec<Frame>, Config)> {
        Self::load_local_prefix(path, span, span.end, pov, control)
    }

    #[cfg(windows)]
    fn load_local_prefix(
        path: &Path,
        span: selection::Span,
        through: i32,
        pov: Option<usize>,
        control: crate::ingest::DemoReadControl,
    ) -> Result<(Vec<Frame>, Config)> {
        let pov = pov
            .and_then(|slot| slot.checked_sub(1))
            .filter(|&slot| slot < SLOT_COUNT);
        let id = local_match_id(path);
        Self {
            window: Some((span.start, span.end)),
            pov,
            mode: Some(Mode::Mix),
            ..Self::default()
        }
        .load_recording(path, id, Some(control), Some(through))
        .map(|(frames, mut config)| {
            config.pov = config.pov.filter(|&wanted| {
                frames.first().is_some_and(|frame| {
                    frame
                        .players
                        .iter()
                        .any(|p| usize::from(p.slot) == wanted + 1)
                })
            });
            (frames, config)
        })
    }

    fn load_recording(
        self,
        path: &Path,
        match_id: Option<u64>,
        control: Option<crate::ingest::DemoReadControl>,
        preview_end: Option<i32>,
    ) -> Result<(Vec<Frame>, Config)> {
        let (start, end) = self
            .window
            .context("DLNS requires --dlns-window START:END ticks")?;
        let (frames, events) = ingest::load(path, start, end, preview_end.unwrap_or(end), control)?;
        let log = self
            .log
            .map(|path| {
                File::create_new(&path)
                    .with_context(|| format!("Choose a new DLNS log path: {}", path.display()))
            })
            .transpose()?;
        Ok((
            frames,
            Config {
                match_id,
                pov: self.pov,
                mode: self.mode.unwrap_or(Mode::Alerts),
                lead: self.lead.unwrap_or(20 * 64),
                log,
                events,
            },
        ))
    }
}

#[cfg(windows)]
fn local_match_id(path: &Path) -> Option<u64> {
    let label = path.file_stem()?.to_str()?;
    if !label.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    label.parse().ok().filter(|&id| id != 0)
}

/// Reserve on issue, never on a hypothetical acceptance. The left edge
/// of the rolling minute is open. Keep the reservation across mode changes.
#[derive(Clone, Default)]
pub(crate) struct Budget(VecDeque<i32>);
impl Budget {
    pub(crate) fn allow(&mut self, tick: i32) -> bool {
        while self
            .0
            .front()
            .is_some_and(|&old| tick.saturating_sub(old) >= 60 * 64)
        {
            self.0.pop_front();
        }
        if self.0.len() >= 3
            || self
                .0
                .back()
                .is_some_and(|&last| tick.saturating_sub(last) < 8 * 64)
        {
            return false;
        }
        self.0.push_back(tick);
        true
    }
}
