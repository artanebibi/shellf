# 155: The seashell prompt icon

- **Context:** the owner said the decision 143 icon looks like PowerShell's and asked for something creative but in scope.
- **Decision:** a copper logarithmic spiral (a seashell: "shellf") that unwinds into a cream prompt chevron, on a warm charcoal rounded square with a soft copper rim. `scripts/make-app-icon.py` draws it (16 to 24 px from a bolder variant) into `crates/app/resources/shellf.ico` (16 to 256 px, resource ID 1) and `assets/brand/shellf-128.png`, which the title bar, the settings navigation and the home screen show through `ui::icon::app_mark`.
- **Why:** it says "shell" twice (seashell and command shell) in the warm palette, reads at 16 px, and is our own artwork, so there are no licence questions.
