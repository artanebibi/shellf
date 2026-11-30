# 191: Machines placed by country are spread over it; pins show names

- **Context:** the owner asked that machines placed only by country are not all on one point, and that each pin shows the machine's name.
- **Decision:** a machine with no city or coordinates goes to a spot spread evenly over the country's main landmass (its largest connected piece of land in the detailed shape, so never an overseas territory or a far island). The spot comes from the session id (splitmix64 over the UUID), so it stays put between openings; it is in memory only, like every map position. Cities and custom places are unchanged. A pin shows its name above it (a bubble: the first name and "+N"), cut with "…" past 160 px; the label takes no clicks.
- **Also:** "Check now" (map card, sidebar) now checks a machine whose status checks are off, once, through `StatusChecker::check_once`; the result shows until the vault changes. Before, it silently did nothing for such machines.
- **Why:** an even, stable spread reads as "somewhere in this country" without pretending to know the city (the card still says "Somewhere in the country").
