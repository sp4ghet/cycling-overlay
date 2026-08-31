use activity::{Activity, Sample};
use layout::{ElevationUnit, ProfileRange, Rect, Theme, Units};
use std::time::Duration;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::text::TextCtx;

/// Render an altitude-vs-distance profile into `pixmap`.
///
/// Shape:
/// - X axis = cumulative `distance_m` across the activity.
/// - Y axis = `altitude_m`, inverted so higher altitude is drawn higher (smaller y).
/// - Filled area under the curve in the accent color at half alpha.
/// - Curve stroked on top in the fg color.
/// - A vertical marker line at the current time's distance position (accent, full alpha).
/// - Optionally, the current altitude (small) and gradient (large) as text
///   beside the marker, bottom-aligned to the rect. The block sits right of
///   the marker and flips to its left when it would overrun the rect.
///
/// `range` picks the whole ride or the lap containing `t` (see
/// [`profile_points`]). Samples missing either `distance_m` or `altitude_m`
/// are skipped; the polyline simply connects across the gap. If fewer than
/// two valid points remain, or if the whole activity has no altitude data,
/// this renders nothing. Likewise for a zero-span distance range.
#[allow(clippy::too_many_arguments)]
pub fn render_elevation_profile(
    pixmap: &mut Pixmap,
    text_ctx: &mut TextCtx,
    theme: &Theme,
    units: &Units,
    rect: Rect,
    show_altitude: bool,
    show_gradient: bool,
    range: ProfileRange,
    activity: &Activity,
    t: Duration,
) {
    let pts = profile_points(activity, range, t);
    if pts.len() < 2 {
        return;
    }

    // Distance bounds come from the min/max of kept points — not pts[0]/pts.last().
    // The samples list is time-ordered, but a skipped first/last sample would
    // leave a gap. min/max is robust either way.
    let mut min_d = f64::INFINITY;
    let mut max_d = f64::NEG_INFINITY;
    let mut min_a = f32::INFINITY;
    let mut max_a = f32::NEG_INFINITY;
    for &(d, a) in &pts {
        if d < min_d {
            min_d = d;
        }
        if d > max_d {
            max_d = d;
        }
        if a < min_a {
            min_a = a;
        }
        if a > max_a {
            max_a = a;
        }
    }
    let d_span = max_d - min_d;
    if d_span < 1e-9 {
        return;
    }
    // At least 1m of altitude span so flat routes still render as a flat band
    // rather than collapsing onto the baseline.
    let a_span = (max_a - min_a).max(1.0);

    // Rect in f32 for pixel math.
    let rx = rect.x as f32;
    let ry = rect.y as f32;
    let rw = rect.w as f32;
    let rh = rect.h as f32;

    let project = |d: f64, a: f32| -> (f32, f32) {
        let x = rx + ((d - min_d) / d_span) as f32 * rw;
        // Invert Y so higher altitude sits higher (smaller y).
        let y = ry + rh - ((a - min_a) / a_span) * rh;
        (x, y)
    };

    // Build the stroked curve and the filled area path.
    let mut curve = PathBuilder::new();
    let mut area = PathBuilder::new();
    let baseline_y = ry + rh;

    let (x0, y0) = project(pts[0].0, pts[0].1);
    curve.move_to(x0, y0);
    area.move_to(x0, baseline_y);
    area.line_to(x0, y0);

    for &(d, a) in &pts[1..] {
        let (x, y) = project(d, a);
        curve.line_to(x, y);
        area.line_to(x, y);
    }
    let (x_last, _) = project(pts.last().unwrap().0, pts.last().unwrap().1);
    area.line_to(x_last, baseline_y);
    area.close();

    let fg = crate::widgets::parse_hex(&theme.fg).unwrap_or(Color::WHITE);
    let accent = crate::widgets::parse_hex(&theme.accent).unwrap_or(fg);

    // Half-alpha accent for the fill. tiny-skia's Color is non-premultiplied
    // (premultiplication happens lazily inside Paint), so set_alpha(0.5) is
    // safe — no need to rebuild from rgba8.
    let mut accent_half = accent;
    accent_half.set_alpha(0.5);

    // Fill first so the stroke sits on top.
    if let Some(path) = area.finish() {
        let mut paint = Paint::default();
        paint.set_color(accent_half);
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Stroke the curve on top of the fill.
    if let Some(path) = curve.finish() {
        let mut paint = Paint::default();
        paint.set_color(fg);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 2.0,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    // Vertical marker at the current distance. Clamp so out-of-range t doesn't
    // draw outside the rect.
    let cur = activity.sample_at(t);
    if let (Some(d_cur), Some(_)) = (cur.distance_m, cur.altitude_m) {
        let clamped_d = d_cur.clamp(min_d, max_d);
        let mx = rx + ((clamped_d - min_d) / d_span) as f32 * rw;
        let mut marker = PathBuilder::new();
        marker.move_to(mx, ry);
        marker.line_to(mx, ry + rh);
        if let Some(path) = marker.finish() {
            let mut paint = Paint::default();
            paint.set_color(accent);
            paint.anti_alias = true;
            let stroke = Stroke {
                width: 2.0,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }

        if show_altitude || show_gradient {
            draw_labels(
                pixmap,
                text_ctx,
                units,
                rect,
                mx,
                fg,
                show_altitude.then_some(cur.altitude_m),
                show_gradient.then_some(cur.gradient_pct),
            );
        }
    }
}

/// The `(distance, altitude)` pairs the profile is drawn from, skipping
/// samples missing either. `ProfileRange::Lap` narrows to the lap containing
/// `t`; when no lap contains `t`, or the lap has too few points to draw, the
/// full ride is returned so the widget never blanks out.
pub(crate) fn profile_points(
    activity: &Activity,
    range: ProfileRange,
    t: Duration,
) -> Vec<(f64, f32)> {
    let collect = |keep: &dyn Fn(&Sample) -> bool| -> Vec<(f64, f32)> {
        activity
            .samples
            .iter()
            .filter(|s| keep(s))
            .filter_map(|s| match (s.distance_m, s.altitude_m) {
                (Some(d), Some(a)) => Some((d, a)),
                _ => None,
            })
            .collect()
    };
    if range == ProfileRange::Lap {
        if let Some(lap) = activity.lap_at(t) {
            let pts = collect(&|s| lap.contains(s.t));
            if pts.len() >= 2 {
                return pts;
            }
        }
    }
    collect(&|_| true)
}

/// Draw the altitude/gradient block beside the marker at `mx`. Each value
/// argument is `None` when that line is disabled and `Some(None)` when it is
/// enabled but the sample has no value (renders `--`).
#[allow(clippy::too_many_arguments)]
fn draw_labels(
    pixmap: &mut Pixmap,
    text_ctx: &mut TextCtx,
    units: &Units,
    rect: Rect,
    mx: f32,
    color: Color,
    altitude_m: Option<Option<f32>>,
    gradient_pct: Option<Option<f32>>,
) {
    let rh = rect.h as f32;
    // Sizes scale with the widget; the gradient is the headline figure.
    let grad_size = rh * 0.25;
    let alt_size = rh * 0.15;
    // cosmic-text's `y` is the top of the line box; Inter's box is ~1.2x
    // the font size, so use that as the line pitch when stacking.
    const LINE_PITCH: f32 = 1.2;
    let gap = grad_size * 0.3;

    // (text, size, top-y), stacked upwards from the bottom of the rect.
    let mut lines: Vec<(String, f32, f32)> = Vec::new();
    let mut bottom = rect.y as f32 + rh;
    if let Some(g) = gradient_pct {
        bottom -= grad_size * LINE_PITCH;
        lines.push((format_gradient(g), grad_size, bottom));
    }
    if let Some(a) = altitude_m {
        bottom -= alt_size * LINE_PITCH;
        lines.push((format_altitude(a, units.elevation), alt_size, bottom));
    }

    let widths: Vec<f32> = lines
        .iter()
        .map(|(s, size, _)| text_ctx.measure_width_numeric(s, *size))
        .collect();
    let block_w = widths.iter().cloned().fold(0.0, f32::max);
    let block_x = text_anchor(mx, block_w, rect, gap);
    // Left of the marker the block is right-aligned against it, so align
    // each line to the block's right edge; otherwise left-align to the marker.
    let flipped = block_x + block_w <= mx;

    for ((text, size, y), w) in lines.iter().zip(widths) {
        let x = if flipped {
            block_x + block_w - w
        } else {
            block_x
        };
        text_ctx.draw_numeric(pixmap, text, x, *y, *size, color);
    }
}

/// Current altitude as an integer in the layout's elevation unit.
pub(crate) fn format_altitude(alt_m: Option<f32>, unit: ElevationUnit) -> String {
    let Some(m) = alt_m else {
        return "--".into();
    };
    let (v, u) = match unit {
        ElevationUnit::M => (m, "m"),
        ElevationUnit::Ft => (m * 3.280_84, "ft"),
    };
    let r = v.round();
    let r = if r == 0.0 { 0.0 } else { r }; // never print "-0"
    format!("{r:.0} {u}")
}

/// Gradient as a signed percentage with one decimal; zero is `+0.0%`.
pub(crate) fn format_gradient(pct: Option<f32>) -> String {
    let Some(p) = pct else {
        return "--".into();
    };
    let s = format!("{p:+.1}");
    let s = if s == "-0.0" { "+0.0".to_string() } else { s };
    format!("{s}%")
}

/// Left x of a `text_w`-wide block anchored to the marker at `mx`: right of
/// the marker when it fits, else left of it, else pinned inside the rect.
fn text_anchor(mx: f32, text_w: f32, rect: Rect, gap: f32) -> f32 {
    let left = rect.x as f32;
    let right = left + rect.w as f32;
    let on_right = mx + gap;
    if on_right + text_w <= right {
        return on_right;
    }
    let on_left = mx - gap - text_w;
    if on_left >= left {
        return on_left;
    }
    (right - text_w).max(left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use activity::Lap;
    use chrono::{TimeZone, Utc};

    fn theme() -> Theme {
        Theme {
            font: "Inter".into(),
            fg: "#ffffff".into(),
            accent: "#ffcc00".into(),
            shadow: None,
        }
    }

    fn units() -> Units {
        Units {
            speed: layout::SpeedUnit::Kmh,
            distance: layout::DistanceUnit::Km,
            elevation: ElevationUnit::M,
            temp: layout::TempUnit::C,
        }
    }

    fn mk(secs: u64, distance: Option<f64>, altitude: Option<f32>) -> Sample {
        Sample {
            t: Duration::from_secs(secs),
            lat: 0.0,
            lon: 0.0,
            altitude_m: altitude,
            speed_mps: None,
            heart_rate_bpm: None,
            cadence_rpm: None,
            power_w: None,
            distance_m: distance,
            elev_gain_cum_m: None,
            gradient_pct: None,
        }
    }

    #[test]
    fn no_altitude_renders_nothing() {
        // Every sample has distance but no altitude — nothing to draw.
        let samples = vec![
            mk(0, Some(0.0), None),
            mk(10, Some(100.0), None),
            mk(20, Some(200.0), None),
        ];
        let activity = Activity::from_samples(Utc.timestamp_opt(0, 0).unwrap(), samples);
        let mut pix = Pixmap::new(64, 64).unwrap();
        render_elevation_profile(
            &mut pix,
            &mut TextCtx::new(),
            &theme(),
            &units(),
            Rect {
                x: 0,
                y: 0,
                w: 64,
                h: 64,
            },
            false,
            false,
            ProfileRange::Full,
            &activity,
            Duration::from_secs(10),
        );
        assert!(
            pix.data().chunks_exact(4).all(|p| p[3] == 0),
            "expected transparent pixmap when altitude is missing"
        );
    }

    #[test]
    fn no_distance_renders_nothing() {
        let samples = vec![
            mk(0, None, Some(10.0)),
            mk(10, None, Some(20.0)),
            mk(20, None, Some(30.0)),
        ];
        let activity = Activity::from_samples(Utc.timestamp_opt(0, 0).unwrap(), samples);
        let mut pix = Pixmap::new(64, 64).unwrap();
        render_elevation_profile(
            &mut pix,
            &mut TextCtx::new(),
            &theme(),
            &units(),
            Rect {
                x: 0,
                y: 0,
                w: 64,
                h: 64,
            },
            false,
            false,
            ProfileRange::Full,
            &activity,
            Duration::from_secs(10),
        );
        assert!(pix.data().chunks_exact(4).all(|p| p[3] == 0));
    }

    #[test]
    fn zero_distance_span_renders_nothing() {
        // All samples at distance 0 (e.g. stationary), but with altitude.
        let samples = vec![
            mk(0, Some(0.0), Some(10.0)),
            mk(10, Some(0.0), Some(20.0)),
            mk(20, Some(0.0), Some(30.0)),
        ];
        let activity = Activity::from_samples(Utc.timestamp_opt(0, 0).unwrap(), samples);
        let mut pix = Pixmap::new(64, 64).unwrap();
        render_elevation_profile(
            &mut pix,
            &mut TextCtx::new(),
            &theme(),
            &units(),
            Rect {
                x: 0,
                y: 0,
                w: 64,
                h: 64,
            },
            false,
            false,
            ProfileRange::Full,
            &activity,
            Duration::from_secs(10),
        );
        assert!(pix.data().chunks_exact(4).all(|p| p[3] == 0));
    }

    #[test]
    fn empty_samples_renders_nothing() {
        let activity = Activity::from_samples(Utc.timestamp_opt(0, 0).unwrap(), vec![]);
        let mut pix = Pixmap::new(64, 64).unwrap();
        render_elevation_profile(
            &mut pix,
            &mut TextCtx::new(),
            &theme(),
            &units(),
            Rect {
                x: 0,
                y: 0,
                w: 64,
                h: 64,
            },
            false,
            false,
            ProfileRange::Full,
            &activity,
            Duration::ZERO,
        );
        assert!(pix.data().chunks_exact(4).all(|p| p[3] == 0));
    }

    #[test]
    fn real_profile_draws_pixels() {
        // Triangle profile rising then falling.
        let mut samples = Vec::new();
        for i in 0..=10 {
            let d = i as f64 * 50.0;
            let a = if i <= 5 {
                i as f32 * 10.0
            } else {
                (10 - i) as f32 * 10.0
            };
            samples.push(mk(i as u64, Some(d), Some(a)));
        }
        let activity = Activity::from_samples(Utc.timestamp_opt(0, 0).unwrap(), samples);
        let mut pix = Pixmap::new(64, 64).unwrap();
        render_elevation_profile(
            &mut pix,
            &mut TextCtx::new(),
            &theme(),
            &units(),
            Rect {
                x: 0,
                y: 0,
                w: 64,
                h: 64,
            },
            false,
            false,
            ProfileRange::Full,
            &activity,
            Duration::from_secs(5),
        );
        assert!(pix.data().chunks_exact(4).any(|p| p[3] > 0));
    }

    fn rect(x: i32, w: u32) -> Rect {
        Rect { x, y: 0, w, h: 50 }
    }

    #[test]
    fn altitude_formats_as_integer_in_layout_unit() {
        assert_eq!(format_altitude(Some(534.4), ElevationUnit::M), "534 m");
        assert_eq!(format_altitude(Some(534.5), ElevationUnit::M), "535 m");
        assert_eq!(format_altitude(Some(534.0), ElevationUnit::Ft), "1752 ft");
    }

    #[test]
    fn altitude_missing_and_negative_zero() {
        assert_eq!(format_altitude(None, ElevationUnit::M), "--");
        assert_eq!(format_altitude(Some(-0.3), ElevationUnit::M), "0 m");
    }

    #[test]
    fn gradient_is_signed_with_one_decimal() {
        assert_eq!(format_gradient(Some(7.14)), "+7.1%");
        assert_eq!(format_gradient(Some(-3.25)), "-3.2%");
        assert_eq!(format_gradient(Some(12.0)), "+12.0%");
    }

    #[test]
    fn gradient_zero_is_positive_and_missing_is_dashes() {
        assert_eq!(format_gradient(Some(0.0)), "+0.0%");
        assert_eq!(format_gradient(Some(-0.04)), "+0.0%");
        assert_eq!(format_gradient(None), "--");
    }

    #[test]
    fn text_anchor_sits_right_of_marker_when_it_fits() {
        assert_eq!(text_anchor(100.0, 50.0, rect(0, 400), 6.0), 106.0);
    }

    #[test]
    fn text_anchor_flips_left_when_it_would_overrun_right_edge() {
        // 380 + 6 + 50 = 436 > 400 -> right-align against the marker instead.
        assert_eq!(text_anchor(380.0, 50.0, rect(0, 400), 6.0), 324.0);
        // Marker exactly on the edge.
        assert_eq!(text_anchor(400.0, 50.0, rect(0, 400), 6.0), 344.0);
    }

    #[test]
    fn text_anchor_clamps_inside_rect_when_neither_side_fits() {
        // rect [10, 50): text 30 wide fits neither right of 40 nor left of 40 with gap.
        // Falls back to right-aligning on the rect's right edge.
        assert_eq!(text_anchor(40.0, 30.0, rect(10, 40), 6.0), 20.0);
        // Text wider than the rect: pin to rect.x rather than going negative.
        assert_eq!(text_anchor(20.0, 60.0, rect(10, 40), 6.0), 10.0);
    }

    /// 0..=20 s, 50 m per second, altitude = t (a straight ramp), with laps
    /// [5, 10) and [10, 20).
    fn ramp_with_laps() -> Activity {
        let samples = (0..=20u64)
            .map(|i| mk(i, Some(i as f64 * 50.0), Some(i as f32)))
            .collect();
        let mut a = Activity::from_samples(Utc.timestamp_opt(0, 0).unwrap(), samples);
        a.laps = vec![
            Lap {
                start: Duration::from_secs(5),
                end: Duration::from_secs(10),
            },
            Lap {
                start: Duration::from_secs(10),
                end: Duration::from_secs(20),
            },
        ];
        a
    }

    #[test]
    fn profile_points_full_uses_every_valid_sample() {
        let a = ramp_with_laps();
        let pts = profile_points(&a, ProfileRange::Full, Duration::from_secs(7));
        assert_eq!(pts.len(), 21);
        assert_eq!(pts[0], (0.0, 0.0));
        assert_eq!(pts[20], (1000.0, 20.0));
    }

    #[test]
    fn profile_points_lap_keeps_only_the_containing_lap_half_open() {
        let a = ramp_with_laps();
        let pts = profile_points(&a, ProfileRange::Lap, Duration::from_secs(7));
        // [5, 10): t = 5, 6, 7, 8, 9
        assert_eq!(pts.len(), 5);
        assert_eq!(pts[0], (250.0, 5.0));
        assert_eq!(pts[4], (450.0, 9.0));
    }

    #[test]
    fn profile_points_lap_outside_any_lap_falls_back_to_full() {
        let a = ramp_with_laps();
        let pts = profile_points(&a, ProfileRange::Lap, Duration::from_secs(2));
        assert_eq!(pts.len(), 21);
        // Past the last lap, too (end is exclusive).
        let pts = profile_points(&a, ProfileRange::Lap, Duration::from_secs(20));
        assert_eq!(pts.len(), 21);
    }

    #[test]
    fn profile_points_lap_with_too_few_points_falls_back_to_full() {
        let mut a = ramp_with_laps();
        // A lap covering a single sample can't make a profile.
        a.laps = vec![Lap {
            start: Duration::from_secs(3),
            end: Duration::from_secs(4),
        }];
        let pts = profile_points(&a, ProfileRange::Lap, Duration::from_millis(3_500));
        assert_eq!(pts.len(), 21);
    }

    #[test]
    fn profile_points_skips_samples_missing_distance_or_altitude() {
        let samples = vec![
            mk(0, Some(0.0), Some(1.0)),
            mk(1, None, Some(2.0)),
            mk(2, Some(100.0), None),
            mk(3, Some(150.0), Some(4.0)),
        ];
        let a = Activity::from_samples(Utc.timestamp_opt(0, 0).unwrap(), samples);
        let pts = profile_points(&a, ProfileRange::Full, Duration::ZERO);
        assert_eq!(pts, vec![(0.0, 1.0), (150.0, 4.0)]);
    }
}
