//! Clip inspection for the preview's Sync mode: ffprobe metadata and
//! ffmpeg single-frame extraction.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use tauri::Manager;

use crate::binary::{self, quiet_command, tool_name};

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
    codec_type: Option<String>,
    pix_fmt: Option<String>,
    #[serde(default)]
    disposition: ProbeDisposition,
}
#[derive(Deserialize, Default)]
struct ProbeDisposition {
    #[serde(default)]
    attached_pic: u8,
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

/// `creation_time` is RFC 3339 in MP4/MOV, but some containers surface
/// `YYYY-MM-DD HH:MM:SS[.fff]` (e.g. Matroska `DateUTC`, passed through
/// verbatim by ffprobe), which is implicitly UTC.
fn parse_creation_time(ct: &str) -> Result<chrono::DateTime<chrono::Utc>, String> {
    chrono::DateTime::parse_from_rfc3339(ct)
        .map(|d| d.with_timezone(&chrono::Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(ct, "%Y-%m-%d %H:%M:%S%.f").map(|n| n.and_utc())
        })
        .map_err(|e| format!("unparseable creation_time '{}': {}", ct, e))
}

/// Parse the JSON from
/// `ffprobe -v error -print_format json -show_entries format=duration:format_tags=creation_time:stream=codec_name,codec_type,pix_fmt:stream_disposition=attached_pic`.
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
    let creation_time_utc = fmt_utc(parse_creation_time(&ct)?);
    // The real video stream: `codec_type == video` that is not cover art
    // (DJI clips carry a trailing mjpeg thumbnail; other containers put it
    // first). Fall back to the first non-cover-art stream with a pix_fmt for
    // older ffprobe builds that omit codec_type.
    let video = p
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video") && s.disposition.attached_pic == 0)
        .or_else(|| {
            p.streams
                .iter()
                .find(|s| s.pix_fmt.is_some() && s.disposition.attached_pic == 0)
        });
    Ok(ClipInfo {
        duration_seconds,
        creation_time_utc,
        video_codec: video.and_then(|s| s.codec_name.clone()),
        pix_fmt: video.and_then(|s| s.pix_fmt.clone()),
    })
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

/// Probe a clip with ffprobe. On success, also allows `path` through the
/// asset protocol so the frontend's `<video>` can load it via
/// `convertFileSrc`, including a clip restored from a saved session (no
/// dialog pick involved). The grant deliberately comes *after* a successful
/// probe: only a path that actually probed as media is exposed to the
/// webview, never an arbitrary caller-supplied file.
///
/// Async + `spawn_blocking` like `clip_frame`: ffprobe on cold/remote
/// storage can take seconds and must not stall the IPC handler.
#[tauri::command]
pub async fn probe_clip(
    app: tauri::AppHandle,
    path: PathBuf,
    ffmpeg_path_override: Option<PathBuf>,
) -> Result<ClipInfo, String> {
    let ffprobe = resolve_tool(
        "ffprobe",
        ffprobe_override_from(ffmpeg_path_override.as_deref()).as_deref(),
    )?;
    let probe_path = path.clone();
    let out = tauri::async_runtime::spawn_blocking(move || {
        quiet_command(&ffprobe)
            .args([
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_entries",
                "format=duration:format_tags=creation_time:stream=codec_name,codec_type,pix_fmt:stream_disposition=attached_pic",
            ])
            .arg(&probe_path)
            .output()
            .map_err(|e| format!("failed to run ffprobe: {}", e))
    })
    .await
    .map_err(|e| e.to_string())??;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = match stderr.trim() {
            "" => out.status.to_string(),
            s => s.to_string(),
        };
        return Err(format!("ffprobe failed on {}: {}", path.display(), detail));
    }
    let info = parse_ffprobe_json(&String::from_utf8_lossy(&out.stdout))?;
    app.asset_protocol_scope()
        .allow_file(&path)
        .map_err(|e| e.to_string())?;
    Ok(info)
}

/// Build the ffmpeg argv that writes one JPEG frame of `clip` at `t` to
/// stdout. Input-side `-ss` is frame-accurate on modern ffmpeg (seeks to the
/// preceding keyframe and decodes forward), so a single seek is both fast and
/// exact. The path is passed as an `OsString`, so non-UTF-8 paths survive.
pub fn ffmpeg_frame_args(clip: &Path, t: f64, downscale_width: Option<u32>) -> Vec<OsString> {
    let mut a: Vec<OsString> = ["-v", "error", "-nostdin", "-ss"]
        .into_iter()
        .map(OsString::from)
        .collect();
    a.push(format!("{:.3}", t.max(0.0)).into());
    a.push("-i".into());
    a.push(OsString::from(clip));
    a.extend(["-frames:v", "1"].map(OsString::from));
    if let Some(w) = downscale_width {
        a.push("-vf".into());
        // min(iw, w): downscale only - upscaling a 1080p clip to a 4K layout
        // width would quadruple the JPEG for no extra detail.
        a.push(format!("scale=min(iw\\,{}):-2", w).into());
    }
    a.extend(
        [
            "-pix_fmt",
            "yuvj420p",
            "-f",
            "image2pipe",
            "-c:v",
            "mjpeg",
            "-q:v",
            "3",
            "-",
        ]
        .map(OsString::from),
    );
    a
}

/// Extract one frame as a `data:image/jpeg;base64,…` URL. Runs ffmpeg on a
/// blocking thread so a slow seek does not stall the IPC handler.
#[tauri::command]
pub async fn clip_frame(
    path: PathBuf,
    t_seconds: f64,
    downscale_width: Option<u32>,
    ffmpeg_path_override: Option<PathBuf>,
) -> Result<String, String> {
    let ffmpeg = resolve_tool("ffmpeg", ffmpeg_path_override.as_deref())?;
    let out = tauri::async_runtime::spawn_blocking(move || {
        quiet_command(&ffmpeg)
            .args(ffmpeg_frame_args(&path, t_seconds, downscale_width))
            .output()
            .map_err(|e| format!("failed to run ffmpeg: {}", e))
    })
    .await
    .map_err(|e| e.to_string())??;
    if out.status.success() && out.stdout.is_empty() {
        return Err(format!(
            "no frame at {:.3}s (past the end of the clip?)",
            t_seconds
        ));
    }
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stderr = stderr.trim();
        let tail = if stderr.is_empty() {
            out.status.to_string()
        } else {
            stderr.to_string()
        };
        return Err(format!(
            "ffmpeg frame extraction failed at {:.3}s: {}",
            t_seconds, tail
        ));
    }
    Ok(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&out.stdout)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Verbatim `ffprobe` output (whitespace aside) for a DJI Osmo Action 4
    /// clip, using the exact `-show_entries` that `probe_clip` passes.
    /// Note the trailing `mjpeg` cover-art stream and the empty data streams.
    const OSMO: &str = r#"{
        "programs": [

        ],
        "stream_groups": [

        ],
        "streams": [
            {
                "codec_name": "hevc",
                "codec_type": "video",
                "pix_fmt": "yuv420p10le",
                "disposition": {
                    "attached_pic": 0
                },
                "side_data_list": [
                    {

                    }
                ]
            },
            {
                "codec_name": "aac",
                "codec_type": "audio",
                "disposition": {
                    "attached_pic": 0
                }
            },
            {
                "codec_type": "data",
                "disposition": {
                    "attached_pic": 0
                }
            },
            {
                "codec_type": "data",
                "disposition": {
                    "attached_pic": 0
                }
            },
            {
                "codec_type": "data",
                "disposition": {
                    "attached_pic": 0
                }
            },
            {
                "codec_name": "mjpeg",
                "codec_type": "video",
                "pix_fmt": "yuvj420p",
                "disposition": {
                    "attached_pic": 1
                }
            }
        ],
        "format": {
            "duration": "37.954583",
            "tags": {
                "creation_time": "2026-08-27T22:00:05.000000Z"
            }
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

    /// Some containers put the cover art *before* the real video stream.
    #[test]
    fn attached_pic_first_is_skipped() {
        let json = r#"{
            "streams": [
                {"codec_name": "mjpeg", "codec_type": "video", "pix_fmt": "yuvj420p",
                 "disposition": {"attached_pic": 1}},
                {"codec_name": "aac", "codec_type": "audio", "disposition": {"attached_pic": 0}},
                {"codec_name": "hevc", "codec_type": "video", "pix_fmt": "yuv420p10le",
                 "disposition": {"attached_pic": 0}}
            ],
            "format": {"duration": "1", "tags": {"creation_time": "2026-08-27T22:00:05Z"}}
        }"#;
        let c = parse_ffprobe_json(json).unwrap();
        assert_eq!(c.video_codec.as_deref(), Some("hevc"));
        assert_eq!(c.pix_fmt.as_deref(), Some("yuv420p10le"));
    }

    /// Older ffprobe builds may omit `codec_type`/`disposition`; fall back to
    /// the first stream that has a `pix_fmt`.
    #[test]
    fn falls_back_to_first_pix_fmt_stream_without_disposition() {
        let json = r#"{
            "streams": [
                {"codec_name": "aac"},
                {"codec_name": "h264", "pix_fmt": "yuv420p"}
            ],
            "format": {"duration": "1", "tags": {"creation_time": "2026-08-27T22:00:05Z"}}
        }"#;
        let c = parse_ffprobe_json(json).unwrap();
        assert_eq!(c.video_codec.as_deref(), Some("h264"));
        assert_eq!(c.pix_fmt.as_deref(), Some("yuv420p"));
    }

    /// Matroska-style `DateUTC` comes through as `YYYY-MM-DD HH:MM:SS`.
    #[test]
    fn space_separated_creation_time_is_parsed_as_utc() {
        let json = r#"{"streams":[],"format":{"duration":"1","tags":{"creation_time":"2026-08-27 22:00:05"}}}"#;
        let c = parse_ffprobe_json(json).unwrap();
        assert_eq!(c.creation_time_utc, "2026-08-27T22:00:05.000Z");
    }

    #[test]
    fn garbage_creation_time_is_error() {
        let json =
            r#"{"streams":[],"format":{"duration":"1","tags":{"creation_time":"yesterday"}}}"#;
        assert!(parse_ffprobe_json(json)
            .unwrap_err()
            .contains("creation_time"));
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

    /// Borrow the argv as `&str`s for readable assertions.
    fn strs(a: &[OsString]) -> Vec<&str> {
        a.iter().map(|x| x.to_str().unwrap()).collect()
    }

    #[test]
    fn ffmpeg_args_seek_is_input_side() {
        let a = ffmpeg_frame_args(Path::new("c.mp4"), 12.5, None);
        let a = strs(&a);
        let ss: Vec<usize> = a
            .iter()
            .enumerate()
            .filter(|(_, x)| **x == "-ss")
            .map(|(i, _)| i)
            .collect();
        let i_in = a.iter().position(|x| *x == "-i").unwrap();
        assert_eq!(ss.len(), 1, "{a:?}");
        assert!(ss[0] < i_in, "{a:?}");
        assert_eq!(a[ss[0] + 1], "12.500");
        assert_eq!(a[i_in + 1], "c.mp4");
        assert_eq!(*a.last().unwrap(), "-"); // image to stdout
        assert!(a.contains(&"mjpeg"), "{a:?}");
    }

    #[test]
    fn ffmpeg_args_clamp_negative_time() {
        let a = ffmpeg_frame_args(Path::new("c.mp4"), -3.0, None);
        let a = strs(&a);
        let i_ss = a.iter().position(|x| *x == "-ss").unwrap();
        assert_eq!(a[i_ss + 1], "0.000");
    }

    #[test]
    fn ffmpeg_args_scale_optional() {
        let scaled = ffmpeg_frame_args(Path::new("c.mp4"), 1.0, Some(800));
        assert!(strs(&scaled).contains(&"scale=min(iw\\,800):-2"));
        let full = ffmpeg_frame_args(Path::new("c.mp4"), 1.0, None);
        assert!(!strs(&full).iter().any(|x| x.starts_with("-vf")));
    }

    /// Smoke test against a real ffmpeg and a real clip; run with
    /// `cargo test -p cycling-overlay-gui -- --ignored`.
    #[test]
    #[ignore]
    fn real_ffmpeg_emits_jpeg() {
        let Ok(ffmpeg) = which::which("ffmpeg") else {
            return;
        };
        let clip = Path::new(
            "C:/Users/sp4ghet/Videos/Video Editing/Projects/arakawa 2026/Footage/DJI_20260828070005_0124_D.MP4",
        );
        if !clip.exists() {
            return;
        }
        let out = Command::new(ffmpeg)
            .args(ffmpeg_frame_args(clip, 5.0, Some(320)))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(&out.stdout[..2], &[0xFF, 0xD8], "not a JPEG SOI marker");
    }

    /// An audio file whose only "video" stream is embedded cover art has no
    /// real video stream, even via the pix_fmt fallback.
    #[test]
    fn audio_with_cover_art_reports_no_video() {
        let json = r#"{
            "streams": [
                {"codec_name": "aac", "codec_type": "audio", "disposition": {"attached_pic": 0}},
                {"codec_name": "mjpeg", "codec_type": "video", "pix_fmt": "yuvj420p",
                 "disposition": {"attached_pic": 1}}
            ],
            "format": {"duration": "1", "tags": {"creation_time": "2026-08-27T22:00:05Z"}}
        }"#;
        let c = parse_ffprobe_json(json).unwrap();
        assert_eq!(c.video_codec, None);
        assert_eq!(c.pix_fmt, None);
    }
}
