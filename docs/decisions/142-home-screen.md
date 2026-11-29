# 142: Home screen and recent sessions

- **Context:** decision 064 asks for a new home screen ("Amaze me") with recent or favourite sessions; when a machine was used is machine data.
- **Decision:** the empty terminal area shows the app mark, four quick actions (New session, Quick connect, Machine map, Themes), the saved/online/offline summary, up to six session cards (recently opened first, then by name) with status dots, and key shortcuts. Recent opens are stored in the vault (`VaultData::recent`, newest first, at most 12, with a Unix time) by `Services::open_saved_at`. The only animation is a one-time 350 ms fade-in (no repeating animation, so an idle window does not redraw).
- **Why:** useful at a glance, consistent with the theme colours, and no machine data in plain files; there is no favourites feature yet, so recent-then-alphabetical fills the cards.
