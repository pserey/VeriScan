//! Pure rules: typed capabilities from options, resolution choice, and
//! Auto preview dpi.

use super::types::{
    Capabilities, Geometry, OptionConstraint, OptionInfo, OptionKind, OptionUnit, Resolutions, Span,
};

pub const SOURCE: &str = "source";
pub const MODE: &str = "mode";
pub const RESOLUTION: &str = "resolution";
pub const DEPTH: &str = "depth";
pub const PREVIEW: &str = "preview";
pub const TL_X: &str = "tl-x";
pub const TL_Y: &str = "tl-y";
pub const BR_X: &str = "br-x";
pub const BR_Y: &str = "br-y";
/// The well-known SANE button that calibrates without scanning
/// (`SANE_NAME_CALIBRATE`).
pub const CALIBRATE: &str = "calibrate";

/// Pixels the Auto preview dpi aims for over the full source area.
pub const AUTO_PREVIEW_PIXELS: f64 = 1_000_000.0;

pub fn find<'a>(options: &'a [OptionInfo], name: &str) -> Option<&'a OptionInfo> {
    options.iter().find(|o| o.name == name && o.active)
}

/// Builds typed capabilities from the current option list.
pub fn capabilities(options: &[OptionInfo]) -> Capabilities {
    let texts = |name| match find(options, name).map(|o| &o.constraint) {
        Some(OptionConstraint::Texts(values)) => values.clone(),
        _ => Vec::new(),
    };
    Capabilities {
        sources: texts(SOURCE),
        modes: texts(MODE),
        resolutions: find(options, RESOLUTION).and_then(resolutions),
        depths: find(options, DEPTH).map(depths).unwrap_or_default(),
        geometry: geometry(options),
        preview_flag: find(options, PREVIEW)
            .is_some_and(|o| o.kind == OptionKind::Bool && o.settable),
        calibrate: find(options, CALIBRATE)
            .is_some_and(|o| o.kind == OptionKind::Button && o.settable),
        options: options.to_vec(),
    }
}

fn resolutions(option: &OptionInfo) -> Option<Resolutions> {
    match &option.constraint {
        OptionConstraint::Numbers(values) if !values.is_empty() => {
            let mut values = values.clone();
            values.sort_by(f64::total_cmp);
            values.dedup();
            Some(Resolutions::List(values))
        }
        &OptionConstraint::Range { min, max, step } => {
            let step = if step <= 0.0 && option.kind == OptionKind::Int {
                1.0
            } else {
                step
            };
            Some(Resolutions::Range { min, max, step })
        }
        _ => None,
    }
}

fn depths(option: &OptionInfo) -> Vec<u32> {
    let mut values: Vec<u32> = match &option.constraint {
        OptionConstraint::Numbers(values) => values.iter().map(|v| *v as u32).collect(),
        &OptionConstraint::Range { min, max, .. } => [1, 8, 16]
            .into_iter()
            .filter(|d| f64::from(*d) >= min && f64::from(*d) <= max)
            .collect(),
        _ => Vec::new(),
    };
    values.sort_unstable();
    values.dedup();
    values
}

fn geometry(options: &[OptionInfo]) -> Option<Geometry> {
    let span = |name| {
        let option = find(options, name)?;
        if option.unit != OptionUnit::Mm {
            return None;
        }
        match option.constraint {
            OptionConstraint::Range { min, max, .. } => Some(Span { min, max }),
            _ => None,
        }
    };
    let (tl_x, tl_y, br_x, br_y) = (span(TL_X)?, span(TL_Y)?, span(BR_X)?, span(BR_Y)?);
    Some(Geometry {
        x: Span {
            min: tl_x.min,
            max: br_x.max,
        },
        y: Span {
            min: tl_y.min,
            max: br_y.max,
        },
    })
}

/// The dpi to use after the resolution list changed, for example after a
/// source change: a supported saved preference, else the accepted current
/// value, else the supported value nearest the preference or the previous
/// dpi (ties lower).
pub fn choose_resolution(
    resolutions: &Resolutions,
    preferred: Option<f64>,
    current: Option<f64>,
    previous: Option<f64>,
) -> f64 {
    if let Some(dpi) = preferred.filter(|dpi| resolutions.supports(*dpi)) {
        return dpi;
    }
    if let Some(dpi) = current.filter(|dpi| resolutions.supports(*dpi)) {
        return dpi;
    }
    let target = preferred
        .or(previous)
        .or(current)
        .unwrap_or_else(|| resolutions.lowest());
    resolutions.nearest(target)
}

/// The lowest supported dpi that yields about [`AUTO_PREVIEW_PIXELS`] over the
/// source area, or the highest supported dpi when every value yields less.
pub fn auto_preview_dpi(resolutions: &Resolutions, geometry: Option<Geometry>) -> f64 {
    let Some(geometry) = geometry else {
        return resolutions.nearest(75.0);
    };
    let area = geometry.full_area();
    match resolutions {
        Resolutions::List(values) => values
            .iter()
            .copied()
            .find(|dpi| area.pixels_at(*dpi) >= AUTO_PREVIEW_PIXELS)
            .unwrap_or_else(|| resolutions.highest()),
        Resolutions::Range { .. } => {
            let square_inches = (area.width / 25.4) * (area.height / 25.4);
            if square_inches <= 0.0 {
                return resolutions.highest();
            }
            let mut dpi = resolutions.at_least((AUTO_PREVIEW_PIXELS / square_inches).sqrt());
            // Pixel rounding can leave the estimate just short of the target.
            while area.pixels_at(dpi) < AUTO_PREVIEW_PIXELS && dpi < resolutions.highest() {
                dpi = resolutions.at_least(dpi + 1e-3);
            }
            dpi
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(values: &[f64]) -> Resolutions {
        Resolutions::List(values.to_vec())
    }

    #[test]
    fn nearest_resolution_breaks_ties_low() {
        assert_eq!(list(&[100.0, 200.0]).nearest(150.0), 100.0);
        assert_eq!(list(&[100.0, 200.0]).nearest(151.0), 200.0);
        let range = Resolutions::Range {
            min: 50.0,
            max: 600.0,
            step: 100.0,
        };
        assert_eq!(range.nearest(200.0), 150.0);
        assert_eq!(range.nearest(201.0), 250.0);
        assert_eq!(range.nearest(9_999.0), 550.0);
        assert!(range.supports(450.0) && !range.supports(400.0));
    }

    #[test]
    fn source_change_resolution_policy() {
        let film = list(&[600.0, 1200.0, 2400.0, 4800.0]);
        // A supported saved preference wins.
        assert_eq!(
            choose_resolution(&film, Some(2400.0), Some(600.0), Some(300.0)),
            2400.0
        );
        // Else the accepted current value.
        assert_eq!(
            choose_resolution(&film, Some(2000.0), Some(1200.0), Some(300.0)),
            1200.0
        );
        // Else nearest to the preference, ties low.
        assert_eq!(
            choose_resolution(&film, Some(1800.0), Some(75.0), None),
            1200.0
        );
        // Else nearest to the previous dpi.
        assert_eq!(
            choose_resolution(&film, None, Some(75.0), Some(300.0)),
            600.0
        );
    }

    #[test]
    fn auto_preview_dpi_targets_one_megapixel() {
        let full = Geometry {
            x: Span {
                min: 0.0,
                max: 216.0,
            },
            y: Span {
                min: 0.0,
                max: 297.0,
            },
        };
        let geometry = Some(full);
        // A4-ish: 75 dpi gives ~0.55 MP, 100 dpi ~0.99 MP, 150 dpi ~2.2 MP.
        let values = list(&[75.0, 100.0, 150.0, 300.0]);
        assert_eq!(auto_preview_dpi(&values, geometry), 150.0);
        // When every value yields less, use the highest.
        assert_eq!(auto_preview_dpi(&list(&[25.0, 50.0]), geometry), 50.0);
        let range = Resolutions::Range {
            min: 1.0,
            max: 1200.0,
            step: 1.0,
        };
        let dpi = auto_preview_dpi(&range, geometry);
        let area = full.full_area();
        assert!(area.pixels_at(dpi) >= AUTO_PREVIEW_PIXELS);
        assert!(area.pixels_at(dpi - 1.0) < AUTO_PREVIEW_PIXELS);
    }

    #[test]
    fn capabilities_from_options() {
        let option = |name: &str, kind, unit, constraint| OptionInfo {
            name: name.into(),
            title: name.into(),
            kind,
            unit,
            constraint,
            len: 1,
            active: true,
            settable: true,
            readable: true,
        };
        let range = |min, max| OptionConstraint::Range {
            min,
            max,
            step: 0.0,
        };
        let options = vec![
            option(
                SOURCE,
                OptionKind::Text,
                OptionUnit::None,
                OptionConstraint::Texts(vec!["Flatbed".into(), "Transparency Adapter".into()]),
            ),
            option(
                RESOLUTION,
                OptionKind::Int,
                OptionUnit::Dpi,
                OptionConstraint::Numbers(vec![300.0, 75.0, 150.0]),
            ),
            option(
                DEPTH,
                OptionKind::Int,
                OptionUnit::Bit,
                OptionConstraint::Numbers(vec![16.0, 8.0]),
            ),
            option(TL_X, OptionKind::Float, OptionUnit::Mm, range(0.0, 216.0)),
            option(TL_Y, OptionKind::Float, OptionUnit::Mm, range(0.0, 297.0)),
            option(BR_X, OptionKind::Float, OptionUnit::Mm, range(0.0, 216.0)),
            option(BR_Y, OptionKind::Float, OptionUnit::Mm, range(0.0, 297.0)),
        ];
        let caps = capabilities(&options);
        assert_eq!(caps.sources.len(), 2);
        assert_eq!(caps.resolutions, Some(list(&[75.0, 150.0, 300.0])));
        assert_eq!(caps.depths, vec![8, 16]);
        assert_eq!(caps.geometry.unwrap().full_area().height, 297.0);
        assert!(!caps.preview_flag);
    }
}
