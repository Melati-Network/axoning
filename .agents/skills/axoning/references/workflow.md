# AXONING Workflow & `axoning.verify.json` Reference

## 1. `axoning.verify.json` Schema

Place `axoning.verify.json` in the root of the original repository (or pass `--spec <path>`):

```json
{
  "orig_cmd": ["python3", "main.py"],
  "cases": [
    {
      "name": "default_run",
      "args": ["--mode", "summary"],
      "stdin": "",
      "check_files": ["out/report.txt"]
    }
  ]
}
```

For compiled projects, `axoning verify` auto-compiles originals before parity checks:
- C: `["gcc", "main.c", "stats.c"]` (or `"__axoning_gcc__"`)
- Go: `["__axoning_go__"]`
- Rust: `["__axoning_rustc__", "main.rs"]`
- Java: `["__axoning_javac__", "Main"]`

Each case also supports optional `"env": {"KEY": "VALUE"}`.

## 2. Automatic C99 FFI Bridge (`shims/axoning_bridge.c`)

When `axoning audit` detects features outside AXON v1.0's core stdlib (`regex`, `hash`, `json`), `axoning convert` automatically emits and builds:
- `shims/axoning_bridge.c` (POSIX `<regex.h>` match & first-match `ax_regex_find` with 16-entry cache, FNV-1a 64-bit hash, flat JSON int/str extractors `ax_json_get_int`/`ax_json_get_str`)
- `shims/bridge.ax` (`extern "C"` declarations including `-> Str`)
- `shims/libaxoning_bridge.so` (`gcc -shared -fPIC -O2`)

Converted projects also receive a runnable `axon.toml` listing `shims/libaxoning_bridge.so` in `[build].links`, and `axoning verify` / `axoning bench` pass `--link` automatically.

## 3. Agentic Repair Checklist

1. Run `axonc check <out-dir>/main.ax --diag=ai-json` (or `axonc check` inside `<out-dir>`).
2. Fix `E_CAP_DENIED` by threading explicit capabilities (`out: OutCap`, `fs: FsReadCap`, `net: NetCap`, `stdin: InCap`, `ffi: FfiCap`) down from `main(sys: SysCaps)`.
3. Fix `E_TRY_CONTEXT` by matching `Res[T, E]` or extracting a helper returning `Res[T, E]`.
4. Ensure Perceus containers (`Map`, `List`) are reassigned (`m = m.set(k, v)`).
5. Re-run `axoning verify <orig-dir> <out-dir> --format=json` until `"parity_percent": 100.0`, then optionally run `axoning bench <orig-dir> <out-dir> --iters 5`.
