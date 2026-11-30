//! Macros (spec F8): recording keys typed into a pane, and replaying a macro into one pane
//! or every MultiExec pane on a UI timer (waits never block the UI).
//!
//! Macro names, text and recorded keys are machine data (they can hold a typed password):
//! they live only in the vault and in zeroizing buffers here, and are never logged.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, Task};
use shellf_core::MacroId;
use shellf_core::macros::{MacroStep, Recorder, parse};
use shellf_term::input::{self, BackspaceMode};
use zeroize::Zeroizing;

use crate::logic::macro_keys::{Recorded, replay_key};
use crate::services::Services;
use crate::sessions::SessionId;

/// Recording and replay state; one recording and one replay at a time.
#[derive(Default)]
pub struct MacroState {
    recording: RefCell<Option<(SessionId, Recorder)>>,
    /// The replay that may run: a newer number stops the older one. 0: none runs.
    running: Cell<u64>,
    next_run: Cell<u64>,
}

impl Services {
    /// The pane being recorded, if any.
    pub fn recording_pane(&self) -> Option<SessionId> {
        self.macros.recording.borrow().as_ref().map(|(id, _)| *id)
    }

    /// Starts recording keys typed into `pane`. False if a recording already runs or the
    /// app is locked.
    pub fn start_recording(&self, pane: SessionId, cx: &mut App) -> bool {
        if !self.is_unlocked() || self.recording_pane().is_some() {
            return false;
        }
        *self.macros.recording.borrow_mut() = Some((pane, Recorder::new()));
        log::info!("macro recording started");
        self.notify_sessions(cx);
        true
    }

    /// Stops the recording and saves it in the vault under `name`. Resolves to the new
    /// macro's id, or plain words; `Ok(None)` when nothing was recorded.
    pub fn stop_recording(
        self: &Rc<Self>,
        name: String,
        cx: &mut App,
    ) -> Task<Result<Option<MacroId>, String>> {
        let taken = self.macros.recording.borrow_mut().take();
        self.notify_sessions(cx);
        let Some((_, recorder)) = taken else {
            return Task::ready(Ok(None));
        };
        log::info!("macro recording stopped ({} steps)", recorder.len());
        if recorder.is_empty() {
            return Task::ready(Ok(None));
        }
        let text = Zeroizing::new(recorder.finish());
        let id = MacroId::new();
        let edit = self.edit_vault(
            move |data| {
                data.macros.push(shellf_core::Macro {
                    id,
                    name,
                    text: text.to_string(),
                });
            },
            cx,
        );
        cx.spawn(async move |_| edit.await.map(|()| Some(id)))
    }

    /// Drops a recording without saving it (on lock). The buffer is wiped.
    pub fn cancel_recording(&self) {
        if self.macros.recording.borrow_mut().take().is_some() {
            log::info!("macro recording dropped (locked)");
        }
    }

    /// Typed input sent to `pane`: kept when `pane` is being recorded.
    pub fn record_input(&self, pane: SessionId, input: Recorded) {
        let mut recording = self.macros.recording.borrow_mut();
        if let Some((id, recorder)) = recording.as_mut()
            && *id == pane
        {
            match input {
                Recorded::Char(c) => recorder.text(c.encode_utf8(&mut [0; 4]), Instant::now()),
                Recorded::Key(k) => recorder.key(k, Instant::now()),
            }
        }
    }

    /// Typed or pasted text sent to `pane`: kept when `pane` is being recorded.
    pub fn record_text(&self, pane: SessionId, text: &str) {
        let mut recording = self.macros.recording.borrow_mut();
        if let Some((id, recorder)) = recording.as_mut()
            && *id == pane
        {
            recorder.text(text, Instant::now());
        }
    }

    /// A macro is being replayed.
    pub fn macro_running(&self) -> bool {
        self.macros.running.get() != 0
    }

    /// Stops a running replay (Esc, the Stop control, lock).
    pub fn stop_macro(&self, cx: &mut App) {
        if self.macros.running.replace(0) != 0 {
            log::info!("macro stopped");
            self.notify_sessions(cx);
        }
    }

    /// Replays macro text into `targets` (the focused pane, or the MultiExec panes).
    /// Err: the text does not parse (plain words with the position).
    pub fn run_macro_text(
        self: &Rc<Self>,
        text: &str,
        targets: Vec<SessionId>,
        cx: &mut App,
    ) -> Result<(), String> {
        let steps = Zeroizing::new(parse(text).map_err(|e| e.to_string())?);
        if targets.is_empty() {
            return Err("There is no pane to run the macro in.".to_string());
        }
        if !self.is_unlocked() {
            return Err("shellf is locked.".to_string());
        }
        self.run_steps(steps, targets, cx);
        Ok(())
    }

    /// Replays saved macro `id` into `targets`, read from the vault off the UI thread. A
    /// macro that no longer exists or does not parse is skipped quietly (start macros).
    pub fn run_saved_macro(self: &Rc<Self>, id: MacroId, targets: Vec<SessionId>, cx: &mut App) {
        let read = self.read_vault(
            move |data| {
                data.macros
                    .iter()
                    .find(|m| m.id == id)
                    .map(|m| Zeroizing::new(m.text.clone()))
            },
            cx,
        );
        let services = self.clone();
        cx.spawn(async move |cx| {
            let Some(Some(text)) = read.await else {
                log::info!("a start macro was skipped (not found or locked)");
                return;
            };
            let _ = cx.update(|cx| {
                if let Err(_e) = services.run_macro_text(&text, targets, cx) {
                    log::info!("a start macro was skipped (it does not parse)");
                }
            });
        })
        .detach();
    }

    fn run_steps(
        self: &Rc<Self>,
        steps: Zeroizing<Vec<MacroStep>>,
        targets: Vec<SessionId>,
        cx: &mut App,
    ) {
        let run = self.macros.next_run.get() + 1;
        self.macros.next_run.set(run);
        self.macros.running.set(run);
        log::info!(
            "macro started ({} steps, {} panes)",
            steps.len(),
            targets.len()
        );
        self.notify_sessions(cx);
        let services = self.clone();
        cx.spawn(async move |cx| {
            for step in steps.iter() {
                if services.macros.running.get() != run {
                    return;
                }
                if let MacroStep::Wait(ms) = step {
                    cx.background_executor()
                        .timer(Duration::from_millis(u64::from(*ms)))
                        .await;
                    continue;
                }
                let sent = cx.update(|_| {
                    if services.macros.running.get() != run {
                        return 0;
                    }
                    let default_ctrl_h = services.settings.borrow().terminal.backspace_sends_ctrl_h;
                    services
                        .sessions
                        .borrow()
                        .send_to(&targets, |s| encode_step(step, s, default_ctrl_h))
                });
                // Every pane closed, disconnected or the app locked: stop.
                if !matches!(sent, Ok(n) if n > 0) {
                    break;
                }
            }
            let _ = cx.update(|cx| {
                if services.macros.running.get() == run {
                    services.macros.running.set(0);
                    log::info!("macro finished");
                    services.notify_sessions(cx);
                }
            });
        })
        .detach();
    }
}

/// The bytes one step sends to one pane: text as typed, keys in the pane's own modes
/// (cursor keys) and Backspace setting.
fn encode_step(
    step: &MacroStep,
    session: &crate::sessions::Session,
    default_ctrl_h: bool,
) -> Option<Vec<u8>> {
    match step {
        MacroStep::Text(text) => Some(text.as_bytes().to_vec()),
        MacroStep::Key(key) => {
            let (key, mods) = replay_key(*key);
            let ctrl_h = session
                .target
                .as_ref()
                .and_then(|t| t.keys.backspace_ctrl_h)
                .unwrap_or(default_ctrl_h);
            let backspace = if ctrl_h {
                BackspaceMode::CtrlH
            } else {
                BackspaceMode::Delete
            };
            input::encode_key(
                crate::ui::terminal_view::to_key(key),
                crate::ui::terminal_view::to_mods(mods),
                &session.terminal.modes(),
                backspace,
            )
        }
        MacroStep::Wait(_) => None,
    }
}
