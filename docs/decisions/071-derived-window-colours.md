# 071: Window colours are derived from the terminal theme

- **Context:** spec F11 "the window theme follows the terminal theme by default"; terminal themes only define 20 colours, and some (Windows Terminal's) use a see-through white selection.
- **Decision:** `shellf_themes::UiColors::from_theme` derives every UI role from the theme (panels mixed from background towards text, accent from the theme's blue), then nudges each text role until it reaches 4.5:1 (muted text and placeholders 3:1) on every background role. A selection colour that would hide the text is blended into the background (`Theme::effective_selection`). The colours live in a UI-thread thread-local read by `ui::theme`.
- **Why:** any imported theme gives a readable window with no per-theme work, and views keep calling `theme::bg()` and friends unchanged.
