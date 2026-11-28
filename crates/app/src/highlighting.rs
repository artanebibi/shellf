//! Keyword highlighting in the running app (spec F12): which sets each tab uses, the user's
//! own sets (read from the vault after unlock, wiped on lock), Ctrl+Shift+H per tab, and
//! the draw-time hook the terminal view calls.
//!
//! The vault is only read and written through `Services::read_vault` / `edit_vault`
//! (background threads). Never log rule text or set names: counts only.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{App, AppContext as _, Task};
use shellf_core::{HighlightChoice, HighlightSet};
use shellf_highlight::Library;
use shellf_term::Frame;

use crate::services::Services;
use crate::sessions::SessionId;

/// Highlighting state on the UI thread.
#[derive(Default)]
pub struct HighlightState {
    /// Built-in and (while unlocked) user sets, and the compiled matchers.
    pub library: Library,
    /// Tabs where Ctrl+Shift+H paused highlighting.
    paused: HashSet<SessionId>,
    /// Plain-words notices waiting for the banner (rule problems, slow rules).
    notices: Vec<String>,
    /// The user's sets were read from the vault since the last unlock. Until then a save
    /// would overwrite them with an empty list, so saving waits.
    loaded: bool,
}

impl HighlightState {
    /// Forgets the user's sets, caches and notices (on lock: they may name machines).
    fn clear(&mut self) {
        self.library.clear_user_sets();
        self.notices.clear();
        self.loaded = false;
    }
}

impl Services {
    /// Paints keyword highlights onto the visible rows of tab `id`'s frame (draw time).
    pub fn highlight_frame(self: &Rc<Self>, id: SessionId, frame: &mut Frame, cx: &mut App) {
        if frame.alt_screen {
            return;
        }
        let settings = {
            let s = self.settings.borrow();
            if !s.highlight.enabled {
                return;
            }
            s.highlight.sets.clone()
        };
        let look = {
            let sessions = self.sessions.borrow();
            let Some(session) = sessions.get(id) else {
                return;
            };
            session
                .target
                .as_ref()
                .map(|t| t.look.highlight.clone())
                .unwrap_or_default()
        };
        let mut state = self.highlight.borrow_mut();
        if state.paused.contains(&id) {
            return;
        }
        let ids = state.library.active_ids(&settings, &look);
        state.library.highlighter(&ids).apply(frame);
        let notices = state.library.take_notices();
        if !notices.is_empty() {
            log::warn!("{} highlight rule notice(s)", notices.len());
            state.notices.extend(notices);
            let services = self.clone();
            cx.defer(move |cx| services.notify_sessions(cx));
        }
    }

    /// Compiles the matchers the open tabs (and new tabs) will need on a background
    /// thread, so the first frame does not wait tens of milliseconds for it.
    pub(crate) fn warm_highlight(self: &Rc<Self>, cx: &mut App) {
        let settings = self.settings.borrow().highlight.sets.clone();
        let mut looks = vec![HighlightChoice::default()];
        for session in self.sessions.borrow().sessions() {
            if let Some(t) = &session.target
                && !looks.contains(&t.look.highlight)
            {
                looks.push(t.look.highlight.clone());
            }
        }
        let (generation, jobs) = {
            let state = self.highlight.borrow();
            let mut jobs: Vec<(Vec<String>, _)> = Vec::new();
            for look in looks {
                let ids = state.library.active_ids(&settings, &look);
                if !jobs.iter().any(|(seen, _)| *seen == ids) {
                    let work = state.library.prepare(&ids);
                    jobs.push((ids, work));
                }
            }
            (state.library.generation(), jobs)
        };
        for (ids, work) in jobs {
            let work = cx.background_spawn(async move { work() });
            let services = self.clone();
            cx.spawn(async move |_| {
                let prepared = work.await;
                services
                    .highlight
                    .borrow_mut()
                    .library
                    .insert(generation, ids, prepared);
            })
            .detach();
        }
    }

    /// Ctrl+Shift+H: pauses or resumes highlighting in one tab. Returns whether it is on.
    pub fn toggle_highlight(&self, id: SessionId) -> bool {
        let mut state = self.highlight.borrow_mut();
        if state.paused.remove(&id) {
            true
        } else {
            state.paused.insert(id);
            false
        }
    }

    /// The next highlighting notice for the banner, if any.
    pub fn take_highlight_notice(&self) -> Option<String> {
        let mut state = self.highlight.borrow_mut();
        if state.notices.is_empty() {
            None
        } else {
            Some(state.notices.remove(0))
        }
    }

    /// The user's sets have been read from the vault since unlock.
    pub fn highlight_ready(&self) -> bool {
        self.highlight.borrow().loaded
    }

    /// The user's own sets, in priority order (copies, for the editor).
    pub fn user_highlight_sets(&self) -> Vec<HighlightSet> {
        self.highlight.borrow().library.user_sets().to_vec()
    }

    /// Every set (user first, then built-in) as `(id, name, built-in)`, for choosers.
    pub fn highlight_set_names(&self) -> Vec<(String, String, bool)> {
        let state = self.highlight.borrow();
        let lib = &state.library;
        lib.sets()
            .map(|s| (s.id.clone(), s.name.clone(), lib.is_builtin(&s.id)))
            .collect()
    }

    /// Reads the user's sets from the vault after unlock.
    pub(crate) fn load_highlight_sets(self: &Rc<Self>, cx: &mut App) {
        let reading = self.read_vault(|data| data.highlight_sets.clone(), cx);
        let services = self.clone();
        cx.spawn(async move |cx| {
            let Some(sets) = reading.await else {
                return;
            };
            log::info!("{} user highlight set(s) loaded", sets.len());
            let _ = cx.update(|cx| {
                if services.is_unlocked() {
                    {
                        let mut state = services.highlight.borrow_mut();
                        state.library.set_user_sets(sets);
                        state.loaded = true;
                    }
                    services.warm_highlight(cx);
                    services.notify_sessions(cx);
                }
            });
        })
        .detach();
    }

    /// Saves the user's sets to the vault and uses them right away.
    pub fn save_highlight_sets(
        self: &Rc<Self>,
        sets: Vec<HighlightSet>,
        cx: &mut App,
    ) -> Task<Result<(), String>> {
        if !self.highlight.borrow().loaded {
            return Task::ready(Err(
                "Your highlight rules are still loading. Try again in a moment.".into(),
            ));
        }
        self.highlight
            .borrow_mut()
            .library
            .set_user_sets(sets.clone());
        self.warm_highlight(cx);
        self.notify_sessions(cx);
        self.edit_vault(move |data| data.highlight_sets = sets, cx)
    }

    /// On lock: the user's sets leave memory.
    pub(crate) fn clear_highlight(&self) {
        self.highlight.borrow_mut().clear();
    }
}
