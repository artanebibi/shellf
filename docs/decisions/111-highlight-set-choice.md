# 111: Which highlight sets a tab uses

- **Context:** F12 says each set can be switched on or off globally, per folder and per session; F2 Look lists "highlight rule sets"; Settings may hold no machine data.
- **Decision:** Each level stores only set ids it switches on or off (`HighlightChoice`): Settings (`highlight.sets`, plus a master on/off), each folder, each session. The nearest level that decides wins; otherwise the set's default applies (built-ins per the spec table, the user's own sets on). User sets get ids `user-<uuid>`, so Settings never holds a set's name. "Where a rule applies" is the set it belongs to. Ctrl+Shift+H pauses highlighting in the current tab until pressed again; it is not saved. Open tabs pick up folder or session changes at their next connect, like themes.
- **Why:** three-state inheritance matches how themes inherit, needs no migration (`#[serde(default)]`), and keeps names and patterns inside the vault.
