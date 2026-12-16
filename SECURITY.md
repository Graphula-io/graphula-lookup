# Security Policy

## Scope

Graphula-Lookup is a zero-dependency Rust library, CLI, Go SDK, and thin Python wrapper that indexes exact rational 2D convex regime partitions and cliff edges exported by public [Graphula](https://github.com/Graphula-io/graphula) (`graphula/v1` `atlas2d --json`). Security-relevant bugs include:

- Parser panics, stack overflow, unbounded recursion (bypassing `MAX_JSON_DEPTH`), or integer overflow (`i64`/`i128` wrapping or truncation) on untrusted JSON or JSONL inputs.
- Bypass of exact scalar validation allowing raw IEEE-754 floats, `NaN`/`Inf`, or non-finite decimals into exact rational fields (`x`, `y`, `eps`).
- Incorrect exact rational classification, false `early_exit` certainty on `partial` queries, missed opposing-verdict edges in `cliff-band`, or uncertified `counterfactual` witnesses.
- Command injection or unsafe argument construction when invoking the `graphula` binary.

## Supported versions

Graphula-Lookup is pre-release (`v0.1.0-alpha.0`, milestone `M0` verified locally). Security fixes land directly on `main`.

## Reporting a vulnerability

Do **not** open a public issue for a suspected security vulnerability. Report privately to `@VeronAImars` (via GitHub Private Vulnerability Reporting once published). Include a minimal synthetic JSONL reproducer (never proprietary telemetry or private user data) and the exact command and commit SHA that triggered it.
