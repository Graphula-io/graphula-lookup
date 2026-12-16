# Changelog

## Unreleased (`v0.1.0-alpha.0`)

- `M1`: Added `batch_locate` / `batch_partial` / atomic `reload` session ops across CLI, `CGO_ENABLED=0` Go `Session`, and Python `GraphulaLookupSession`; added zero-dependency `crates/graphula-lookup-ffi` (`cdylib`/`staticlib`, C99 `graphula_lookup.h`, and pure `wasm32-unknown-unknown`), in-process stdlib `ctypes` `NativeRegimeIndex` + Python FFI falsification benchmark, and offline HTML/SVG regime & cliff explorer (`export-html`) gated by `hack/acceptance/m1.sh`.
- `M0`: Added `crates/graphula-lookup-core` (`Rat`/`I512`/`BigRat` with checked `i128` fast paths, `64x64` exact tile accelerator, adaptive `8..384` CSR per-regime `k`-NN + `locate_knn_raw`, `partial` early-exit, LSD radix-sorted `cliff-band`, certified `counterfactual`, `stats`, `100k`/`1M` benchmark), `crates/graphula-lookup-cli`, full `CGO_ENABLED=0` Go SDK + `Session` (`bindings/go`), Python wrapper + `GraphulaLookupSession` (`bindings/python`), `scripts/bench_falsification.py`, and `sh hack/ci.sh` local gate.
