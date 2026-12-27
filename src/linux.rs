//! Linux desktop helpers for the taskbar widget.
//!
//! Rune draws overlays with Wayland layer-shell on COSMIC. The compositor places layer surfaces
//! relative to the usable area (display minus the panels' exclusive zones), while anytaskbar and
//! its callers work in display coordinates. This module converts between the two, reads the
//! COSMIC panel configuration to find the panel band and reads the desktop theme mode so the
//! widget lands in the panel with readable text.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::place::DisplayGeometry;

/// The side of a display a panel sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// One COSMIC panel entry from the desktop configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub name: String,
    pub edge: Edge,
    /// Whether the panel reserves space: exclusive zone set and not auto-hidden.
    pub reserved: bool,
    /// Thickness estimate in points, used only to split a measured band between several panels.
    pub estimate: f32,
}

/// Whether the session runs a Wayland compositor.
pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
}

fn config_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
}

/// Whether the desktop uses a dark theme, as the panel background follows it.
pub fn dark() -> Option<bool> {
    config_home().and_then(|config| dark_in(&config))
}

fn dark_in(config: &Path) -> Option<bool> {
    let mode = config.join("cosmic/com.system76.CosmicTheme.Mode/v1/is_dark");
    if let Ok(text) = fs::read_to_string(mode) {
        match text.trim() {
            "true" => return Some(true),
            "false" => return Some(false),
            _ => {}
        }
    }
    let gtk = config.join("gtk-3.0/settings.ini");
    if let Ok(text) = fs::read_to_string(gtk) {
        for line in text.lines() {
            if let Some(value) = line
                .trim()
                .strip_prefix("gtk-application-prefer-dark-theme=")
            {
                return Some(value.trim() == "1" || value.eq_ignore_ascii_case("true"));
            }
        }
    }
    None
}

/// Reads the COSMIC panels from the desktop configuration.
pub fn panels() -> Vec<Panel> {
    config_home()
        .map(|config| panels_in(&config))
        .unwrap_or_default()
}

fn panels_in(config: &Path) -> Vec<Panel> {
    let entries = config.join("cosmic/com.system76.CosmicPanel/v1/entries");
    let Ok(text) = fs::read_to_string(entries) else {
        return Vec::new();
    };
    let mut panels = Vec::new();
    for name in quoted_strings(&text) {
        let dir = config.join(format!("cosmic/com.system76.CosmicPanel.{name}/v1"));
        let anchor = fs::read_to_string(dir.join("anchor")).unwrap_or_default();
        let edge = match anchor.trim() {
            "Bottom" => Edge::Bottom,
            "Left" => Edge::Left,
            "Right" => Edge::Right,
            _ => Edge::Top,
        };
        let autohide = fs::read_to_string(dir.join("autohide")).unwrap_or_default();
        let exclusive = fs::read_to_string(dir.join("exclusive_zone")).unwrap_or_default();
        let reserved = autohide.trim() == "Never" && exclusive.trim() != "false";
        let size = fs::read_to_string(dir.join("size")).unwrap_or_default();
        let estimate = estimate_thickness(size.trim(), name == "Dock");
        panels.push(Panel {
            name,
            edge,
            reserved,
            estimate,
        });
    }
    panels
}

/// Extracts the quoted strings of a RON list such as `["Panel", "Dock"]`.
fn quoted_strings(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else { break };
        out.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    out
}

/// Approximate panel thickness from the COSMIC size setting and defaults.
///
/// COSMIC sizes a panel from its content (two paddings plus the tallest applet), so the exact
/// height depends on the applets. This mirrors the built-in size table and is only used to split
/// a measured total between panels on the same axis.
fn estimate_thickness(size: &str, dock: bool) -> f32 {
    let base = match size {
        "XS" => 32.0,
        "S" => 40.0,
        "M" => 56.0,
        "L" => 64.0,
        "XL" => 80.0,
        other => other
            .strip_prefix("Custom(")
            .and_then(|rest| rest.trim_end_matches(')').trim().parse::<f32>().ok())
            .unwrap_or(32.0),
    };
    if dock { base + 8.0 } else { base }
}

/// Fills the work area of `display` when the caller only knows the full display, using the
/// usable size measured from the compositor and the COSMIC panel configuration.
pub fn with_work_area(display: &DisplayGeometry, usable: Option<(f32, f32)>) -> DisplayGeometry {
    let mut geometry = display.clone();
    if !wayland() {
        return geometry;
    }
    let has_work_area = geometry.work_x != geometry.pos_x
        || geometry.work_y != geometry.pos_y
        || geometry.work_w != geometry.size_w
        || geometry.work_h != geometry.size_h;
    if has_work_area {
        return geometry;
    }
    let scale = if display.scale > 0.0 {
        display.scale
    } else {
        1.0
    };
    let logical_w = display.size_w / scale;
    let logical_h = display.size_h / scale;
    let panels: Vec<Panel> = panels()
        .into_iter()
        .filter(|panel| panel.reserved)
        .collect();

    let (left, right, top, bottom) = match usable {
        Some((usable_w, usable_h))
            if (f64::from(usable_w) - logical_w).abs() <= 2.0
                && f64::from(usable_h) <= logical_h + 1.0
                && f64::from(usable_w) <= logical_w + 1.0 =>
        {
            let reserve_x = (logical_w - f64::from(usable_w)).max(0.0) as f32;
            let reserve_y = (logical_h - f64::from(usable_h)).max(0.0) as f32;
            let ((left, right), (top, bottom)) = split_bands(&panels, reserve_x, reserve_y);
            (left, right, top, bottom)
        }
        _ => {
            let (mut left, mut right, mut top, mut bottom) = (0.0f32, 0.0, 0.0, 0.0);
            for panel in &panels {
                match panel.edge {
                    Edge::Top => top += panel.estimate,
                    Edge::Bottom => bottom += panel.estimate,
                    Edge::Left => left += panel.estimate,
                    Edge::Right => right += panel.estimate,
                }
            }
            (left, right, top, bottom)
        }
    };

    geometry.work_x = display.pos_x + f64::from(left) * scale;
    geometry.work_y = display.pos_y + f64::from(top) * scale;
    geometry.work_w = display.size_w - f64::from(left + right) * scale;
    geometry.work_h = display.size_h - f64::from(top + bottom) * scale;
    geometry
}

/// Splits a measured reserve into `(left, right)` and `(top, bottom)` bands using the panels.
fn split_bands(panels: &[Panel], reserve_x: f32, reserve_y: f32) -> ((f32, f32), (f32, f32)) {
    let vertical: Vec<&Panel> = panels
        .iter()
        .filter(|panel| matches!(panel.edge, Edge::Top | Edge::Bottom))
        .collect();
    let horizontal: Vec<&Panel> = panels
        .iter()
        .filter(|panel| matches!(panel.edge, Edge::Left | Edge::Right))
        .collect();
    let (top, bottom) = split_axis(&vertical, reserve_y);
    let (left, right) = split_axis(&horizontal, reserve_x);
    ((left, right), (top, bottom))
}

/// Returns `(start, end)` bands for Top/Left and Bottom/Right panels on one axis.
fn split_axis(panels: &[&Panel], measured: f32) -> (f32, f32) {
    if panels.is_empty() {
        return (0.0, 0.0);
    }
    let estimated: f32 = panels.iter().map(|panel| panel.estimate).sum();
    let reserve = if measured > 0.0 { measured } else { estimated };
    if panels.len() == 1 {
        return match panels[0].edge {
            Edge::Top | Edge::Left => (reserve, 0.0),
            Edge::Bottom | Edge::Right => (0.0, reserve),
        };
    }
    // Several panels on one axis: the main panel (not the dock) takes what the others leave.
    let main = panels
        .iter()
        .position(|panel| panel.name != "Dock")
        .unwrap_or(0);
    let others: f32 = panels
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != main)
        .map(|(_, panel)| panel.estimate)
        .sum();
    let mut start = 0.0;
    let mut end = 0.0;
    for (index, panel) in panels.iter().enumerate() {
        let band = if index == main {
            (reserve - others).max(0.0)
        } else {
            panel.estimate
        };
        match panel.edge {
            Edge::Top | Edge::Left => start += band,
            Edge::Bottom | Edge::Right => end += band,
        }
    }
    (start, end)
}

/// Converts a display-local point to the usable-area-relative point Wayland layer-shell
/// placement expects. Elsewhere coordinates are already display-local.
pub fn usable_relative(display: &DisplayGeometry, x: f32, y: f32) -> (f32, f32) {
    if !wayland() {
        return (x, y);
    }
    relative_to_work_area(display, x, y)
}

fn relative_to_work_area(display: &DisplayGeometry, x: f32, y: f32) -> (f32, f32) {
    let scale = if display.scale > 0.0 {
        display.scale
    } else {
        1.0
    };
    let offset_x = ((display.work_x - display.pos_x) / scale) as f32;
    let offset_y = ((display.work_y - display.pos_y) / scale) as f32;
    (x - offset_x, y - offset_y)
}

/// Height in points the COSMIC panel gives an applet cell, read from `COSMIC_PANEL_SIZE`.
/// Returns `None` outside a COSMIC panel applet process.
pub fn cosmic_applet_height() -> Option<f32> {
    let size = std::env::var("COSMIC_PANEL_SIZE").ok()?;
    panel_applet_height(size.trim())
}

/// Mirrors the COSMIC applet symbolic icon size plus twice its padding for a PanelSize.
fn panel_applet_height(size: &str) -> Option<f32> {
    let (icon, padding): (f32, f32) = match size {
        "XS" => (16.0, 8.0),
        "S" => (20.0, 10.0),
        "M" => (28.0, 14.0),
        "L" => (32.0, 16.0),
        "XL" => (48.0, 16.0),
        other => {
            let raw: f32 = other
                .strip_prefix("Custom(")?
                .trim_end_matches(')')
                .trim()
                .parse()
                .ok()?;
            let rounded = (raw.max(16.0) / 4.0).floor() * 4.0;
            // Symbolic icon is half the custom size and padding a quarter: the cell equals it.
            return Some(rounded);
        }
    };
    Some(icon + padding * 2.0)
}

/// Rune window options for a window hosted by the COSMIC panel as an applet: transparent,
/// undecorated and not user-resizable, as the panel sizes the cell.
pub fn cosmic_applet_window_options() -> rune::WindowOptions {
    rune::WindowOptions::default()
        .borderless(true)
        .transparent(true)
        .resizable(false)
        .min_size((0.0, 0.0))
}

/// Shared state for the transparent full-screen probe that measures the compositor usable area.
#[derive(Clone)]
pub struct ProbeState {
    pub size: Arc<Mutex<Option<(f32, f32)>>>,
}

/// Probe view: records the surface size the compositor gave the layer surface.
pub fn probe_view(state: &ProbeState, cx: &mut rune::Cx<ProbeState>) -> rune::El {
    if let Ok(mut slot) = state.size.lock() {
        *slot = Some(cx.window_size());
    }
    rune::el()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(size_w: f64, size_h: f64) -> DisplayGeometry {
        DisplayGeometry {
            pos_x: 0.0,
            pos_y: 0.0,
            size_w,
            size_h,
            work_x: 0.0,
            work_y: 0.0,
            work_w: size_w,
            work_h: size_h,
            scale: 1.0,
            native: None,
        }
    }

    fn panel(name: &str, edge: Edge, estimate: f32) -> Panel {
        Panel {
            name: name.to_string(),
            edge,
            reserved: true,
            estimate,
        }
    }

    #[test]
    fn parses_ron_lists() {
        assert_eq!(
            quoted_strings("[\n    \"Panel\",\n    \"Dock\",\n]"),
            vec!["Panel".to_string(), "Dock".to_string()]
        );
        assert!(quoted_strings("[]").is_empty());
    }

    #[test]
    fn splits_measured_reserve_between_panel_and_dock() {
        // Measured on a COSMIC desktop: 1200 px display, 1099 px usable, panel (XS) on top and
        // dock (M) on the bottom.
        let panels = vec![
            panel("Panel", Edge::Top, 32.0),
            panel("Dock", Edge::Bottom, 64.0),
        ];
        let ((left, right), (top, bottom)) = split_bands(&panels, 0.0, 101.0);
        assert_eq!((left, right), (0.0, 0.0));
        assert_eq!(top, 37.0);
        assert_eq!(bottom, 64.0);
    }

    #[test]
    fn one_panel_gets_the_whole_measured_band() {
        let panels = vec![panel("Panel", Edge::Bottom, 32.0)];
        assert_eq!(split_bands(&panels, 0.0, 37.0).1, (0.0, 37.0));
    }

    #[test]
    fn falls_back_to_estimates_without_a_measurement() {
        let panels = vec![panel("Panel", Edge::Left, 32.0)];
        assert_eq!(split_bands(&panels, 0.0, 0.0).0, (32.0, 0.0));
    }

    #[test]
    fn dark_mode_reads_the_theme_file() {
        let dir = std::env::temp_dir().join(format!("anytaskbar-dark-test-{}", std::process::id()));
        let mode_dir = dir.join("cosmic/com.system76.CosmicTheme.Mode/v1");
        fs::create_dir_all(&mode_dir).unwrap();
        fs::write(mode_dir.join("is_dark"), "true\n").unwrap();
        assert_eq!(dark_in(&dir), Some(true));
        fs::write(mode_dir.join("is_dark"), "false\n").unwrap();
        assert_eq!(dark_in(&dir), Some(false));
        let gtk = dir.join("gtk-3.0/settings.ini");
        fs::create_dir_all(gtk.parent().unwrap()).unwrap();
        fs::write(&gtk, "[Settings]\ngtk-application-prefer-dark-theme=1\n").unwrap();
        fs::remove_file(mode_dir.join("is_dark")).unwrap();
        assert_eq!(dark_in(&dir), Some(true));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn applet_cell_height_follows_panel_size() {
        assert_eq!(panel_applet_height("XS"), Some(32.0));
        assert_eq!(panel_applet_height("S"), Some(40.0));
        assert_eq!(panel_applet_height("M"), Some(56.0));
        assert_eq!(panel_applet_height("L"), Some(64.0));
        assert_eq!(panel_applet_height("XL"), Some(80.0));
        assert_eq!(panel_applet_height("Custom(50)"), Some(48.0));
        assert_eq!(panel_applet_height("nope"), None);
    }

    #[test]
    fn estimates_panel_thickness_from_size() {
        assert_eq!(estimate_thickness("XS", false), 32.0);
        assert_eq!(estimate_thickness("M", true), 64.0);
        assert_eq!(estimate_thickness("Custom(50)", false), 50.0);
    }

    #[test]
    fn usable_relative_subtracts_the_work_area_origin() {
        let mut display = geometry(1920.0, 1200.0);
        display.work_y = 37.0;
        display.work_h = 1099.0;
        let (x, y) = relative_to_work_area(&display, 12.0, 3.5);
        assert_eq!(x, 12.0);
        assert!((y - (3.5 - 37.0)).abs() < 0.001);
    }
}
