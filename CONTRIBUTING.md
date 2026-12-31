# Contributing to Axiom

Thank you for contributing to Axiom! This guide covers local setup, required checks, and the engineering invariants that keep Axiom's verification pipeline fail-closed and trustworthy.

Before opening a pull request, read [AGENTS.md](AGENTS.md) for the full repository rules and workspace map.

## Prerequisites

- **Rust 1.85 or newer** for workspace builds. Use stable Rust for formatting and linting (`rustup component add rustfmt clippy --toolchain stable`).
- **Z3 SMT solver (`5.x`)** available on `PATH` (required for full verification tests)

The [workspace manifest](Cargo.toml) sets the minimum supported Rust version (MSRV). `axiom doctor` reports the detected Rust and Cargo versions, but only checks solver availability and any requested solver pin.

### Installing Z3

- **Ubuntu / Debian**:
  ```bash
  sudo apt-get update && sudo apt-get install -y z3
  ```
- **macOS (Homebrew)**:
  ```bash
  brew install z3
  ```
- **Windows (Chocolatey)**:
  ```powershell
  choco install z3 --no-progress
  ```

Verify your toolchain once installed:

```bash
cargo run -p axiom-cli -- doctor
```

(See `axiom solver-info --json` for sealed solver SHA-256 provenance, and pass `--pin-solver-sha256 <hex>` to `axiom doctor`, `axiom verify`, or `axiom audit-cert` in CI/release environments to pin a specific Z3 binary digest.)

## Running Checks Locally

CI runs formatting (`cargo fmt`), clippy with `-D warnings`, workspace tests on Ubuntu and Windows with Z3, `axiom doctor`, and strict verification of the 3-function self-hosted gate policy (`crates/axiom-diagnostics/ax/gate_policy.ax`: `verify_status_passes`, `emit_gate_allows`, `cert_audit_allows`). As of `v1.1.0`, `axiom fmt <paths>... [--check]` preserves `//` and `/* ... */` comments, declaration order, blank lines, and idiomatic `if / else if / else` syntax (failing closed on parse errors; pass `--canonical-ast` only if comment-free AST projection is desired). Release tags additionally run the `verify-before-release` gate, emit a proof certificate, and audit it with `axiom audit-cert --require-strong`.

### Minimum supported Rust version

Alongside the stable toolchain checks, [CI](.github/workflows/ci.yml) builds and tests the workspace on Ubuntu and Windows with Rust `1.85.0` and Z3. With Z3 on `PATH`, run these commands from the repository root to check the minimum version locally.

```sh
rustup toolchain install 1.85.0 --profile minimal
cargo +1.85.0 build --workspace
cargo +1.85.0 test --workspace -- --test-threads=2
```

The `+1.85.0` override keeps the default toolchain unchanged. Keep the rustup proxies on `PATH` so tests that launch `rustc` directly use the same toolchain.

### POSIX Shell (Linux / macOS)

```bash
cargo fmt --all -- --check && \
cargo clippy --workspace --all-targets -- -D warnings && \
cargo test --workspace && \
cargo run -p axiom-cli -- doctor && \
cargo run -p axiom-cli -- verify crates/axiom-diagnostics/ax/gate_policy.ax --strict --check-contract-strength --fail-on-weak --emit-cert release_gate.cert.json && \
cargo run -p axiom-cli -- audit-cert release_gate.cert.json --require-strong
```

### Windows PowerShell 5.1

Windows PowerShell 5.1 does not support `&&` or `||`. Chain steps with `;` and check `$LASTEXITCODE`.

```powershell
cargo fmt --all -- --check
if ($LASTEXITCODE -eq 0) { cargo clippy --workspace --all-targets -- -D warnings }
if ($LASTEXITCODE -eq 0) { cargo test --workspace }
if ($LASTEXITCODE -eq 0) { cargo run -p axiom-cli -- doctor }
if ($LASTEXITCODE -eq 0) { cargo run -p axiom-cli -- verify crates/axiom-diagnostics/ax/gate_policy.ax --strict --check-contract-strength --fail-on-weak --emit-cert release_gate.cert.json }
if ($LASTEXITCODE -eq 0) { cargo run -p axiom-cli -- audit-cert release_gate.cert.json --require-strong }
```

*(Append `--pin-solver-sha256 <hex>` to `doctor`, `verify`, and `audit-cert` when verifying against a pinned Z3 build.)*

### Checking a release candidate locally

The commands above cover the self-hosted policy. For a release candidate, use the full module list in [`verify-before-release`](.github/workflows/release.yml). Verify with `--strict --check-contract-strength --fail-on-weak --emit-cert` and audit the resulting certificate with `--require-strong`. Check the CLI version, [Action default](action.yml), [Action driver](.github/actions/axiom-verify/run_action.py), [extension manifest](editors/vscode-axiom/package.json) and [changelog](CHANGELOG.md) against the workspace version.

Use [Action source mode](docs/GITHUB_ACTION.md#quickstart) to exercise the current checkout before building release assets. Run the [MCP protocol checks](tools/mcp_verify/README.md#offline-protocol-tests) and [offline Agent example](examples/mcp_credit_agent/README.md#set-up-once) with the candidate CLI and a pinned solver. The hosted workflow separately checks the four platform archives, standalone skills archive, proof certificate and six SHA-256 files. It tests installation from published assets on Windows and Linux after publication.

## Key Engineering Rules

These rules are mandatory for every contribution (full details in [AGENTS.md](AGENTS.md) and [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md)):

1. **Contract Lock (No Spec Weakening)**
   When fixing a failing proof or counterexample, do **not** weaken `requires`, `ensures`, or `invariant` clauses or alter function signatures unless the change explicitly targets the specification and is justified in the PR description. Fix the implementation or report the specification conflict.
2. **Fail-Closed Verification & Floats**
   - `axiom verify` must fail closed on `ParseError`, `TypeError`, `EffectViolation`, `UnresolvedHole`, `ContractViolation`, `VacuousContract`, `Unknown`, and `Skipped` (when `has_contracts == true`).
   - IEEE-754 `Float` is **not** verified soundly under Z3's `Real` theory; contracted functions transitively tainted by `Float` return `SmtResult::Skipped`. Use fixed-point `Decimal` (`i64` micros) for exact-precision contracted logic. Mixing `Decimal` and `Float` is a `TypeError`.
   - Never pass `--unsafe-unverified` to `emit-rust` or `run` in production workflows or CI gates.
3. **No `Expr::Raw` in Contracted Functions**
   `Expr::Raw` is rejected inside any function that carries `requires` or `ensures`.
4. **Explicit Effects Only**
   Side effects must be declared with module-level `effect` declarations and listed in `with [EffectName]` on every caller. Direct calls to `std::`, `core::`, or `alloc::` are rejected as `EffectError::DisallowedExternalCall`.
5. **Verification Profile Updates**
   Whenever SMT encoding semantics change, update `CURRENT_VERIFICATION_PROFILE` in `crates/axiom-db/src/lib.rs` (currently `axiom-smt-v17-ordered-match-and-wrapped-invariants`) so stale cached receipts are invalidated and re-verified. Never bypass `SealedSolverBinary` SHA-256 sealing or `VerificationReceipt::is_currently_valid_proved`.
6. **Keep PRs Scoped**
   Modify only the files needed for your task. Do **not** commit untracked temporary files or unrelated `graphify-out/` churn. Use explicit `git add <files>` rather than `git add -A`.

## Contribution Workflow

1. Fork the repository and create a focused branch off `master`.
2. Make your changes following the language and verification rules in [docs/SPECIFICATION.md](docs/SPECIFICATION.md) and [AGENTS.md](AGENTS.md).
3. Add or update unit/integration tests covering your change (including fail-closed edge cases where applicable).
4. Run the full local check sequence above.
5. Open a pull request using the PR template and note whether [CHANGELOG.md](CHANGELOG.md) or `CURRENT_VERIFICATION_PROFILE` needs an update.

## License

By contributing to Axiom, you agree that your contributions will be licensed under the [MIT License](LICENSE).
