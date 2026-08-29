//! ffprobe wrapper: read clip duration + UTC creation time.

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// What we need to know about one clip to place it on the activity timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipInfo {
    pub duration: Duration,
    pub creation_time: DateTime<Utc>,
}

#[derive(Deserialize)]
struct FfprobeOut {
    format: FfprobeFormat,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    #[serde(default)]
    tags: FfprobeTags,
}

#[derive(Deserialize, Default)]
struct FfprobeTags {
    creation_time: Option<String>,
}

/// Parse the JSON produced by
/// `ffprobe -v error -print_format json -show_entries format=duration:format_tags=creation_time`.
pub fn parse_ffprobe_json(json: &str) -> Result<ClipInfo> {
    let out: FfprobeOut = serde_json::from_str(json).context("parsing ffprobe JSON")?;
    let dur_str = out
        .format
        .duration
        .ok_or_else(|| anyhow!("ffprobe reported no duration"))?;
    let secs: f64 = dur_str
        .parse()
        .map_err(|_| anyhow!("ffprobe duration is not a number: '{}'", dur_str))?;
    let duration = Duration::try_from_secs_f64(secs)
        .map_err(|e| anyhow!("ffprobe duration out of range '{}': {}", dur_str, e))?;
    let ct_str = out.format.tags.creation_time.ok_or_else(|| {
        anyhow!("clip has no creation_time tag; cannot place it on the activity timeline")
    })?;
    let creation_time = DateTime::parse_from_rfc3339(&ct_str)
        .map_err(|e| anyhow!("unparseable creation_time '{}': {}", ct_str, e))?
        .with_timezone(&Utc);
    Ok(ClipInfo {
        duration,
        creation_time,
    })
}

/// Run ffprobe on `clip` and return its duration + creation time.
pub fn probe_clip(clip: &Path) -> Result<ClipInfo> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_entries",
            "format=duration:format_tags=creation_time",
        ])
        .arg(clip)
        .output()
        .map_err(|e| anyhow!("failed to run ffprobe (is it on PATH?): {}", e))?;
    if !output.status.success() {
        return Err(anyhow!(
            "ffprobe failed on {:?}: {}",
            clip,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_ffprobe_json(&String::from_utf8_lossy(&output.stdout))
        .with_context(|| format!("probing {:?}", clip))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// Captured from `ffprobe -v error -print_format json
    /// -show_entries format=duration:format_tags=creation_time` on a
    /// DJI Osmo Action 4 clip.
    const OSMO_JSON: &str = r#"{
        "format": {
            "duration": "877.930667",
            "tags": {
                "creation_time": "2026-04-21T05:14:11.000000Z"
            }
        }
    }"#;

    #[test]
    fn parses_osmo_action_4_output() {
        let info = parse_ffprobe_json(OSMO_JSON).unwrap();
        assert_eq!(
            info.creation_time,
            Utc.with_ymd_and_hms(2026, 4, 21, 5, 14, 11).unwrap()
        );
        assert!((info.duration.as_secs_f64() - 877.930667).abs() < 1e-6);
    }

    #[test]
    fn missing_creation_time_is_an_error() {
        let json = r#"{"format":{"duration":"10.0","tags":{}}}"#;
        let err = parse_ffprobe_json(json).unwrap_err().to_string();
        assert!(err.contains("creation_time"), "got: {err}");
    }

    #[test]
    fn missing_tags_block_is_an_error() {
        let json = r#"{"format":{"duration":"10.0"}}"#;
        let err = parse_ffprobe_json(json).unwrap_err().to_string();
        assert!(err.contains("creation_time"), "got: {err}");
    }

    #[test]
    fn bad_timestamp_is_an_error() {
        let json = r#"{"format":{"duration":"10.0","tags":{"creation_time":"yesterday"}}}"#;
        let err = parse_ffprobe_json(json).unwrap_err().to_string();
        assert!(err.contains("creation_time"), "got: {err}");
    }

    #[test]
    fn bad_duration_is_an_error() {
        let json =
            r#"{"format":{"duration":"N/A","tags":{"creation_time":"2026-04-21T05:14:11Z"}}}"#;
        let err = parse_ffprobe_json(json).unwrap_err().to_string();
        assert!(err.contains("duration"), "got: {err}");
    }

    #[test]
    fn creation_time_with_offset_is_normalised_to_utc() {
        let json = r#"{"format":{"duration":"10.0","tags":{"creation_time":"2026-04-21T14:14:11+09:00"}}}"#;
        let info = parse_ffprobe_json(json).unwrap();
        assert_eq!(
            info.creation_time,
            Utc.with_ymd_and_hms(2026, 4, 21, 5, 14, 11).unwrap()
        );
    }

    #[test]
    fn creation_time_without_fraction_parses() {
        let json =
            r#"{"format":{"duration":"10.0","tags":{"creation_time":"2026-04-21T05:14:11Z"}}}"#;
        let info = parse_ffprobe_json(json).unwrap();
        assert_eq!(
            info.creation_time,
            Utc.with_ymd_and_hms(2026, 4, 21, 5, 14, 11).unwrap()
        );
    }
}
