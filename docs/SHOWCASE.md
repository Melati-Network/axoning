# axoning v1.0 Migration Showcase (Real Measured Results)

Generated live by `./scripts/run_showcase.sh` on Linux x86-64.

## 1. Full 8-Sample Parity Matrix (16/16 Runs)

| Sample | Language | JIT Parity | `--release-max` Parity | Native Binary Size |
| :--- | :--- | :--- | :--- | ---: |
| `samples/py_ledger` | `py` | `100.0%` | `100.0%` | 21648 B |
| `samples/js_inventory` | `js` | `100.0%` | `100.0%` | 16680 B |
| `samples/c_metrics` | `c` | `100.0%` | `100.0%` | 16664 B |
| `samples/go_stats` | `go` | `100.0%` | `100.0%` | 16712 B |
| `samples/rs_cipher` | `rs` | `100.0%` | `100.0%` | 16584 B |
| `samples/java_orders` | `java` | `100.0%` | `100.0%` | 16800 B |
| `samples/py_webhook` | `py` | `100.0%` | `100.0%` | 25184 B |
| `samples/py_log_analyzer` | `py` | `100.0%` | `100.0%` | 25184 B |

## 2. Head-to-Head Benchmark (`samples/py_ledger`, `--iters 3`)

```text
axoning bench (3 iterations, parity=100.0%):
  original:         avg=213.99 ms  min=204.21 ms
  axon jit:         avg=5.43 ms  min=4.44 ms  (39.44x vs orig)
  axon release-max: avg=1.74 ms  min=1.61 ms  (122.80x vs orig)
```

## 3. Zero-Bridge Native Lowering Highlights

- `samples/py_webhook` and `samples/py_log_analyzer` migrate Python `sys.stdin.read()`, `os.environ.get()`, `json.loads()`, `hashlib.sha256().hexdigest()`, `base64.b64encode().decode()`, and `[:n]` slices directly to native AXON v1.0 built-ins with **zero C FFI bridge** (`links = []`).
