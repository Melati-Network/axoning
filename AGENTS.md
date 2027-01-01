# Repository Instructions (`axoning`)

This repository implements **`axoning` v2.0.0**, the zero-dependency Repo-to-AXON v2.0 migration, automatic C FFI bridge generation, and behavioral parity verification engine.

- Supported source languages: Python, JS/TS, C, Java, Go, Rust (**do not** claim Kotlin `.kt` support).
- When migrating repositories to AXON, follow [.agents/skills/axoning/SKILL.md](./.agents/skills/axoning/SKILL.md).
- Keep `Cargo.toml` at **zero external crate dependencies**.
- Run `cargo test` and verify zero compiler warnings before pushing.
- Keep documentation honest about heuristic transpilation limits and `FfiCap` unsandboxed C shims.
