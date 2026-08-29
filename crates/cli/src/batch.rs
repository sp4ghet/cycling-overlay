//! `batch` subcommand: one overlay per clip, aligned by UTC creation time.

use crate::args::{BatchArgs, Codec, RenderArgs};
use crate::probe::{probe_clip, ClipInfo};
use crate::run::{load_activity, load_and_validate_layout, print_warnings, render};
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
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

/// Overlaps shorter than this are treated as no overlap at all: they would
/// plan as `Render { from ≈ to }` and then fail with "nothing to render".
const MIN_OVERLAP_S: f64 = 0.001;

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

    let from = from_s.max(0.0);
    let to = to_s.min(end_s);
    let action = if to - from < MIN_OVERLAP_S {
        Action::Skip(Skip::OutsideActivity)
    } else {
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

/// `<out_dir>/<clip stem><suffix>.<ext>` where ext follows the codec.
pub fn output_path(out_dir: &Path, clip: &Path, suffix: &str, codec: Codec) -> PathBuf {
    let stem = clip
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "clip".to_string());
    let ext = if codec.needs_chromakey() {
        "mp4"
    } else {
        "mov"
    };
    out_dir.join(format!("{}{}.{}", stem, suffix, ext))
}

/// Expand `--clips` inputs: each path is either a directory (scanned
/// non-recursively for .mp4/.mov, case-insensitive, sorted by name) or an
/// explicit clip file. Duplicates are dropped, keeping first-seen order.
pub fn discover_clips(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for p in inputs {
        if p.is_dir() {
            let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(p)
                .and_then(|rd| rd.collect::<std::io::Result<Vec<_>>>())
                .with_context(|| format!("reading clip directory {:?}", p))?;
            let mut found: Vec<PathBuf> = entries
                .into_iter()
                .map(|e| e.path())
                .filter(|f| f.is_file() && is_video_ext(f))
                .collect();
            found.sort();
            out.extend(found.into_iter().filter(|f| seen.insert(f.clone())));
        } else if p.is_file() {
            if seen.insert(p.clone()) {
                out.push(p.clone());
            }
        } else {
            return Err(anyhow!("clip path does not exist: {:?}", p));
        }
    }
    Ok(out)
}

/// Per-clip result after the render loop.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Rendered(PathBuf),
    Skipped(String),
    Failed(String),
}

/// `HH:MM:SS`, with `.mmm` appended only when there is a fractional part.
pub fn hms(d: Duration) -> String {
    let total_ms = d.as_millis();
    let ms = total_ms % 1000;
    let s = total_ms / 1000;
    let base = format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60);
    if ms == 0 {
        base
    } else {
        format!("{}.{:03}", base, ms)
    }
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn status_text(a: &Action) -> String {
    match a {
        Action::Render { .. } => "render".into(),
        Action::Skip(Skip::OutsideActivity) => "skip: outside activity".into(),
        Action::Skip(Skip::ProbeFailed(e)) => format!("error: {}", e),
    }
}

/// Human-readable plan, printed before rendering and by --dry-run.
pub fn format_plan_table(
    activity_start: DateTime<Utc>,
    activity_duration: Duration,
    plan: &[PlannedClip],
) -> String {
    let fmt = "%Y-%m-%dT%H:%M:%SZ";
    let end = activity_start + chrono::Duration::milliseconds(activity_duration.as_millis() as i64);
    let mut s = format!(
        "activity: {} -> {} ({})\n",
        activity_start.format(fmt),
        end.format(fmt),
        hms(activity_duration)
    );
    let name_w = plan
        .iter()
        .map(|p| file_name(&p.clip).len())
        .max()
        .unwrap_or(4)
        .max(4);
    s += &format!(
        "{:<name_w$}  {:<20}  {:<12}  {:<12}  {:<14}  status\n",
        "clip", "utc start", "from", "to", "in-clip offset"
    );
    for p in plan {
        let start = p
            .clip_start
            .map(|t| t.format(fmt).to_string())
            .unwrap_or_else(|| "-".into());
        let (from, to, off) = match &p.action {
            Action::Render {
                from,
                to,
                in_clip_offset,
            } => (hms(*from), hms(*to), hms(*in_clip_offset)),
            _ => ("-".into(), "-".into(), "-".into()),
        };
        s += &format!(
            "{:<name_w$}  {:<20}  {:<12}  {:<12}  {:<14}  {}\n",
            file_name(&p.clip),
            start,
            from,
            to,
            off,
            status_text(&p.action)
        );
    }
    s
}

/// JSON manifest written next to the outputs after the loop.
pub fn manifest_json(
    activity_start: DateTime<Utc>,
    activity_duration: Duration,
    clock_offset_s: f64,
    plan: &[PlannedClip],
    outcomes: &[Outcome],
) -> String {
    use serde_json::{json, Value};
    let missing = Outcome::Failed("no outcome recorded".into());
    let clips: Vec<Value> = plan
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let o = outcomes.get(i).unwrap_or(&missing);
            let mut v = json!({
                "clip": p.clip.to_string_lossy(),
                "clip_start_utc": p.clip_start.map(|t| t.to_rfc3339()),
                "clip_duration_s": p.clip_duration.map(|d| d.as_secs_f64()),
            });
            if let Action::Render {
                from,
                to,
                in_clip_offset,
            } = &p.action
            {
                v["from_s"] = json!(from.as_secs_f64());
                v["to_s"] = json!(to.as_secs_f64());
                v["in_clip_offset_s"] = json!(in_clip_offset.as_secs_f64());
            }
            match o {
                Outcome::Rendered(out) => {
                    v["status"] = json!("rendered");
                    v["output"] = json!(out.to_string_lossy());
                }
                Outcome::Skipped(why) => {
                    v["status"] = json!("skipped");
                    v["reason"] = json!(why);
                }
                Outcome::Failed(err) => {
                    v["status"] = json!("failed");
                    v["error"] = json!(err);
                }
            }
            v
        })
        .collect();
    let doc = json!({
        "activity_start_utc": activity_start.to_rfc3339(),
        "activity_duration_s": activity_duration.as_secs_f64(),
        "clock_offset_s": clock_offset_s,
        "clips": clips,
    });
    serde_json::to_string_pretty(&doc).expect("manifest serializes")
}

/// `--output-dir` if given, else the clip's own directory, else ".".
fn dir_for(args: &BatchArgs, clip: &Path) -> PathBuf {
    args.output_dir
        .clone()
        .or_else(|| clip.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Entry point for `cycling-overlay batch`.
pub fn run(args: &BatchArgs) -> Result<()> {
    let activity = load_activity(&args.common.input)?;
    let start = activity.start_time;
    let dur = activity.duration();
    // Validate the layout once up front so a broken layout aborts before any
    // probing (and is caught by --dry-run) instead of failing every clip.
    let (_layout, warnings) = load_and_validate_layout(&args.common, &activity)?;
    print_warnings(&warnings);
    drop(activity); // render() reloads per clip; keep memory flat.

    let clips = discover_clips(&args.clips)?;
    if clips.is_empty() {
        return Err(anyhow!("no .mp4/.mov clips found in {:?}", args.clips));
    }

    let plan: Vec<PlannedClip> = clips
        .into_iter()
        .map(|c| {
            let probed = probe_clip(&c).map_err(|e| format!("{:#}", e));
            plan_clip(c, probed, start, dur, args.clock_offset)
        })
        .collect();

    print!("{}", format_plan_table(start, dur, &plan));
    {
        use std::io::Write;
        std::io::stdout().flush().ok();
    }
    if args.common.dry_run {
        return Ok(());
    }

    let total = plan
        .iter()
        .filter(|p| matches!(p.action, Action::Render { .. }))
        .count();
    let mut outcomes = Vec::with_capacity(plan.len());
    let mut done = 0usize;
    for p in &plan {
        let (from, to) = match &p.action {
            Action::Render { from, to, .. } => (*from, *to),
            Action::Skip(Skip::OutsideActivity) => {
                outcomes.push(Outcome::Skipped("outside activity".into()));
                continue;
            }
            Action::Skip(Skip::ProbeFailed(e)) => {
                outcomes.push(Outcome::Failed(e.clone()));
                continue;
            }
        };
        done += 1;
        let out_dir = dir_for(args, &p.clip);
        if let Err(e) = std::fs::create_dir_all(&out_dir)
            .with_context(|| format!("creating output dir {:?}", out_dir))
        {
            eprintln!("error: {:#}", e);
            outcomes.push(Outcome::Failed(format!("{:#}", e)));
            continue;
        }
        let output = output_path(&out_dir, &p.clip, &args.suffix, args.common.codec);

        if args.common.progress_json {
            eprintln!(
                r#"{{"type":"clip","index":{},"total":{},"clip":{}}}"#,
                done,
                total,
                serde_json::to_string(&file_name(&p.clip)).unwrap()
            );
        } else {
            eprintln!(
                "[{}/{}] {} -> {}",
                done,
                total,
                file_name(&p.clip),
                output.display()
            );
        }

        let rargs = RenderArgs {
            common: args.common.clone(),
            output: output.clone(),
            from: Some(from),
            to: Some(to),
        };
        match render(&rargs) {
            Ok(()) => outcomes.push(Outcome::Rendered(output)),
            Err(e) => {
                eprintln!("error: {:#}", e);
                outcomes.push(Outcome::Failed(format!("{:#}", e)));
            }
        }
    }

    debug_assert_eq!(outcomes.len(), plan.len());

    // Manifest goes to --output-dir, or next to the first clip.
    let manifest_dir = plan
        .first()
        .map(|p| dir_for(args, &p.clip))
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&manifest_dir)
        .with_context(|| format!("creating output dir {:?}", manifest_dir))?;
    let manifest_path = manifest_dir.join("batch-manifest.json");
    std::fs::write(
        &manifest_path,
        manifest_json(start, dur, args.clock_offset, &plan, &outcomes),
    )
    .with_context(|| format!("writing {:?}", manifest_path))?;

    let failed = outcomes
        .iter()
        .filter(|o| matches!(o, Outcome::Failed(_)))
        .count();
    let rendered = outcomes
        .iter()
        .filter(|o| matches!(o, Outcome::Rendered(_)))
        .count();
    let skipped = outcomes.len() - rendered - failed;
    if args.common.progress_json {
        eprintln!(
            r#"{{"type":"batch_done","rendered":{},"skipped":{},"failed":{},"manifest":{}}}"#,
            rendered,
            skipped,
            failed,
            serde_json::to_string(&manifest_path.to_string_lossy()).unwrap()
        );
    } else {
        eprintln!(
            "batch: {} rendered, {} skipped, {} failed; manifest at {}",
            rendered,
            skipped,
            failed,
            manifest_path.display()
        );
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(anyhow!("{} clip(s) failed; see manifest", failed))
    }
}

fn is_video_ext(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("mp4") | Some("mov")
    )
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
    fn sub_millisecond_overlap_is_skipped() {
        // Starts 100 s before the ride, lasts 100.0005 s: overlaps by 0.5 ms.
        let probed = Ok(ClipInfo {
            creation_time: t0() - chrono::Duration::seconds(100),
            duration: Duration::from_micros(100_000_500),
        });
        assert_eq!(
            plan(probed, 0.0).action,
            Action::Skip(Skip::OutsideActivity)
        );
    }

    #[test]
    fn one_millisecond_overlap_still_renders() {
        let probed = Ok(ClipInfo {
            creation_time: t0() - chrono::Duration::seconds(100),
            duration: Duration::from_millis(100_001),
        });
        assert_eq!(
            plan(probed, 0.0).action,
            Action::Render {
                from: Duration::ZERO,
                to: Duration::from_millis(1),
                in_clip_offset: Duration::from_secs(100),
            }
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

    #[test]
    fn spans_whole_activity() {
        // Starts 60 s before, ends 60 s after: both clamps at once.
        let p = plan(info(-60, 3720), 0.0);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::ZERO,
                to: HOUR,
                in_clip_offset: Duration::from_secs(60),
            }
        );
    }

    #[test]
    fn output_name_uses_stem_suffix_and_codec_ext() {
        use crate::args::Codec;
        let out_dir = PathBuf::from("out");
        let clip = PathBuf::from("footage/DJI_0004_D.MP4");
        assert_eq!(
            output_path(&out_dir, &clip, "_overlay", Codec::Prores4444),
            PathBuf::from("out/DJI_0004_D_overlay.mov")
        );
        assert_eq!(
            output_path(&out_dir, &clip, "_ov", Codec::H264Nvenc),
            PathBuf::from("out/DJI_0004_D_ov.mp4")
        );
    }

    #[test]
    fn discover_clips_from_directory_filters_and_sorts() {
        let tmp = tempfile::TempDir::new().unwrap();
        for name in ["b.MP4", "a.mp4", "c.mov", "notes.txt", "d.MOV"] {
            std::fs::write(tmp.path().join(name), b"").unwrap();
        }
        std::fs::create_dir(tmp.path().join("sub")).unwrap();
        std::fs::write(tmp.path().join("sub/e.mp4"), b"").unwrap();

        let clips = discover_clips(&[tmp.path().to_path_buf()]).unwrap();
        let names: Vec<String> = clips
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.mp4", "b.MP4", "c.mov", "d.MOV"]);
    }

    #[test]
    fn discover_clips_accepts_explicit_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("x.mp4");
        std::fs::write(&f, b"").unwrap();
        assert_eq!(discover_clips(std::slice::from_ref(&f)).unwrap(), vec![f]);
    }

    #[test]
    fn discover_clips_rejects_missing_path() {
        assert!(discover_clips(&[PathBuf::from("does/not/exist.mp4")]).is_err());
    }

    fn sample_plan() -> Vec<PlannedClip> {
        vec![
            plan_clip(
                PathBuf::from("f/DJI_0004_D.MP4"),
                info(69, 878),
                t0(),
                HOUR,
                0.0,
            ),
            plan_clip(
                PathBuf::from("f/DJI_0123_D.MP4"),
                info(-9000, 384),
                t0(),
                HOUR,
                0.0,
            ),
            plan_clip(
                PathBuf::from("f/bad.mp4"),
                Err("boom".into()),
                t0(),
                HOUR,
                0.0,
            ),
        ]
    }

    #[test]
    fn table_lists_every_clip_with_status() {
        let s = format_plan_table(t0(), HOUR, &sample_plan());
        assert!(s.contains("2026-04-21T05:00:00Z"), "{s}");
        assert!(s.contains("DJI_0004_D.MP4"), "{s}");
        assert!(s.contains("2026-04-21T05:01:09Z"), "{s}"); // utc start, dated
        assert!(s.contains("00:01:09"), "{s}"); // from
        assert!(s.contains("00:15:47"), "{s}"); // to
        assert!(s.contains("render"), "{s}");
        assert!(s.contains("skip: outside activity"), "{s}");
        assert!(s.contains("error: boom"), "{s}");
    }

    #[test]
    fn table_shows_fractional_seconds() {
        let plan = vec![plan_clip(
            PathBuf::from("f/DJI_0004_D.MP4"),
            info(69, 877),
            t0(),
            HOUR,
            0.93,
        )];
        let s = format_plan_table(t0(), HOUR, &plan);
        assert!(s.contains("00:15:46.930"), "{s}");
    }

    #[test]
    fn manifest_json_round_trips_status() {
        let plan = sample_plan();
        let outcomes = vec![
            Outcome::Rendered(PathBuf::from("o/DJI_0004_D_overlay.mov")),
            Outcome::Skipped("outside activity".into()),
            Outcome::Failed("boom".into()),
        ];
        let json = manifest_json(t0(), HOUR, 0.0, &plan, &outcomes);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["clock_offset_s"], 0.0);
        assert_eq!(v["clips"].as_array().unwrap().len(), 3);
        assert_eq!(v["clips"][0]["status"], "rendered");
        assert_eq!(v["clips"][0]["from_s"], 69.0);
        assert_eq!(v["clips"][0]["to_s"], 947.0);
        assert_eq!(v["clips"][0]["in_clip_offset_s"], 0.0);
        assert_eq!(v["clips"][0]["output"], "o/DJI_0004_D_overlay.mov");
        assert_eq!(v["clips"][1]["status"], "skipped");
        assert_eq!(v["clips"][2]["status"], "failed");
        assert_eq!(v["clips"][2]["error"], "boom");
    }

    #[test]
    fn manifest_json_marks_missing_outcomes_failed() {
        let plan = sample_plan();
        let outcomes = vec![
            Outcome::Rendered(PathBuf::from("o/DJI_0004_D_overlay.mov")),
            Outcome::Skipped("outside activity".into()),
        ];
        let json = manifest_json(t0(), HOUR, 0.0, &plan, &outcomes);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["clips"].as_array().unwrap().len(), 3);
        assert_eq!(v["clips"][2]["status"], "failed");
        assert_eq!(v["clips"][2]["error"], "no outcome recorded");
    }

    #[test]
    fn hms_formats_whole_and_fractional_seconds() {
        assert_eq!(hms(Duration::from_secs(69)), "00:01:09");
        assert_eq!(hms(Duration::from_secs_f64(3723.5)), "01:02:03.500");
    }

    #[test]
    fn discover_clips_dedupes_dir_plus_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let a = tmp.path().join("a.mp4");
        let b = tmp.path().join("b.mp4");
        std::fs::write(&a, b"").unwrap();
        std::fs::write(&b, b"").unwrap();
        let clips = discover_clips(&[tmp.path().to_path_buf(), a.clone()]).unwrap();
        assert_eq!(clips, vec![a, b]);
    }
}
