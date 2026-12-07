//! The Settings panel, an overlay inside the main window (Esc closes it): Security
//! (auto-lock, disconnect on lock), Terminal, Appearance (themes), Highlighting, Known hosts, Master password, Recovery key,
//! Diagnostics and About.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, ClickEvent, Context, DragMoveEvent, Entity, EventEmitter, FocusHandle, FontWeight,
    MouseButton, MouseDownEvent, Pixels, SharedString, Subscription, Window, canvas, div,
    prelude::*, relative,
};

use super::theme::px;
use shellf_core::KnownHost;
use shellf_core::settings::{AUTO_LOCK_CHOICES, DEFAULT_FONT_SIZE, FONT_SIZE_RANGE};
use shellf_core::{APP_NAME, APP_VERSION};
use shellf_vault::recovery::WORD_LIST_CREDIT;
use shellf_win::metrics::{GpuMemoryUsage, MemoryUsage};
use zeroize::Zeroizing;

use super::highlight_editor::HighlightEditor;
use super::icon::{Icon, app_mark, icon};
use super::password_form::{PasswordForm, PasswordSubmitted};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{
    ButtonKind, DropdownOption, button, checkbox, chip, divider, dropdown, error_text, heading,
    icon_button, paragraph, section_label, subheading, switch_row, tooltip, truncated,
};
use crate::actions::CloseSettings;
use crate::logic::format::{date_from_unix_ms, format_bytes, wait_message};
use crate::logic::slot::Generation;
use crate::logic::term_geometry::zoom;
use crate::services::{PasswordChange, Services};

#[path = "settings_backup.rs"]
mod backup;

/// What the panel tells the workspace.
pub enum SettingsEvent {
    /// Close the panel.
    Close,
    /// A setting changed (the status bar shows the auto-lock time).
    Changed,
    /// Close the panel and open the theme picker.
    OpenThemePicker,
    /// Close the panel and open "Import sessions" (spec F10).
    Import,
    /// Lock and show "Restore from a backup" (spec F9).
    Restore,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    AiAccess,
    Sessions,
    Security,
    Terminal,
    Appearance,
    Highlighting,
    KnownHosts,
    Password,
    Recovery,
    Backup,
    Diagnostics,
    About,
}

/// The navigation: groups of (section, label, icon). About sits in the bottom corner.
type NavGroup = (&'static str, &'static [(Section, &'static str, Icon)]);
const NAV: [NavGroup; 3] = [
    (
        "Preferences",
        &[
            (Section::Appearance, "Appearance", Icon::Palette),
            (Section::Terminal, "Terminal", Icon::Terminal),
            (Section::Highlighting, "Highlighting", Icon::Highlighter),
            (Section::Sessions, "Sessions", Icon::Server),
            (Section::Security, "Security", Icon::Shield),
            (Section::AiAccess, "AI access", Icon::Bot),
        ],
    ),
    (
        "Vault",
        &[
            (Section::KnownHosts, "Known hosts", Icon::Fingerprint),
            (Section::Password, "Master password", Icon::Lock),
            (Section::Recovery, "Recovery key", Icon::Key),
            (Section::Backup, "Backup and restore", Icon::HardDrive),
        ],
    ),
    (
        "App",
        &[
            (Section::Diagnostics, "Diagnostics", Icon::Activity),
            (Section::About, "About", Icon::Info),
        ],
    ),
];

/// The title of a section, shown above its content.
fn section_title(section: Section) -> &'static str {
    NAV.iter()
        .flat_map(|(_, items)| items.iter())
        .find(|(s, _, _)| *s == section)
        .map_or("Settings", |(_, label, _)| label)
}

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
    /// Settings → AI access, made when its section is shown (holds machine data: dropped
    /// by `wipe`).
    ai_view: Option<Entity<super::settings_ai::AiAccessView>>,
    // Open without the master password on this Windows account (decision 144)
    device_on: bool,
    /// Switching it on: asking for the master password.
    device_asking: bool,
    device_password: Entity<TextField>,
    device_busy: bool,
    device_outcome: Option<Outcome>,
    // Backup and restore (spec F9) and "Export unencrypted"
    backup_busy: bool,
    backup_outcome: Option<Outcome>,
    export_asking: bool,
    export_password: Entity<TextField>,
    export_busy: bool,
    export_outcome: Option<Outcome>,
    // Appearance: the open drop-down, the one a click outside just closed (so the same
    // click on its field does not open it again), and the interface size slider.
    dropdown: Option<&'static str>,
    dropdown_closed: Option<(&'static str, Instant)>,
    size_preview: Option<u16>,
    size_track: Rc<Cell<Bounds<Pixels>>>,
    /// The window theme before the light/dark switch fell back to a built-in one (a theme
    /// with no light or dark version), and whether it was dark: switching back restores it.
    light_dark_back: Option<(String, bool)>,
    _subscriptions: Vec<Subscription>,
}

/// What dragging the interface size slider carries.
#[derive(Clone, Copy)]
struct SizeDrag;

impl Render for SizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The interface size at `x` (window pixels) on a slider track.
fn size_at(track: Bounds<Pixels>, x: Pixels) -> u16 {
    use shellf_core::settings::{INTERFACE_SIZE_RANGE, INTERFACE_SIZE_STEP};
    let width = f32::from(track.size.width).max(1.0);
    let fraction = (f32::from(x - track.origin.x) / width).clamp(0.0, 1.0);
    let (min, max) = INTERFACE_SIZE_RANGE;
    let steps = f32::from((max - min) / INTERFACE_SIZE_STEP);
    min + (fraction * steps).round() as u16 * INTERFACE_SIZE_STEP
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
        let device_password = cx.new(|cx| TextField::new(cx, "Master password", true, 1));
        let export_password = cx.new(|cx| TextField::new(cx, "Master password", true, 1));
        let subscriptions = vec![
            cx.subscribe_in(
                &export_password,
                window,
                |this, _, event: &TextFieldEvent, window, cx| {
                    if *event == TextFieldEvent::Submitted {
                        this.export_unencrypted(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &device_password,
                window,
                |this, _, event: &TextFieldEvent, _, cx| {
                    if *event == TextFieldEvent::Submitted {
                        this.enable_device_unlock(cx);
                    }
                },
            ),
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
            section: Section::Appearance,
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
            ai_view: None,
            device_on: false,
            device_asking: false,
            device_password,
            device_busy: false,
            device_outcome: None,
            backup_busy: false,
            backup_outcome: None,
            export_asking: false,
            export_password,
            export_busy: false,
            export_outcome: None,
            dropdown: None,
            dropdown_closed: None,
            size_preview: None,
            size_track: Rc::new(Cell::new(Bounds::default())),
            light_dark_back: None,
            _subscriptions: subscriptions,
        };
        this.device_on = this.services.device_unlock_on();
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
        self.device_password.update(cx, |f, cx| f.clear(cx));
        self.device_asking = false;
        self.export_password.update(cx, |f, cx| f.clear(cx));
        self.export_asking = false;
        self.recovery_words.clear();
        // The list shows hosts (machine data); reload it when the section opens again.
        self.known_hosts = None;
        if let Some(editor) = self.highlight_editor.take() {
            editor.update(cx, |e, cx| e.wipe(cx));
        }
        if let Some(view) = self.ai_view.take() {
            view.update(cx, |v, cx| v.wipe(cx));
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
            Section::Backup => {
                self.backup_outcome = None;
                self.export_outcome = None;
                window.focus(&self.focus_handle);
            }
            Section::Security
            | Section::AiAccess
            | Section::Sessions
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
            .child(subheading("What shellf protects"))
            .child(paragraph(
                "Your vault is encrypted with your master password. That protects your \
                 machines, passwords and keys if the laptop is lost or stolen or the disk is \
                 copied, from other Windows accounts on this PC, and in folders that are \
                 backed up or synced (OneDrive, roaming profiles).",
            ))
            .child(paragraph(
                "It cannot protect against malware running as you while shellf is \
                 unlocked: such a program can read the screen, your keys and memory. Keys \
                 are kept in locked memory, but that does not cover the hibernation file or \
                 crash dumps (shellf locks before the PC sleeps). Turn on BitLocker for full \
                 disk protection.",
            ))
            .child(divider())
            .child(subheading("Lock automatically"))
            .child(paragraph("Lock after"))
            .child(chips)
            .child(paragraph("minutes without keyboard or mouse input."))
            .child(paragraph(
                "shellf also locks when Windows locks or the PC goes to sleep.",
            ))
            .child(divider())
            .child(subheading("Opening shellf"))
            .child(switch_row(
                "device-unlock",
                self.device_on || self.device_asking,
                "Open shellf without the master password on this Windows account",
                "Windows keeps the vault key for your account. The master password and the \
                 recovery key still work, and are still needed on another PC.",
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_device_unlock(window, cx)
                }),
            ))
            .when(self.device_asking, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(theme::space::MD))
                        .p(px(theme::space::LG))
                        .rounded(px(theme::radius::MD))
                        .bg(theme::notice_bg())
                        .child(paragraph(crate::logic::device_unlock::WARNING))
                        .child(paragraph("Type your master password to switch this on."))
                        .child(self.device_password.clone())
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap(px(theme::space::MD))
                                .child(button(
                                    "device-cancel",
                                    "Cancel",
                                    ButtonKind::Normal,
                                    !self.device_busy,
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.device_asking = false;
                                        this.device_outcome = None;
                                        this.device_password.update(cx, |f, cx| f.clear(cx));
                                        cx.notify();
                                    }),
                                ))
                                .child(button(
                                    "device-on",
                                    if self.device_busy {
                                        "Checking\u{2026}"
                                    } else {
                                        "Switch on"
                                    },
                                    ButtonKind::Primary,
                                    !self.device_busy && self.can_check_password(),
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.enable_device_unlock(cx)
                                    }),
                                )),
                        ),
                )
            })
            .when_some(self.device_outcome.clone(), |d, o| d.child(outcome_line(o)))
            .child(divider())
            .child(subheading("SSH sessions while locked"))
            .child(switch_row(
                "disconnect-on-lock",
                self.services.settings.borrow().disconnect_on_lock,
                "Disconnect SSH sessions when shellf locks",
                "When this is off, open sessions keep running while shellf is locked, but \
                 nothing you type reaches them until you unlock.",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.change_settings(cx, |s| s.disconnect_on_lock = !s.disconnect_on_lock);
                }),
            ))
    }

    /// The "open without the master password" switch: off → ask for the password; on →
    /// remove the key file at once.
    fn toggle_device_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.device_busy {
            return;
        }
        self.device_outcome = None;
        if self.device_asking {
            self.device_asking = false;
            self.device_password.update(cx, |f, cx| f.clear(cx));
        } else if self.device_on {
            self.device_busy = true;
            let task = self.services.disable_device_unlock(cx);
            cx.spawn(async move |this, cx| {
                let gone = task.await;
                this.update(cx, |this, cx| {
                    this.device_busy = false;
                    this.device_on = !gone;
                    this.device_outcome = (!gone).then(|| Outcome {
                        ok: false,
                        text: "The key file could not be removed. Try again.".into(),
                    });
                    cx.notify();
                })
                .ok();
            })
            .detach();
        } else {
            self.device_asking = true;
            self.device_password.read(cx).focus(window);
        }
        cx.notify();
    }

    fn enable_device_unlock(&mut self, cx: &mut Context<Self>) {
        if self.device_busy
            || self.device_password.read(cx).is_empty()
            || !self.can_check_password()
        {
            return;
        }
        let password = self.device_password.update(cx, |f, cx| f.take_secret(cx));
        self.device_busy = true;
        self.device_outcome = None;
        cx.notify();
        let task = self
            .services
            .enable_device_unlock(self.generation, password, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.device_busy = false;
                match result {
                    Ok(true) => {
                        this.services.record_success(cx);
                        this.device_on = true;
                        this.device_asking = false;
                        this.device_outcome = Some(Outcome {
                            ok: true,
                            text: "On. shellf opens without the master password on this \
                                   Windows account."
                                .into(),
                        });
                    }
                    Ok(false) => {
                        this.services.record_failure(cx);
                        this.device_outcome = Some(Outcome {
                            ok: false,
                            text: "That password is not correct. Try again.".into(),
                        });
                    }
                    Err(message) => {
                        this.device_outcome = Some(Outcome {
                            ok: false,
                            text: message.into(),
                        });
                    }
                }
                this.sync_wait(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Settings → Sessions: import from MobaXterm, OpenSSH and PuTTY (spec F10).
    fn render_sessions(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::LG))
            .child(subheading("Import"))
            .child(paragraph(
                "Bring your sessions over from MobaXterm (an exported .mxtsessions file), \
                 your OpenSSH config or PuTTY. You check the list and choose a country \
                 before anything is saved; the sessions go into a new folder.",
            ))
            .child(div().flex().child(button(
                "settings-import",
                "Import sessions\u{2026}",
                ButtonKind::Normal,
                true,
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsEvent::Import)),
            )))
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

    fn toggle_dropdown(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let just_closed = self
            .dropdown_closed
            .take()
            .is_some_and(|(closed, at)| closed == id && at.elapsed() < Duration::from_millis(300));
        self.dropdown = if self.dropdown == Some(id) || just_closed {
            None
        } else {
            Some(id)
        };
        cx.notify();
    }

    /// A drop-down of the Appearance section; `pick` changes the settings for a choice.
    fn appearance_dropdown(
        &self,
        id: &'static str,
        current: String,
        choices: Vec<(String, String, bool)>,
        pick: fn(&mut shellf_core::settings::Settings, String),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let options = choices
            .into_iter()
            .map(|(label, value, selected)| {
                DropdownOption::new(
                    label,
                    selected,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.dropdown = None;
                        let value = value.clone();
                        this.change_settings(cx, |s| pick(s, value));
                    }),
                )
            })
            .collect();
        let entity = cx.entity().downgrade();
        dropdown(
            id,
            current,
            self.dropdown == Some(id),
            cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_dropdown(id, cx)),
            options,
            move |_, cx| {
                let _ = entity.update(cx, |this, cx| {
                    if this.dropdown == Some(id) {
                        this.dropdown = None;
                        this.dropdown_closed = Some((id, Instant::now()));
                        cx.notify();
                    }
                });
            },
        )
    }

    /// The interface size slider (feedback): drag or click on the track; the size
    /// applies when the drag ends, so the page does not rescale under the pointer.
    fn render_size_slider(&self, current: u16, cx: &mut Context<Self>) -> impl IntoElement {
        use shellf_core::settings::INTERFACE_SIZE_RANGE;
        let (min, max) = INTERFACE_SIZE_RANGE;
        let shown = self.size_preview.unwrap_or(current).clamp(min, max);
        let fraction = f32::from(shown - min) / f32::from(max - min);
        let track_cell = self.size_track.clone();
        let track = div()
            .id("interface-size-track")
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h(px(22.))
            .cursor_pointer()
            .child(
                canvas(move |bounds, _, _| track_cell.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(9.))
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(theme::border()),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .w(relative(fraction))
                    .top(px(9.))
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(theme::accent()),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(fraction))
                    .top(px(3.))
                    .ml(px(-8.))
                    .size(px(16.))
                    .rounded_full()
                    .bg(theme::accent())
                    .border_2()
                    .border_color(theme::bg()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    let size = size_at(this.size_track.get(), e.position.x);
                    this.size_preview = None;
                    this.services.set_interface_size(size, cx);
                    cx.emit(SettingsEvent::Changed);
                    cx.notify();
                }),
            )
            .on_drag(SizeDrag, |drag, _, _, cx| cx.new(|_| *drag))
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<SizeDrag>, _, cx| {
                let size = size_at(e.bounds, e.event.position.x);
                if this.size_preview != Some(size) {
                    this.size_preview = Some(size);
                    cx.notify();
                }
            }));
        div()
            .flex()
            .items_center()
            .gap(px(theme::space::LG))
            .w_full()
            .max_w(px(480.))
            .child(
                div()
                    .flex_none()
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_muted())
                    .child(format!("{min} %")),
            )
            .child(track)
            .child(
                div()
                    .flex_none()
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_muted())
                    .child(format!("{max} %")),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(56.))
                    .text_size(px(theme::text::MD))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{shown} %")),
            )
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> gpui::Div {
        use shellf_core::settings::{
            FOLLOW_TERMINAL_THEME, WARM_LIGHT_WINDOW_THEME, WARM_WINDOW_THEME,
        };
        let appearance = self.services.settings.borrow().appearance.clone();
        let names: Vec<String> = self
            .services
            .themes
            .borrow()
            .names()
            .map(String::from)
            .collect();
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let mut window_choices: Vec<(String, String, bool)> = [
            (WARM_WINDOW_THEME, WARM_WINDOW_THEME),
            (WARM_LIGHT_WINDOW_THEME, WARM_LIGHT_WINDOW_THEME),
            ("Follow the terminal theme", FOLLOW_TERMINAL_THEME),
        ]
        .into_iter()
        .map(|(label, value)| {
            (
                label.to_owned(),
                value.to_owned(),
                same(&appearance.app_theme, value),
            )
        })
        .collect();
        window_choices.extend(names.iter().map(|n| {
            (
                format!("{n} (terminal theme colours)"),
                n.clone(),
                same(&appearance.app_theme, n),
            )
        }));
        let window_current = window_choices
            .iter()
            .find(|c| c.2)
            .map_or_else(|| appearance.app_theme.clone(), |c| c.0.clone());
        let terminal_choices: Vec<(String, String, bool)> = names
            .iter()
            .map(|n| (n.clone(), n.clone(), same(&appearance.terminal_theme, n)))
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::LG))
            .child(subheading("Window theme"))
            .child(paragraph(
                "The colours of the window around the terminals: bars, panels and dialogs.",
            ))
            .child(self.appearance_dropdown(
                "app-theme",
                window_current,
                window_choices,
                |s, value| {
                    s.appearance.app_theme = value;
                    s.app_theme_chosen = true;
                },
                cx,
            ))
            .child(subheading("Interface size"))
            .child(paragraph(
                "Makes buttons, tabs, panels and their text smaller or larger. Ctrl+= and \
                 Ctrl+- change it from anywhere, Ctrl+0 resets it. The terminal font size is \
                 set under Terminal.",
            ))
            .child(self.render_size_slider(appearance.interface_size, cx))
            .child(subheading("Terminal theme"))
            .child(paragraph(
                "Used by every tab whose session and folders have no theme of their own.",
            ))
            .child(self.appearance_dropdown(
                "terminal-theme",
                appearance.terminal_theme.clone(),
                terminal_choices,
                |s, value| s.appearance.terminal_theme = value,
                cx,
            ))
            .child(
                div().flex().child(
                    button(
                        "open-theme-picker",
                        "Theme picker with preview, import and editor\u{2026}",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|_, _: &ClickEvent, _, cx| {
                            cx.emit(SettingsEvent::OpenThemePicker)
                        }),
                    )
                    .tooltip(tooltip("Ctrl+Shift+T")),
                ),
            )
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
                            .text_size(px(theme::text::MD))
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
            .child(subheading("Autocomplete"))
            .child(toggle(
                "autocomplete",
                terminal.autocomplete,
                "Suggest commands while typing at the shell prompt",
                |t| t.autocomplete = !t.autocomplete,
            ))
            .child(paragraph(
                "The suggestion shows greyed out after the cursor: \u{2192} or End accepts it, \
                 Ctrl+Space lists more. Tab stays the shell's own completion. Commands you \
                 run in a saved session are remembered in the vault only.",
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
    /// documentation-only addresses (a test aid for "200 sessions load instantly").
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
                            .rounded(px(theme::radius::LG))
                            .bg(theme::field_bg())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .min_w(px(0.))
                                    .child(
                                        truncated(SharedString::from(address))
                                            .text_size(px(theme::text::MD))
                                            .font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(theme::text::SM))
                                            .text_color(theme::text_muted())
                                            .child(SharedString::from(format!(
                                                "{} \u{b7} added {}",
                                                row.key_type, row.added
                                            ))),
                                    )
                                    .child(
                                        truncated(SharedString::from(row.fingerprint.clone()))
                                            .font_family(theme::MONO_FONT)
                                            .text_size(px(theme::text::SM)),
                                    ),
                            )
                            .child(button(
                                ("known-host-remove", i),
                                "Remove",
                                ButtonKind::Danger,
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
                            .min_w(px(0.))
                            .w(relative(1. / 3.))
                            .gap(px(6.))
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(theme::radius::LG))
                            .bg(theme::field_bg())
                            .child(
                                div()
                                    .text_color(theme::text_muted())
                                    .child(format!("{}.", row * 3 + col + 1)),
                            )
                            .child(
                                div()
                                    .font_family(theme::MONO_FONT)
                                    .text_size(px(theme::text::LG))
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
                "Keys kept out of the page file",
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
                    .text_size(px(theme::text::MD))
                    .child(
                        div()
                            .w(relative(0.4))
                            .flex_none()
                            .min_w(px(0.))
                            .text_color(theme::text_muted())
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_color(theme::text())
                            .child(value),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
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
            .text_size(px(theme::text::MD))
            .text_color(theme::success())
            .child(outcome.text)
    } else {
        error_text(outcome.text)
    }
}

impl SettingsView {
    /// The left navigation (decision 154): the app mark and name, grouped items with
    /// icons, the selected one on a soft card with a thin accent bar; a light/dark switch
    /// and About in the bottom corner.
    /// The sun/moon button: the light or dark version of the theme in use (the terminal
    /// theme's when the window follows it); a theme without one falls back to the built-in
    /// window theme, and the next press brings it back.
    fn toggle_light_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        use shellf_core::settings::{WARM_LIGHT_WINDOW_THEME, WARM_WINDOW_THEME};
        let appearance = self.services.settings.borrow().appearance.clone();
        let want_dark = !dark;
        if let Some((back, back_dark)) = self.light_dark_back.take()
            && back_dark == want_dark
        {
            self.change_settings(cx, |s| {
                s.appearance.app_theme = back;
                s.app_theme_chosen = true;
            });
            return;
        }
        let mut names: Vec<String> = self
            .services
            .themes
            .borrow()
            .names()
            .map(String::from)
            .collect();
        names.push(WARM_WINDOW_THEME.to_owned());
        names.push(WARM_LIGHT_WINDOW_THEME.to_owned());
        let names = names.iter().map(String::as_str);
        if appearance.follows_terminal() {
            if let Some(other) =
                crate::logic::light_dark::counterpart(&appearance.terminal_theme, names)
            {
                self.change_settings(cx, |s| s.appearance.terminal_theme = other);
                return;
            }
        } else if let Some(other) =
            crate::logic::light_dark::counterpart(&appearance.app_theme, names)
        {
            self.change_settings(cx, |s| {
                s.appearance.app_theme = other;
                s.app_theme_chosen = true;
            });
            return;
        }
        self.light_dark_back = Some((appearance.app_theme.clone(), dark));
        self.change_settings(cx, |s| {
            s.appearance.app_theme = if want_dark {
                WARM_WINDOW_THEME
            } else {
                WARM_LIGHT_WINDOW_THEME
            }
            .to_string();
            s.app_theme_chosen = true;
        });
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use theme::{height, radius, space, text};
        let item = |section: Section, label: &'static str, which: Icon| {
            let selected = section == self.section;
            div()
                .id(label)
                .relative()
                .flex()
                .items_center()
                .gap(px(space::MD + 2.))
                .h(px(height::ROW + 4.))
                .px(px(space::MD + 2.))
                .rounded(px(radius::LG))
                .border_1()
                .text_size(px(text::MD))
                .cursor_pointer()
                .map(|d| {
                    if selected {
                        d.bg(theme::surface())
                            .border_color(theme::border_subtle())
                            .text_color(theme::text())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(
                                div()
                                    .absolute()
                                    .left(px(-space::XS))
                                    .top(px(space::SM))
                                    .bottom(px(space::SM))
                                    .w(px(3.))
                                    .rounded(px(radius::SM))
                                    .bg(theme::accent()),
                            )
                    } else {
                        d.border_color(gpui::transparent_black())
                            .text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
                    }
                })
                .child(icon(
                    which,
                    px(height::ICON),
                    if selected {
                        theme::accent()
                    } else {
                        theme::text_muted()
                    },
                ))
                .child(truncated(label).flex_1())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.select(section, window, cx)
                }))
        };
        let mut groups = div().flex().flex_col().gap(px(space::XL));
        for (group, items) in NAV {
            let mut list = div().flex().flex_col().gap(px(space::XXS)).child(
                section_label(group)
                    .px(px(space::MD + 2.))
                    .pb(px(space::XS)),
            );
            for &(section, label, which) in items {
                if section != Section::About {
                    list = list.child(item(section, label, which));
                }
            }
            groups = groups.child(list);
        }
        let dark = theme::is_dark();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(220.))
            .h_full()
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::MD + 2.))
                    .px(px(space::XL + 2.))
                    .pt(px(space::XL + 2.))
                    .pb(px(space::XL))
                    .child(app_mark(px(32.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .child(
                                truncated(APP_NAME)
                                    .text_size(px(text::LG))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme::text()),
                            )
                            .child(
                                truncated("Settings")
                                    .text_size(px(text::SM))
                                    .text_color(theme::text_muted()),
                            ),
                    ),
            )
            .child(
                div()
                    .id("settings-nav")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(px(space::MD))
                    .child(groups),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::XS))
                    .px(px(space::LG))
                    .py(px(space::LG))
                    .child(
                        icon_button(
                            "settings-light-dark",
                            if dark { Icon::Sun } else { Icon::Moon },
                            false,
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.toggle_light_dark(dark, cx)
                            }),
                        )
                        .tooltip(tooltip(if dark {
                            "Light window theme"
                        } else {
                            "Dark window theme"
                        })),
                    )
                    .child(
                        icon_button(
                            "settings-about",
                            Icon::Info,
                            self.section == Section::About,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.select(Section::About, window, cx)
                            }),
                        )
                        .tooltip(tooltip("About shellf")),
                    ),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use theme::{space, text};
        // The interface size slider was let go: apply the size it shows.
        if let Some(size) = self.size_preview
            && !cx.has_active_drag()
        {
            self.size_preview = None;
            let services = self.services.clone();
            cx.defer(move |cx| services.set_interface_size(size, cx));
        }
        let content = match self.section {
            Section::Security => self.render_security(cx),
            Section::Sessions => self.render_sessions(cx),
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
            Section::AiAccess => {
                let services = self.services.clone();
                let view = self
                    .ai_view
                    .get_or_insert_with(|| {
                        cx.new(|cx| super::settings_ai::AiAccessView::new(services, window, cx))
                    })
                    .clone();
                div().child(view)
            }
            Section::KnownHosts => self.render_known_hosts(cx),
            Section::Password => self.render_password(),
            Section::Recovery => self.render_recovery(cx),
            Section::Backup => self.render_backup(cx),
            Section::Diagnostics => self.render_diagnostics(cx),
            Section::About => self.render_about(),
        };
        // Decision 154: a page in the window (not a fixed-size dialog), so nothing can run
        // out of it: the content scrolls, paragraphs wrap, long values end in an ellipsis.
        div()
            .id("settings-panel")
            .key_context("Settings")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::close))
            .flex()
            .size_full()
            .bg(theme::bg())
            .text_color(theme::text())
            .text_size(px(text::MD))
            .child(self.render_nav(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_between()
                            .gap(px(space::LG))
                            .px(px(space::XXL))
                            .pt(px(space::XL + 2.))
                            .pb(px(space::LG))
                            .child(
                                heading(section_title(self.section))
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap(),
                            )
                            .child(
                                icon_button(
                                    "settings-close",
                                    Icon::Close,
                                    false,
                                    cx.listener(|_, _: &ClickEvent, _, cx| {
                                        cx.emit(SettingsEvent::Close)
                                    }),
                                )
                                .tooltip(tooltip("Close settings (Esc)")),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-content")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(space::XXL))
                            .pb(px(space::XXXL))
                            .child(div().max_w(px(780.)).min_w(px(0.)).child(content)),
                    ),
            )
    }
}
