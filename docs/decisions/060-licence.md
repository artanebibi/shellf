# 060: Licence is MIT OR Apache-2.0

- **Context:** the licence was an open question for the owner (spec, "Open questions"). On 28 Nov 2026 the owner said shellf should be open source.
- **Decision:** shellf is dual-licensed, MIT OR Apache-2.0 at the user's choice (`LICENSE-MIT`, `LICENSE-APACHE`). Every crate states it through `license.workspace = true`, and `cargo deny` now checks our own crates too. The copyright line names "the shellf authors"; the git history records who they are.
- **Why:** it is the usual choice for Rust projects, matches GPUI (Apache-2.0) and the spec's own suggestion, and every licence hard rule 9 allows for dependencies fits inside it.
- **Note:** bundled third-party parts keep their own licences (Cascadia Mono: SIL OFL; EFF word list: CC BY 4.0) and stay credited on the About screen.
