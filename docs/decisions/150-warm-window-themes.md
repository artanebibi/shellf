# 150: Warm built-in window themes

- **Context:** the owner wants the window "rich, warm and nice to look at" (QleanDesk, Cursor); decision 071 only derived window colours from the terminal theme, so the default Campbell gave a cold black-and-blue window.
- **Decision:** two hand-tuned window palettes in `shellf_themes::UiColors` (`warm_dark`, `warm_light`): "shellf Warm" (warm charcoal and stone greys, soft copper accent), the new default, and "shellf Warm Light" (cream, deeper copper). `appearance.app_theme` is now a string: a warm name, `follow-terminal` (decision 071's derivation) or a terminal theme's name; an old settings file without the key gets "shellf Warm". New roles `titlebar`, `hover`, `active`, `accent_soft`, `border_subtle` and `hues` serve the flat controls; tests keep every text role at 4.5:1 (muted 3:1).
- **Why:** fixed palettes can be tuned by eye, derived ones cannot; the terminal theme stays the user's own choice (Campbell stays the terminal default).
