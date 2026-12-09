//! Settings → AI access (decision 195): the switch, which machines a local AI agent may
//! use, the only commands it may run, whether each run is approved first, the setup line
//! for Claude Code and the audit log.
//!
//! Everything here comes from the vault (machine data): the view keeps a copy only while
//! it is open and wipes it when Settings moves to another section or locks.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::{
    ClickEvent, ClipboardItem, Context, Entity, SharedString, Subscription, Window, div, prelude::*,
};
use shellf_core::{AiCommand, AiCommandId, AiLogEntry, SessionId};
use zeroize::{Zeroize, Zeroizing};

use super::text_field::TextField;
use super::theme::{self, px};
use super::widgets::{
    ButtonKind, button, checkbox, divider, error_text, paragraph, section_label, subheading,
    switch_row, tooltip,
};
use crate::ai_access::{AiAccessService, setup_command};
use crate::logic::tree::TreeData;
use crate::services::Services;

/// The log shows this many runs, newest first.
const LOG_SHOWN: usize = 60;

struct Loaded {
    /// Every saved session: id, name, folder path.
    sessions: Vec<(SessionId, String, String)>,
    picked: HashSet<SessionId>,
    commands: Vec<AiCommand>,
    ask_for_allowed: bool,
    allow_other: bool,
    token: Zeroizing<String>,
    log: Vec<AiLogEntry>,
}

impl Drop for Loaded {
    fn drop(&mut self) {
        for (_, name, folder) in &mut self.sessions {
            name.zeroize();
            folder.zeroize();
        }
        for c in &mut self.commands {
            c.zeroize();
        }
        for e in &mut self.log {
            e.zeroize();
        }
    }
}

/// The command being added or edited.
struct Editing {
    id: Option<AiCommandId>,
    name: Entity<TextField>,
    description: Entity<TextField>,
    template: Entity<TextField>,
    error: Option<SharedString>,
}

pub struct AiAccessView {
    services: Rc<Services>,
    loaded: Option<Loaded>,
    filter: Entity<TextField>,
    editing: Option<Editing>,
    show_token: bool,
    note: Option<SharedString>,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl AiAccessView {
    pub fn new(services: Rc<Services>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| TextField::new(cx, "Filter machines", false, 1));
        let subscriptions = vec![
            cx.observe(&services.ai.changed, |_, _, cx| cx.notify()),
            cx.observe(&services.vault_changed, |this, _, cx| {
                if this.services.is_unlocked() {
                    this.load(cx);
                } else {
                    this.wipe(cx);
                }
            }),
            cx.observe(&filter, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            services,
            loaded: None,
            filter,
            editing: None,
            show_token: false,
            note: None,
            error: None,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    /// Forgets every copied machine name, command and log line.
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        self.loaded = None;
        self.editing = None;
        self.show_token = false;
        self.filter.update(cx, |f, cx| f.clear(cx));
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let read = self.services.read_vault(
            |data| {
                let tree = TreeData::from_vault(data);
                let mut sessions: Vec<(SessionId, String, String)> = data
                    .sessions
                    .iter()
                    .map(|s| {
                        (
                            s.id,
                            s.name.clone(),
                            s.folder.map(|f| tree.folder_path(f)).unwrap_or_default(),
                        )
                    })
                    .collect();
                sessions.sort_by(|a, b| {
                    (a.2.to_lowercase(), a.1.to_lowercase())
                        .cmp(&(b.2.to_lowercase(), b.1.to_lowercase()))
                });
                Loaded {
                    sessions,
                    picked: data.ai_access.machines.iter().copied().collect(),
                    commands: data.ai_access.commands.clone(),
                    ask_for_allowed: data.ai_access.ask_for_allowed,
                    allow_other: data.ai_access.allow_other,
                    token: Zeroizing::new(data.ai_access.token.expose().clone()),
                    log: data.ai_access.log.clone(),
                }
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let Some(loaded) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.loaded = Some(loaded);
                cx.notify();
            });
        })
        .detach();
    }

    /// Changes the vault's AI access settings, then reloads.
    fn edit(
        &mut self,
        change: impl FnOnce(&mut shellf_core::AiAccess) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = self
            .services
            .edit_vault(move |data| change(&mut data.ai_access), cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.error = result.err().map(Into::into);
                this.load(cx);
            });
        })
        .detach();
    }

    fn toggle_machine(&mut self, id: SessionId, cx: &mut Context<Self>) {
        self.edit(
            move |a| {
                if let Some(at) = a.machines.iter().position(|m| *m == id) {
                    a.machines.remove(at);
                } else {
                    a.machines.push(id);
                }
            },
            cx,
        );
    }

    fn start_edit(&mut self, command: Option<&AiCommand>, cx: &mut Context<Self>) {
        let field = |cx: &mut Context<Self>, placeholder: &str, text: &str, index| {
            let placeholder = placeholder.to_owned();
            let text = text.to_owned();
            cx.new(|cx| {
                let mut f = TextField::new(cx, placeholder, false, index);
                f.set_text(&text, cx);
                f
            })
        };
        let (name, description, template) = command.map_or(("", "", ""), |c| {
            (c.name.as_str(), c.description.as_str(), c.template.as_str())
        });
        self.editing = Some(Editing {
            id: command.map(|c| c.id),
            name: field(cx, "Name, such as Service status", name, 10),
            description: field(cx, "What it shows (the AI reads this)", description, 11),
            template: field(cx, "systemctl status {service} --no-pager", template, 12),
            error: None,
        });
        cx.notify();
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.editing else {
            return;
        };
        let name = editing.name.read(cx).text().trim().to_owned();
        let description = editing.description.read(cx).text().trim().to_owned();
        let template = editing.template.read(cx).text().trim().to_owned();
        if name.is_empty() {
            editing.error = Some("Give the command a name.".into());
            cx.notify();
            return;
        }
        if let Err(e) = shellf_mcp::template::parse(&template) {
            editing.error = Some(format!("The command line: {e}").into());
            cx.notify();
            return;
        }
        let id = editing.id;
        self.editing = None;
        self.edit(
            move |a| match id.and_then(|id| a.commands.iter_mut().find(|c| c.id == id)) {
                Some(c) => {
                    c.name = name;
                    c.description = description;
                    c.template = template;
                }
                None => a
                    .commands
                    .push(AiCommand::new(&name, &description, &template)),
            },
            cx,
        );
    }

    fn copy_setup(&mut self, cx: &mut Context<Self>) {
        let Some(loaded) = &self.loaded else {
            return;
        };
        if loaded.token.is_empty() {
            self.note = Some("Switch AI access on once first: that makes the key.".into());
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(setup_command(&loaded.token)));
            self.note = Some(
                "Copied. Paste it into a terminal where Claude Code is installed, then start \
                 Claude Code."
                    .into(),
            );
        }
        cx.notify();
    }

    fn render_switch(&self, cx: &mut Context<Self>) -> gpui::Div {
        let on = self.services.ai.is_enabled();
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .child(switch_row(
                "ai-switch",
                on,
                "Let a local AI agent run the commands below",
                "Off after every start and every lock. While it is on, Claude Code on this PC \
                 (which starts shellf in its MCP mode) can list the machines and commands below and \
                 ask to run them.",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    let services = this.services.clone();
                    if services.ai.is_enabled() {
                        services.ai.switch_off(cx);
                    } else {
                        AiAccessService::switch_on(&services, cx);
                    }
                    // The first switch-on makes the key: show it.
                    this.load(cx);
                }),
            ))
            .when_some(self.services.ai.error(), |d, e| d.child(error_text(e)))
            .child(
                div()
                    .p(px(theme::space::LG))
                    .rounded(px(theme::radius::MD))
                    .bg(theme::notice_bg())
                    .flex()
                    .flex_col()
                    .gap(px(theme::space::SM))
                    .child(paragraph(
                        "What a command prints goes to the AI service (for Claude Code: \
                         Anthropic's servers) as part of the conversation. Allow only commands \
                         whose output you are fine to share.",
                    ))
                    .child(paragraph(
                        "Output can also contain text that tries to steer the AI. The \
                         allow-list below and approving each run keep that harmless.",
                    )),
            )
    }

    fn render_machines(&self, loaded: &Loaded, cx: &mut Context<Self>) -> gpui::Div {
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let mut list = div().flex().flex_col().gap(px(2.));
        let mut shown = 0;
        for (id, name, folder) in &loaded.sessions {
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !folder.to_lowercase().contains(&query)
            {
                continue;
            }
            shown += 1;
            let id = *id;
            let label = if folder.is_empty() {
                name.clone()
            } else {
                format!("{name}  \u{b7}  {folder}")
            };
            list = list.child(checkbox(
                SharedString::from(format!("ai-machine-{id}")),
                loaded.picked.contains(&id),
                label,
                cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_machine(id, cx)),
            ));
        }
        if shown == 0 {
            list = list.child(paragraph(if loaded.sessions.is_empty() {
                "No saved sessions yet."
            } else {
                "No machine matches the filter."
            }));
        }
        let all: Vec<SessionId> = loaded.sessions.iter().map(|s| s.0).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .child(subheading(format!(
                "Machines ({} of {} picked)",
                loaded.picked.len(),
                loaded.sessions.len()
            )))
            .child(paragraph(
                "The AI can only see and use the machines ticked here. It sees their names and \
                 folders, never hosts, users or passwords.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(theme::space::MD))
                    .child(div().w(px(260.)).child(self.filter.clone()))
                    .child(button(
                        "ai-none",
                        "Untick all",
                        ButtonKind::Ghost,
                        !loaded.picked.is_empty(),
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.edit(|a| a.machines.clear(), cx)
                        }),
                    ))
                    .child(button(
                        "ai-all",
                        "Tick all",
                        ButtonKind::Ghost,
                        loaded.picked.len() < loaded.sessions.len(),
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let all = all.clone();
                            this.edit(move |a| a.machines = all, cx)
                        }),
                    )),
            )
            .child(
                div()
                    .id("ai-machines")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .child(list),
            )
    }

    fn render_commands(&self, loaded: &Loaded, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().flex().flex_col().gap(px(theme::space::SM));
        for c in &loaded.commands {
            let id = c.id;
            let parsed = shellf_mcp::template::parse(&c.template);
            // What the AI fills in: each {placeholder} and what it accepts.
            let fills = parsed
                .as_ref()
                .ok()
                .filter(|p| !p.is_empty())
                .map(|params| {
                    let parts: Vec<String> = params
                        .iter()
                        .map(|p| format!("{{{}}}: {}", p.name, p.kind.describe()))
                        .collect();
                    format!("Claude fills in {}", parts.join("; "))
                });
            let problem = parsed.err();
            let command = c.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::space::MD))
                    .p(px(theme::space::MD))
                    .rounded(px(theme::radius::MD))
                    .border_1()
                    .border_color(if problem.is_some() {
                        theme::error()
                    } else {
                        theme::border()
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(SharedString::from(c.name.clone())),
                            )
                            .when(!c.description.is_empty(), |d| {
                                d.child(paragraph(c.description.clone()))
                            })
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .px(px(theme::space::SM))
                                    .py(px(2.))
                                    .rounded(px(theme::radius::SM))
                                    .bg(theme::field_bg())
                                    .font_family(super::terminal_font::FAMILY)
                                    .text_size(px(theme::text::SM))
                                    .child(SharedString::from(c.template.clone())),
                            )
                            .when_some(fills, |d, fills| {
                                d.child(
                                    div()
                                        .min_w(px(0.))
                                        .text_size(px(theme::text::SM))
                                        .text_color(theme::text_muted())
                                        .child(SharedString::from(fills)),
                                )
                            })
                            .when_some(problem, |d, p| {
                                d.child(error_text(format!("Not offered to the AI: {p}")))
                            }),
                    )
                    .child(button(
                        SharedString::from(format!("ai-edit-{id}")),
                        "Edit",
                        ButtonKind::Ghost,
                        true,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.start_edit(Some(&command), cx)
                        }),
                    ))
                    .child(button(
                        SharedString::from(format!("ai-delete-{id}")),
                        "Remove",
                        ButtonKind::Danger,
                        true,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.edit(move |a| a.commands.retain(|c| c.id != id), cx)
                        }),
                    )),
            );
        }
        if loaded.commands.is_empty() {
            list = list.child(paragraph(
                "No commands yet: the AI can run nothing. Add your own, or start with the \
                 read-only examples.",
            ));
        }
        let editor = self.editing.as_ref().map(|e| {
            div()
                .flex()
                .flex_col()
                .gap(px(theme::space::SM))
                .p(px(theme::space::LG))
                .rounded(px(theme::radius::MD))
                .bg(theme::surface())
                .border_1()
                .border_color(theme::accent())
                .child(section_label(if e.id.is_some() {
                    "Edit command"
                } else {
                    "New command"
                }))
                .child(e.name.clone())
                .child(e.description.clone())
                .child(e.template.clone())
                .child(paragraph(
                    "Parts the AI fills in go in braces: {service} is one word, \
                     {lines:number} a number, {path:path} a path without .., {text:text} free \
                     text, {mode:start|stop} one of a list. Every value is checked and quoted, \
                     so it can never add a second command.",
                ))
                .when_some(e.error.clone(), |d, err| d.child(error_text(err)))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(px(theme::space::MD))
                        .child(button(
                            "ai-edit-cancel",
                            "Cancel",
                            ButtonKind::Normal,
                            true,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.editing = None;
                                cx.notify();
                            }),
                        ))
                        .child(button(
                            "ai-edit-save",
                            "Save",
                            ButtonKind::Primary,
                            true,
                            cx.listener(|this, _: &ClickEvent, _, cx| this.save_edit(cx)),
                        )),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .child(subheading(format!(
                "Allowed commands ({})",
                loaded.commands.len()
            )))
            .child(paragraph(
                "These run on any picked machine without asking (unless you switch that on \
                 above), as the session's user, with a one-minute limit. Words in braces, like \
                 {service}, are filled in by Claude for each run: it reads what each one \
                 accepts, and shellf checks and quotes the value, so it can never turn into a \
                 second command.",
            ))
            .child(list)
            .children(editor)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(theme::space::MD))
                    .child(button(
                        "ai-add",
                        "Add command",
                        ButtonKind::Normal,
                        self.editing.is_none(),
                        cx.listener(|this, _: &ClickEvent, _, cx| this.start_edit(None, cx)),
                    ))
                    .child(
                        button(
                            "ai-examples",
                            "Add read-only examples",
                            ButtonKind::Ghost,
                            true,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.edit(
                                    |a| {
                                        for example in AiCommand::examples() {
                                            if !a.commands.iter().any(|c| c.name == example.name) {
                                                a.commands.push(example);
                                            }
                                        }
                                    },
                                    cx,
                                )
                            }),
                        )
                        .tooltip(tooltip(
                            "Uptime, disk space, memory, top processes, service status and \
                             log, list a folder",
                        )),
                    ),
            )
    }

    fn render_setup(&self, loaded: &Loaded, cx: &mut Context<Self>) -> gpui::Div {
        let line = if loaded.token.is_empty() {
            "Switch AI access on once to make the key.".to_owned()
        } else if self.show_token {
            setup_command(&loaded.token)
        } else {
            setup_command("\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}")
        };
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .child(subheading("Connect Claude Code"))
            .child(paragraph(
                "Run this once in a terminal on this PC. It registers shellf as an MCP server \
                 for Claude Code (Claude Code starts shellf.exe mcp, which opens no window), with a key only it and shellf \
                 know. Nothing listens on the network: the two talk through a Windows pipe \
                 that only your account can open.",
            ))
            .child(
                div()
                    .min_w(px(0.))
                    .p(px(theme::space::MD))
                    .rounded(px(theme::radius::MD))
                    .bg(theme::field_bg())
                    .border_1()
                    .border_color(theme::border())
                    .font_family(super::terminal_font::FAMILY)
                    .text_size(px(theme::text::SM))
                    .child(SharedString::from(line)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(theme::space::MD))
                    .child(button(
                        "ai-copy",
                        "Copy setup command",
                        ButtonKind::Primary,
                        !loaded.token.is_empty(),
                        cx.listener(|this, _: &ClickEvent, _, cx| this.copy_setup(cx)),
                    ))
                    .child(button(
                        "ai-show-token",
                        if self.show_token {
                            "Hide key"
                        } else {
                            "Show key"
                        },
                        ButtonKind::Ghost,
                        !loaded.token.is_empty(),
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.show_token = !this.show_token;
                            cx.notify();
                        }),
                    ))
                    .child(
                        button(
                            "ai-new-token",
                            "Make a new key",
                            ButtonKind::Ghost,
                            !loaded.token.is_empty(),
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                AiAccessService::new_token(&this.services, cx);
                                this.note = Some(
                                    "New key made: copy the setup command again and run it.".into(),
                                );
                                this.load(cx);
                            }),
                        )
                        .tooltip(tooltip("The old setup stops working")),
                    ),
            )
            .when_some(self.note.clone(), |d, n| d.child(paragraph(n)))
    }

    fn render_log(&self, loaded: &Loaded, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().flex().flex_col().gap(px(theme::space::SM));
        for e in loaded.log.iter().rev().take(LOG_SHOWN) {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .pb(px(theme::space::SM))
                    .border_b_1()
                    .border_color(theme::border_subtle())
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(theme::space::MD))
                            .text_size(px(theme::text::SM))
                            .child(
                                div()
                                    .text_color(theme::text_muted())
                                    .child(time_text(e.at_unix_ms)),
                            )
                            .child(SharedString::from(e.machine.clone()))
                            .child(
                                div()
                                    .text_color(theme::text_muted())
                                    .child(SharedString::from(e.command.clone())),
                            )
                            .child(
                                div()
                                    .text_color(if e.outcome.starts_with("ran") {
                                        theme::success()
                                    } else {
                                        theme::warning()
                                    })
                                    .child(SharedString::from(e.outcome.clone())),
                            ),
                    )
                    .when(!e.rendered.is_empty(), |d| {
                        d.child(
                            div()
                                .min_w(px(0.))
                                .font_family(super::terminal_font::FAMILY)
                                .text_size(px(theme::text::SM))
                                .child(SharedString::from(e.rendered.clone())),
                        )
                    }),
            );
        }
        if loaded.log.is_empty() {
            list = list.child(paragraph("Nothing asked yet."));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(subheading("What the AI asked"))
                    .child(button(
                        "ai-clear-log",
                        "Clear",
                        ButtonKind::Ghost,
                        !loaded.log.is_empty(),
                        cx.listener(|this, _: &ClickEvent, _, cx| this.edit(|a| a.log.clear(), cx)),
                    )),
            )
            .child(paragraph(
                "Every request, allowed or not, kept in the vault (the last 500).",
            ))
            .child(list)
    }
}

/// "2026-12-07 14:02:07" in local time.
fn time_text(ms: u64) -> SharedString {
    let date = crate::logic::format::date_from_unix_ms(ms);
    let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(ms);
    let (h, m, s, _) = shellf_win::clock::local_time(time).unwrap_or((0, 0, 0, 0));
    SharedString::from(format!("{date} {h:02}:{m:02}:{s:02}"))
}

impl Render for AiAccessView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let switch = self.render_switch(cx);
        let Some(loaded) = self.loaded.take() else {
            return div()
                .flex()
                .flex_col()
                .gap(px(theme::space::LG))
                .child(switch)
                .child(paragraph("Loading\u{2026}"));
        };
        let (ask_for_allowed, allow_other) = (loaded.ask_for_allowed, loaded.allow_other);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(theme::space::LG))
            .child(switch)
            .when_some(self.error.clone(), |d, e| d.child(error_text(e)))
            .child(switch_row(
                "ai-allow-other",
                allow_other,
                "Let the AI propose other commands",
                "A command that is not in your list opens a window in shellf with the exact \
                 command line: Allow once, Allow and add to my commands, or Deny. Nothing runs \
                 without your click; unanswered requests are denied after two minutes.",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.edit(move |a| a.allow_other = !allow_other, cx)
                }),
            ))
            .child(switch_row(
                "ai-ask-allowed",
                ask_for_allowed,
                "Ask me for allowed commands too",
                "Off: the commands in your list run at once, and a card at the bottom right \
                 shows what ran. On: they also wait for Allow or Deny.",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.edit(move |a| a.ask_for_allowed = !ask_for_allowed, cx)
                }),
            ))
            .child(divider())
            .child(self.render_machines(&loaded, cx))
            .child(divider())
            .child(self.render_commands(&loaded, cx))
            .child(divider())
            .child(self.render_setup(&loaded, cx))
            .child(divider())
            .child(self.render_log(&loaded, cx));
        self.loaded = Some(loaded);
        body
    }
}
