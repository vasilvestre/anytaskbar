# anytaskbar

A micro-framework for small widgets on the Windows taskbar, built on the [Rune](https://github.com/anomalyco/rune) UI framework. It puts a transparent overlay pill in the taskbar band and keeps it there while your app supplies the readouts.

## What it does

- Shows one row of short readouts, or a placeholder while there is no data.
- Takes clicks when the widget is interactive, and passes them through to the taskbar otherwise.
- Tracks the taskbar: the widget hides while the taskbar is hidden or covered by a fullscreen app.
- Samples the taskbar background and flips the text between light and dark so it stays readable.
- Shifts right to stay clear of other programs' widgets in the same taskbar band, such as TraySense or BatteryHub.
- Re-raises itself above Explorer's taskbar every `refresh_ms`, because Explorer re-asserts its own topmost order.
- Optionally draws a muted leading title, for example `SYS`, before the readouts.

## Usage

Until the crate is on crates.io, depend on the repository:

```toml
[dependencies]
anytaskbar = { git = "https://github.com/vasilvestre/anytaskbar" }
```

Rune is re-exported as `anytaskbar::rune`, so the app and the widget share one Rune revision.

Create the widget after `App::new` and before `App::run`:

```rust
use anytaskbar::rune::App;
use anytaskbar::{DisplayGeometry, Entry, Severity, TaskbarOptions, TaskbarWidget, WidgetState};

let mut app = App::new(/* your spec */);
let widget = TaskbarWidget::install(&mut app, TaskbarOptions::default());
widget.set_enabled(true);

let geometry = DisplayGeometry {
    pos_x: 0.0,
    pos_y: 0.0,
    size_w: 1920.0,
    size_h: 1080.0,
    work_x: 0.0,
    work_y: 0.0,
    work_w: 1920.0,
    work_h: 1032.0,
    scale: 1.0,
    native: None,
};

widget.present(
    &geometry,
    12.0,
    WidgetState {
        title: Some("SYS".to_string()),
        entries: vec![Entry {
            badge: "CPU".to_string(),
            value: "42 %".to_string(),
            severity: Severity::Ok,
        }],
        ..WidgetState::default()
    },
);
```

`set_enabled(false)` hides the widget. `hide()` hides it without changing the enabled flag. The next `present` call shows it again when the taskbar is on screen.

A runnable version is in `examples/minimal.rs`:

```bash
cargo run --example minimal
```

## Public API

- `rune`: re-export of the Rune crate the widget is built with.
- `TaskbarOptions`: window name, size, interactivity, overlay level and refresh period. `Default` uses the name `taskbar-widget`, a height of 30 points and a refresh every 700 ms.
- `TaskbarWidget`: `install`, `set_enabled`, `enabled`, `present`, `hide`, `last_origin`.
- `WidgetState`: title, entries, placeholder, dark flag, click handler and accessibility label.
- `Entry`: badge, formatted value and `Severity` (`Ok`, `Warn`, `Critical`).
- `WIDGET_HEIGHT`: the widget height in points.
- `view`: the Rune view function, for tests and custom specs.
- `DisplayGeometry` and `widget_origin`: where the widget sits in the taskbar band.
- `debug_probe`: prints the platform probe: the Windows taskbar visibility check, or on Linux the session, theme mode and COSMIC panels.

## Shared quota core

`opencode-quota-core/` is the cross-OS crate shared by the OpenCode Go quota apps:

- `opencode-go-quota`: the Windows tray app and taskbar widget;
- `cosmic-applet-opencode-usage`: the COSMIC panel applet on Linux.

It calls the OpenCode Go usage API and reads the local OpenCode credential (`opencode.db` or `auth.json`), including the console OAuth token refresh. Both apps build against this repository as a git dependency. See [opencode-quota-core/README.md](opencode-quota-core/README.md).

## Tests

`cargo test --workspace` runs the unit tests, the property tests in `tests/props.rs` and the `opencode-quota-core` tests. The properties use [tear](https://github.com/anomalyco/tear) through the `tear-pbt` dev-dependency, pinned to tag `v0.4.0`.

They check `widget_origin` for a bottom, top and left taskbar, at scales from 1.0 to 2.0: the widget stays inside the display, is centred in its band or work area, and keeps the requested horizontal offset. The top taskbar property caught a missing division by the display scale, now fixed in `place::widget_origin`.

Run only the properties:

```bash
cargo test --test props
```

Environment variables: `PBT_SEED=<seed>` repeats a run, `PBT_MAX_RUNS=500` sets the number of cases per property, `PBT_REPLAY=tpbt2_...` replays one case, and `PBT_STATS=1` prints label counts. Failures are saved under `.tear-failures/`.

## Platforms

- **Windows**: a topmost tool window in the taskbar band, kept above Explorer, with the taskbar background sampled for text contrast. The Win32 helpers compile on every platform.
- **Linux / COSMIC**: a Wayland layer-shell overlay through Rune, placed in the COSMIC panel band. The compositor positions layer surfaces relative to the usable area, so the widget subtracts the work-area origin from its coordinates. At startup a transparent full-screen probe measures the usable area once, then the COSMIC panel configuration (`~/.config/cosmic/com.system76.CosmicPanel.*`) selects the panel edge and splits the reserved band between the panel and the dock. The text contrast follows the COSMIC theme mode (`com.system76.CosmicTheme.Mode/v1/is_dark`), with a GTK dark-theme fallback.
- **Elsewhere**: `visible_on` returns `true`, `find_own_window` and `raise_topmost` do nothing, and the caller supplies the display geometry.

On Linux the widget cannot list other programs' taskbar widgets, cannot sample screen pixels, and does not hide itself when a fullscreen app covers the panel.

## License

MIT. See `LICENSE`.

Next:

```bash
cargo test
cargo run --example minimal
```
