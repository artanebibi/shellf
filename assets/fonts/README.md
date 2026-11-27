# Bundled terminal font: Cascadia Mono

shellf's terminal uses **Cascadia Mono** by Microsoft, bundled inside `shellf.exe`
(`crates/app/src/ui/terminal_font.rs`), so the terminal looks the same on every PC.

- **Source:** https://github.com/microsoft/cascadia-code/releases/download/v2407.24/CascadiaCode-2407.24.zip
  (release tag `v2407.24`; zip SHA-256 `e67a68ee3386db63f48b9054bd196ea752bc6a4ebb4df35adce6733da50c8474`).
- **Files:** the static TTFs from `ttf/static/` in that zip, unchanged:

| File | SHA-256 |
| --- | --- |
| `CascadiaMono-Regular.ttf` | `06520d032ec274fa5040b22c6f4a1d829081b24ba40b2da56dae89bf10c7b481` |
| `CascadiaMono-Bold.ttf` | `b22cb603ed23cac36e8444846e1841caca21719a5e852780a8d37ae7a49b0a36` |
| `CascadiaMono-Italic.ttf` | `8d98a33e7617c14dd1d200b4900bc6c2d5d7165abb5c09e9d2fd51c38ce9c9ff` |
| `CascadiaMono-BoldItalic.ttf` | `ecaeab55e6334408f8ff1fde78a99ddaeb3bb7fad4fcd177df8475c88a7d240f` |

- **Licence:** SIL Open Font License 1.1, full text in `OFL.txt` (copied from the same tag).
  Hard rule 9 allows fonts under the OFL. The credit is shown on the About screen.
