---
name: axoning
description: >-
  Use this skill whenever migrating, converting, auditing, planning, or
  verifying parity of an existing repository, application, or multi-file
  program (Python, JS/TS, C, Java, Go, Rust) into AXON v1.0 using `axoning`.
---

# AXONING Skill — Repo-to-AXON Migration & Parity Verification

`axoning` migrates whole multi-file repositories and CLI applications into **AXON v1.0** without dropping features by combining:
1. Repository audit & capability graph extraction (`axoning audit`)
2. Bottom-up topological wave planning (`axoning plan`)
3. Multi-file transpilation + automatic C99 FFI bridge (`axoning convert`)
4. Byte-for-byte behavioral parity verification (`axoning verify`)

For the detailed agentic repair workflow and `axoning.verify.json` schema, read [references/workflow.md](./references/workflow.md).

## 1. CLI Check

```bash
command -v axoning || cargo install --git https://github.com/Melati-Network/axoning.git
command -v axonc   || cargo install --git https://github.com/Melati-Network/axon-lang.git
```

## 2. Standard Migration Loop

1. **Audit** the source repo (local path or Git URL):
   `axoning audit <repo> --format=json`
2. **Plan** bottom-up topological waves and propagated capability contracts:
   `axoning plan <repo> --format=json`
3. **Convert** into a multi-file AXON v1.0 project (with automatic C FFI bridge + runnable `axon.toml`):
   `axoning convert <repo> -o <out-dir>`
   *(Or run steps 1–4 in one shot with `axoning migrate <repo> -o <out-dir>`.)*
4. **Repair any remaining diagnostics** using `axonc check <out-dir>/main.ax --diag=ai-json`:
   - Apply every `deterministic_fixes` entry.
   - Preserve external library behavior via `shims/axoning_bridge.c` (`extern "C"` guarded by `FfiCap`/`SysCaps`) — **never delete features**.
5. **Verify 100% behavioral parity** against the original app:
   `axoning verify <orig-dir> <out-dir> [--release-max] --format=json`
   Stop only when `"parity_percent": 100.0` and `"failed": 0`.
6. **Benchmark (optional, parity-gated)** original vs AXON JIT vs `--release-max`:
   `axoning bench <orig-dir> <out-dir> [--iters 5] --format=json`
7. **Format** output canonically:
   `axonc fmt -w <out-dir>`

## 3. Rules to Guarantee Zero Lost Features

- Never drop regex, hashing, JSON parsing, networking, or database logic — wrap missing stdlib features in `shims/*.c` and call them through `extern "C"` with `FfiCap` or `SysCaps`.
- Keep all capabilities explicit (`OutCap`, `ErrCap`, `InCap`, `FsReadCap`, `FsCap`, `EnvCap`, `ClockCap`, `NetCap`, `FfiCap`).
- Converted projects include `axon.toml` so `axonc check` and `axonc run` work inside `<out-dir>` without extra flags.
- For complex dynamic repos, run `axoning prompt <repo>` to generate a wave-by-wave migration brief and finish each wave from Wave 0 (leaves) up to `main.ax`.
