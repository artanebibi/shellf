# 072: Small own readers for JSON with comments and iTerm2 plists

- **Context:** Windows Terminal's `settings.json` allows comments and trailing commas (strict JSON crates refuse it); `.itermcolors` is an XML plist. Hard rule 9 and a short dependency list.
- **Decision:** `shellf-themes` has a ~200-line relaxed JSON reader and a tiny XML/plist tokenizer, both with depth and size limits (files over 2 MB are refused); base16 YAML is read line by line (flat `baseXX` keys, also inside `palette:`). No new dependencies.
- **Why:** the formats are small and fixed; own readers avoid pulling in serde_json, a YAML and a plist crate, and error messages never quote file contents.
