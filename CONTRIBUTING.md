# Contributing to Graphula-Lookup

Thank you for contributing to Graphula-Lookup.

## Prerequisites

- Rust toolchain (`cargo`, `rustfmt`, `clippy`)
- Go `1.21+` (`CGO_ENABLED=0` stdlib only)
- Python `3.10+` (stdlib only for tests; optional `numpy`/`scipy` for `scripts/bench_falsification.py`)
- Public `graphula` CLI binary (from sibling `../graphula/target/release/graphula` or via `GRAPHULA_BIN`) for live `atlas2d` policy compilation

## Local Commit Gate (Proof of Record)

Every change must pass the single local commit gate before opening or updating a pull request:

```sh
sh hack/ci.sh
```

The gate enforces:
- Zero `.github/workflows/` directory (local gate policy)
- `shellcheck -s sh` on gate scripts (when installed)
- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, release build
- `gofmt`, `go vet`, and `CGO_ENABLED=0 go test -count=1 ./...`
- Python syntax and stdlib `unittest` suite
- Bidirectional `hack/acceptance/phases.json` <-> `docs/PHASES.md` parity and phase acceptance execution
- Conventional Commits, exact DCO `Signed-off-by:` trailers, and zero attribution trailers

## Commit Discipline

1. Use Conventional Commits (`feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `build`, `ci`, `chore`) with a lowercase imperative subject `<= 72` characters and one topic per commit.
2. Sign off every commit with `git commit -s` (see [DCO](DCO)).
3. Never add co-author or attribution trailers.
4. Keep all fixtures and examples strictly synthetic; never include personal records, proprietary datasets, or private workspace paths.
5. Keep `crates/` and `bindings/` strictly zero external runtime dependencies and strictly zero IEEE-754 floats on exact geometric predicates or thresholds.
