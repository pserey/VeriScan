# VeriScan Interface Design

This document records the visual rules for VeriScan's desktop interface. Exact color values, font sizes, and spacing constants live in `src/ui/theme.rs`.

## Brand and color rules

The palette comes from the VeriScan mark (`#FFFFFF`, `#000000`, `#BF5454`, `#BCC5D4`, and `#F5F5F5`).

Surfaces stay near neutral with a slight cool slate tint matching the `218°` hue of `#BCC5D4`, so the interface does not bias color judgment on photos or film.

Reserve `#BF5454` (`accent`) for focal points: the single primary footer action (`Preview`, `Scan`, or `Export`), the active inspector tab underline, job progress, keyboard focus rings, active crop badges, and the rotation knob.

Use `success` (mineral green) for the `Connected` scanner indicator rather than `accent`, so healthy hardware status does not look like an error.

Every text and button color pair meets WCAG 2.1 AA contrast (`>= 4.5:1`).

## Themes

VeriScan ships two themes defined in `src/ui/theme.rs`: Darkroom (dark, default) and Flatbed (light).

The selected theme persists in `settings.json` as `theme` (`"dark"` or `"light"`), handled by `Prefs.theme` in `src/prefs.rs` and toggled from the segmented pill at the right of the device bar. Switching themes swaps the logo lockup between `docs/images/veriscan-logo-dark.svg` and `docs/images/veriscan-logo-light.svg`.

## Typography

Static TTF files are embedded from `src/ui/fonts/`: IBM Plex Sans (Regular, Medium, SemiBold) and IBM Plex Mono (Regular). They are licensed under SIL OFL 1.1, with notices in `src/ui/fonts/OFL.txt` and `packaging/arch/notices.hbs`.

Use the helpers in `src/ui/theme.rs` instead of constructing ad hoc `FontId` values:

- `heading()` (`15 pt` SemiBold) for modal titles and the dev scene heading.
- `section()` (`13 pt` SemiBold) for inspector section titles and active inspector tabs.
- `body()` (`14 pt` Regular) for option labels, dropdown items, and body text.
- `button()` (`14 pt` Medium) for buttons, toolbar controls, and segmented switches.
- `small()` (`12 pt` Regular) for hints, validation messages, filename previews, and canvas captions.
- `mono()` (`13 pt` Monospace) for footer telemetry, `DragValue` numeric inputs, zoom percentage, elapsed time, and slider values.

## Geometry and controls

Corner radii follow the scale in `src/ui/theme.rs`:

- `0 px` for scanned images, the flatbed frame, and the live scan canvas.
- `RADIUS_SM` (`2 px`) for crop badges, canvas captions, and progress rails.
- `RADIUS` (`4 px`) for buttons, text fields, dropdowns, numeric inputs, and session thumbnails.
- `RADIUS_LG` (`6 px`) for segmented switch trays, modals, and popups.

Inspector tabs (`Input`, `Crop`, `Color`, `Output`) use transparent backgrounds and mark the active tab with a `2 px` `accent` underline along the bottom divider.

Mode switches (`Preview` / `Captured` in the canvas toolbar, and Darkroom / Flatbed in the device bar) sit inside a `matte` tray with a `1 px` `divider` border. The active segment uses `field_hover` fill with a `control_outline` border.

## Buttons and icons

Controls follow a hybrid presentation policy:

- Pure icons with hover tooltips and shortcuts: canvas edit tools (`crop`, `rotate-left`, `rotate-right`, `flip-horizontal`), device bar `Refresh`, the Darkroom and Flatbed theme pill (`theme-dark`, `theme-light`), session strip reorder and remove buttons (`move-left`, `move-right`, `remove`), and the `Output` folder picker (`browse-folder`).
- Icon with text: `New session` in the session strip, and `Reset` in the `Color` pane and the item crop toolbar.
- Text only: footer actions (`Preview`, `Scan`, `Export`, `Cancel`), canvas zoom (`Fit`, `Actual size`), inspector actions (`Auto levels`, `Add sub-crop`, `Calibrate`, `Save profile`, `Profile actions`, `Apply crop`), and confirmation dialogs.

Custom icons live in `assets/icons/` and load through `egui_extras` in `src/ui/icons.rs`. Author every icon on a `32x32` viewBox with a transparent background and pure `#ffffff` presentation attributes (`fill="#ffffff"`), with no `<style>` tags, so `.tint(...)` produces exact theme colors in both Darkroom and Flatbed. Every icon button sets an accessible `WidgetInfo` label and a hover tooltip.

## Optical crop reticle

Crop overlays in `src/ui/canvas.rs` paint a `3 px` dark backing stroke (`reticle_casing`) under `#FFFFFF` active strokes (`reticle_active`) and `#BCC5D4` secondary strokes (`reticle_secondary`). This keeps crops readable over both white paper and orange film negatives. Crops outside the valid area switch to `error`.

Resize handles are `8x8` `#FFFFFF` squares with a `1 px` black inside border. The rotation stem is `1.5 px` `#FFFFFF` over dark casing, ending in a `5.5 px` radius `accent` circle with a `1.5 px` `#FFFFFF` border.

## Verifying visual changes

- Run `cargo run -- --dev-scene` to inspect shared controls, button states, and icons in both themes.
- Run `cargo run -- --simulated` to test the full workspace without scanner hardware. Check `--scale 1.25` and narrow window widths too.
- Run `VERISCAN_UI_SHOTS=/tmp/veriscan-shots cargo test --test ui_workspace -- --test-threads=1` to render headless PNGs of both themes and every workspace flow.
