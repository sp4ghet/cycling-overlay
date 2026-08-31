//! Clip inspection for the preview's Sync mode: ffprobe metadata and
//! ffmpeg single-frame extraction.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::binary::{self, tool_name};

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
    let creation_time_utc = fmt_utc(
        chrono::DateTime::parse_from_rfc3339(&ct)
            .map_err(|e| format!("unparseable creation_time '{}': {}", ct, e))?
            .with_timezone(&chrono::Utc),
    );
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
            "format=duration:format_tags=creation_time:stream=codec_name,codec_type,pix_fmt:stream_disposition=attached_pic",
        ])
        .arg(&path)
        .output()
        .map_err(|e| format!("failed to run ffprobe: {}", e))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = match stderr.trim() {
            "" => out.status.to_string(),
            s => s.to_string(),
        };
        return Err(format!("ffprobe failed on {}: {}", path.display(), detail));
    }
    parse_ffprobe_json(&String::from_utf8_lossy(&out.stdout))
}

/// How far before `t` the accurate seek jumps (input-side `-ss`) before
/// decoding forward to the exact frame. Must exceed the clip's GOP length
/// (DJI: <= 1-2 s) or the pre-seek lands past the keyframe we need.
const PRE_SEEK_S: f64 = 2.0;

/// Build the ffmpeg argv that writes one PNG frame of `clip` at `t` to stdout.
///
/// `accurate = false`: a single `-ss t` before `-i`, which snaps to the
/// nearest keyframe (fast, +-GOP/2). `accurate = true`: `-ss (t - PRE_SEEK_S)`
/// before `-i` for a cheap keyframe jump, then `-ss PRE_SEEK_S` after it so
/// ffmpeg decodes only the last couple of seconds up to the exact frame. A
/// lone output-side `-ss` would instead decode from the start of the file.
pub fn ffmpeg_frame_args(
    clip: &Path,
    t: f64,
    downscale_width: Option<u32>,
    accurate: bool,
) -> Vec<String> {
    let t = t.max(0.0);
    let secs = |x: f64| format!("{:.3}", x);
    let mut a: Vec<String> = vec!["-v".into(), "error".into(), "-nostdin".into()];
    let pre = if accurate {
        (t - PRE_SEEK_S).max(0.0)
    } else {
        t
    };
    a.extend(["-ss".to_string(), secs(pre)]);
    a.extend(["-i".to_string(), clip.to_string_lossy().into_owned()]);
    if accurate {
        a.extend(["-ss".to_string(), secs(t - pre)]);
    }
    a.extend(["-frames:v".to_string(), "1".to_string()]);
    if let Some(w) = downscale_width {
        a.extend(["-vf".to_string(), format!("scale={}:-2", w)]);
    }
    a.extend([
        "-f".to_string(),
        "image2pipe".to_string(),
        "-c:v".to_string(),
        "png".to_string(),
        "-".to_string(),
    ]);
    a
}

/// Extract one frame as a `data:image/png;base64,…` URL.
#[tauri::command]
pub fn clip_frame(
    path: PathBuf,
    t_seconds: f64,
    downscale_width: Option<u32>,
    accurate: bool,
    ffmpeg_path_override: Option<PathBuf>,
) -> Result<String, String> {
    let ffmpeg = resolve_tool("ffmpeg", ffmpeg_path_override.as_deref())?;
    let out = Command::new(&ffmpeg)
        .args(ffmpeg_frame_args(
            &path,
            t_seconds,
            downscale_width,
            accurate,
        ))
        .output()
        .map_err(|e| format!("failed to run ffmpeg: {}", e))?;
    if !out.status.success() || out.stdout.is_empty() {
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
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&out.stdout)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn ffmpeg_args_fast_vs_accurate_seek() {
        let clip = Path::new("c.mp4");
        let fast = ffmpeg_frame_args(clip, 12.5, Some(800), false);
        // Fast seek: -ss before -i.
        let i_ss = fast.iter().position(|a| a == "-ss").unwrap();
        let i_in = fast.iter().position(|a| a == "-i").unwrap();
        assert!(i_ss < i_in, "{fast:?}");
        assert!(fast.contains(&"scale=800:-2".to_string()));
        // Accurate seek: a coarse -ss before -i, then an exact -ss after it.
        let accurate = ffmpeg_frame_args(clip, 12.5, None, true);
        let ss: Vec<usize> = accurate
            .iter()
            .enumerate()
            .filter(|(_, a)| *a == "-ss")
            .map(|(i, _)| i)
            .collect();
        let i_in = accurate.iter().position(|a| a == "-i").unwrap();
        assert_eq!(ss.len(), 2, "{accurate:?}");
        assert!(ss[0] < i_in && ss[1] > i_in, "{accurate:?}");
        assert_eq!(accurate[ss[0] + 1], "10.500");
        assert_eq!(accurate[ss[1] + 1], "2.000");
        assert!(!accurate.iter().any(|a| a.starts_with("scale=")));
        assert_eq!(accurate.last().unwrap(), "-"); // PNG to stdout
    }

    #[test]
    fn accurate_seek_near_start_clamps() {
        let a = ffmpeg_frame_args(Path::new("c.mp4"), 0.5, None, true);
        let ss: Vec<usize> = a
            .iter()
            .enumerate()
            .filter(|(_, x)| *x == "-ss")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(ss.len(), 2, "{a:?}");
        assert_eq!(a[ss[0] + 1], "0.000");
        assert_eq!(a[ss[1] + 1], "0.500");
    }

    #[test]
    fn ffmpeg_args_clamp_negative_time() {
        let a = ffmpeg_frame_args(Path::new("c.mp4"), -3.0, None, true);
        assert!(a.contains(&"0.000".to_string()));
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
