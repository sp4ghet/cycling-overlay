//! `batch` subcommand: one overlay per clip, aligned by UTC creation time.
#![allow(dead_code)] // TODO(batch): remove when `run` lands

use crate::probe::ClipInfo;
use chrono::{DateTime, Utc};
use std::path::PathBuf;
use std::time::Duration;

/// Why a clip will not be rendered.
#[derive(Debug, Clone, PartialEq)]
pub enum Skip {
    /// Clip ends before the activity starts, or starts after it ends.
    OutsideActivity,
    /// ffprobe failed; message is the error text.
    ProbeFailed(String),
}

/// One row of the batch plan.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedClip {
    pub clip: PathBuf,
    /// `creation_time + clock_offset`, i.e. the corrected UTC start.
    pub clip_start: Option<DateTime<Utc>>,
    pub clip_duration: Option<Duration>,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Render {
        /// Activity-relative range to render.
        from: Duration,
        to: Duration,
        /// Where the overlay's frame 0 lands inside the clip. Non-zero only
        /// when the clip started before the activity.
        in_clip_offset: Duration,
    },
    Skip(Skip),
}

/// Map one probed clip onto the activity timeline.
///
/// `activity_start` / `activity_duration` describe the activity;
/// `clock_offset_s` is added to the clip's `creation_time` to correct camera
/// clock drift (may be negative).
pub fn plan_clip(
    clip: PathBuf,
    probed: Result<ClipInfo, String>,
    activity_start: DateTime<Utc>,
    activity_duration: Duration,
    clock_offset_s: f64,
) -> PlannedClip {
    let info = match probed {
        Ok(i) => i,
        Err(e) => {
            return PlannedClip {
                clip,
                clip_start: None,
                clip_duration: None,
                action: Action::Skip(Skip::ProbeFailed(e)),
            }
        }
    };
    let offset_ms = (clock_offset_s * 1000.0).round() as i64;
    let clip_start = info.creation_time + chrono::Duration::milliseconds(offset_ms);

    // Signed seconds from activity start to clip start / end.
    let from_s = (clip_start - activity_start).num_milliseconds() as f64 / 1000.0;
    let to_s = from_s + info.duration.as_secs_f64();
    let end_s = activity_duration.as_secs_f64();

    let action = if to_s <= 0.0 || from_s >= end_s {
        Action::Skip(Skip::OutsideActivity)
    } else {
        let from = from_s.max(0.0);
        let to = to_s.min(end_s);
        Action::Render {
            from: Duration::from_secs_f64(from),
            to: Duration::from_secs_f64(to),
            in_clip_offset: Duration::from_secs_f64((-from_s).max(0.0)),
        }
    };
    PlannedClip {
        clip,
        clip_start: Some(clip_start),
        clip_duration: Some(info.duration),
        action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 4, 21, 5, 0, 0).unwrap()
    }
    const HOUR: Duration = Duration::from_secs(3600);

    fn info(start_offset_s: i64, dur_s: u64) -> Result<ClipInfo, String> {
        Ok(ClipInfo {
            creation_time: t0() + chrono::Duration::seconds(start_offset_s),
            duration: Duration::from_secs(dur_s),
        })
    }

    fn plan(probed: Result<ClipInfo, String>, offset: f64) -> PlannedClip {
        plan_clip(PathBuf::from("c.mp4"), probed, t0(), HOUR, offset)
    }

    #[test]
    fn fully_inside() {
        let p = plan(info(600, 300), 0.0);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::from_secs(600),
                to: Duration::from_secs(900),
                in_clip_offset: Duration::ZERO,
            }
        );
        assert_eq!(p.clip_start, Some(t0() + chrono::Duration::seconds(600)));
        assert_eq!(p.clip_duration, Some(Duration::from_secs(300)));
    }

    #[test]
    fn straddles_activity_start() {
        // Clip starts 30 s before the ride, lasts 90 s.
        let p = plan(info(-30, 90), 0.0);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::ZERO,
                to: Duration::from_secs(60),
                in_clip_offset: Duration::from_secs(30),
            }
        );
    }

    #[test]
    fn straddles_activity_end() {
        let p = plan(info(3500, 300), 0.0);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::from_secs(3500),
                to: HOUR,
                in_clip_offset: Duration::ZERO,
            }
        );
    }

    #[test]
    fn entirely_before_is_skipped() {
        assert_eq!(
            plan(info(-500, 100), 0.0).action,
            Action::Skip(Skip::OutsideActivity)
        );
    }

    #[test]
    fn entirely_after_is_skipped() {
        assert_eq!(
            plan(info(3600, 100), 0.0).action,
            Action::Skip(Skip::OutsideActivity)
        );
    }

    #[test]
    fn ending_exactly_at_start_is_skipped() {
        assert_eq!(
            plan(info(-100, 100), 0.0).action,
            Action::Skip(Skip::OutsideActivity)
        );
    }

    #[test]
    fn clock_offset_shifts_clip() {
        // Camera 2.5 s fast: subtract 2.5 s.
        let p = plan(info(600, 300), -2.5);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::from_secs_f64(597.5),
                to: Duration::from_secs_f64(897.5),
                in_clip_offset: Duration::ZERO,
            }
        );
    }

    #[test]
    fn probe_failure_is_recorded() {
        let p = plan(Err("no creation_time".into()), 0.0);
        assert_eq!(
            p.action,
            Action::Skip(Skip::ProbeFailed("no creation_time".into()))
        );
        assert_eq!(p.clip_start, None);
        assert_eq!(p.clip, PathBuf::from("c.mp4"));
    }
}
