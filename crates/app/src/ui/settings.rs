//! The Settings panel, an overlay inside the main window (Esc closes it): Security
//! (auto-lock, disconnect on lock), Terminal, Appearance (themes), Highlighting, Known hosts, Master password, Recovery key,
//! Diagnostics and About.

use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, FontWeight, SharedString, Subscription,
    Window, div, prelude::*, px, relative,
};
use shellf_core::KnownHost;
use shellf_core::settings::{AUTO_LOCK_CHOICES, DEFAULT_FONT_SIZE, FONT_SIZE_RANGE};
use shellf_core::{APP_NAME, APP_VERSION};
use shellf_vault::recovery::WORD_LIST_CREDIT;
use shellf_win::metrics::{GpuMemoryUsage, MemoryUsage};
use zeroize::Zeroizing;

use super::highlight_editor::HighlightEditor;
use super::password_form::{PasswordForm, PasswordSubmitted};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{
    ButtonKind, button, checkbox, chip, error_text, heading, paragraph, subheading,
};
use crate::actions::CloseSettings;
use crate::logic::format::{date_from_unix_ms, format_bytes, wait_message};
use crate::logic::slot::Generation;
use crate::logic::term_geometry::zoom;
use crate::services::{PasswordChange, Services};

/// What the panel tells the workspace.
pub enum SettingsEvent {
    /// Close the panel.
    Close,
    /// A setting changed (the status bar shows the auto-lock time).
    Changed,
    /// Close the panel and open the theme picker.
    OpenThemePicker,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Security,
    Terminal,
    Appearance,
    Highlighting,
    KnownHosts,
    Password,
    Recovery,
    Diagnostics,
    About,
}

const SECTIONS: [(Section, &str); 9] = [
    (Section::Security, "Security"),
    (Section::Terminal, "Terminal"),
    (Section::Appearance, "Appearance"),
    (Section::Highlighting, "Highlighting"),
    (Section::KnownHosts, "Known hosts"),
    (Section::Password, "Master password"),
    (Section::Recovery, "Recovery key"),
    (Section::Diagnostics, "Diagnostics"),
    (Section::About, "About"),
];

/// Scrollback lengths offered in Settings → Terminal.
const SCROLLBACK_CHOICES: [u32; 5] = [1_000, 5_000, 10_000, 50_000, 100_000];

/// One trusted host key, as listed in Settings → Known hosts.
#[derive(Clone)]
struct KnownHostRow {
    host: String,
    port: u16,
    key_type: String,
    public_key: String,
    fingerprint: String,
    added: String,
}

impl KnownHostRow {
    fn new(known: KnownHost) -> Self {
        let fingerprint = shellf_ssh::fingerprint_sha256(&known.public_key)
            .unwrap_or_else(|| "(not a valid key)".to_string());
        Self {
            added: date_from_unix_ms(known.added_unix_ms),
            fingerprint,
            host: known.host,
            port: known.port,
            key_type: known.key_type,
            public_key: known.public_key,
        }
    }
}

/// Numbers gathered on a background thread for the Diagnostics section.
#[derive(Clone, Copy)]
struct Snapshot {
    memory: Option<MemoryUsage>,
    gpu: Option<GpuMemoryUsage>,
}

/// A result line under a form: good news or a problem.
#[derive(Clone)]
struct Outcome {
    ok: bool,
    text: SharedString,
}

pub struct SettingsView {
    services: Rc<Services>,
    generation: Generation,
    focus_handle: FocusHandle,
    section: Section,
    snapshot: Option<Snapshot>,
    // Master password
    current_password: Entity<TextField>,
    new_password: Entity<PasswordForm>,
    password_busy: bool,
    password_outcome: Option<Outcome>,
    // Recovery key
    recovery_password: Entity<TextField>,
    recovery_words: Vec<Zeroizing<String>>,
    recovery_busy: bool,
    recovery_outcome: Option<Outcome>,
    // Known hosts: `None` while loading.
    known_hosts: Option<Vec<KnownHostRow>>,
    known_hosts_outcome: Option<Outcome>,
    ticking: bool,
    /// Result of "Add 200 test sessions".
    test_sessions_note: Option<SharedString>,
    /// Keyword highlighting editor, made when its section is shown (holds machine data:
    /// dropped by `wipe`).
    highlight_editor: Option<Entity<HighlightEditor>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        services: Rc<Services>,
        generation: Generation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let current_password = cx.new(|cx| TextField::new(cx, "Current master password", true, 1));
        let new_password = cx.new(|cx| PasswordForm::new(cx, "Change password", 2));
        let recovery_password = cx.new(|cx| TextField::new(cx, "Master password", true, 1));
        let subscriptions = vec![
            cx.subscribe_in(
                &new_password,
                window,
                |this, _, _: &PasswordSubmitted, _, cx| this.change_password(cx),
            ),
            cx.subscribe_in(
                &current_password,
                window,
                |_, _, event: &TextFieldEvent, window, _| {
                    if *event == TextFieldEvent::Submitted {
                        window.focus_next();
                    }
                },
            ),
            cx.subscribe_in(
                &recovery_password,
                window,
                |this, _, event: &TextFieldEvent, _, cx| {
                    if *event == TextFieldEvent::Submitted {
                        this.show_recovery_key(cx);
                    }
                },
            ),
        ];
        let mut this = Self {
            services,
            generation,
            focus_handle: cx.focus_handle(),
            section: Section::Security,
            snapshot: None,
            current_password,
            new_password,
            password_busy: false,
            password_outcome: None,
            recovery_password,
            recovery_words: Vec::new(),
            recovery_busy: false,
            recovery_outcome: None,
            known_hosts: None,
            known_hosts_outcome: None,
            ticking: false,
            test_sessions_note: None,
            highlight_editor: None,
            _subscriptions: subscriptions,
        };
        if this.services.guard_ready() {
            this.sync_wait(cx);
        } else {
            let load = this.services.load_guard(cx);
            cx.spawn(async move |this, cx| {
                let guard = load.await;
                this.update(cx, |this, cx| {
                    this.services.set_guard(guard);
                    this.sync_wait(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        // Spec: log the diagnostics values whenever the panel opens.
        this.refresh_diagnostics(true, cx);
        this
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    /// Wipes every field and the recovery words. Called on close and on lock.
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.current_password.update(cx, |f, cx| f.clear(cx));
        self.new_password.update(cx, |f, cx| f.clear(cx));
        self.recovery_password.update(cx, |f, cx| f.clear(cx));
        self.recovery_words.clear();
        // The list shows hosts (machine data); reload it when the section opens again.
        self.known_hosts = None;
        if let Some(editor) = self.highlight_editor.take() {
            editor.update(cx, |e, cx| e.wipe(cx));
        }
    }

    fn close(&mut self, _: &CloseSettings, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::Close);
    }

    fn select(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if self.section == section {
            return;
        }
        self.wipe(cx);
        self.password_outcome = None;
        self.recovery_outcome = None;
        self.section = section;
        match section {
            Section::Diagnostics => self.refresh_diagnostics(false, cx),
            Section::Password => self.current_password.read(cx).focus(window),
            Section::Recovery => self.recovery_password.read(cx).focus(window),
            Section::KnownHosts => {
                self.known_hosts_outcome = None;
                self.load_known_hosts(cx);
                window.focus(&self.focus_handle);
            }
            Section::Security
            | Section::Terminal
            | Section::Appearance
            | Section::Highlighting
            | Section::About => window.focus(&self.focus_handle),
        }
        cx.notify();
    }

    // ----- The wrong-password wait (F7: Settings uses the same guard as the unlock screen) -----

    fn can_check_password(&self) -> bool {
        self.services.guard_ready() && self.services.guard_wait().is_none()
    }

    /// Blocks the password form during a wait and keeps the countdown ticking.
    fn sync_wait(&mut self, cx: &mut Context<Self>) {
        let waiting = !self.can_check_password();
        self.new_password
            .update(cx, |f, cx| f.set_blocked(waiting, cx));
        if waiting && !self.ticking && self.services.guard_wait().is_some() {
            self.ticking = true;
            super::tick_every_second(cx, |this: &mut Self, cx| {
                let waiting = this.services.guard_wait().is_some();
                this.ticking = waiting;
                let blocked = !this.can_check_password();
                this.new_password
                    .update(cx, |f, cx| f.set_blocked(blocked, cx));
                waiting
            });
        }
    }

    /// The countdown line, if a wait is running.
    fn wait_line(&self) -> Option<gpui::Div> {
        self.services
            .guard_wait()
            .map(|wait| error_text(wait_message(wait)))
    }

    // ----- Security -----

    fn set_auto_lock(&mut self, minutes: u32, cx: &mut Context<Self>) {
        self.services.settings.borrow_mut().auto_lock_minutes = minutes;
        log::info!("auto-lock set to {minutes} min");
        self.services.save_settings(cx).detach();
        cx.emit(SettingsEvent::Changed);
        cx.notify();
    }

    fn render_security(&self, cx: &mut Context<Self>) -> gpui::Div {
        let current = self.services.settings.borrow().auto_lock_minutes;
        let mut chips = div().flex().flex_wrap().gap(px(8.));
        for minutes in AUTO_LOCK_CHOICES {
            chips = chips.child(chip(
                ("auto-lock", minutes as usize),
                minutes.to_string(),
                minutes == current,
                cx.listener(move |this, _: &ClickEvent, _, cx| this.set_auto_lock(minutes, cx)),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(subheading("Lock automatically"))
            .child(paragraph("Lock after"))
            .child(chips)
            .child(paragraph("minutes without keyboard or mouse input."))
            .child(paragraph(
                "shellf also locks when Windows locks or the PC goes to sleep.",
            ))
            .child(subheading("SSH sessions while locked"))
            .child(checkbox(
                "disconnect-on-lock",
                self.services.settings.borrow().disconnect_on_lock,
                "Disconnect SSH sessions when shellf locks",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.change_settings(cx, |s| s.disconnect_on_lock = !s.disconnect_on_lock);
                }),
            ))
            .child(paragraph(
                "When this is off, open sessions keep running while shellf is locked, but \
                 nothing you type reaches them until you unlock.",
            ))
    }

    /// Changes settings, saves them in the background and refreshes what depends on them.
    fn change_settings(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut shellf_core::settings::Settings),
    ) {
        change(&mut self.services.settings.borrow_mut());
        self.services.save_settings(cx).detach();
        // Each tab keeps its own theme and look; this re-applies them with the new settings.
        self.services.apply_appearance(cx);
        cx.emit(SettingsEvent::Changed);
        cx.notify();
    }

    // ----- Appearance (spec F11) -----

    fn render_appearance(&self, cx: &mut Context<Self>) -> gpui::Div {
        let appearance = self.services.settings.borrow().appearance.clone();
        let names: Vec<String> = self
            .services
            .themes
            .borrow()
            .names()
            .map(String::from)
            .collect();
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let mut terminal = div().flex().flex_wrap().gap(px(6.));
        let mut window_row = div().flex().flex_wrap().gap(px(6.)).child(chip(
            "app-theme-follow",
            "Follow the terminal theme",
            appearance.app_theme.is_none(),
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.change_settings(cx, |s| s.appearance.app_theme = None);
            }),
        ));
        for (i, name) in names.iter().enumerate() {
            let pick = name.clone();
            terminal = terminal.child(chip(
                ("terminal-theme", i),
                name.clone(),
                same(&appearance.terminal_theme, name),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let pick = pick.clone();
                    this.change_settings(cx, |s| s.appearance.terminal_theme = pick);
                }),
            ));
            let pick = name.clone();
            window_row = window_row.child(chip(
                ("app-theme", i),
                name.clone(),
                appearance
                    .app_theme
                    .as_deref()
                    .is_some_and(|a| same(a, name)),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let pick = pick.clone();
                    this.change_settings(cx, |s| s.appearance.app_theme = Some(pick));
                }),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(subheading("Terminal theme"))
            .child(paragraph(
                "Used by every tab whose session and folders have no theme of their own.",
            ))
            .child(terminal)
            .child(subheading("Window theme"))
            .child(window_row)
            .child(div().flex().child(button(
                "open-theme-picker",
                "Theme picker with preview, import and editor\u{2026} (Ctrl+Shift+T)",
                ButtonKind::Normal,
                true,
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsEvent::OpenThemePicker)),
            )))
    }

    // ----- Terminal -----

    fn render_terminal(&self, cx: &mut Context<Self>) -> gpui::Div {
        let terminal = self.services.settings.borrow().terminal.clone();
        let size = terminal.font_size();
        let mut scrollback = div().flex().flex_wrap().gap(px(8.));
        for lines in SCROLLBACK_CHOICES {
            scrollback = scrollback.child(chip(
                ("scrollback", lines as usize),
                format!("{lines}"),
                terminal.scrollback_lines() == lines,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change_settings(cx, |s| s.terminal.scrollback_lines = lines);
                }),
            ));
        }
        let size_button = |id: &'static str, label: &'static str, step: f32| {
            button(
                id,
                label,
                ButtonKind::Normal,
                true,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change_settings(cx, |s| {
                        s.terminal.font_size = if step == 0.0 {
                            DEFAULT_FONT_SIZE
                        } else {
                            zoom(s.terminal.font_size(), step, FONT_SIZE_RANGE)
                        };
                    });
                }),
            )
        };
        let toggle = |id: &'static str,
                      checked: bool,
                      label: &'static str,
                      flip: fn(&mut shellf_core::settings::TerminalSettings)| {
            checkbox(
                id,
                checked,
                label,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change_settings(cx, |s| flip(&mut s.terminal));
                }),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(subheading("Font size"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(size_button("font-smaller", "\u{2212}", -1.0))
                    .child(
                        div()
                            .w(px(60.))
                            .flex()
                            .justify_center()
                            .text_size(px(14.))
                            .child(format!("{size:.0} pt")),
                    )
                    .child(size_button("font-larger", "+", 1.0))
                    .child(size_button("font-reset", "Reset", 0.0)),
            )
            .child(paragraph(
                "Ctrl+= and Ctrl+- (or Ctrl and the mouse wheel) change it in the terminal too.",
            ))
            .child(subheading("Scrollback"))
            .child(paragraph("Lines kept above the screen in each terminal:"))
            .child(scrollback)
            .child(subheading("Mouse and keyboard"))
            .child(toggle(
                "copy-on-select",
                terminal.copy_on_select,
                "Copy text as soon as it is selected",
                |t| t.copy_on_select = !t.copy_on_select,
            ))
            .child(toggle(
                "right-click-paste",
                terminal.right_click_paste,
                "Right-click copies the selection, or pastes when nothing is selected",
                |t| t.right_click_paste = !t.right_click_paste,
            ))
            .child(toggle(
                "confirm-paste",
                terminal.confirm_multiline_paste,
                "Ask before pasting text with more than one line",
                |t| t.confirm_multiline_paste = !t.confirm_multiline_paste,
            ))
            .child(toggle(
                "backspace-ctrl-h",
                terminal.backspace_sends_ctrl_h,
                "Backspace sends Ctrl+H (^H) instead of DEL (^?)",
                |t| t.backspace_sends_ctrl_h = !t.backspace_sends_ctrl_h,
            ))
            .child(subheading("Sessions"))
            .child(checkbox(
                "open-on-single-click",
                self.services.settings.borrow().sidebar.open_on_single_click,
                "Open saved sessions with one click (instead of a double-click)",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.change_settings(cx, |s| {
                        s.sidebar.open_on_single_click = !s.sidebar.open_on_single_click
                    });
                }),
            ))
            .child(checkbox(
                "remote-monitoring",
                self.services.settings.borrow().remote_monitoring,
                "Show remote monitoring under each terminal (CPU, memory, network, disks)",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.change_settings(cx, |s| s.remote_monitoring = !s.remote_monitoring);
                }),
            ))
            .child(paragraph(
                "A saved session's own Backspace and right-click choices (Edit \u{2192} \
                 Advanced \u{2192} Keys) win over the ones above.",
            ))
    }

    /// Settings → Diagnostics: a "Test sessions" folder with 200 sessions on
    /// documentation-only addresses (owner test aid for "200 sessions load instantly").
    fn add_test_sessions(&mut self, cx: &mut Context<Self>) {
        self.test_sessions_note = Some("Adding\u{2026}".into());
        cx.notify();
        let task = self.services.edit_vault(
            |data| {
                let (folder, sessions) = crate::logic::test_sessions::make(200);
                data.folders.push(folder);
                data.sessions.extend(sessions);
                data.sessions.len()
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.test_sessions_note = Some(match result {
                    Ok(total) => {
                        log::info!("200 test sessions added ({total} sessions in the vault)");
                        format!(
                            "Added the folder \u{201c}Test sessions\u{201d} with 200 sessions \
                             ({total} in total). Delete the folder and its sessions when done."
                        )
                        .into()
                    }
                    Err(err) => err.into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    // ----- Known hosts -----

    fn load_known_hosts(&mut self, cx: &mut Context<Self>) {
        self.known_hosts = None;
        let list = self.services.known_hosts(cx);
        cx.spawn(async move |this, cx| {
            let Some(list) = list.await else {
                return; // locked
            };
            let rows = cx
                .background_spawn(async move {
                    list.into_iter().map(KnownHostRow::new).collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                this.known_hosts = Some(rows);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove_known_host(&mut self, row: KnownHostRow, cx: &mut Context<Self>) {
        let task =
            self.services
                .remove_known_host(row.host, row.port, row.key_type, row.public_key, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.known_hosts_outcome = Some(match result {
                    Ok(()) => Outcome {
                        ok: true,
                        text: "The key was removed. shellf will ask again the next time \
                               you connect to that server."
                            .into(),
                    },
                    Err(err) => Outcome {
                        ok: false,
                        text: format!("shellf could not remove the key. {err}").into(),
                    },
                });
                this.load_known_hosts(cx);
            })
            .ok();
        })
        .detach();
    }

    fn render_known_hosts(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(subheading("Known hosts"))
            .child(paragraph(
                "The server keys you trusted. If a server's key changes, shellf blocks the \
                 connection; remove the old key here only if you know the change is real.",
            ));
        match &self.known_hosts {
            None => section = section.child(paragraph("Loading\u{2026}")),
            Some(rows) if rows.is_empty() => {
                section = section.child(paragraph("No trusted keys yet."));
            }
            Some(rows) => {
                for (i, row) in rows.iter().enumerate() {
                    let address = if row.host.contains(':') {
                        format!("[{}]:{}", row.host, row.port)
                    } else {
                        format!("{}:{}", row.host, row.port)
                    };
                    let remove_row = row.clone();
                    section = section.child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(10.))
                            .p(px(10.))
                            .rounded(px(6.))
                            .bg(theme::field_bg())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .min_w(px(0.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(SharedString::from(address)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(theme::text_muted())
                                            .child(SharedString::from(format!(
                                                "{} \u{b7} added {}",
                                                row.key_type, row.added
                                            ))),
                                    )
                                    .child(
                                        div()
                                            .font_family(theme::MONO_FONT)
                                            .text_size(px(12.))
                                            .child(SharedString::from(row.fingerprint.clone())),
                                    ),
                            )
                            .child(button(
                                ("known-host-remove", i),
                                "Remove",
                                ButtonKind::Normal,
                                true,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.remove_known_host(remove_row.clone(), cx)
                                }),
                            )),
                    );
                }
            }
        }
        section.when_some(self.known_hosts_outcome.clone(), |d, o| {
            d.child(outcome_line(o))
        })
    }

    // ----- Master password -----

    fn change_password(&mut self, cx: &mut Context<Self>) {
        if self.password_busy || !self.can_check_password() {
            return;
        }
        if self.current_password.read(cx).is_empty() {
            self.password_outcome = Some(Outcome {
                ok: false,
                text: "Type your current master password first.".into(),
            });
            cx.notify();
            return;
        }
        let Some(new) = self.new_password.update(cx, |f, cx| f.take_password(cx)) else {
            return;
        };
        let current = self.current_password.update(cx, |f, cx| f.take_secret(cx));
        self.password_busy = true;
        self.password_outcome = None;
        cx.notify();

        let services = self.services.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = services
                .clone()
                .change_master_password(generation, Some(current), new, cx)
                .await;
            // Some(true): the current password was right; Some(false): wrong (F7).
            let mut checked = None;
            let outcome = match result {
                PasswordChange::Changed => {
                    checked = Some(true);
                    Outcome {
                        ok: true,
                        text: "Your master password is changed.".into(),
                    }
                }
                PasswordChange::WrongCurrent => {
                    checked = Some(false);
                    Outcome {
                        ok: false,
                        text: "That is not your current master password.".into(),
                    }
                }
                PasswordChange::Failed(err) => save_failed(&err),
                PasswordChange::Locked => return,
            };
            this.update(cx, |this, cx| {
                match checked {
                    Some(true) => this.services.record_success(cx),
                    Some(false) => this.services.record_failure(cx),
                    None => {}
                }
                this.password_busy = false;
                this.password_outcome = Some(outcome);
                this.sync_wait(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_password(&self) -> gpui::Div {
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(subheading("Change master password"))
            .child(paragraph(
                "Your recovery key stays the same. The old password stops working everywhere, \
                 including the backup copy.",
            ));
        if self.password_busy {
            section = section.child(paragraph(
                "Changing your master password\u{2026} This takes a few seconds.",
            ));
        } else {
            section = section
                .child(self.current_password.clone())
                .child(self.new_password.clone());
        }
        section
            .when_some(self.wait_line(), |d, line| d.child(line))
            .when_some(self.password_outcome.clone(), |d, o| {
                d.child(outcome_line(o))
            })
    }

    // ----- Recovery key -----

    fn show_recovery_key(&mut self, cx: &mut Context<Self>) {
        if self.recovery_busy
            || self.recovery_password.read(cx).is_empty()
            || !self.can_check_password()
        {
            return;
        }
        let password = self.recovery_password.update(cx, |f, cx| f.take_secret(cx));
        self.recovery_busy = true;
        self.recovery_outcome = None;
        cx.notify();
        let slot = self.services.vault.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let words = cx
                .background_spawn(async move {
                    slot.with(generation, |vault| {
                        vault.verify_password(&password).then(|| {
                            vault
                                .recovery_phrase()
                                .words()
                                .iter()
                                .map(|w| Zeroizing::new((*w).to_string()))
                                .collect::<Vec<_>>()
                        })
                    })
                })
                .await;
            let Some(words) = words else {
                return; // locked in the meantime
            };
            this.update(cx, |this, cx| {
                this.recovery_busy = false;
                match words {
                    Some(words) => {
                        this.services.record_success(cx);
                        log::info!("recovery key shown after password check");
                        this.recovery_words = words;
                    }
                    None => {
                        this.services.record_failure(cx);
                        this.recovery_outcome = Some(Outcome {
                            ok: false,
                            text: "That password is not correct. Try again.".into(),
                        })
                    }
                }
                this.sync_wait(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_recovery(&self, cx: &mut Context<Self>) -> gpui::Div {
        let section = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(subheading("Show recovery key"));
        if !self.recovery_words.is_empty() {
            let mut grid = div().flex().flex_col().gap(px(8.));
            for (row, words) in self.recovery_words.chunks(3).enumerate() {
                let mut line = div().flex().gap(px(8.));
                for (col, word) in words.iter().enumerate() {
                    line = line.child(
                        div()
                            .flex()
                            .flex_1()
                            .w(relative(1. / 3.))
                            .gap(px(6.))
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .bg(theme::field_bg())
                            .child(
                                div()
                                    .text_color(theme::text_muted())
                                    .child(format!("{}.", row * 3 + col + 1)),
                            )
                            .child(
                                div()
                                    .font_family(theme::MONO_FONT)
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(SharedString::from(word.as_str().to_string())),
                            ),
                    );
                }
                grid = grid.child(line);
            }
            return section
                .child(paragraph(
                    "Write these words on paper and keep them safe. Do not store them on this PC.",
                ))
                .child(grid)
                .child(div().flex().justify_end().child(button(
                    "recovery-hide",
                    "Hide",
                    ButtonKind::Normal,
                    true,
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.recovery_words.clear();
                        cx.notify();
                    }),
                )));
        }
        let busy = self.recovery_busy;
        let allowed = self.can_check_password();
        section
            .child(paragraph(
                "To see your 12-word recovery key again, type your master password.",
            ))
            .child(self.recovery_password.clone())
            .child(div().flex().justify_end().child(button(
                "recovery-show",
                if busy {
                    "Checking\u{2026}"
                } else {
                    "Show recovery key"
                },
                ButtonKind::Primary,
                !busy && allowed,
                cx.listener(|this, _: &ClickEvent, _, cx| this.show_recovery_key(cx)),
            )))
            .when_some(self.wait_line(), |d, line| d.child(line))
            .when_some(self.recovery_outcome.clone(), |d, o| {
                d.child(outcome_line(o))
            })
    }

    // ----- Diagnostics -----

    fn refresh_diagnostics(&mut self, log_values: bool, cx: &mut Context<Self>) {
        let cold_start = self.services.cold_start_ms.get();
        cx.spawn(async move |this, cx| {
            let snapshot = cx
                .background_spawn(async move {
                    Snapshot {
                        memory: shellf_win::metrics::process_memory()
                            .inspect_err(|e| log::warn!("memory use not available: {e}"))
                            .ok(),
                        gpu: shellf_win::metrics::gpu_memory()
                            .inspect_err(|e| log::warn!("GPU memory use not available: {e}"))
                            .ok(),
                    }
                })
                .await;
            if log_values {
                log::info!(
                    "diagnostics: cold start {}, working set {}, private {}, GPU dedicated {}, GPU shared {}, keys pinned {}",
                    cold_start.map_or("not measured".into(), |ms| format!("{ms} ms")),
                    snapshot.memory.map_or("n/a".into(), |m| format_bytes(m.working_set_bytes)),
                    snapshot.memory.map_or("n/a".into(), |m| format_bytes(m.private_bytes)),
                    snapshot.gpu.map_or("n/a".into(), |g| format_bytes(g.dedicated_bytes)),
                    snapshot.gpu.map_or("n/a".into(), |g| format_bytes(g.shared_bytes)),
                    shellf_vault::key_memory_pinned(),
                );
            }
            this.update(cx, |this, cx| {
                this.snapshot = Some(snapshot);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_diagnostics(&self, cx: &mut Context<Self>) -> gpui::Div {
        let na = || "not available".to_string();
        let snapshot = self.snapshot;
        let memory = snapshot.and_then(|s| s.memory);
        let gpu = snapshot.and_then(|s| s.gpu);
        let loading = snapshot.is_none();
        let value = |v: Option<u64>| {
            if loading {
                "\u{2026}".to_string()
            } else {
                v.map_or_else(na, format_bytes)
            }
        };
        let dir = &self.services.data_dir;
        let rows: Vec<(&str, String)> = vec![
            (
                "Cold start to unlock screen (shown)",
                self.services
                    .cold_start_ms
                    .get()
                    .map_or("not measured".into(), |ms| format!("{ms} ms")),
            ),
            (
                "Memory in use (working set)",
                value(memory.map(|m| m.working_set_bytes)),
            ),
            ("Private memory", value(memory.map(|m| m.private_bytes))),
            (
                "GPU memory, dedicated",
                value(gpu.map(|g| g.dedicated_bytes)),
            ),
            ("GPU memory, shared", value(gpu.map(|g| g.shared_bytes))),
            ("Data folder", dir.path().display().to_string()),
            (
                "Portable mode",
                if dir.is_portable() { "On" } else { "Off" }.to_string(),
            ),
            (
                "Keys pinned in memory (never written to the page file)",
                if shellf_vault::key_memory_pinned() {
                    "Yes"
                } else {
                    "No"
                }
                .to_string(),
            ),
        ];
        let mut table = div().flex().flex_col().gap(px(6.));
        for (label, value) in rows {
            table = table.child(
                div()
                    .flex()
                    .gap(px(12.))
                    .text_size(px(14.))
                    .child(
                        div()
                            .w(px(260.))
                            .flex_none()
                            .text_color(theme::text_muted())
                            .child(label),
                    )
                    .child(div().text_color(theme::text()).child(value)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(subheading("Diagnostics"))
            .child(table)
            .child(div().flex().justify_end().child(button(
                "diagnostics-refresh",
                "Refresh",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.refresh_diagnostics(true, cx)),
            )))
            .child(subheading("Test data"))
            .child(paragraph(
                "Adds a folder with 200 sessions on documentation-only addresses (they lead \
                 nowhere), to check that the sidebar stays fast. The log shows how long it took.",
            ))
            .child(div().flex().child(button(
                "diagnostics-test-sessions",
                "Add 200 test sessions",
                ButtonKind::Normal,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.add_test_sessions(cx)),
            )))
            .when_some(self.test_sessions_note.clone(), |d, note| {
                d.child(paragraph(note))
            })
    }

    // ----- About -----

    fn render_about(&self) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(subheading(format!("{APP_NAME} {APP_VERSION}")))
            .child(paragraph("A native SSH client for Windows."))
            .child(paragraph(format!(
                "{APP_NAME} is open source: MIT or Apache-2.0, at your choice."
            )))
            .child(paragraph("Built with GPUI (Apache-2.0)."))
            .child(paragraph(WORD_LIST_CREDIT))
            .child(paragraph(super::terminal_font::CREDIT))
            .child(paragraph(super::icon::CREDIT))
            .child(paragraph(shellf_themes::CREDIT))
            .child(paragraph(shellf_geo::CREDIT))
            .child(paragraph(shellf_geo::map::CREDIT))
    }
}

fn save_failed(err: &str) -> Outcome {
    log::error!("could not save the changed master password: {err}");
    Outcome {
        ok: false,
        text: format!("shellf could not save the change: {err}. Your old password still works.")
            .into(),
    }
}

fn outcome_line(outcome: Outcome) -> gpui::Div {
    if outcome.ok {
        div()
            .text_size(px(13.))
            .text_color(theme::success())
            .child(outcome.text)
    } else {
        error_text(outcome.text)
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(170.))
            .gap(px(2.))
            .p(px(10.))
            .border_r_1()
            .border_color(theme::border());
        for (section, label) in SECTIONS {
            let selected = section == self.section;
            nav = nav.child(
                div()
                    .id(label)
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(5.))
                    .text_size(px(14.))
                    .cursor_pointer()
                    .map(|d| {
                        if selected {
                            d.bg(theme::button()).text_color(theme::text())
                        } else {
                            d.text_color(theme::text_muted())
                                .hover(|s| s.bg(theme::button()))
                        }
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.select(section, window, cx)
                    })),
            );
        }
        let content = match self.section {
            Section::Security => self.render_security(cx),
            Section::Terminal => self.render_terminal(cx),
            Section::Appearance => self.render_appearance(cx),
            Section::Highlighting => {
                let services = self.services.clone();
                let editor = self
                    .highlight_editor
                    .get_or_insert_with(|| cx.new(|cx| HighlightEditor::new(services, window, cx)))
                    .clone();
                div().child(editor)
            }
            Section::KnownHosts => self.render_known_hosts(cx),
            Section::Password => self.render_password(),
            Section::Recovery => self.render_recovery(cx),
            Section::Diagnostics => self.render_diagnostics(cx),
            Section::About => self.render_about(),
        };
        div()
            .id("settings-panel")
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::close))
            .flex()
            .flex_col()
            .w(px(760.))
            .h(px(560.))
            .rounded(px(10.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(theme::border())
                    .child(heading("Settings").text_size(px(18.)))
                    .child(button(
                        "settings-close",
                        "Close",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsEvent::Close)),
                    )),
            )
            .child(
                div().flex().flex_1().min_h(px(0.)).child(nav).child(
                    div()
                        .id("settings-content")
                        .flex_1()
                        .p(px(20.))
                        .overflow_y_scroll()
                        .child(content),
                ),
            )
    }
}
