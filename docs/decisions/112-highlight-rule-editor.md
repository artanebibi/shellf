# 112: The highlight rule editor lives in Settings

- **Context:** F12 asks for a rule editor with a test box, plain-word regex errors, drag to reorder, built-ins that can be switched off but not edited, and import/export of sets.
- **Decision:** Settings → Highlighting holds everything: master switch, one tick per set (on for every session), the user's sets and rules, a rule form with colour swatches from the current terminal theme, live error text, and a "Try it" line that shows the selected set's matches as you type. Text fields are single-line, so pasted sample output becomes one line. Reordering uses Move up / Move down buttons for now (P-081). Built-ins show their rules read-only with Duplicate. Import and export of sets as files is not built yet (P-080).
- **Why:** one place to find it, reuses the existing widgets; drag and drop and file import can follow without changing the data model.
