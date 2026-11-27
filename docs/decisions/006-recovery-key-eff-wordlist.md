# 006 Recovery key: 12 words from the EFF Large Wordlist

- **Context:** Spec: 12 random words from a public word list, about 150 bits.
- **Decision:** EFF Large Wordlist (7,776 words, about 155 bits for 12), bundled unchanged in `crates/vault/data/`, CC BY 4.0, credited on the About screen. The recovery-key wrapping key also uses Argon2id (own salt, same cost). No copy button for the recovery key.
- **Why:** The best-known diceware list and the only one matching "about 150 bits". Argon2id on both paths is the conservative choice. Windows clipboard history and cloud clipboard could keep a copied key.
