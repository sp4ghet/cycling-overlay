#![cfg(feature = "ffmpeg-tests")]

//! End-to-end: synthesize tiny clips with known creation_time, run
//! `batch` against examples/short.gpx (2024-06-01T06:00:00Z → 06:00:19Z),
//! and check the outputs, manifest, and progress-JSON stream.

use assert_cmd::Command;
use std::path::{Path, PathBuf};
use std::process::Command as Proc;

fn workspace_root() -> PathBuf {
    let p = std::env::current_dir().unwrap();
    p.parent().unwrap().parent().unwrap().to_path_buf()
}

/// 16x16 black clip, `secs` long, stamped with `creation_time`.
fn make_clip(path: &Path, secs: f64, creation_time: &str) {
    let st = Proc::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c=black:s=16x16:r=10:d={secs}"),
            "-metadata",
            &format!("creation_time={creation_time}"),
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(path)
        .status()
        .expect("ffmpeg runs");
    assert!(st.success());
}

fn probe_duration(path: &Path) -> f64 {
    let out = Proc::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[test]
fn batch_renders_one_overlay_per_clip_and_writes_manifest() {
    let ws = workspace_root();
    let tmp = tempfile::TempDir::new().unwrap();
    let clips = tmp.path().join("clips");
    std::fs::create_dir(&clips).unwrap();

    // Inside: 06:00:05 → 06:00:09. Straddles end: 06:00:15 → 06:00:25 (clipped to 19).
    // Outside: 07:00:00.
    make_clip(&clips.join("inside.mp4"), 4.0, "2024-06-01T06:00:05Z");
    make_clip(&clips.join("late.mp4"), 10.0, "2024-06-01T06:00:15Z");
    make_clip(&clips.join("outside.mp4"), 2.0, "2024-06-01T07:00:00Z");

    let out = tmp.path().join("out");
    let assert = Command::cargo_bin("cycling-overlay")
        .unwrap()
        .args([
            "batch",
            "--input",
            ws.join("examples/short.gpx").to_str().unwrap(),
            "--layout",
            ws.join("examples/layout.json").to_str().unwrap(),
            "--clips",
            clips.to_str().unwrap(),
            "--output-dir",
            out.to_str().unwrap(),
            "--codec",
            "h264",
            "--fps",
            "10",
            "--progress-json",
        ])
        .assert()
        .success();

    let inside = out.join("inside_overlay.mp4");
    let late = out.join("late_overlay.mp4");
    assert!(inside.exists());
    assert!(late.exists());
    assert!(!out.join("outside_overlay.mp4").exists());
    assert!((probe_duration(&inside) - 4.0).abs() < 0.2);
    assert!((probe_duration(&late) - 4.0).abs() < 0.2); // 15 → 19

    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("batch-manifest.json")).unwrap())
            .unwrap();
    let statuses: Vec<&str> = manifest["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, vec!["rendered", "rendered", "skipped"]);
    assert_eq!(manifest["clips"][0]["from_s"], 5.0);
    assert_eq!(manifest["clips"][1]["to_s"], 19.0);

    // Progress stream: two clip events, and batch_done is the last line.
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    let lines: Vec<&str> = stderr.lines().filter(|l| l.starts_with('{')).collect();
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.contains(r#""type":"clip""#))
            .count(),
        2,
        "{stderr}"
    );
    let last: serde_json::Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    assert_eq!(last["type"], "batch_done", "{stderr}");
    assert_eq!(last["rendered"], 2);
    assert_eq!(last["skipped"], 1);
    assert_eq!(last["failed"], 0);
}

#[test]
fn batch_dry_run_prints_plan_and_renders_nothing() {
    let ws = workspace_root();
    let tmp = tempfile::TempDir::new().unwrap();
    let clip = tmp.path().join("c.mp4");
    make_clip(&clip, 2.0, "2024-06-01T06:00:05Z");
    let out = tmp.path().join("out");

    Command::cargo_bin("cycling-overlay")
        .unwrap()
        .args([
            "batch",
            "--input",
            ws.join("examples/short.gpx").to_str().unwrap(),
            "--layout",
            ws.join("examples/layout.json").to_str().unwrap(),
            "--clips",
            clip.to_str().unwrap(),
            "--output-dir",
            out.to_str().unwrap(),
            "--dry-run",
        ])
        .assert()
        .success()
        .stdout(predicates::str::contains("2024-06-01T06:00:05Z"))
        .stdout(predicates::str::contains("render"));

    assert!(!out.exists());
}
