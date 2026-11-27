# 055 How the terminal view draws

- **Context:** Spec F3 needs a fast terminal view; Zed's terminal view is GPL-3.0 and cannot be used. GPUI 0.2.2 can shape a line with `force_width`, which puts glyph number *n* at *n* × cell width.
- **Decision:** A custom GPUI element copies one `Frame` per draw. Runs with one character per cell are joined into one shaped line per stretch and laid on the cell grid with `force_width`; wide or combined runs are shaped alone at their own column, so a wide character always takes two cells. Backgrounds are quads, the block cursor is drawn under the text. The font is the bundled Cascadia Mono (SIL OFL 1.1), cell width = advance of `m`, cell height = 1.3 × font size, 4 px padding.
- **Why:** Few shaping calls per frame (GPUI caches unchanged lines between frames), exact grid alignment, and the same look on every PC with nothing downloaded.
