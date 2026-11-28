# 103: Zoom for a session with its own font size (P-009)

- **Context:** Ctrl+= / Ctrl+- changed only the Settings font size, so a session whose Look sets its own size never zoomed.
- **Decision:** in a pane whose session has its own font size, Ctrl+= / Ctrl+- zoom that pane only, kept within the allowed range; the zoom lasts until the pane closes and is not saved. Every other pane zooms the Settings font size, which is saved as before.
- **Why:** the user asked that session for a specific size, so changing the saved session (a vault write) on every key press would be surprising; a temporary zoom is what "zoom" means in other terminals.
