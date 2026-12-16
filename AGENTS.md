# Agent Routing — Graphula-Lookup

Read these authorities before changing code or documentation:

- **Overall architecture and constraints:** [docs/DESIGN.md](docs/DESIGN.md)
- **Wire schemas and contracts:** [spec/graphula-lookup-v1.md](spec/graphula-lookup-v1.md)
- **Delivery ledger (authoritative milestone status):** [docs/PHASES.md](docs/PHASES.md)
- **Baseline parity record:** [docs/setup-review.md](docs/setup-review.md)
- **Local commit gate (proof of record):** `sh hack/ci.sh`
- **Acceptance manifest:** [hack/acceptance/phases.json](hack/acceptance/phases.json)

## Rules

1. **Public Open Core Boundary:** This repository is strictly clean-room Apache-2.0 open core built on top of public `Graphula-io/graphula` (`graphula/v1`). Keep core indexing strictly domain-agnostic; never import or reference private repositories, proprietary datasets, or private architectures.
2. **Zero External Runtime Dependencies:** Keep `crates/graphula-lookup-core`, `crates/graphula-lookup-cli`, `crates/graphula-lookup-ffi`, `bindings/go/` (`CGO_ENABLED=0`), and `bindings/python/` strictly standard-library only so the workspace builds and verifies offline.
3. **Exact Rational Discipline:** Never accept raw IEEE-754 JSON floats on exact rational fields (`x`, `y`, `eps`). All half-space boundary evaluations (`a*x + b*y <= c`), partial affine slices, and cliff-band boundary gates use exact `i128` / `I512` / `BigRat` rational arithmetic.
4. **Process Boundary:** Invoke `graphula` strictly via explicit argv arrays (`Command::new`) over canonical `graphula/v1` JSON (`atlas2d`); never use shell interpolation or take a Cargo dependency on `graphula` internals.
5. **Language & Binding Hierarchy:** Rust core & CLI (`crates/graphula-lookup-{core,cli}`) -> primary `CGO_ENABLED=0` Go SDK (`bindings/go/`) -> C/WASM ABI (`crates/graphula-lookup-ffi`, `include/graphula_lookup.h`) -> secondary thin Python binding (`bindings/python/`).
6. **Verification & Commits:** Run `sh hack/ci.sh` before claiming green. Keep zero `.github/workflows/`. Use Conventional Commits with `git commit -s` (DCO) and never add co-author or attribution trailers.
