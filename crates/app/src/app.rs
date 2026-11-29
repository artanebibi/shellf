//! Startup (spec "Architecture", decisions 010 and 011) and the main window.
//!
//! Before the window opens, the main thread resolves the data folder, takes the
//! single-instance lock, reads `settings.toml` and checks which vault files exist. After
//! that, every file access, Argon2id call and settings save runs on background tasks.

use std::cell::Cell;
use std::fs::File;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use shellf_core::paths::DataDir;
use shellf_core::settings::{Settings, WindowSize};
use shellf_core::{APP_NAME, APP_VERSION};
use shellf_vault::VaultStore;

use crate::logic::stress::parse_stress_tabs;
use crate::logic::window::{MIN_SIZE, initial_size};
use crate::services::Services;
use crate::ui::root::Root;

/// Shows a message box and ends the process (only before the window exists).
fn fail(message: &str) -> ! {
    shellf_win::dialog::show_error(APP_NAME, message);
    std::process::exit(1);
}

/// Takes the lock on `shellf.lock` (decision 011). The returned file must stay open for
/// the whole run; the lock is released when the process ends, even after a crash.
fn take_instance_lock(dir: &DataDir) -> Option<File> {
    let file = match File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.instance_lock_file())
    {
        Ok(file) => file,
        Err(err) => {
            // Without the file we cannot guard; carry on rather than refuse to start.
            eprintln!("cannot open the lock file: {err}");
            return None;
        }
    };
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(std::fs::TryLockError::WouldBlock) => fail("shellf is already running."),
        Err(std::fs::TryLockError::Error(err)) => {
            eprintln!("cannot lock the lock file: {err}");
            None
        }
    }
}

pub fn run() {
    // 1. The data folder.
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_default();
    let app_data = match shellf_win::folders::roaming_app_data() {
        Ok(path) => path,
        Err(err) => fail(&format!(
            "shellf cannot find your AppData folder ({err}), so it does not know where to keep its files."
        )),
    };
    let data_dir = DataDir::resolve(&exe_dir, &app_data);
    if let Err(err) = std::fs::create_dir_all(data_dir.path()) {
        fail(&format!(
            "shellf cannot create its data folder {}: {err}",
            data_dir.path().display()
        ));
    }

    // 3. One running copy per data folder (before logging, so a second copy writes nothing).
    let instance_lock = take_instance_lock(&data_dir);

    // 2. Logging.
    crate::logger::init(data_dir.logs_dir());
    log::info!(
        "{APP_NAME} {APP_VERSION} starting (portable mode: {})",
        if data_dir.is_portable() { "on" } else { "off" }
    );
    if instance_lock.is_none() {
        log::warn!("running without the single-instance lock");
    }

    // 4. Settings.
    let settings = match Settings::load(&data_dir.settings_file()) {
        Ok(settings) => settings,
        Err(err) => {
            log::warn!("settings.toml could not be read, using defaults: {err}");
            Settings::default()
        }
    };

    // 5. Which vault files exist.
    let store = VaultStore::new(&data_dir);
    let state = store.state();
    log::info!("vault: {state:?}");

    // F12: `args()` panics on arguments that are not valid Unicode; skip those instead.
    let args = std::env::args_os()
        .skip(1)
        .filter_map(|arg| arg.into_string().ok());
    let stress_tabs = match parse_stress_tabs(args) {
        Ok(n) => n,
        Err(message) => {
            log::warn!("ignoring the command line: {message}");
            None
        }
    };

    Application::new()
        .with_assets(crate::ui::icon::Assets)
        .run(move |cx: &mut App| {
            crate::actions::bind_keys(cx);
            let saved = settings.window;
            crate::ui::terminal_font::load(cx);
            let services = match Services::new(data_dir, store, settings, stress_tabs, cx) {
                Ok(services) => services,
                Err(err) => {
                    log::error!("cannot start the SSH runtime: {err}");
                    shellf_win::dialog::show_error(
                        APP_NAME,
                        &format!("shellf cannot start: {err}"),
                    );
                    cx.quit();
                    return;
                }
            };
            if let Err(err) = open_main_window(services, state, saved, cx) {
                log::error!("cannot open the main window: {err}");
                shellf_win::dialog::show_error(
                    APP_NAME,
                    &format!("shellf cannot open its window: {err}"),
                );
                cx.quit();
                return;
            }
            cx.activate(true);
        });

    drop(instance_lock);
    log::info!("{APP_NAME} closed");
    log::logger().flush();
}

fn open_main_window(
    services: Rc<Services>,
    state: shellf_vault::StoreState,
    saved: Option<WindowSize>,
    cx: &mut App,
) -> anyhow::Result<()> {
    let (width, height) = initial_size(saved.map(|s| (s.width, s.height)));
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    let window_bounds = if saved.is_some_and(|s| s.maximized) {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        // Decision 151: shellf draws its own title bar (`ui::title_bar`).
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            appears_transparent: true,
            ..Default::default()
        }),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        install_close_handler(services.clone(), window, cx);
        cx.new(|cx| Root::new(services, state, window, cx))
    })?;
    Ok(())
}

/// On close: drop the vault, save the window size in the background, wait for queued
/// vault saves, then close.
fn install_close_handler(services: Rc<Services>, window: &mut gpui::Window, cx: &mut App) {
    let closing = Rc::new(Cell::new(false));
    let saved = Rc::new(Cell::new(false));
    window.on_window_should_close(cx, move |window, cx| {
        if saved.get() {
            return true;
        }
        if closing.replace(true) {
            return false;
        }
        services.clear_vaults();
        services.close_detached_windows(cx);
        // Close SSH sessions politely before the process ends.
        services.sessions.borrow_mut().lock(true);
        let window_bounds = window.window_bounds();
        let bounds = window_bounds.get_bounds();
        services.settings.borrow_mut().window = Some(WindowSize {
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            maximized: matches!(window_bounds, WindowBounds::Maximized(_)),
        });
        let save = services.save_settings(cx);
        // F6: vault saves still queued must reach the disk before the process ends.
        let vault_saves = services.writer.flush();
        let handle = window.window_handle();
        let saved = saved.clone();
        cx.spawn(async move |cx| {
            save.await;
            let _ = vault_saves.await;
            saved.set(true);
            let _ = cx.update_window(handle, |_, window, _| window.remove_window());
        })
        .detach();
        false
    });
}
