# Repository Instructions (`axoning`)

This repository implements **`axoning`**, the zero-dependency Repo-to-AXON migration, automatic C FFI bridge generation, and behavioral parity verification engine.

- When migrating repositories to AXON, follow [.agents/skills/axoning/SKILL.md](./.agents/skills/axoning/SKILL.md).
- Keep `Cargo.toml` at **zero external crate dependencies**.
- Run `cargo test` and verify zero compiler warnings before pushing.
