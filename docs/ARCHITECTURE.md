# AXONING Architecture

`axoning` is built as a **zero-dependency Rust CLI** (0 external crates in `Cargo.toml`).

```text
Source Repo / Git URL
        │
        ▼
  src/scanner.rs     ── Multi-language AST-lite scan, imports, capabilities, FFI bridge needs
        │
        ▼
  src/planner.rs     ── Kahn topological wave sort + fixed-point call-graph cap propagation
        │
        ├──▶ src/ffi_bridge.rs  ── Generates shims/axoning_bridge.c, bridge.ax, libaxoning_bridge.so
        ▼
  src/converter.rs   ── Multi-file Python/JS/TS/C/Java -> AXON v1.0 + ai-json repair + axonc fmt
        │
        ▼
  src/verifier.rs    ── Runs original app vs AXON (W^X JIT or --release-max), byte-for-byte diff
        │
        ▼
  axoning.manifest.json + AXONING_REPORT.md + Parity Report (human / JSON)
```

## Module Responsibilities
- `src/axonc.rs`: locates `axonc`, wraps `check`/`fmt`/`run`/`test`/`build`, and provides zero-dependency JSON encoding/decoding.
- `src/scanner.rs`: shallow-clones remote Git URLs or walks local trees while skipping build/vendor folders.
- `src/planner.rs`: computes bottom-up waves and propagates `OutCap`, `ErrCap`, `FsReadCap`, `FsCap`, `EnvCap`, `ClockCap`, and `FfiCap` across files.
- `src/ffi_bridge.rs`: emits C99 shims and compiles `libaxoning_bridge.so` with `gcc`/`cc`.
- `src/converter.rs`: handles indentation-aware Python, C-like JS/TS/C/Java, C header structs, `ClassName(...)` → `ClassName.new(...)`, and safe `FsReadCap` read helpers.
- `src/verifier.rs`: runs identical CLI scenarios against both binaries/runtimes and reports exact `parity_percent`.
- `src/agent_prompt.rs`: generates structured briefs for AGY, Claude Code, and Codex.
