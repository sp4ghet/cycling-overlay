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

/// 16x16 black clip, `secs` long, stamped with `creation_time` when given.
fn make_clip_with(path: &Path, secs: f64, creation_time: Option<&str>) {
    let mut cmd = Proc::new("ffmpeg");
    cmd.args([
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        &format!("color=c=black:s=16x16:r=10:d={secs}"),
    ]);
    if let Some(ct) = creation_time {
        cmd.args(["-metadata", &format!("creation_time={ct}")]);
    }
    let st = cmd
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(path)
        .status()
        .expect("ffmpeg runs");
    assert!(st.success());
}

/// 16x16 black clip, `secs` long, stamped with `creation_time`.
fn make_clip(path: &Path, secs: f64, creation_time: &str) {
    make_clip_with(path, secs, Some(creation_time));
}

/// Same, but without any creation_time tag (so `batch` cannot place it).
fn make_clip_untagged(path: &Path, secs: f64) {
    make_clip_with(path, secs, None);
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
        .expect("ffprobe to run");
    assert!(
        out.status.success(),
        "ffprobe failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.2
}

#[test]
fn batch_renders_one_overlay_per_clip_and_writes_manifest() {
    let ws = workspace_root();
    let tmp = tempfile::TempDir::new().unwrap();
    let clips = tmp.path().join("clips");
    std::fs::create_dir(&clips).unwrap();

    // Early: 05:59:57 → 06:00:03 (starts 3 s before the activity; clipped to 0 → 3).
    // Inside: 06:00:05 → 06:00:09. Straddles end: 06:00:15 → 06:00:25 (clipped to 19).
    // Outside: 07:00:00.
    // Manifest/progress order relies on `discover_clips` sorting by file name:
    // early, inside, late, outside.
    make_clip(&clips.join("early.mp4"), 6.0, "2024-06-01T05:59:57Z");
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
            "--clock-offset",
            "0",
            "--progress-json",
        ])
        .assert()
        .success();

    let early = out.join("early_overlay.mp4");
    let inside = out.join("inside_overlay.mp4");
    let late = out.join("late_overlay.mp4");
    assert!(early.exists());
    assert!(inside.exists());
    assert!(late.exists());
    assert!(!out.join("outside_overlay.mp4").exists());
    assert!(approx(probe_duration(&early), 3.0)); // -3 → 3, clipped to 0 → 3
    assert!(approx(probe_duration(&inside), 4.0));
    assert!(approx(probe_duration(&late), 4.0)); // 15 → 19

    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("batch-manifest.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["clock_offset_s"], 0.0);
    let rows = manifest["clips"].as_array().unwrap();
    let statuses: Vec<&str> = rows.iter().map(|c| c["status"].as_str().unwrap()).collect();
    assert_eq!(
        statuses,
        vec!["rendered", "rendered", "rendered", "skipped"]
    );

    // Full mapping for each rendered row: (from_s, to_s, in_clip_offset_s).
    for (i, (from, to, off)) in [(0.0, 3.0, 3.0), (5.0, 9.0, 0.0), (15.0, 19.0, 0.0)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(rows[i]["from_s"], from, "row {i}: {}", rows[i]);
        assert_eq!(rows[i]["to_s"], to, "row {i}: {}", rows[i]);
        assert_eq!(rows[i]["in_clip_offset_s"], off, "row {i}: {}", rows[i]);
    }
    assert_eq!(rows[1]["clip_start_utc"], "2024-06-01T06:00:05+00:00");
    assert!(
        approx(rows[1]["clip_duration_s"].as_f64().unwrap(), 4.0),
        "{}",
        rows[1]
    );

    // Progress stream: three clip events in order, and batch_done is the last line.
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    let lines: Vec<&str> = stderr.lines().filter(|l| l.starts_with('{')).collect();
    let clip_events: Vec<serde_json::Value> = lines
        .iter()
        .filter(|l| l.contains(r#""type":"clip""#))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(clip_events.len(), 3, "{stderr}");
    for (i, (ev, name)) in clip_events
        .iter()
        .zip(["early.mp4", "inside.mp4", "late.mp4"])
        .enumerate()
    {
        assert_eq!(ev["index"], i as u64 + 1, "{ev}");
        assert_eq!(ev["total"], 3, "{ev}");
        assert_eq!(ev["clip"], name, "{ev}");
    }
    let last: serde_json::Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    assert_eq!(last["type"], "batch_done", "{stderr}");
    assert_eq!(last["rendered"], 3);
    assert_eq!(last["skipped"], 1);
    assert_eq!(last["failed"], 0);
    assert!(
        last["manifest"]
            .as_str()
            .unwrap()
            .ends_with("batch-manifest.json"),
        "{last}"
    );
}

#[test]
fn batch_dry_run_prints_plan_and_renders_nothing() {
    let ws = workspace_root();
    let tmp = tempfile::TempDir::new().unwrap();
    let clip = tmp.path().join("c.mp4");
    make_clip(&clip, 2.0, "2024-06-01T06:00:05Z");
    let out = tmp.path().join("out");

    // --clock-offset -5 shifts the clip's 06:00:05 start back to 06:00:00,
    // i.e. activity offset 00:00:00.
    let assert = Command::cargo_bin("cycling-overlay")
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
            "--clock-offset",
            "-5",
            "--dry-run",
        ])
        .assert()
        .success()
        .stdout(predicates::str::contains("2024-06-01T06:00:00Z"))
        .stdout(predicates::str::contains("00:00:00"));

    let stdout = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    assert!(
        stdout
            .lines()
            .any(|l| l.contains("c.mp4") && l.trim_end().ends_with("render")),
        "{stdout}"
    );
    assert!(!out.exists());
}

#[test]
fn batch_clip_without_creation_time_fails_but_others_render() {
    let ws = workspace_root();
    let tmp = tempfile::TempDir::new().unwrap();
    let clips = tmp.path().join("clips");
    std::fs::create_dir(&clips).unwrap();
    make_clip(&clips.join("good.mp4"), 2.0, "2024-06-01T06:00:05Z");
    make_clip_untagged(&clips.join("untagged.mp4"), 2.0);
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
            clips.to_str().unwrap(),
            "--output-dir",
            out.to_str().unwrap(),
            "--codec",
            "h264",
            "--fps",
            "10",
        ])
        .assert()
        .failure();

    assert!(out.join("good_overlay.mp4").exists());
    assert!(!out.join("untagged_overlay.mp4").exists());

    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("batch-manifest.json")).unwrap())
            .unwrap();
    let rows = manifest["clips"].as_array().unwrap();
    let statuses: Vec<&str> = rows.iter().map(|c| c["status"].as_str().unwrap()).collect();
    assert!(statuses.contains(&"rendered"), "{statuses:?}");
    assert!(statuses.contains(&"failed"), "{statuses:?}");
    let failed = rows.iter().find(|c| c["status"] == "failed").unwrap();
    assert!(
        failed["error"].as_str().unwrap().contains("creation_time"),
        "{failed}"
    );
}

#[test]
fn batch_dry_run_rejects_invalid_layout() {
    let ws = workspace_root();
    let tmp = tempfile::TempDir::new().unwrap();
    let clip = tmp.path().join("c.mp4");
    make_clip(&clip, 2.0, "2024-06-01T06:00:05Z");

    // Widget rect starts at x=5000 on a 1920-wide canvas: validation must fail.
    let layout_json = r##"{
        "version": 1,
        "canvas": { "width": 1920, "height": 1080, "fps": 30 },
        "units": { "speed": "kmh", "distance": "km", "elevation": "m", "temp": "c" },
        "theme": { "font": "Inter", "fg": "#ffffff", "accent": "#ffcc00", "shadow": null },
        "widgets": [
            { "type": "readout", "id": "spd",
              "metric": "speed",
              "rect": { "x": 5000, "y": 900, "w": 300, "h": 120 },
              "label": "SPEED", "decimals": 1, "font_size": 72.0 }
        ]
    }"##;
    let layout_path = tmp.path().join("layout.json");
    std::fs::write(&layout_path, layout_json).unwrap();

    Command::cargo_bin("cycling-overlay")
        .unwrap()
        .args([
            "batch",
            "--input",
            ws.join("examples/short.gpx").to_str().unwrap(),
            "--layout",
            layout_path.to_str().unwrap(),
            "--clips",
            clip.to_str().unwrap(),
            "--dry-run",
        ])
        .assert()
        .failure()
        .stderr(predicates::str::contains("validating layout"));
}
