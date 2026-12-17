# Roadmap

- **`M0` (Done):** Zero-dep Rust `Rat`/`I512`/`BigRat` exact 2D regime atlas + `64 x 64` tile accelerator + `32 x 32` per-regime spatial `k`-NN + `partial` early-exit + `cliff-band` + certified `counterfactual` + `serve --jsonl` + `compile-atlas` (`graphula atlas2d`) + `CGO_ENABLED=0` Go SDK + Python wrapper + `100k`/`1M` falsification benchmark.
- **`M1` (Done):** C ABI + `wasm32` embedding (`graphula-lookup-ffi`), batch RPC + atomic `reload`, Python stdlib `ctypes` wrapper, and zero-dependency offline HTML regime/cliff explorer (`export-html`).
- **`M2` (Done):** Exact policy blast-radius audit (`diff-atlas` + offline HTML diff view), multi-atlas `N`-D slice joins with cross-plane early-exit (`multi-locate`, `multi-partial`), and `graphula-ml` boundary-mining JSONL bridge (`mine-boundary`) with FFI, Go, and Python wrappers.
- **`M3` (Done):** Zero-friction linear decision-rule compiler (`compile-rules` CSV/JSON -> `graphula/v1`), exact conditional 3D `(x, y) | z` slabs (`cond3d-slice`, `cond3d-locate`, `cond3d-partial`), and standalone interactive `z`-slider HTML explorer (`export-cond3d-html`).
