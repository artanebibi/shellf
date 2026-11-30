//! Settings → Vault → Backup and restore (spec F9 Backup) and "Export unencrypted" (spec
//! "Data model and storage": behind a warning that needs the master password).
//!
//! The backup is the vault freshly sealed (encrypted) and written atomically. The plain
//! export is written only to the file the user picked, after the password check, and the
//! text is wiped from memory right after.

use std::path::PathBuf;

use gpui::{ClickEvent, Context, Window, div, prelude::*};
use shellf_vault::VaultStore;

use super::super::theme::{self, px};
use super::super::widgets::{ButtonKind, button, divider, paragraph, subheading};
use super::{Outcome, SettingsEvent, SettingsView, outcome_line};

/// Where the save dialogs start: the user's Documents folder, or the profile.
fn start_folder() -> PathBuf {
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    match profile {
        Some(p) if p.join("Documents").is_dir() => p.join("Documents"),
        Some(p) => p,
        None => std::env::temp_dir(),
    }
}

fn today() -> String {
    crate::logic::time::date_stamp(std::time::SystemTime::now())
}

impl SettingsView {
    /// "Back up the vault…": a save dialog, then the vault sealed afresh and written there.
    fn back_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backup_busy {
            return;
        }
        let name = format!("{}-backup-{}.shellfbak", shellf_core::APP_NAME, today());
        let picked = cx.prompt_for_new_path(&start_folder(), Some(&name));
        let slot = self.services.vault.clone();
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.backup_busy = true;
                this.backup_outcome = None;
                cx.notify();
            });
            let written = cx
                .background_spawn(async move {
                    let sealed = slot.with(generation, |v| v.seal())?;
                    Some(sealed.and_then(|sealed| VaultStore::export_backup(&sealed, &path)))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.backup_busy = false;
                this.backup_outcome = match written {
                    None => None, // locked meanwhile
                    Some(Ok(())) => {
                        log::info!("encrypted vault backup written");
                        Some(Outcome {
                            ok: true,
                            text: "Backup saved. It opens with today's master password or \
                                   your recovery key."
                                .into(),
                        })
                    }
                    Some(Err(err)) => {
                        log::warn!("the vault backup could not be written: {err}");
                        Some(Outcome {
                            ok: false,
                            text: format!(
                                "The backup could not be saved: {}",
                                super::super::plain_vault_error(&err)
                            )
                            .into(),
                        })
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// "Export unencrypted": checks the master password, then asks where to save and
    /// writes the plain text there.
    pub(super) fn export_unencrypted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.export_busy
            || self.export_password.read(cx).is_empty()
            || !self.can_check_password()
        {
            return;
        }
        let password = self.export_password.update(cx, |f, cx| f.take_secret(cx));
        self.export_busy = true;
        self.export_outcome = None;
        cx.notify();
        let slot = self.services.vault.clone();
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let check_slot = slot.clone();
            let ok = cx
                .background_spawn(async move {
                    check_slot.with(generation, |v| v.verify_password(&password))
                })
                .await;
            let Some(ok) = ok else {
                return; // locked meanwhile
            };
            let picked = this.update(cx, |this, cx| {
                this.export_busy = false;
                if ok {
                    this.services.record_success(cx);
                    let name = format!("{}-export-{}.json", shellf_core::APP_NAME, today());
                    Some(cx.prompt_for_new_path(&start_folder(), Some(&name)))
                } else {
                    this.services.record_failure(cx);
                    this.export_outcome = Some(Outcome {
                        ok: false,
                        text: "That password is not correct. Try again.".into(),
                    });
                    this.sync_wait(cx);
                    cx.notify();
                    None
                }
            });
            let Ok(Some(picked)) = picked else {
                return;
            };
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let written = cx
                .background_spawn(async move {
                    let text = slot.with(generation, |v| v.export_plaintext())?;
                    Some(match text {
                        Ok(text) => std::fs::write(&path, text.expose().as_bytes())
                            .map_err(|e| e.to_string()),
                        Err(err) => Err(err.to_string()),
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.export_outcome = match written {
                    None => None,
                    Some(Ok(())) => {
                        log::warn!("the vault was exported unencrypted, at the user's request");
                        this.export_asking = false;
                        Some(Outcome {
                            ok: true,
                            text: "Exported. The file holds every password and key in plain \
                                   text: delete it as soon as you are done with it."
                                .into(),
                        })
                    }
                    Some(Err(err)) => {
                        log::warn!("the unencrypted export failed: {err}");
                        Some(Outcome {
                            ok: false,
                            text: format!("The export could not be saved: {err}").into(),
                        })
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_backup(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(subheading("Back up"))
            .child(paragraph(
                "Saves an encrypted copy of your vault. The backup opens with today's master \
                 password or your recovery key, on this PC or another one.",
            ))
            .child(div().flex().child(button(
                "backup-save",
                if self.backup_busy {
                    "Saving\u{2026}"
                } else {
                    "Back up the vault\u{2026}"
                },
                ButtonKind::Primary,
                !self.backup_busy,
                cx.listener(|this, _: &ClickEvent, window, cx| this.back_up(window, cx)),
            )))
            .when_some(self.backup_outcome.clone(), |d, o| d.child(outcome_line(o)))
            .child(divider())
            .child(subheading("Restore"))
            .child(paragraph(
                "Replaces the vault on this PC with a backup. shellf locks first; the current \
                 vault is kept, encrypted, in shellf's data folder.",
            ))
            .child(div().flex().child(button(
                "backup-restore",
                "Restore from a backup\u{2026}",
                ButtonKind::Normal,
                true,
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsEvent::Restore)),
            )))
            .child(divider())
            .child(subheading("Export unencrypted"))
            .child(paragraph(
                "Writes everything in the vault to a plain JSON file, for moving to another \
                 program.",
            ))
            .map(|d| {
                if !self.export_asking {
                    return d.child(div().flex().child(button(
                        "export-start",
                        "Export unencrypted\u{2026}",
                        ButtonKind::Danger,
                        true,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.export_asking = true;
                            this.export_outcome = None;
                            this.export_password.read(cx).focus(window);
                            cx.notify();
                        }),
                    )));
                }
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(theme::space::MD))
                        .p(px(theme::space::LG))
                        .rounded(px(theme::radius::MD))
                        .bg(theme::notice_bg())
                        .child(
                            div()
                                .text_color(theme::warning())
                                .text_size(px(theme::text::MD))
                                .child(
                                    "The file will hold every password, private key and \
                                     machine in plain text. Anyone who gets the file can use \
                                     them. Delete it as soon as you are done.",
                                ),
                        )
                        .child(paragraph("Type your master password to export."))
                        .child(self.export_password.clone())
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap(px(theme::space::MD))
                                .child(button(
                                    "export-cancel",
                                    "Cancel",
                                    ButtonKind::Normal,
                                    !self.export_busy,
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.export_asking = false;
                                        this.export_outcome = None;
                                        this.export_password.update(cx, |f, cx| f.clear(cx));
                                        cx.notify();
                                    }),
                                ))
                                .child(button(
                                    "export-go",
                                    if self.export_busy {
                                        "Checking\u{2026}"
                                    } else {
                                        "Export\u{2026}"
                                    },
                                    ButtonKind::Danger,
                                    !self.export_busy && self.can_check_password(),
                                    cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.export_unencrypted(window, cx)
                                    }),
                                )),
                        ),
                )
                .when_some(self.wait_line(), |d, line| d.child(line))
            })
            .when_some(self.export_outcome.clone(), |d, o| d.child(outcome_line(o)))
    }
}
