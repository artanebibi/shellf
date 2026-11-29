//! Split view (spec F4): which panes each tab holds, how they are split, which pane has
//! focus, and which window each tab lives in (detach). Generic over the pane id so the
//! tests need no SSH sessions.

/// At most four panes per tab (spec "UI layout": one to four panes per tab).
pub const MAX_PANES: usize = 4;

pub type TabId = u64;

/// Which window a tab lives in. The main window is [`MAIN_WINDOW`]; each detached window
/// gets its own key.
pub type WindowKey = u64;
pub const MAIN_WINDOW: WindowKey = 0;

/// How a split divides its space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side (split right, Ctrl+Shift+D).
    Horizontal,
    /// Stacked (split down, Ctrl+Shift+E).
    Vertical,
}

/// Focus moves between panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Which edge of a pane a dragged tab is dropped on (owner feedback item 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn axis(self) -> Axis {
        match self {
            Side::Left | Side::Right => Axis::Horizontal,
            Side::Top | Side::Bottom => Axis::Vertical,
        }
    }

    /// The new part goes first (left or top).
    fn first(self) -> bool {
        matches!(self, Side::Left | Side::Top)
    }
}

/// A tab's own name, set with Rename (memory only). Machine data: redacting `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct TabName(pub String);

impl std::fmt::Debug for TabName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TabName(<redacted>)")
    }
}

/// A pane's place in its tab, as fractions of the tab's area (0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const FULL: Rect = Rect {
        x: 0.,
        y: 0.,
        w: 1.,
        h: 1.,
    };
}

/// The smallest and largest share a divider can give the first side.
pub const RATIO_RANGE: (f32, f32) = (0.1, 0.9);

#[derive(Clone, Debug, PartialEq)]
pub enum Node<T> {
    Pane(T),
    Split {
        axis: Axis,
        /// The first child's share of the space.
        ratio: f32,
        first: Box<Node<T>>,
        second: Box<Node<T>>,
    },
}

impl<T: Copy + Eq> Node<T> {
    fn split_of(axis: Axis, first: Node<T>, second: Node<T>) -> Self {
        Node::Split {
            axis,
            ratio: 0.5,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// The panes in reading order (left to right, top to bottom).
    pub fn panes(&self) -> Vec<T> {
        let mut out = Vec::with_capacity(MAX_PANES);
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<T>) {
        match self {
            Node::Pane(p) => out.push(*p),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    pub fn first_pane(&self) -> T {
        match self {
            Node::Pane(p) => *p,
            Node::Split { first, .. } => first.first_pane(),
        }
    }

    pub fn count(&self) -> usize {
        match self {
            Node::Pane(_) => 1,
            Node::Split { first, second, .. } => first.count() + second.count(),
        }
    }

    pub fn contains(&self, pane: T) -> bool {
        match self {
            Node::Pane(p) => *p == pane,
            Node::Split { first, second, .. } => first.contains(pane) || second.contains(pane),
        }
    }

    /// Replaces pane `at` with a split of `at` and `new`. False if `at` is not here.
    fn split_pane(&mut self, at: T, new: T, axis: Axis) -> bool {
        match self {
            Node::Pane(p) if *p == at => {
                *self = Node::split_of(axis, Node::Pane(at), Node::Pane(new));
                true
            }
            Node::Pane(_) => false,
            Node::Split { first, second, .. } => {
                first.split_pane(at, new, axis) || second.split_pane(at, new, axis)
            }
        }
    }

    /// Replaces pane `at` with a split of `at` and `part`, `part` on `side`.
    fn insert_at(&mut self, at: T, part: &mut Option<Node<T>>, side: Side) -> bool {
        match self {
            Node::Pane(p) if *p == at => {
                let Some(new) = part.take() else {
                    return false;
                };
                let old = Node::Pane(at);
                *self = if side.first() {
                    Node::split_of(side.axis(), new, old)
                } else {
                    Node::split_of(side.axis(), old, new)
                };
                true
            }
            Node::Pane(_) => false,
            Node::Split { first, second, .. } => {
                first.insert_at(at, part, side) || second.insert_at(at, part, side)
            }
        }
    }

    /// Removes `pane`. Returns what is left (`None` if this was that pane) and the first
    /// pane of the node that took the removed pane's place (where focus goes).
    fn remove(self, pane: T) -> (Option<Node<T>>, Option<T>) {
        match self {
            Node::Pane(p) if p == pane => (None, None),
            leaf @ Node::Pane(_) => (Some(leaf), None),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                if first.contains(pane) {
                    match first.remove(pane) {
                        (None, _) => {
                            let next = second.first_pane();
                            (Some(*second), Some(next))
                        }
                        (Some(rest), next) => (
                            Some(Node::Split {
                                axis,
                                ratio,
                                first: Box::new(rest),
                                second,
                            }),
                            next,
                        ),
                    }
                } else if second.contains(pane) {
                    match second.remove(pane) {
                        (None, _) => {
                            let next = first.first_pane();
                            (Some(*first), Some(next))
                        }
                        (Some(rest), next) => (
                            Some(Node::Split {
                                axis,
                                ratio,
                                first,
                                second: Box::new(rest),
                            }),
                            next,
                        ),
                    }
                } else {
                    (
                        Some(Node::Split {
                            axis,
                            ratio,
                            first,
                            second,
                        }),
                        None,
                    )
                }
            }
        }
    }

    /// Each pane's rectangle inside `area`.
    pub fn rects(&self, area: Rect, out: &mut Vec<(T, Rect)>) {
        match self {
            Node::Pane(p) => out.push((*p, area)),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b) = match axis {
                    Axis::Horizontal => {
                        let w = area.w * ratio;
                        (
                            Rect { w, ..area },
                            Rect {
                                x: area.x + w,
                                w: area.w - w,
                                ..area
                            },
                        )
                    }
                    Axis::Vertical => {
                        let h = area.h * ratio;
                        (
                            Rect { h, ..area },
                            Rect {
                                y: area.y + h,
                                h: area.h - h,
                                ..area
                            },
                        )
                    }
                };
                first.rects(a, out);
                second.rects(b, out);
            }
        }
    }

    /// The key of a split, used to find it again when its divider is dragged: the first
    /// pane of its second side. No two splits of a tree share one.
    pub fn split_key(second: &Node<T>) -> T {
        second.first_pane()
    }

    fn set_ratio(&mut self, key: T, value: f32) -> bool {
        match self {
            Node::Pane(_) => false,
            Node::Split {
                ratio,
                first,
                second,
                ..
            } => {
                if second.first_pane() == key {
                    *ratio = value.clamp(RATIO_RANGE.0, RATIO_RANGE.1);
                    true
                } else {
                    first.set_ratio(key, value) || second.set_ratio(key, value)
                }
            }
        }
    }

    /// The preset layouts for up to four panes: one, two side by side, one left and two
    /// stacked right, four tiles. `None` for no panes or more than four.
    pub fn tiled(panes: &[T]) -> Option<Node<T>> {
        let p = |i: usize| Node::Pane(panes[i]);
        Some(match panes.len() {
            1 => p(0),
            2 => Node::split_of(Axis::Horizontal, p(0), p(1)),
            3 => Node::split_of(
                Axis::Horizontal,
                p(0),
                Node::split_of(Axis::Vertical, p(1), p(2)),
            ),
            4 => Node::split_of(
                Axis::Vertical,
                Node::split_of(Axis::Horizontal, p(0), p(1)),
                Node::split_of(Axis::Horizontal, p(2), p(3)),
            ),
            _ => return None,
        })
    }
}

/// One tab: its pane tree, the focused pane and its window.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab<T> {
    pub id: TabId,
    pub root: Node<T>,
    pub focused: T,
    pub window: WindowKey,
    /// Its own name (Rename), shown instead of the session's.
    pub name: Option<TabName>,
    /// Its colour (index into the tab colour list), a thin bar on the tab.
    pub color: Option<usize>,
}

/// Why a split did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitError {
    /// The tab already has [`MAX_PANES`] panes.
    Full,
    /// The pane to split is not in any tab.
    NoSuchPane,
}

/// What removing a pane did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Removed {
    /// The window the pane's tab was in.
    pub window: WindowKey,
    /// The tab had no panes left and is gone.
    pub tab_closed: bool,
}

/// Every tab of every window.
#[derive(Clone, Debug)]
pub struct Layout<T> {
    tabs: Vec<Tab<T>>,
    /// The active tab of each window that has tabs.
    active: Vec<(WindowKey, TabId)>,
    next_tab: TabId,
}

impl<T: Copy + Eq> Default for Layout<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy + Eq> Layout<T> {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: Vec::new(),
            next_tab: 1,
        }
    }

    #[cfg(test)]
    pub fn tabs(&self) -> &[Tab<T>] {
        &self.tabs
    }

    pub fn tabs_in(&self, window: WindowKey) -> impl Iterator<Item = &Tab<T>> {
        self.tabs.iter().filter(move |t| t.window == window)
    }

    pub fn tab(&self, id: TabId) -> Option<&Tab<T>> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab<T>> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn tab_of(&self, pane: T) -> Option<&Tab<T>> {
        self.tabs.iter().find(|t| t.root.contains(pane))
    }

    pub fn active_tab(&self, window: WindowKey) -> Option<&Tab<T>> {
        let id = self.active.iter().find(|(w, _)| *w == window)?.1;
        self.tab(id)
    }

    /// The focused pane of the window's active tab.
    pub fn focused(&self, window: WindowKey) -> Option<T> {
        self.active_tab(window).map(|t| t.focused)
    }

    /// True if `pane` is the focused pane of a window's active tab (it is on screen).
    pub fn is_visible(&self, pane: T) -> bool {
        self.tab_of(pane)
            .is_some_and(|t| self.active_tab(t.window).is_some_and(|a| a.id == t.id))
    }

    fn set_active(&mut self, window: WindowKey, tab: Option<TabId>) {
        self.active.retain(|(w, _)| *w != window);
        if let Some(tab) = tab {
            self.active.push((window, tab));
        }
    }

    /// Opens `pane` as a new tab in `window`; it becomes that window's active tab.
    pub fn open_tab(&mut self, pane: T, window: WindowKey) -> TabId {
        self.open_tab_with(Node::Pane(pane), pane, window)
    }

    fn open_tab_with(&mut self, root: Node<T>, focused: T, window: WindowKey) -> TabId {
        let id = self.next_tab;
        self.next_tab += 1;
        self.tabs.push(Tab {
            id,
            root,
            focused,
            window,
            name: None,
            color: None,
        });
        self.set_active(window, Some(id));
        id
    }

    /// Opens `panes` as tiled tabs of up to four panes each (spec F1 "open a folder as
    /// tiled panes"). The first new tab becomes active.
    pub fn open_tiled(&mut self, panes: &[T], window: WindowKey) -> Vec<TabId> {
        let mut ids = Vec::new();
        for chunk in panes.chunks(MAX_PANES) {
            if let Some(root) = Node::tiled(chunk) {
                ids.push(self.open_tab_with(root, chunk[0], window));
            }
        }
        if let Some(&first) = ids.first() {
            self.set_active(window, Some(first));
        }
        ids
    }

    /// Splits pane `at` and puts `new` beside it (Horizontal) or below it (Vertical).
    /// The new pane gets focus.
    pub fn split(&mut self, at: T, new: T, axis: Axis) -> Result<(), SplitError> {
        let tab = self
            .tabs
            .iter_mut()
            .find(|t| t.root.contains(at))
            .ok_or(SplitError::NoSuchPane)?;
        if tab.root.count() >= MAX_PANES {
            return Err(SplitError::Full);
        }
        tab.root.split_pane(at, new, axis);
        tab.focused = new;
        let (window, id) = (tab.window, tab.id);
        self.set_active(window, Some(id));
        Ok(())
    }

    /// Room for one more pane in the tab of `pane`.
    pub fn can_split(&self, pane: T) -> bool {
        self.tab_of(pane)
            .is_some_and(|t| t.root.count() < MAX_PANES)
    }

    /// Gives `pane` focus and makes its tab active in its window.
    pub fn focus(&mut self, pane: T) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.root.contains(pane)) else {
            return false;
        };
        tab.focused = pane;
        let (window, id) = (tab.window, tab.id);
        self.set_active(window, Some(id));
        true
    }

    /// Makes tab `id` active in its window.
    pub fn activate_tab(&mut self, id: TabId) -> bool {
        let Some(window) = self.tab(id).map(|t| t.window) else {
            return false;
        };
        self.set_active(window, Some(id));
        true
    }

    /// The active tab of `window` is leaving (closed or moved): pick its neighbour among
    /// the window's tabs, before `tab` is taken out.
    fn active_after_leaving(&self, window: WindowKey, tab: TabId) -> Option<TabId> {
        let ids: Vec<TabId> = self.tabs_in(window).map(|t| t.id).collect();
        let closed = ids.iter().position(|&i| i == tab)?;
        let active = self
            .active_tab(window)
            .and_then(|a| ids.iter().position(|&i| i == a.id))
            .unwrap_or(closed);
        let next = super::tabs::active_after_close(active, closed, ids.len())?;
        let rest: Vec<TabId> = ids.into_iter().filter(|&i| i != tab).collect();
        rest.get(next).copied()
    }

    /// Removes `pane` from its tab; a tab with no panes left closes.
    pub fn remove(&mut self, pane: T) -> Option<Removed> {
        let index = self.tabs.iter().position(|t| t.root.contains(pane))?;
        let window = self.tabs[index].window;
        let id = self.tabs[index].id;
        if self.tabs[index].root.count() == 1 {
            let next = self.active_after_leaving(window, id);
            self.tabs.remove(index);
            self.set_active(window, next);
            return Some(Removed {
                window,
                tab_closed: true,
            });
        }
        let tab = &mut self.tabs[index];
        let root = std::mem::replace(&mut tab.root, Node::Pane(pane));
        let (rest, next) = root.remove(pane);
        if let Some(rest) = rest {
            if tab.focused == pane {
                tab.focused = next.unwrap_or_else(|| rest.first_pane());
            }
            tab.root = rest;
        }
        Some(Removed {
            window,
            tab_closed: false,
        })
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab among the tabs of `window`.
    pub fn cycle(&mut self, window: WindowKey, forward: bool) {
        let ids: Vec<TabId> = self.tabs_in(window).map(|t| t.id).collect();
        let Some(current) = self
            .active_tab(window)
            .and_then(|a| ids.iter().position(|&i| i == a.id))
        else {
            return;
        };
        let next = super::stress::cycle_index(current, ids.len(), forward);
        self.set_active(window, Some(ids[next]));
    }

    /// The pane next to the focused one in `direction`, in the active tab of `window`;
    /// focus moves there. `None` if there is no pane that way.
    pub fn focus_towards(&mut self, window: WindowKey, direction: Direction) -> Option<T> {
        let tab = self.active_tab(window)?;
        let mut rects = Vec::with_capacity(MAX_PANES);
        tab.root.rects(Rect::FULL, &mut rects);
        let target = neighbour(&rects, tab.focused, direction)?;
        let id = tab.id;
        if let Some(tab) = self.tab_mut(id) {
            tab.focused = target;
        }
        Some(target)
    }

    /// Sets the ratio of the split found by `key` (see [`Node::split_key`]).
    pub fn set_ratio(&mut self, tab: TabId, key: T, ratio: f32) -> bool {
        if !ratio.is_finite() {
            return false;
        }
        self.tab_mut(tab)
            .is_some_and(|t| t.root.set_ratio(key, ratio))
    }

    /// Moves tab `id` to `window` (detach, or back to the main window); it becomes that
    /// window's active tab.
    pub fn move_tab(&mut self, id: TabId, window: WindowKey) -> bool {
        let Some(from) = self.tab(id).map(|t| t.window) else {
            return false;
        };
        if from == window {
            return true;
        }
        if self.active_tab(from).is_some_and(|a| a.id == id) {
            let next = self.active_after_leaving(from, id);
            self.set_active(from, next);
        }
        if let Some(tab) = self.tab_mut(id) {
            tab.window = window;
        }
        self.set_active(window, Some(id));
        true
    }

    /// Gives tab `id` its own name; an empty or blank name clears it.
    pub fn rename_tab(&mut self, id: TabId, name: Option<String>) -> bool {
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        tab.name = name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .map(TabName);
        true
    }

    /// Sets (or clears) the colour of tab `id`.
    pub fn set_tab_color(&mut self, id: TabId, color: Option<usize>) -> bool {
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        tab.color = color;
        true
    }

    /// Drag to reorder: tab `id` takes the place of tab `to` in the same window (moving
    /// right it lands after `to`, moving left before it).
    pub fn reorder_tab(&mut self, id: TabId, to: TabId) -> bool {
        if id == to {
            return false;
        }
        let (Some(from), Some(target)) = (
            self.tabs.iter().position(|t| t.id == id),
            self.tabs.iter().position(|t| t.id == to),
        ) else {
            return false;
        };
        if self.tabs[from].window != self.tabs[target].window {
            return false;
        }
        let tab = self.tabs.remove(from);
        // After the removal, `target` is the index of `to` when moving left and one past
        // it when moving right: both are where the tab goes.
        self.tabs.insert(target, tab);
        true
    }

    /// Drag a tab onto a pane's edge: every pane of tab `id` moves into the tab holding
    /// `at`, on `side` of it, and tab `id` closes. Fails when the result would pass
    /// [`MAX_PANES`] or `at` is in tab `id` itself.
    pub fn merge_tab(&mut self, id: TabId, at: T, side: Side) -> Result<(), SplitError> {
        let source = self.tab(id).ok_or(SplitError::NoSuchPane)?;
        let target = self.tab_of(at).ok_or(SplitError::NoSuchPane)?;
        if source.id == target.id {
            return Err(SplitError::NoSuchPane);
        }
        if source.root.count() + target.root.count() > MAX_PANES {
            return Err(SplitError::Full);
        }
        let (source_window, focused, target_id) = (source.window, source.focused, target.id);
        if self.active_tab(source_window).is_some_and(|a| a.id == id) {
            let next = self.active_after_leaving(source_window, id);
            self.set_active(source_window, next);
        }
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return Err(SplitError::NoSuchPane);
        };
        let mut part = Some(self.tabs.remove(index).root);
        let Some(tab) = self.tab_mut(target_id) else {
            return Err(SplitError::NoSuchPane);
        };
        tab.root.insert_at(at, &mut part, side);
        tab.focused = focused;
        let window = tab.window;
        self.set_active(window, Some(target_id));
        Ok(())
    }

    /// Every tab of `window` goes back to the main window (its window closed, or the app
    /// locked). The main window's active tab stays.
    pub fn return_to_main(&mut self, window: WindowKey) {
        if window == MAIN_WINDOW {
            return;
        }
        let mut first = None;
        for tab in self.tabs.iter_mut().filter(|t| t.window == window) {
            tab.window = MAIN_WINDOW;
            first.get_or_insert(tab.id);
        }
        self.set_active(window, None);
        if self.active_tab(MAIN_WINDOW).is_none() {
            self.set_active(MAIN_WINDOW, first);
        }
    }

    /// Every window other than the main one that holds a tab.
    #[cfg(test)]
    pub fn other_windows(&self) -> Vec<WindowKey> {
        let mut out: Vec<WindowKey> = Vec::new();
        for tab in &self.tabs {
            if tab.window != MAIN_WINDOW && !out.contains(&tab.window) {
                out.push(tab.window);
            }
        }
        out
    }
}

/// The pane next to `from` in `direction`: the closest one whose edge touches that side
/// and that overlaps it across; ties go to the top or left one.
pub fn neighbour<T: Copy + Eq>(rects: &[(T, Rect)], from: T, direction: Direction) -> Option<T> {
    const EPS: f32 = 1e-4;
    let (_, c) = *rects.iter().find(|(p, _)| *p == from)?;
    let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| (a1.min(b1) - a0.max(b0)).max(0.);
    rects
        .iter()
        .filter(|(p, _)| *p != from)
        .filter_map(|&(p, r)| {
            let (gap, across, order) = match direction {
                Direction::Left => (
                    c.x - (r.x + r.w),
                    overlap(c.y, c.y + c.h, r.y, r.y + r.h),
                    r.y,
                ),
                Direction::Right => (
                    (r.x) - (c.x + c.w),
                    overlap(c.y, c.y + c.h, r.y, r.y + r.h),
                    r.y,
                ),
                Direction::Up => (
                    c.y - (r.y + r.h),
                    overlap(c.x, c.x + c.w, r.x, r.x + r.w),
                    r.x,
                ),
                Direction::Down => (
                    r.y - (c.y + c.h),
                    overlap(c.x, c.x + c.w, r.x, r.x + r.w),
                    r.x,
                ),
            };
            (gap > -EPS && across > EPS).then_some((p, gap, order))
        })
        .min_by(|a, b| {
            a.1.partial_cmp(&b.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
        })
        .map(|(p, _, _)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_with(panes: &[u32]) -> Layout<u32> {
        let mut l = Layout::new();
        l.open_tab(panes[0], MAIN_WINDOW);
        for pair in panes.windows(2) {
            l.split(pair[0], pair[1], Axis::Horizontal).unwrap();
        }
        l
    }

    #[test]
    fn split_up_to_four_and_focus_new() {
        let mut l = layout_with(&[1]);
        l.split(1, 2, Axis::Horizontal).unwrap();
        assert_eq!(l.focused(MAIN_WINDOW), Some(2));
        l.split(2, 3, Axis::Vertical).unwrap();
        l.split(1, 4, Axis::Vertical).unwrap();
        assert_eq!(l.split(1, 5, Axis::Vertical), Err(SplitError::Full));
        assert!(!l.can_split(3));
        assert_eq!(l.split(9, 5, Axis::Vertical), Err(SplitError::NoSuchPane));
        let tab = l.active_tab(MAIN_WINDOW).unwrap();
        assert_eq!(tab.root.panes(), vec![1, 4, 2, 3]);
        assert_eq!(l.tabs().len(), 1);
    }

    #[test]
    fn closing_panes_moves_focus_to_the_sibling() {
        let mut l = layout_with(&[1]);
        l.split(1, 2, Axis::Horizontal).unwrap();
        l.split(2, 3, Axis::Vertical).unwrap();
        // Focus is on 3; closing it gives focus to 2, which took its place.
        let r = l.remove(3).unwrap();
        assert!(!r.tab_closed);
        assert_eq!(l.focused(MAIN_WINDOW), Some(2));
        // Closing an unfocused pane keeps focus.
        l.focus(1);
        l.remove(2);
        assert_eq!(l.focused(MAIN_WINDOW), Some(1));
        assert_eq!(l.active_tab(MAIN_WINDOW).unwrap().root, Node::Pane(1));
        // The last pane closes the tab.
        let r = l.remove(1).unwrap();
        assert!(r.tab_closed);
        assert!(l.tabs().is_empty());
        assert_eq!(l.focused(MAIN_WINDOW), None);
        assert_eq!(l.remove(1), None);
    }

    #[test]
    fn closing_the_active_tab_picks_a_neighbour() {
        let mut l: Layout<u32> = Layout::new();
        l.open_tab(1, MAIN_WINDOW);
        l.open_tab(2, MAIN_WINDOW);
        l.open_tab(3, MAIN_WINDOW);
        l.focus(2);
        l.remove(2);
        assert_eq!(l.focused(MAIN_WINDOW), Some(3));
        l.remove(3);
        assert_eq!(l.focused(MAIN_WINDOW), Some(1));
    }

    #[test]
    fn focus_moves_by_direction() {
        // Four tiles: 1 2 / 3 4.
        let mut l: Layout<u32> = Layout::new();
        l.open_tiled(&[1, 2, 3, 4], MAIN_WINDOW);
        assert_eq!(l.focused(MAIN_WINDOW), Some(1));
        assert_eq!(l.focus_towards(MAIN_WINDOW, Direction::Right), Some(2));
        assert_eq!(l.focus_towards(MAIN_WINDOW, Direction::Down), Some(4));
        assert_eq!(l.focus_towards(MAIN_WINDOW, Direction::Left), Some(3));
        assert_eq!(l.focus_towards(MAIN_WINDOW, Direction::Up), Some(1));
        assert_eq!(l.focus_towards(MAIN_WINDOW, Direction::Up), None);
        assert_eq!(l.focused(MAIN_WINDOW), Some(1));
        // Three: 1 | (2 / 3). Left from 3 goes to 1; right from 1 picks the top one.
        let mut l: Layout<u32> = Layout::new();
        l.open_tiled(&[1, 2, 3], MAIN_WINDOW);
        l.focus(3);
        assert_eq!(l.focus_towards(MAIN_WINDOW, Direction::Left), Some(1));
        assert_eq!(l.focus_towards(MAIN_WINDOW, Direction::Right), Some(2));
    }

    #[test]
    fn tiled_tabs_take_four_each() {
        let mut l: Layout<u32> = Layout::new();
        let ids = l.open_tiled(&[1, 2, 3, 4, 5, 6, 7, 8, 9], MAIN_WINDOW);
        assert_eq!(ids.len(), 3);
        let counts: Vec<usize> = l.tabs().iter().map(|t| t.root.count()).collect();
        assert_eq!(counts, vec![4, 4, 1]);
        assert_eq!(l.active_tab(MAIN_WINDOW).unwrap().id, ids[0]);
        assert!(l.open_tiled(&[], MAIN_WINDOW).is_empty());
        assert_eq!(Node::<u32>::tiled(&[1, 2, 3, 4, 5]), None);
    }

    #[test]
    fn rects_follow_ratios() {
        let mut l = layout_with(&[1, 2]);
        let tab = l.active_tab(MAIN_WINDOW).unwrap().id;
        assert!(l.set_ratio(tab, 2, 0.25));
        let mut rects = Vec::new();
        l.tab(tab).unwrap().root.rects(Rect::FULL, &mut rects);
        assert_eq!(rects[0].1.w, 0.25);
        assert_eq!(rects[1].1.x, 0.25);
        // Clamped, and NaN is refused.
        assert!(l.set_ratio(tab, 2, 0.0));
        assert!(!l.set_ratio(tab, 2, f32::NAN));
        rects.clear();
        l.tab(tab).unwrap().root.rects(Rect::FULL, &mut rects);
        assert_eq!(rects[0].1.w, RATIO_RANGE.0);
        // An unknown key changes nothing.
        assert!(!l.set_ratio(tab, 1, 0.5));
    }

    #[test]
    fn split_keys_are_unique() {
        let mut l: Layout<u32> = Layout::new();
        l.open_tiled(&[1, 2, 3, 4], MAIN_WINDOW);
        fn keys(n: &Node<u32>, out: &mut Vec<u32>) {
            if let Node::Split { first, second, .. } = n {
                out.push(Node::split_key(second));
                keys(first, out);
                keys(second, out);
            }
        }
        let mut out = Vec::new();
        keys(&l.tabs()[0].root, &mut out);
        out.sort();
        out.dedup();
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn tabs_cycle_within_their_window() {
        let mut l: Layout<u32> = Layout::new();
        let a = l.open_tab(1, MAIN_WINDOW);
        let b = l.open_tab(2, MAIN_WINDOW);
        let c = l.open_tab(3, MAIN_WINDOW);
        l.move_tab(b, 7);
        l.activate_tab(a);
        l.cycle(MAIN_WINDOW, true);
        assert_eq!(l.active_tab(MAIN_WINDOW).unwrap().id, c);
        l.cycle(MAIN_WINDOW, true);
        assert_eq!(l.active_tab(MAIN_WINDOW).unwrap().id, a);
        l.cycle(MAIN_WINDOW, false);
        assert_eq!(l.active_tab(MAIN_WINDOW).unwrap().id, c);
    }

    #[test]
    fn detach_and_return() {
        let mut l: Layout<u32> = Layout::new();
        let a = l.open_tab(1, MAIN_WINDOW);
        let b = l.open_tab(2, MAIN_WINDOW);
        assert!(l.move_tab(b, 5));
        assert_eq!(l.active_tab(MAIN_WINDOW).unwrap().id, a);
        assert_eq!(l.active_tab(5).unwrap().id, b);
        assert_eq!(l.other_windows(), vec![5]);
        assert!(l.is_visible(1) && l.is_visible(2));
        l.return_to_main(5);
        assert!(l.other_windows().is_empty());
        assert_eq!(l.active_tab(5), None);
        // The main window keeps its active tab.
        assert_eq!(l.active_tab(MAIN_WINDOW).unwrap().id, a);
        assert!(!l.is_visible(2));
        // Moving the only main tab away leaves the main window empty, and back again.
        l.remove(2);
        l.move_tab(a, 6);
        assert_eq!(l.focused(MAIN_WINDOW), None);
        l.return_to_main(6);
        assert_eq!(l.focused(MAIN_WINDOW), Some(1));
        assert!(!l.move_tab(99, 6));
    }

    #[test]
    fn rename_colour_and_reorder() {
        let mut l: Layout<u32> = Layout::new();
        let a = l.open_tab(1, MAIN_WINDOW);
        let b = l.open_tab(2, MAIN_WINDOW);
        let c = l.open_tab(3, MAIN_WINDOW);
        assert!(l.rename_tab(a, Some("  web  ".into())));
        assert_eq!(l.tab(a).unwrap().name, Some(TabName("web".into())));
        assert_eq!(
            format!("{:?}", l.tab(a).unwrap().name),
            "Some(TabName(<redacted>))"
        );
        l.rename_tab(a, Some("   ".into()));
        assert_eq!(l.tab(a).unwrap().name, None);
        assert!(l.set_tab_color(b, Some(2)));
        assert_eq!(l.tab(b).unwrap().color, Some(2));
        let order = |l: &Layout<u32>| l.tabs_in(MAIN_WINDOW).map(|t| t.id).collect::<Vec<_>>();
        // Moving right lands after the target, moving left before it.
        assert!(l.reorder_tab(a, c));
        assert_eq!(order(&l), vec![b, c, a]);
        assert!(l.reorder_tab(a, b));
        assert_eq!(order(&l), vec![a, b, c]);
        assert!(!l.reorder_tab(a, a));
        l.move_tab(c, 4);
        assert!(!l.reorder_tab(a, c));
    }

    #[test]
    fn drop_tab_on_pane_edge() {
        let mut l: Layout<u32> = Layout::new();
        let a = l.open_tab(1, MAIN_WINDOW);
        let b = l.open_tab(2, MAIN_WINDOW);
        assert_eq!(l.merge_tab(b, 1, Side::Left), Ok(()));
        assert!(l.tab(b).is_none());
        let tab = l.tab(a).unwrap();
        assert_eq!(tab.root.panes(), vec![2, 1]);
        assert_eq!(tab.focused, 2);
        assert_eq!(l.active_tab(MAIN_WINDOW).unwrap().id, a);
        // Bottom of pane 1: stacked under it.
        let c = l.open_tab(3, MAIN_WINDOW);
        l.merge_tab(c, 1, Side::Bottom).unwrap();
        let mut rects = Vec::new();
        l.tab(a).unwrap().root.rects(Rect::FULL, &mut rects);
        assert_eq!(
            rects[2],
            (
                3,
                Rect {
                    x: 0.5,
                    y: 0.5,
                    w: 0.5,
                    h: 0.5
                }
            )
        );
        // A two-pane tab does not fit beside three panes; the source tab stays.
        let d = l.open_tab(4, MAIN_WINDOW);
        l.split(4, 5, Axis::Horizontal).unwrap();
        assert_eq!(l.merge_tab(d, 1, Side::Right), Err(SplitError::Full));
        assert!(l.tab(d).is_some());
        // Not onto its own pane.
        assert_eq!(l.merge_tab(d, 4, Side::Top), Err(SplitError::NoSuchPane));
        // The fourth pane fits.
        l.remove(5);
        l.merge_tab(d, 3, Side::Top).unwrap();
        assert_eq!(l.tab(a).unwrap().root.count(), MAX_PANES);
    }
}
