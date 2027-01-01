# AXONING Migration Guide

## 1. Preparing a Verification Spec (`axoning.verify.json`)

To prove **zero lost features**, create `axoning.verify.json` in the source repository root:

```json
{
  "orig_cmd": ["python3", "main.py"],
  "cases": [
    {
      "name": "default_run",
      "args": [],
      "stdin": "",
      "check_files": []
    }
  ]
}
```

- For Node.js apps: `"orig_cmd": ["node", "index.js"]`
- For C apps: `"orig_cmd": ["gcc", "main.c", "stats.c"]` (`axoning verify` compiles the original binary automatically)
- If no `axoning.verify.json` exists, `axoning verify` auto-detects `main.py`, `index.js`, `main.js`, or `main.c`.

## 2. Preserving Features via Auto C FFI Bridges

AXON v1.0 stays intentionally small. When `axoning audit` sees features outside AXON's core stdlib (`regex`, `hash`, `json`), `axoning convert` automatically emits and builds:

- `shims/axoning_bridge.c` (POSIX `<regex.h>`, 64-bit FNV-1a hash, flat JSON int extractor)
- `shims/bridge.ax` (`extern "C"` declarations)
- `shims/libaxoning_bridge.so` (compiled via `gcc -shared -fPIC -O2`)

All calls stay capability-guarded via `FfiCap` or `SysCaps`.

## 3. Hybrid AI-Agent Loop for Large Repositories

For complex or dynamic repos (e.g., Go, Rust, large Python/TS services):

1. Run `axoning prompt <repo> > MIGRATION_BRIEF.md`.
2. Run `axoning convert <repo> -o <out-dir>`.
3. Open `<out-dir>` with AGY, Claude Code, or Codex (with the `axon` and `axoning` skills installed).
4. Work wave by wave (Wave 0 leaves first → `main.ax` last), fixing diagnostics with `axonc check <out-dir>/main.ax --diag=ai-json`.
5. Run `axoning verify <orig-dir> <out-dir> --format=json` until `"parity_percent": 100.0`.
