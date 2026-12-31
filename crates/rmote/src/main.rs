#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui_kit::{AppContext as _, TaskExt as _, WindowOptions, component::TitleBar};
use rmote::{actions, library::Kept, theme, workspace::Workspace};
use rmote_core::{OPEN, Settings};
use tracing_subscriber::EnvFilter;

fn main() {
    stand_beside_the_program();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            // Only what is ours. GPUI looks for a font that does not exist on purpose, and
            // for graphics debugging tools, and complains about both at every start.
            EnvFilter::new("off,rmote=info,rmote_core=info,gpui=error,gpui_component=warn")
        }))
        .init();

    let visit = visit();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            actions::init(cx);

            cx.background_executor()
                .spawn(async { rmote_core::delete_old_copies() })
                .detach();
            let reading = cx.background_executor().spawn(async move {
                let folder = Kept::folder_of_the_user();
                let kept = folder.map_or_else(Kept::nowhere, |folder| Kept::read(&folder));
                let mut kept = if visit.is_some() {
                    kept.for_a_visit()
                } else {
                    kept
                };
                kept.desktop = rmote_core::desktop();
                kept
            });
            cx.spawn(async move |cx| {
                let kept = reading.await;
                let opening = cx.update(move |cx| {
                    let (bounds, display_id) = theme::window_bounds(kept.place.window, cx);
                    let options = WindowOptions {
                        window_bounds: Some(bounds),
                        display_id,
                        window_min_size: Some(theme::window_least()),
                        ..TitleBar::window_options()
                    };
                    gpui_kit::open_window(options, cx, move |window, cx| {
                        window.set_window_title("RMote");
                        cx.new(|cx| {
                            let settings = Settings::of_the_user();
                            let mut workspace =
                                Workspace::with_settings(settings, kept, window, cx);
                            workspace.read_programs(cx);
                            if let Some(id) = visit {
                                workspace.visit(id, window, cx);
                            } else {
                                workspace.begin(cx);
                            }
                            workspace
                        })
                    })
                });
                opening.await.map(drop)
            })
            .detach_and_log_err(cx);
        });
}

/// The number of the server that a shortcut wants. One that is no number is nobody's.
fn visit() -> Option<u64> {
    let mut words = std::env::args().skip_while(|word| word != OPEN);
    words.next()?;
    Some(words.next()?.parse().unwrap_or_default())
}

/// The library for consoles looks for a `conpty.dll` in the current folder, too. RMote may be started
/// from any folder, and a file that lies there by chance or on purpose must not be loaded.
fn stand_beside_the_program() {
    let folder = std::env::current_exe()
        .ok()
        .and_then(|program| program.parent().map(std::path::Path::to_owned));
    if let Some(folder) = folder {
        // Without it everything works as before, only less strictly.
        let _ = std::env::set_current_dir(folder);
    }
}
