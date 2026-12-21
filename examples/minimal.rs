//! Minimal taskbar widget: install one pill with three dummy readouts, then run the app.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anytaskbar::rune;
use anytaskbar::{DisplayGeometry, Entry, Severity, TaskbarOptions, TaskbarWidget, WidgetState};

fn init() {}

fn view(_state: &(), _cx: &mut rune::Cx<()>) -> rune::El {
    rune::text("anytaskbar minimal example")
}

/// Builds the geometry the widget host expects from a connected display.
fn geometry(d: &rune::Display) -> DisplayGeometry {
    let ((work_x, work_y), (work_w, work_h)) = d.work_area();
    DisplayGeometry {
        pos_x: d.position.0 as f64,
        pos_y: d.position.1 as f64,
        size_w: d.size.0 as f64,
        size_h: d.size.1 as f64,
        work_x: work_x as f64,
        work_y: work_y as f64,
        work_w: work_w as f64,
        work_h: work_h as f64,
        scale: d.scale.max(0.5),
        native: d.native_id(),
    }
}

fn state() -> WidgetState {
    WidgetState {
        title: Some("SYS".to_string()),
        entries: vec![
            Entry {
                badge: "CPU".to_string(),
                value: "12 %".to_string(),
                severity: Severity::Ok,
            },
            Entry {
                badge: "RAM".to_string(),
                value: "61 %".to_string(),
                severity: Severity::Warn,
            },
            Entry {
                badge: "SSD".to_string(),
                value: "94 %".to_string(),
                severity: Severity::Critical,
            },
        ],
        press_label: Some("Example taskbar widget".to_string()),
        ..WidgetState::default()
    }
}

fn main() {
    let mut app = rune::App::new(rune::AppSpec::new(
        "anytaskbar example",
        (320.0, 120.0),
        init,
        view,
    ));
    let widget = TaskbarWidget::install(&mut app, TaskbarOptions::default());
    widget.set_enabled(true);
    let handle = app.handle();
    let done = Arc::new(AtomicBool::new(false));
    std::thread::spawn(move || {
        // Displays are only known on the UI thread once the event loop runs.
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(500));
            if done.load(Ordering::Relaxed) {
                break;
            }
            let widget = widget.clone();
            let done = done.clone();
            handle.update(move |_state: &mut (), _tx: &mut rune::Tx| {
                let displays = rune::displays();
                if let Some(display) = displays.iter().find(|d| d.primary).or(displays.first()) {
                    widget.present(&geometry(display), 12.0, state());
                    done.store(true, Ordering::Relaxed);
                }
            });
        }
    });
    app.run();
}
