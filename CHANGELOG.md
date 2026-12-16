# Changelog

## Unreleased (`v0.1.0-alpha.0`)

- `M0`: Added `crates/graphula-lookup-core` (`Rat`/`I512`/`BigRat`, `64x64` exact tile accelerator, `32x32` per-regime `k`-NN, `partial` early-exit, `O(R log(N/R))` `cliff-band`, certified `counterfactual`, `100k`/`1M` benchmark), `crates/graphula-lookup-cli`, `CGO_ENABLED=0` Go SDK (`bindings/go`), thin Python wrapper (`bindings/python`), `scripts/bench_falsification.py`, and `sh hack/ci.sh` local gate.
