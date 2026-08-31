//! Clip inspection for the preview's Sync mode: ffprobe metadata and
//! ffmpeg single-frame extraction.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::binary;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClipInfo {
    pub duration_seconds: f64,
    /// RFC 3339 UTC with milliseconds, e.g. `2026-08-29T21:22:05.000Z`.
    pub creation_time_utc: String,
    pub video_codec: Option<String>,
    pub pix_fmt: Option<String>,
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: ProbeFormat,
}
#[derive(Deserialize)]
struct ProbeStream {
    codec_name: Option<String>,
    pix_fmt: Option<String>,
}
#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    #[serde(default)]
    tags: ProbeTags,
}
#[derive(Deserialize, Default)]
struct ProbeTags {
    creation_time: Option<String>,
}

/// JS-safe RFC 3339: milliseconds + `Z`. Shared with `ActivityInfo.start_time_utc`.
pub fn fmt_utc(t: chrono::DateTime<chrono::Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Parse the JSON from
/// `ffprobe -v error -print_format json -show_entries format=duration:format_tags=creation_time:stream=codec_name,pix_fmt`.
pub fn parse_ffprobe_json(json: &str) -> Result<ClipInfo, String> {
    let p: Probe = serde_json::from_str(json).map_err(|e| format!("ffprobe JSON: {}", e))?;
    let dur_str = p.format.duration.ok_or("ffprobe reported no duration")?;
    let duration_seconds: f64 = dur_str
        .parse()
        .ok()
        .filter(|d: &f64| d.is_finite() && *d >= 0.0)
        .ok_or_else(|| format!("bad duration '{}'", dur_str))?;
    let ct = p
        .format
        .tags
        .creation_time
        .ok_or("clip has no creation_time tag; cannot place it on the activity timeline")?;
    let creation_time_utc = fmt_utc(
        chrono::DateTime::parse_from_rfc3339(&ct)
            .map_err(|e| format!("unparseable creation_time '{}': {}", ct, e))?
            .with_timezone(&chrono::Utc),
    );
    // First stream with a pix_fmt is the video stream.
    let video = p.streams.iter().find(|s| s.pix_fmt.is_some());
    Ok(ClipInfo {
        duration_seconds,
        creation_time_utc,
        video_codec: video.and_then(|s| s.codec_name.clone()),
        pix_fmt: video.and_then(|s| s.pix_fmt.clone()),
    })
}

pub fn tool_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{}.exe", base)
    } else {
        base.to_string()
    }
}

/// The GUI stores an override *for ffmpeg*; ffprobe is assumed to live next
/// to it. Returns that sibling if it exists.
pub fn ffprobe_override_from(ffmpeg_override: Option<&Path>) -> Option<PathBuf> {
    let dir = ffmpeg_override?.parent()?;
    let p = dir.join(tool_name("ffprobe"));
    p.exists().then_some(p)
}

fn resolve_tool(base: &str, override_path: Option<&Path>) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    binary::resolve(override_path, &exe, &tool_name(base)).ok_or_else(|| {
        format!(
            "{} not found (checked override, sibling, PATH)",
            tool_name(base)
        )
    })
}

#[tauri::command]
pub fn probe_clip(
    path: PathBuf,
    ffmpeg_path_override: Option<PathBuf>,
) -> Result<ClipInfo, String> {
    let ffprobe = resolve_tool(
        "ffprobe",
        ffprobe_override_from(ffmpeg_path_override.as_deref()).as_deref(),
    )?;
    let out = Command::new(&ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_entries",
            "format=duration:format_tags=creation_time:stream=codec_name,pix_fmt",
        ])
        .arg(&path)
        .output()
        .map_err(|e| format!("failed to run ffprobe: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed on {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    parse_ffprobe_json(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captured from a DJI Osmo Action 4 clip.
    const OSMO: &str = r#"{
      "streams": [
        {"codec_name": "hevc", "pix_fmt": "yuv420p10le"},
        {"codec_name": "aac"}
      ],
      "format": {
        "duration": "37.954583",
        "tags": {"creation_time": "2026-08-27T22:00:05.000000Z"}
      }
    }"#;

    #[test]
    fn parses_osmo_output() {
        let c = parse_ffprobe_json(OSMO).unwrap();
        assert!((c.duration_seconds - 37.954583).abs() < 1e-6);
        assert_eq!(c.creation_time_utc, "2026-08-27T22:00:05.000Z");
        assert_eq!(c.video_codec.as_deref(), Some("hevc"));
        assert_eq!(c.pix_fmt.as_deref(), Some("yuv420p10le"));
    }

    #[test]
    fn local_offset_is_normalised_to_utc() {
        let json = r#"{"streams":[],"format":{"duration":"1","tags":{"creation_time":"2026-08-30T07:00:05+09:00"}}}"#;
        let c = parse_ffprobe_json(json).unwrap();
        assert_eq!(c.creation_time_utc, "2026-08-29T22:00:05.000Z");
    }

    #[test]
    fn missing_creation_time_is_error() {
        let json = r#"{"streams":[],"format":{"duration":"1","tags":{}}}"#;
        let err = parse_ffprobe_json(json).unwrap_err();
        assert!(err.contains("creation_time"), "{err}");
    }

    #[test]
    fn bad_duration_is_error() {
        let json = r#"{"streams":[],"format":{"duration":"N/A","tags":{"creation_time":"2026-08-27T22:00:05Z"}}}"#;
        assert!(parse_ffprobe_json(json).unwrap_err().contains("duration"));
    }

    #[test]
    fn ffprobe_sibling_of_ffmpeg_override() {
        let dir = tempfile::tempdir().unwrap();
        let ffmpeg = dir.path().join(tool_name("ffmpeg"));
        let ffprobe = dir.path().join(tool_name("ffprobe"));
        std::fs::File::create(&ffmpeg).unwrap();
        std::fs::File::create(&ffprobe).unwrap();
        assert_eq!(ffprobe_override_from(Some(&ffmpeg)), Some(ffprobe));
        assert_eq!(ffprobe_override_from(None), None);
    }
}
