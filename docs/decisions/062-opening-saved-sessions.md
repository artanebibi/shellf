# 062: How a saved session opens

- **Context:** the spec (F1) says a double-click opens a saved session; the owner (28 Nov 2026) said "when I click the session which is saved, I want it to use my saved ssh creds, and to open the ssh immediately".
- **Decision:** a double-click or Enter opens a saved session in a new tab and connects at once with its saved login; a single click selects it. Settings has "Open saved sessions with one click" (`sidebar.open_on_single_click`, off by default) for the owner's way. Opening never shows a prompt when the login is saved; it asks only for what is missing (a password not saved, a 2FA code).
- **Why:** double-click is what MobaXterm users expect and lets a click select a session for Edit or drag and drop; the setting gives one-click opening to whoever wants it.
