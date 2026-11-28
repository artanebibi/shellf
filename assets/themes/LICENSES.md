# Built-in themes: sources and licences

Each built-in theme is a list of colour values taken from the project named below. Only the
colour values are used; no code or other files from these projects are copied. All licences
are on the allowed list of hard rule 9. The About screen shows the short credit in
`shellf_themes::CREDIT`.

| Theme | Source | Licence |
| --- | --- | --- |
| Campbell | Microsoft, Windows Terminal (`defaults.json`) | MIT |
| One Half Dark, One Half Light | Son A. Pham, One Half (`sonph/onehalf`), as shipped in Windows Terminal | MIT |
| Dracula | Dracula Theme (`dracula/dracula-theme`) | MIT |
| Solarized Dark, Solarized Light | Ethan Schoonover, Solarized (`altercation/solarized`) | MIT |
| Gruvbox Dark | Pavel Pertsev, gruvbox (`morhetz/gruvbox`) | MIT |
| Nord | Arctic Ice Studio and Sven Greb, Nord (`nordtheme/nord`) | MIT |
| Catppuccin Mocha, Catppuccin Latte | Catppuccin (`catppuccin/catppuccin`) | MIT |
| Tokyo Night | enkia, Tokyo Night (`enkia/tokyo-night-vscode-theme`, MIT); terminal colours as in Folke Lemaitre's `tokyonight.nvim` (Apache-2.0) | MIT, Apache-2.0 |
| One Dark | GitHub, Atom One Dark (`atom/one-dark-syntax`) | MIT |
| High Contrast | shellf's own | MIT OR Apache-2.0 (the app's licence) |

Changes made by shellf: selection colours were picked for One Half Dark and One Half Light
(the Windows Terminal versions use a see-through white that shellf cannot draw); the
terminal blends any selection colour that would hide the text (see `Theme::effective_selection`).

Not bundled: themes and highlight files under GPL or without a clear licence.
