use activity::{apply_lap_specs, Activity, Lap, LapSpec};
use serde::Serialize;

/// One lap as the GUI shows it: the spec it came from (empty for laps read
/// from the file), its kind (`time` | `strava` | `file`), and resolved times.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LapInfo {
    pub spec: String,
    pub kind: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

/// Put the GUI's lap list into effect on `activity`: start from the laps
/// the file carried, then apply `specs` (empty keeps the file's laps).
/// Any bad spec fails the whole call and leaves `activity` untouched.
pub fn apply_specs(
    activity: &mut Activity,
    file_laps: &[Lap],
    specs: &[String],
) -> Result<Vec<LapInfo>, String> {
    let parsed = specs
        .iter()
        .map(|s| LapSpec::parse(s).map_err(|e| e.to_string()))
        .collect::<Result<Vec<LapSpec>, String>>()?;

    let previous = std::mem::replace(&mut activity.laps, file_laps.to_vec());
    if let Err(e) = apply_lap_specs(activity, &parsed) {
        activity.laps = previous;
        return Err(e.to_string());
    }

    let info = |spec: String, kind: &str, l: &Lap| LapInfo {
        spec,
        kind: kind.into(),
        start_seconds: l.start.as_secs_f64(),
        end_seconds: l.end.as_secs_f64(),
    };
    let infos = if parsed.is_empty() {
        activity
            .laps
            .iter()
            .map(|l| info(String::new(), "file", l))
            .collect()
    } else {
        // apply_lap_specs keeps activity.laps in spec order.
        specs
            .iter()
            .zip(&parsed)
            .zip(&activity.laps)
            .map(|((spec, p), l)| {
                let kind = match p {
                    LapSpec::Time(_) => "time",
                    LapSpec::SampleRange { .. } => "strava",
                };
                info(spec.clone(), kind, l)
            })
            .collect()
    };
    Ok(infos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use activity::{Activity, Lap, Sample};
    use chrono::{TimeZone, Utc};
    use std::time::Duration;

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    fn lap(a: u64, b: u64) -> Lap {
        Lap {
            start: secs(a),
            end: secs(b),
        }
    }

    /// Ten samples at t = 0..=9 s.
    fn ride() -> Activity {
        let samples = (0..10u64)
            .map(|t| Sample {
                t: secs(t),
                lat: 0.0,
                lon: 0.0,
                altitude_m: None,
                speed_mps: None,
                heart_rate_bpm: None,
                cadence_rpm: None,
                power_w: None,
                distance_m: None,
                elev_gain_cum_m: None,
                gradient_pct: None,
            })
            .collect();
        Activity::from_samples(Utc.timestamp_opt(0, 0).unwrap(), samples)
    }

    #[test]
    fn empty_specs_restore_file_laps_and_report_them() {
        let mut a = ride();
        a.laps = vec![lap(1, 2)]; // stale GUI laps from a previous call
        let file_laps = vec![lap(0, 4), lap(4, 9)];
        let infos = apply_specs(&mut a, &file_laps, &[]).unwrap();
        assert_eq!(a.laps, file_laps);
        assert_eq!(
            infos,
            vec![
                LapInfo {
                    spec: String::new(),
                    kind: "file".into(),
                    start_seconds: 0.0,
                    end_seconds: 4.0
                },
                LapInfo {
                    spec: String::new(),
                    kind: "file".into(),
                    start_seconds: 4.0,
                    end_seconds: 9.0
                },
            ]
        );
    }

    #[test]
    fn specs_replace_file_laps_and_report_kind_and_times() {
        let mut a = ride();
        let file_laps = vec![lap(0, 9)];
        let specs = vec![
            "0:00:01-0:00:03".to_string(),
            "https://www.strava.com/activities/1/analysis/5/7".to_string(),
        ];
        let infos = apply_specs(&mut a, &file_laps, &specs).unwrap();
        assert_eq!(a.laps, vec![lap(1, 3), lap(5, 8)]);
        assert_eq!(
            infos,
            vec![
                LapInfo {
                    spec: specs[0].clone(),
                    kind: "time".into(),
                    start_seconds: 1.0,
                    end_seconds: 3.0
                },
                LapInfo {
                    spec: specs[1].clone(),
                    kind: "strava".into(),
                    start_seconds: 5.0,
                    end_seconds: 8.0
                },
            ]
        );
    }

    #[test]
    fn bad_spec_fails_whole_call_and_leaves_activity_untouched() {
        let mut a = ride();
        a.laps = vec![lap(1, 2)];
        let err = apply_specs(&mut a, &[lap(0, 9)], &["0-5".into(), "nope".into()]).unwrap_err();
        assert!(err.contains("nope"), "{err}");
        assert_eq!(a.laps, vec![lap(1, 2)]);
    }

    #[test]
    fn overlap_error_surfaces_message() {
        let mut a = ride();
        let err = apply_specs(&mut a, &[], &["0-5".into(), "3-8".into()]).unwrap_err();
        assert!(err.contains("overlap"), "{err}");
    }
}
