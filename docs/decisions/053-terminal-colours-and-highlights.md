# 053 How the terminal resolves colours and highlights

- **Context:** Spec F3 needs 256 colours and truecolour, plus selection and search highlights; xterm's bold and dim rules leave choices open.
- **Decision:** Bold makes only the 8 normal colours bright (SGR 30-37 and indexed 0-7), never the default foreground or truecolour. Dim (SGR 2) is two thirds of the colour and wins over bold. Inverse swaps, hidden paints the text in its background. Colours the program sets (OSC 4/10/11/12) override the palette. Selection (#3A3A3A) paints over search matches (amber #7A5C12); every visible match is highlighted, the search moves between them. Campbell is the M1 palette.
- **Why:** Same defaults as xterm and Windows Terminal, so programs look the way their authors tested them, and both highlights stay readable on the dark Campbell background.
