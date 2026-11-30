//! Themes in the running app (spec F11): which theme each tab and the window use, live
//! preview, and the user's theme files. Theme files are read and written on background
//! threads only (threading rule 1); the registry itself lives on the UI thread.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, AppContext as _, Task};
use shellf_core::Look;
use shellf_core::settings::{FONT_SIZE_RANGE, MAX_SCROLLBACK_LINES};
use shellf_term::{CursorShape, TermConfig};
use shellf_themes::format::{self, ExportFormat, ImportError};
use shellf_themes::store::ThemeStore;
use shellf_themes::{Origin, Theme, UiColors};

use crate::services::Services;
use crate::ui::theme;

/// What importing some files did, in plain words for the picker.
#[derive(Debug, Default)]
pub struct ImportReport {
    /// Names the new themes got (after "Name (2)" renaming).
    pub added: Vec<String>,
    /// One line per file that failed: "file name: reason".
    pub problems: Vec<String>,
}

/// The built-in theme used for the window in Windows high-contrast mode.
const HIGH_CONTRAST_THEME: &str = "High Contrast";

impl Services {
    fn theme_store(&self) -> ThemeStore {
        ThemeStore::new(self.data_dir.themes_dir())
    }

    /// The terminal theme for a tab with this look (its own or its folders' theme, else
    /// Settings). A name that no longer exists falls back to Campbell.
    pub fn tab_theme(&self, look: Option<&Look>) -> Theme {
        let settings = self.settings.borrow();
        let name = look
            .and_then(|l| l.theme.as_deref())
            .unwrap_or(&settings.appearance.terminal_theme);
        self.themes.borrow().get_or_default(Some(name)).clone()
    }

    /// The window colours (decision 150): a built-in window theme, the colours derived
    /// from a chosen terminal theme, or from the terminal theme in Settings.
    ///
    /// With Windows high-contrast mode on, the built-in High Contrast theme is used until
    /// the user picks a window theme in Settings (decision 183).
    pub fn window_colors(&self) -> UiColors {
        let settings = self.settings.borrow();
        if !settings.app_theme_chosen && shellf_win::accessibility::high_contrast_on() {
            return UiColors::from_theme(
                self.themes
                    .borrow()
                    .get_or_default(Some(HIGH_CONTRAST_THEME)),
            );
        }
        let appearance = &settings.appearance;
        if let Some(colors) = UiColors::builtin_window(&appearance.app_theme) {
            return colors;
        }
        let name = if appearance.follows_terminal() {
            &appearance.terminal_theme
        } else {
            &appearance.app_theme
        };
        UiColors::from_theme(self.themes.borrow().get_or_default(Some(name)))
    }

    /// Applies the window colours and the interface size from Settings.
    pub fn apply_window_style(&self) {
        theme::set_colors(self.window_colors());
        theme::set_scale(self.settings.borrow().appearance.interface_scale());
    }

    /// Terminal options for a tab with this look (`None` for a demo tab).
    pub fn term_config_for(&self, look: Option<&Look>) -> TermConfig {
        self.term_config_with(look, &self.tab_theme(look))
    }

    fn term_config_with(&self, look: Option<&Look>, theme: &Theme) -> TermConfig {
        let scrollback = {
            let settings = self.settings.borrow();
            look.and_then(|l| l.scrollback_lines)
                .map(|n| n.min(MAX_SCROLLBACK_LINES))
                .unwrap_or_else(|| settings.terminal.scrollback_lines())
        };
        let cursor_shape = match look.and_then(|l| l.cursor) {
            Some(shellf_core::CursorStyle::Bar) => CursorShape::Beam,
            Some(shellf_core::CursorStyle::Underline) => CursorShape::Underline,
            Some(shellf_core::CursorStyle::Block) | None => CursorShape::Block,
        };
        TermConfig {
            scrollback_lines: scrollback as usize,
            palette: theme::palette(theme),
            cursor_shape,
        }
    }

    /// The terminal font size of session `id`: its own (plus its Ctrl+= / Ctrl+- zoom),
    /// else Settings.
    pub fn font_size_of(&self, id: crate::sessions::SessionId) -> f32 {
        let own = self.sessions.borrow().get(id).and_then(|s| {
            s.target
                .as_ref()
                .and_then(|t| t.look.font_size)
                .filter(|f| f.is_finite())
                .map(|f| f.clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1) + s.zoom)
        });
        match own {
            Some(size) => size.clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1),
            None => self.settings.borrow().terminal.font_size(),
        }
    }

    /// Ctrl+= / Ctrl+- in pane `id`: a session with its own font size zooms alone (P-009);
    /// otherwise the Settings font size changes for every pane and is saved.
    pub fn zoom_pane(&self, id: crate::sessions::SessionId, step: f32, cx: &mut App) {
        if self.sessions.borrow_mut().zoom(id, step, FONT_SIZE_RANGE) {
            cx.refresh_windows();
            return;
        }
        {
            let mut settings = self.settings.borrow_mut();
            let size = settings.terminal.font_size();
            settings.terminal.font_size =
                crate::logic::term_geometry::zoom(size, step, FONT_SIZE_RANGE);
        }
        self.save_settings(cx).detach();
        cx.refresh_windows();
    }

    /// Applies the current settings and themes everywhere: window colours and every tab's
    /// colours, cursor and scrollback. Also undoes a preview.
    /// Sets the interface size (percent), saves the settings and redraws (Settings slider,
    /// Ctrl+= / Ctrl+- / Ctrl+0).
    pub fn set_interface_size(&self, percent: u16, cx: &mut App) {
        {
            let mut settings = self.settings.borrow_mut();
            if settings.appearance.interface_size == percent {
                return;
            }
            settings.appearance.interface_size = percent;
        }
        self.save_settings(cx).detach();
        self.apply_appearance(cx);
    }

    pub fn apply_appearance(&self, cx: &mut App) {
        self.apply_window_style();
        for session in self.sessions.borrow().sessions() {
            let look = session.target.as_ref().map(|t| &t.look);
            session.terminal.set_config(self.term_config_for(look));
        }
        cx.refresh_windows();
    }

    /// Shows `name` on the active tab, and on the window unless it has its own theme. Saves
    /// nothing; [`Self::apply_appearance`] undoes it.
    pub fn preview_theme(&self, name: &str, cx: &mut App) {
        let preview = self.themes.borrow().get(name).cloned();
        if let Some(preview) = preview {
            self.preview_theme_value(&preview, cx);
        }
    }

    /// Like [`Self::preview_theme`], for a theme being edited.
    pub fn preview_theme_value(&self, preview: &Theme, cx: &mut App) {
        if self.settings.borrow().appearance.follows_terminal() {
            theme::set(preview);
        }
        if let Some(session) = self.sessions.borrow().active() {
            let look = session.target.as_ref().map(|t| &t.look);
            session
                .terminal
                .set_config(self.term_config_with(look, preview));
        }
        cx.refresh_windows();
    }

    /// True when the active tab has its own theme (from its session or folders), so the
    /// terminal theme in Settings does not change it.
    pub fn active_tab_has_own_theme(&self) -> Option<String> {
        self.sessions
            .borrow()
            .active()
            .and_then(|s| s.target.as_ref())
            .and_then(|t| t.look.theme.clone())
    }

    /// Reads the user's theme files on a background thread, then applies them.
    pub fn load_user_themes(self: &Rc<Self>, cx: &mut App) {
        let store = self.theme_store();
        let loading = cx.background_spawn(async move { store.load_all() });
        let services = self.clone();
        cx.spawn(async move |cx| {
            let loaded = loading.await;
            let count = loaded.themes.len();
            let _ = cx.update(|cx| {
                {
                    let mut themes = services.themes.borrow_mut();
                    for theme in loaded.themes {
                        themes.add_user(theme);
                    }
                }
                services.apply_appearance(cx);
            });
            log::info!(
                "{count} user theme(s) loaded, {} broken file(s) skipped",
                loaded.broken.len()
            );
        })
        .detach();
    }

    /// Adds or replaces a user theme and writes its file in the background. A theme with
    /// a built-in's name is renamed ("Nord (2)"). Returns the name it got.
    pub fn save_user_theme(
        &self,
        theme: Theme,
        cx: &mut App,
    ) -> (String, Task<Result<(), String>>) {
        let theme = {
            let mut themes = self.themes.borrow_mut();
            let mut theme = theme;
            theme.name = Theme::clean_name(&theme.name);
            if themes.origin(&theme.name) == Some(Origin::User) {
                themes.put_user(theme.clone());
            } else {
                theme.name = themes.add_user(theme.clone());
            }
            theme
        };
        let name = theme.name.clone();
        let store = self.theme_store();
        let task = cx.background_spawn(async move {
            store.save(&theme).map(|_| ()).map_err(|err| {
                log::warn!("could not save a theme file: {err}");
                "shellf could not save the theme file. Check that the data folder can be \
                 written to."
                    .to_string()
            })
        });
        self.apply_appearance(cx);
        (name, task)
    }

    /// Removes a user theme and its file. Built-in themes cannot be deleted.
    pub fn delete_user_theme(&self, name: &str, cx: &mut App) -> Task<Result<(), String>> {
        if !self.themes.borrow_mut().remove_user(name) {
            return Task::ready(Err("Built-in themes cannot be deleted.".into()));
        }
        let store = self.theme_store();
        let name = name.to_string();
        let task = cx.background_spawn(async move {
            match store.delete(&name) {
                Ok(_) => Ok(()),
                Err(err) => {
                    log::warn!("could not delete a theme file: {err}");
                    Err("shellf could not delete the theme file.".to_string())
                }
            }
        });
        self.apply_appearance(cx);
        task
    }

    /// Imports theme files (picker button or drag and drop): reads them on a background
    /// thread, adds every theme found as a user theme and saves it.
    pub fn import_theme_files(
        self: &Rc<Self>,
        paths: Vec<PathBuf>,
        cx: &mut App,
    ) -> Task<ImportReport> {
        let reading = cx.background_spawn(async move {
            paths
                .into_iter()
                .map(|path| {
                    let file_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let result =
                        read_limited(&path).and_then(|bytes| format::import(&bytes, &file_name));
                    (file_name, result)
                })
                .collect::<Vec<_>>()
        });
        let services = self.clone();
        cx.spawn(async move |cx| {
            let results = reading.await;
            let mut report = ImportReport::default();
            let mut saves = Vec::new();
            let _ = cx.update(|cx| {
                for (file_name, result) in results {
                    match result {
                        Ok(themes) => {
                            for theme in themes {
                                let mut theme = theme;
                                theme.name = services.themes.borrow().unique_name(&theme.name);
                                let (name, task) = services.save_user_theme(theme, cx);
                                report.added.push(name);
                                saves.push(task);
                            }
                        }
                        Err(err) => report.problems.push(format!("{file_name}: {err}")),
                    }
                }
            });
            for save in saves {
                if let Err(err) = save.await {
                    report.problems.push(err);
                }
            }
            log::info!(
                "theme import: {} added, {} problem(s)",
                report.added.len(),
                report.problems.len()
            );
            report
        })
    }

    /// Writes a theme to a file the user picked.
    pub fn export_theme(
        &self,
        theme: &Theme,
        format: ExportFormat,
        path: PathBuf,
        cx: &App,
    ) -> Task<Result<(), String>> {
        let text = format::export(theme, format);
        cx.background_spawn(async move {
            std::fs::write(&path, text).map_err(|err| {
                log::warn!("could not export a theme: {err}");
                "shellf could not write that file. Pick another folder.".to_string()
            })
        })
    }
}

/// Reads a file, refusing anything larger than a theme can be.
fn read_limited(path: &std::path::Path) -> Result<Vec<u8>, ImportError> {
    let meta = std::fs::metadata(path).map_err(|_| ImportError::Unreadable)?;
    if meta.len() > format::MAX_FILE_BYTES {
        return Err(ImportError::TooLarge);
    }
    if !meta.is_file() {
        return Err(ImportError::NotATheme);
    }
    std::fs::read(path).map_err(|_| ImportError::Unreadable)
}
