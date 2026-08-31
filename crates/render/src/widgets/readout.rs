use activity::{Activity, Metric, Sample};
use chrono::{DateTime, FixedOffset, Local, TimeZone, Utc};
use layout::{DistanceUnit, ElevationUnit, Rect, Rider, SpeedUnit, Theme, Units, UtcOffset};
use std::time::Duration;
use tiny_skia::{Color, Pixmap};

use crate::text::TextCtx;

/// Render a readout widget into `pixmap`.
#[allow(clippy::too_many_arguments)]
pub fn render_readout(
    pixmap: &mut Pixmap,
    text_ctx: &mut TextCtx,
    theme: &Theme,
    units: &Units,
    rider: Option<&Rider>,
    timezone: Option<UtcOffset>,
    rect: Rect,
    metric_name: &str,
    label: &str,
    decimals: u32,
    font_size: f32,
    label_font_size: Option<f32>,
    unit_font_size: Option<f32>,
    activity: &Activity,
    t: Duration,
) {
    let sample = activity.sample_at(t);
    let (value_str, unit_str) = match Metric::from_str(metric_name) {
        Some(m) => format_metric(
            m,
            &sample,
            units,
            rider,
            activity.start_time,
            timezone,
            t,
            decimals,
        ),
        None => ("--".to_string(), ""),
    };

    // Colors: parse hex strings into tiny_skia::Color.
    let fg = super::parse_hex(&theme.fg).unwrap_or(Color::WHITE);
    let accent = super::parse_hex(&theme.accent).unwrap_or(fg);

    // Layout: label takes ~1/3 of height (top), value takes ~2/3 (below).
    let label_size = label_font_size.unwrap_or(font_size * 0.35);
    let label_x = rect.x as f32;
    let label_y = rect.y as f32;
    let value_y = rect.y as f32 + label_size * 1.4;

    text_ctx.draw(pixmap, label, label_x, label_y, label_size, accent);

    // Split the rect into a "number column" (left) and a "unit column"
    // (right) at a fixed fraction of the rect width. The unit left-aligns
    // to the column boundary and the number right-aligns against it with
    // a small gap. When multiple readouts share the same rect width (e.g.,
    // a vertical stack), their numbers and units share column positions
    // regardless of digit count.
    //
    // Cap the column leftward so the unit's right edge never leaves the
    // rect. On stacks of identically-sized readouts with identically-wide
    // units this preserves alignment; on mixed-unit stacks the widest
    // unit nudges its own column left, but the number column shifts with
    // it so number + unit stay paired.
    const UNIT_COL_FRAC: f32 = 0.7;
    const RIGHT_PAD: f32 = 2.0;
    let unit_size = unit_font_size.unwrap_or(font_size);
    let gap = font_size * 0.15;

    let default_unit_col_left = rect.x as f32 + rect.w as f32 * UNIT_COL_FRAC;
    let unit_w = if unit_str.is_empty() {
        0.0
    } else {
        text_ctx.measure_width_numeric(unit_str, unit_size)
    };
    let max_unit_col_left = rect.x as f32 + rect.w as f32 - unit_w - RIGHT_PAD;
    let unit_col_left = default_unit_col_left.min(max_unit_col_left);

    // Number's right edge: just left of the unit (with gap) when a unit is
    // present; at the rect's right edge otherwise. Without this, unit-less
    // metrics like elapsed time right-align to the 70% column and the
    // empty right-third of the rect lets a wide value bleed past the
    // rect's left edge into the neighboring readout.
    let num_right = if unit_str.is_empty() {
        rect.x as f32 + rect.w as f32 - RIGHT_PAD
    } else {
        unit_col_left - gap
    };

    let num_w = text_ctx.measure_width_numeric(&value_str, font_size);
    let num_x = num_right - num_w;
    text_ctx.draw_numeric(pixmap, &value_str, num_x, value_y, font_size, fg);
    if !unit_str.is_empty() {
        // Baseline-align the unit to the number. cosmic-text draws with `y`
        // as the top of the layout box; the baseline sits ≈0.85 * font_size
        // below that for Inter. Offset the unit's top by the baseline
        // difference so the two baselines coincide.
        const BASELINE_RATIO: f32 = 0.85;
        let unit_y = value_y + (font_size - unit_size) * BASELINE_RATIO;
        text_ctx.draw_numeric(pixmap, unit_str, unit_col_left, unit_y, unit_size, fg);
    }
}

#[allow(clippy::too_many_arguments)]
fn format_metric(
    m: Metric,
    s: &Sample,
    units: &Units,
    rider: Option<&Rider>,
    start_time: DateTime<Utc>,
    timezone: Option<UtcOffset>,
    t: Duration,
    decimals: u32,
) -> (String, &'static str) {
    let dec = decimals as usize;
    match m {
        Metric::Speed => match s.speed_mps {
            Some(mps) => match units.speed {
                SpeedUnit::Kmh => (format!("{:.*}", dec, mps * 3.6), "km/h"),
                SpeedUnit::Mph => (format!("{:.*}", dec, mps * 2.236_936_3), "mph"),
            },
            None => ("--".into(), ""),
        },
        Metric::HeartRate => match s.heart_rate_bpm {
            Some(v) => (format!("{}", v), "bpm"),
            None => ("--".into(), ""),
        },
        Metric::Power => match s.power_w {
            Some(v) => (format!("{}", v), "W"),
            None => ("--".into(), ""),
        },
        Metric::Cadence => match s.cadence_rpm {
            Some(v) => (format!("{}", v), "rpm"),
            None => ("--".into(), ""),
        },
        Metric::Altitude => match s.altitude_m {
            Some(m) => match units.elevation {
                ElevationUnit::M => (format!("{:.*}", dec, m), "m"),
                ElevationUnit::Ft => (format!("{:.*}", dec, m * 3.280_84), "ft"),
            },
            None => ("--".into(), ""),
        },
        Metric::Distance => match s.distance_m {
            Some(v) => match units.distance {
                DistanceUnit::Km => (format!("{:.*}", dec, v / 1000.0), "km"),
                DistanceUnit::Mi => (format!("{:.*}", dec, v / 1609.344), "mi"),
            },
            None => ("--".into(), ""),
        },
        Metric::ElevGain => match s.elev_gain_cum_m {
            Some(v) => match units.elevation {
                ElevationUnit::M => (format!("{:.*}", dec, v), "m"),
                ElevationUnit::Ft => (format!("{:.*}", dec, v * 3.280_84), "ft"),
            },
            None => ("--".into(), ""),
        },
        Metric::Gradient => match s.gradient_pct {
            Some(v) => (format!("{:.*}", dec, v), "%"),
            None => ("--".into(), ""),
        },
        Metric::TimeElapsed => (format_duration(t), ""),
        Metric::TimeOfDay => (format_time_of_day(start_time, t, timezone), ""),
        Metric::PowerToWeight => match (s.power_w, rider.map(|r| r.weight_kg)) {
            (Some(p), Some(w)) if w > 0.0 => (format!("{:.*}", dec, p as f32 / w), "W/kg"),
            _ => ("--".into(), ""),
        },
    }
}

/// Wall-clock time `t` into the activity, as `HH:MM:SS` (24-hour).
///
/// Uses the layout's fixed `timezone` when set; otherwise the rendering
/// machine's local zone, evaluated at the ride's instant so DST is respected.
fn format_time_of_day(
    start_time: DateTime<Utc>,
    t: Duration,
    timezone: Option<UtcOffset>,
) -> String {
    let Some(at) = chrono::TimeDelta::from_std(t)
        .ok()
        .and_then(|d| start_time.checked_add_signed(d))
    else {
        return "--".into();
    };
    let offset = match timezone {
        Some(tz) => FixedOffset::east_opt(tz.seconds_east()).expect("UtcOffset is range-checked"),
        None => Local.offset_from_utc_datetime(&at.naive_utc()),
    };
    at.with_timezone(&offset).format("%H:%M:%S").to_string()
}

fn format_duration(t: Duration) -> String {
    let total = t.as_secs();
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let sec = total % 60;
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, sec)
    } else {
        format!("{}:{:02}", m, sec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn epoch() -> DateTime<Utc> {
        Utc.timestamp_opt(0, 0).unwrap()
    }

    #[test]
    fn format_duration_under_hour() {
        assert_eq!(format_duration(Duration::from_secs(65)), "1:05");
    }

    #[test]
    fn format_duration_over_hour() {
        assert_eq!(format_duration(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn format_metric_speed_kmh() {
        let s = Sample {
            t: Duration::ZERO,
            lat: 0.0,
            lon: 0.0,
            altitude_m: None,
            speed_mps: Some(10.0), // 36 km/h
            heart_rate_bpm: None,
            cadence_rpm: None,
            power_w: None,
            distance_m: None,
            elev_gain_cum_m: None,
            gradient_pct: None,
        };
        let units = Units {
            speed: SpeedUnit::Kmh,
            distance: DistanceUnit::Km,
            elevation: ElevationUnit::M,
            temp: layout::TempUnit::C,
        };
        let (v, u) = format_metric(
            Metric::Speed,
            &s,
            &units,
            None,
            epoch(),
            None,
            Duration::ZERO,
            1,
        );
        assert_eq!(v, "36.0");
        assert_eq!(u, "km/h");
    }

    #[test]
    fn format_metric_speed_missing() {
        let s = Sample {
            t: Duration::ZERO,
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
        };
        let units = Units {
            speed: SpeedUnit::Kmh,
            distance: DistanceUnit::Km,
            elevation: ElevationUnit::M,
            temp: layout::TempUnit::C,
        };
        let (v, u) = format_metric(
            Metric::Speed,
            &s,
            &units,
            None,
            epoch(),
            None,
            Duration::ZERO,
            1,
        );
        assert_eq!(v, "--");
        assert_eq!(u, "");
    }

    #[test]
    fn format_metric_distance_km() {
        let s = Sample {
            t: Duration::ZERO,
            lat: 0.0,
            lon: 0.0,
            altitude_m: None,
            speed_mps: None,
            heart_rate_bpm: None,
            cadence_rpm: None,
            power_w: None,
            distance_m: Some(2500.0),
            elev_gain_cum_m: None,
            gradient_pct: None,
        };
        let units = Units {
            speed: SpeedUnit::Kmh,
            distance: DistanceUnit::Km,
            elevation: ElevationUnit::M,
            temp: layout::TempUnit::C,
        };
        let (v, u) = format_metric(
            Metric::Distance,
            &s,
            &units,
            None,
            epoch(),
            None,
            Duration::ZERO,
            2,
        );
        assert_eq!(v, "2.50");
        assert_eq!(u, "km");
    }

    #[test]
    fn format_metric_w_per_kg() {
        let s = Sample {
            t: Duration::ZERO,
            lat: 0.0,
            lon: 0.0,
            altitude_m: None,
            speed_mps: None,
            heart_rate_bpm: None,
            cadence_rpm: None,
            power_w: Some(220),
            distance_m: None,
            elev_gain_cum_m: None,
            gradient_pct: None,
        };
        let units = Units {
            speed: SpeedUnit::Kmh,
            distance: DistanceUnit::Km,
            elevation: ElevationUnit::M,
            temp: layout::TempUnit::C,
        };
        let rider = Rider { weight_kg: 73.3 };
        let (v, u) = format_metric(
            Metric::PowerToWeight,
            &s,
            &units,
            Some(&rider),
            epoch(),
            None,
            Duration::ZERO,
            2,
        );
        assert_eq!(v, "3.00");
        assert_eq!(u, "W/kg");
    }

    #[test]
    fn format_metric_w_per_kg_missing_weight() {
        let s = Sample {
            t: Duration::ZERO,
            lat: 0.0,
            lon: 0.0,
            altitude_m: None,
            speed_mps: None,
            heart_rate_bpm: None,
            cadence_rpm: None,
            power_w: Some(250),
            distance_m: None,
            elev_gain_cum_m: None,
            gradient_pct: None,
        };
        let units = Units {
            speed: SpeedUnit::Kmh,
            distance: DistanceUnit::Km,
            elevation: ElevationUnit::M,
            temp: layout::TempUnit::C,
        };
        let (v, u) = format_metric(
            Metric::PowerToWeight,
            &s,
            &units,
            None,
            epoch(),
            None,
            Duration::ZERO,
            1,
        );
        assert_eq!(v, "--");
        assert_eq!(u, "");
    }

    #[test]
    fn format_metric_distance_mi() {
        let s = Sample {
            t: Duration::ZERO,
            lat: 0.0,
            lon: 0.0,
            altitude_m: None,
            speed_mps: None,
            heart_rate_bpm: None,
            cadence_rpm: None,
            power_w: None,
            distance_m: Some(1609.344),
            elev_gain_cum_m: None,
            gradient_pct: None,
        };
        let units = Units {
            speed: SpeedUnit::Kmh,
            distance: DistanceUnit::Mi,
            elevation: ElevationUnit::M,
            temp: layout::TempUnit::C,
        };
        let (v, u) = format_metric(
            Metric::Distance,
            &s,
            &units,
            None,
            epoch(),
            None,
            Duration::ZERO,
            2,
        );
        assert_eq!(v, "1.00");
        assert_eq!(u, "mi");
    }

    fn blank_sample() -> Sample {
        Sample {
            t: Duration::ZERO,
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
        }
    }

    fn metric_units() -> Units {
        Units {
            speed: SpeedUnit::Kmh,
            distance: DistanceUnit::Km,
            elevation: ElevationUnit::M,
            temp: layout::TempUnit::C,
        }
    }

    #[test]
    fn time_of_day_is_wall_clock_in_layout_timezone() {
        // Ride started 05:13:02 UTC; 67 s in, a +09:00 clock reads 14:14:09.
        let start = Utc.with_ymd_and_hms(2026, 4, 21, 5, 13, 2).unwrap();
        let tz = UtcOffset::parse("+09:00").unwrap();
        assert_eq!(
            format_time_of_day(start, Duration::from_secs(67), Some(tz)),
            "14:14:09"
        );
    }

    #[test]
    fn time_of_day_wraps_past_midnight() {
        let start = Utc.with_ymd_and_hms(2026, 4, 21, 23, 59, 50).unwrap();
        assert_eq!(
            format_time_of_day(start, Duration::from_secs(20), Some(UtcOffset::UTC)),
            "00:00:10"
        );
    }

    #[test]
    fn time_of_day_negative_offset_crosses_date_backwards() {
        // 03:00:00 UTC at -05:30 is 21:30:00 the previous evening.
        let start = Utc.with_ymd_and_hms(2026, 4, 21, 3, 0, 0).unwrap();
        let tz = UtcOffset::parse("-05:30").unwrap();
        assert_eq!(
            format_time_of_day(start, Duration::ZERO, Some(tz)),
            "21:30:00"
        );
    }

    #[test]
    fn time_of_day_without_layout_timezone_uses_local_zone() {
        // Can't pin a value (depends on the machine), but it must agree with
        // chrono's Local for the same instant and must not be the elapsed time.
        let start = Utc.with_ymd_and_hms(2026, 4, 21, 5, 13, 2).unwrap();
        let t = Duration::from_secs(67);
        let expected = (start + chrono::TimeDelta::from_std(t).unwrap())
            .with_timezone(&chrono::Local)
            .format("%H:%M:%S")
            .to_string();
        assert_eq!(format_time_of_day(start, t, None), expected);
    }

    #[test]
    fn format_metric_time_of_day_differs_from_time_elapsed() {
        // Regression: time_of_day used to be a placeholder that rendered the
        // elapsed duration, making the two readouts indistinguishable.
        let start = Utc.with_ymd_and_hms(2026, 4, 21, 5, 13, 2).unwrap();
        let tz = Some(UtcOffset::parse("+09:00").unwrap());
        let s = blank_sample();
        let t = Duration::from_secs(67);
        let (elapsed, _) = format_metric(
            Metric::TimeElapsed,
            &s,
            &metric_units(),
            None,
            start,
            tz,
            t,
            0,
        );
        let (tod, unit) = format_metric(
            Metric::TimeOfDay,
            &s,
            &metric_units(),
            None,
            start,
            tz,
            t,
            0,
        );
        assert_eq!(elapsed, "1:07");
        assert_eq!(tod, "14:14:09");
        assert_eq!(unit, "");
    }
}
