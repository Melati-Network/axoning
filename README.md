# axoning

**A Zero-Dependency Repo-to-AXON Migration Helper with Whole-Repo Capability Propagation, Automatic C FFI Bridges, and Behavioral Parity Verification.**

[![CI](https://github.com/Melati-Network/axoning/actions/workflows/ci.yml/badge.svg)](https://github.com/Melati-Network/axoning/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)
[![Dependencies: Zero](https://img.shields.io/badge/dependencies-0%20crates-brightgreen)](./Cargo.toml)

Companion tool to **[`Melati-Network/axon-lang`](https://github.com/Melati-Network/axon-lang)**.

---

## Honest Scope & Limitations (`v2.1.0`)

`axoning` automates the repetitive scaffolding, capability propagation, C FFI bridging, and parity testing of migrating **small-to-medium multi-file apps** into **AXON v2.1**. Be realistic about what it does:

- **Supported source languages:** **Python** (`.py`), **JavaScript/TypeScript** (`.js`/`.mjs`/`.cjs`/`.ts`/`.tsx`/`.jsx`), **C** (`.c`/`.h`), **Java** (`.java`), **Go** (`.go`), and **Rust** (`.rs`). *(Kotlin `.kt` is **not** supported.)*
- **Heuristic transpiler, not a full compiler frontend:** Complex dynamic Python metaprogramming, macro-heavy Rust, generics-heavy TypeScript/Java, or framework-coupled repos will emit `axonc check` diagnostics that require human or AI-agent follow-up (`axoning prompt`).
- **Safety defaults (`--trust-verify-spec`):** `axoning verify` / `bench` / `migrate` allow known language runners (`python3`, `node`, `tsx`, `npx`, `java`, `go`, `gcc`, `cc`, `rustc`, `__axoning_*`) by default, and refuse arbitrary executables in `axoning.verify.json` unless you explicitly pass `--trust-verify-spec`.
- **FfiCap caveat:** Generated `shims/axoning_bridge.c` (`libaxoning_bridge.so`, thread-safe mutex-guarded regex cache + `__thread` string ring) preserves POSIX regex/hash/flat-JSON helpers via `extern "C"`, which runs unsandboxed outside pure AXON capability checks.

---

## Pipeline Commands

1. **Audit (`axoning audit <path-or-git-url>`)** — Detects languages, internal vs. external deps, required AXON capabilities (`OutCap`, `ErrCap`, `InCap`, `FsReadCap`, `FsCap`, `EnvCap`, `ClockCap`, `NetCap`, `FfiCap`, `SysArgs`), and needed C bridges.
2. **Plan (`axoning plan <path-or-git-url>`)** — Bottom-up Kahn topological wave plan with fixed-point capability propagation across functions and `Owner__method` calls.
3. **Convert (`axoning convert <path-or-git-url> -o <out-dir>`)** — Transpiles to AXON v2.1 (with improved Python `elif`/`not`/raw & single-quoted strings and Rust `&&` vs `&` handling), compiles thread-safe `shims/axoning_bridge.c` (`-Wall -Wextra -Werror -pthread`) only when needed, runs `axonc fmt -w`, and runs `axonc check --fix` plus deterministic repair rounds (supporting both `--diag=ai-json` and `--diag=ai-compact`).
4. **Verify (`axoning verify <orig-dir> <axon-dir> [--release-max] [--trust-verify-spec]`)** — Compares `exit_code`, `stdout`, `stderr`, and output files byte-for-byte with a 30s per-case timeout, path-traversal guard, and failure when expected `check_files` are not produced.
5. **Benchmark (`axoning bench <orig-dir> <axon-dir>`)** — Parity-gated benchmark comparing original vs AXON JIT vs `--release-max`.
6. **Doctor (`axoning doctor`)** — Probes `axonc` (via `AXONC_BIN`, `PATH`, `~/.local/bin/axonc`, `~/.cargo/bin/axonc`), `gcc`, `git`, `python3`, `node`, `go`, `rustc`, `javac`, `java`.
7. **AI Agent Brief (`axoning prompt <path-or-git-url>`)** — Generates a wave-by-wave migration packet for AGY, Claude Code, and Codex.

---

## Install

```sh
# POSIX shell installer (Linux/macOS, SHA-256 verified)
curl -fsSL https://raw.githubusercontent.com/Melati-Network/axon-lang/main/scripts/install.sh | sh
curl -fsSL https://raw.githubusercontent.com/Melati-Network/axoning/main/scripts/install.sh | sh

# Homebrew
brew install Melati-Network/tap/axon-lang Melati-Network/tap/axoning

# Scoop (Windows)
scoop bucket add melati https://github.com/Melati-Network/scoop-bucket
scoop install axon-lang axoning

# Cargo (from source)
cargo install --git https://github.com/Melati-Network/axon-lang.git
cargo install --git https://github.com/Melati-Network/axoning.git
```

Windows PowerShell:

```powershell
irm https://raw.githubusercontent.com/Melati-Network/axoning/main/scripts/install.ps1 | iex
```

GitHub Action: `uses: Melati-Network/setup-axon@v2.1.0` with `with-axoning: 'true'`.

---

## Quick Start (9 Verified Reference Samples)

```sh
axoning migrate samples/py_ledger -o /tmp/migrated_py
axoning migrate samples/py_webhook -o /tmp/migrated_webhook --release-max
axoning migrate samples/py_log_analyzer -o /tmp/migrated_log --release-max
axoning migrate samples/js_inventory -o /tmp/migrated_js
axoning migrate samples/ts_budget -o /tmp/migrated_ts --release-max
axoning migrate samples/c_metrics -o /tmp/migrated_c --release-max
axoning migrate samples/go_stats -o /tmp/migrated_go --release-max
axoning migrate samples/rs_cipher -o /tmp/migrated_rs --release-max
axoning migrate samples/java_orders -o /tmp/migrated_java --release-max
axoning doctor
```

All 9 samples + v2.1 hardening/converter tests pass (`cargo test`: **21 / 21**, 0 warnings).

## License

MIT License — see [LICENSE](./LICENSE).
