# 005 Vault body format: MessagePack with named fields

- **Context:** The spec suggests postcard "or similar". The data model grows every milestone.
- **Decision:** `rmp-serde` with named fields (self-describing maps). New fields use `#[serde(default)]`; the body carries a schema version and the vault refuses newer versions. No internally tagged/untagged enums or `flatten` in the model.
- **Why:** postcard is not self-describing, so every added field would need a migration. Serde's buffered enum forms would leave unwiped copies of secrets.
