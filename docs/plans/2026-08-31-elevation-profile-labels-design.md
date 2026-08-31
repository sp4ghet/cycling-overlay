# Elevation profile: altitude and gradient labels

Date: 2026-08-31

## Goal

Let the `elevation_profile` widget show the current altitude and gradient
beside its progress marker, in the style of a climbing-app overlay:

```
                     │ 534 m
                     │ +7.1%
─────────────────────┴────────
```

## Layout config

Two optional booleans on `elevation_profile`, both defaulting to `false` so
existing layouts render byte-identically:

```json
{
    "type": "elevation_profile", "id": "elev_profile",
    "rect": { "x": 80, "y": 60, "w": 600, "h": 180 },
    "show_altitude": true,
    "show_gradient": true
}
```

No validation changes: booleans cannot be malformed, and the widget already
tolerates missing altitude/distance at render time. No font-size fields for
now; sizes derive from the rect (below) and fields can be added later.

## Rendering

- Text block is anchored to the vertical marker and travels with it. It is
  bottom-aligned to the rect baseline and stacked: altitude on top (small),
  gradient below (large). With one flag on, that line sits alone at the bottom.
- Sizes derive from rect height: gradient ≈ 25 % of `h`, altitude ≈ 15 % of
  `h` (`h: 180` → 45 px / 27 px).
- Both lines use the theme `fg` colour and the numeric text path
  (`draw_numeric`) so digits do not jitter as values change.
- Text starts a small gap right of the marker. If it would overrun the rect's
  right edge, the block flips to the left of the marker, right-aligned against
  it. Text never leaves the rect horizontally; overlapping the fill vertically
  is intended.
- Altitude: integer in the layout's elevation unit (`534 m`, `1752 ft`).
- Gradient: always signed, one decimal (`+7.1%`, `-3.2%`, `+0.0%`), taken
  directly from `sample.gradient_pct`, which the activity crate already
  smooths over a distance window.
- Missing data renders `--` for that line (readout convention); an enabled
  flag never silently draws nothing.

## Implementation

- `crates/layout/src/lib.rs`: add `#[serde(default)] show_altitude: bool` and
  `#[serde(default)] show_gradient: bool` to `Widget::ElevationProfile`.
- `crates/render/src/widgets/elevation_profile.rs`: `render_elevation_profile`
  gains `text_ctx: &mut TextCtx`, `units: &Units`, and the two flags. Existing
  fill/curve/marker geometry is untouched; the text step runs after the marker
  and reuses its `mx`. Pure helpers `format_altitude`, `format_gradient`, and
  `text_anchor(mx, text_w, rect)` hold the string and flip rules.
- `crates/render/src/frame.rs` passes the new arguments through.
  `render_frame`'s signature is unchanged, so CLI and GUI need no edits.

## Testing

- Unit: altitude in m/ft, rounding, `--` when missing; gradient sign for
  positive/negative/zero, one decimal, `--` when missing.
- Unit: `text_anchor` for the normal case, the flip at the right edge, and a
  marker exactly at the edge.
- Golden: new `elev_mid_labels.png` (existing `elev_mid` fixture with both
  flags on). Existing `elev_mid.png` must remain byte-identical.
- End-to-end: render 2 s of a real ride and inspect a frame.

## Docs

- `docs/layouts.md`: document the two fields and the format rules.
- `examples/layout-cycling.json`: enable both flags in the showcase layout.

## Out of scope

- Font-size overrides, colour overrides, fixed-corner placement.
- Showing the labels on `bar`/`meter`/`gauge`.
