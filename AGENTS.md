# AGENTS.md

Onboarding and operating rules for AI agents working in the **Axiom** repository.

## 1. Repository Commands

This workspace is a Cargo workspace (`resolver = "2"`). CI enforces formatting, clippy with `-D warnings`, and full workspace tests on Ubuntu and Windows with Z3 installed (see `.github/workflows/ci.yml`).

### PowerShell 5.1 (Windows)

Windows PowerShell 5.1 does **not** support `&&` or `||`. Chain steps with `;` and check `$LASTEXITCODE`.

```powershell
# Format check
cargo fmt --all -- --check

# Clippy (warnings are errors)
cargo clippy --workspace --all-targets -- -D warnings

# Run all workspace tests (requires Z3 for full proof tests)
cargo test --workspace

# Build CLI
cargo build -p axiom-cli

# Common CI gate sequence
cargo fmt --all -- --check; if ($LASTEXITCODE -eq 0) { cargo clippy --workspace --all-targets -- -D warnings }; if ($LASTEXITCODE -eq 0) { cargo test --workspace }
```

### POSIX Shell (Linux / macOS)

```bash
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

### Axiom CLI Commands

```text
axiom check <file>
axiom doctor [--json] [--pin-solver-sha256 <hex>]
axiom fmt <paths>... [--check] [--canonical-ast]
axiom verify <paths>... [--json] [--format <text|json|sarif>] [--strict] [--check-contract-strength] [--fail-on-weak] [--emit-cert <path>] [--pin-solver-sha256 <hex>]
axiom audit-cert <cert.json> [--base-dir <dir>] [--require-strong] [--pin-solver-sha256 <hex>] [--json]
axiom lsp
axiom export-smt2 <file> [-o <output>]
axiom extract-holes <file> [--out-dir <dir>]
axiom emit-rust <file> [-o <output>] [--unsafe-unverified]
axiom run <file> [--unsafe-unverified]
axiom export-wit <file> [-o <output>] [--package <pkg>]
axiom export-ffi <file> --lang <ts|c|rust> [-o <output>] [--guard <name>]
axiom scaffold <name> [--target <web|native|ffi>] [--out-dir <dir>]
axiom bridge <source> --target unity --out <dir> [--library-name <name>]
axiom db put <file> [--db .axiom/astdb.json]
axiom db export <hash> [--db .axiom/astdb.json] [--out <file>]
axiom pool status <file> [--db <path>] [--strict] [--json]
axiom pool submit <file> --hole <id> --expr <expr_or_path> [--db <path>] [--strict] [--json]
axiom pool assemble <file> [--solutions <json>] [--db <path>] [-o <file>] [--strict]
axiom pool solve <file> --hole <id> [--engine <mock|codex|openai|anthropic|gemini|ollama|openai-compat>] [--model <id>] [--base-url <url>] [--api-key-env <var>] [--temperature <f32>] [--timeout-secs <u64>] [--max-steps 3] [--db <path>] [--strict] [--json]
axiom solver-info [--json]
```

## 2. Hard Engineering Rules

1. **Contract Lock (No Spec Weakening)**: When fixing a failing proof or counterexample, do **not** weaken `requires`, `ensures`, or `invariant` clauses or alter function signatures unless the user explicitly asks to change the specification. Fix the function body or report the specification conflict.
2. **Fail-Closed Verification**:
   - `axiom verify` hard-fails on `ParseError`, `TypeError` (including duplicate types across records+enums, duplicate record fields, enum variants, effects, effect ops, functions, and params), `EffectViolation`, `UnresolvedHole`, `ContractViolation`, `VacuousContract`, `Unknown`, and `Skipped` (when `has_contracts == true`).
   - Pass `--strict` to require `Proved` (reject `Sampled`).
   - Pass `--check-contract-strength` (or `--fail-on-weak`) to run contract falsification / mutation testing (prioritizing `"swap if/else branches"` and `"drop logical negation (!)"`) and catch weak specifications (`FalsificationStatus::WeakContract`).
   - Pass `--format sarif` for SARIF 2.1.0 CI output (rules `AX001`–`AX009`), `--emit-cert <path>` to emit an offline-auditable `ProofCertificate` (schema `1.0.0`), and `--pin-solver-sha256 <hex>` on `doctor`, `verify`, and `audit-cert` to pin the expected Z3 binary digest.
   - Use `axiom audit-cert <cert.json> [--base-dir <dir>] [--require-strong] [--pin-solver-sha256 <hex>] [--json]` to audit certificates offline via the self-hosted `cert_audit_allows` kernel.
   - Never pass `--unsafe-unverified` to `emit-rust` or `run` in production workflows.
3. **Fail-Closed Floats & Decimal Isolation**:
   - IEEE-754 `Float` is **not** verified soundly under Z3's `Real` theory. Contracted functions transitively tainted by `Float` return `SmtResult::Skipped` (fail-closed) rather than emitting a false proof.
   - `Decimal` is fixed-point (`i64` micros, scale `1_000_000`). Mixing `Decimal` and `Float` is rejected with `TypeError`. Use `Decimal` for monetary or exact-precision contracted logic.
4. **No `Expr::Raw` in Contracted Functions**: `check_function_types_with_ctx` forbids `Expr::Raw` inside functions with `requires` or `ensures`.
5. **Explicit Effects Only**: Side effects require module-level `effect` declarations and `with [EffectName]` on every caller. Direct calls to `std::`, `core::`, or `alloc::` are rejected as `EffectError::DisallowedExternalCall`.
6. **Record Invariants**:
   ```axiom
   type Account = {
       id: Int,
       balance: Decimal,
   } invariant {
       balance >= 0.0,
   }
   ```
   - `invariant { ... }` clauses may reference fields bare (`balance`) or via `self.` (`self.balance`).
   - Auto-injected as `requires` assumptions for Record parameters and as `ensures` proof obligations (`ObligationKind::TypeInvariant(type_name)`) for Record return values.
7. **Ghost Functions (`ghost fn`)**:
   ```axiom
   ghost fn total_balance(a: Account, b: Account) -> Decimal {
       a.balance + b.balance
   }
   ```
   - `ghost fn` cannot declare `with [...]` effects.
   - Calling a `ghost fn` from a non-ghost function body is rejected with `TypeError`.
   - Calling a `ghost fn` from `requires`, `ensures`, `invariant`, or another `ghost fn` body is allowed.
   - `ghost fn` is completely erased (omitted) in `axiom-transpiler`, `axiom-ffi-gen`, `axiom-wit`, and Unity bridge codegen.
8. **Verification Profile & Solver Provenance**:
   - Never bypass `SealedSolverBinary` SHA-256 sealing or `VerificationReceipt::is_currently_valid_proved` checks.
   - When SMT encoding semantics change, update `CURRENT_VERIFICATION_PROFILE` in `crates/axiom-db/src/lib.rs` so stale receipts are invalidated and re-verified.
9. **Respect Scoped Work**: Only modify files required for your task. Do not commit untracked temp files or unrelated `graphify-out/` churn.

## 3. Workspace Map

| Crate | Purpose |
| :--- | :--- |
| `crates/axiom-ast` | AST types, `TypeEnv`, `ModuleCapabilityMap` (float/external taint), `CallGraph`, 3-way AST merge |
| `crates/axiom-parser` | Lexer and parser for `.ax` source files |
| `crates/axiom-effects` | Effect checking (`UndefinedEffect`, `UndeclaredEffect`, `DisallowedExternalCall`) and handlers |
| `crates/axiom-hole-extractor` | Extracts `?hole` definitions into isolated `HoleTask` JSON contexts |
| `crates/axiom-smt` | SMT-LIB2 encoder, `SealedSolverBinary` Z3 runner, process watchdog, internal sampler, cascade verifier |
| `crates/axiom-diagnostics` | Static `typecheck` (incl. duplicate-declaration checks), 3-function self-hosted `generated_gate_policy.rs`, and pipeline orchestrator returning `DiagnosticReport` (with `obligations` & `falsification`) |
| `crates/axiom-db` | Content-addressed AST DB (`NodeHash`), commit DAG, task envelopes, receipts, verification profiles, and `ProofCertificate` (`certificate.rs`) |
| `crates/axiom-vfs` | Lossless comment-preserving formatter (`format_source` in `fmt.rs`) and deterministic sync/export between `.ax` source files and `AstDatabase` (`--canonical-ast` idiomatic `if / else if / else` projection) |
| `crates/axiom-agent-pool` | `AgentTaskPool`, `VerifiedWorkspace`, CAS rebase, `CasEvent`, auto-heal loop, and zero-dep universal LLM engine (`llm.rs`: `openai`, `anthropic`, `gemini`, `ollama`, `openai-compat`) |
| `crates/axiom-transpiler` | Transpiles verified, hole-free Axiom AST to Rust (erases `ghost fn`) |
| `crates/axiom-ffi-gen` | Generates TypeScript declarations, C headers, and Rust C-ABI glue (erases `ghost fn`) |
| `crates/axiom-wit` | Generates WebAssembly Component Model (`.wit`) interfaces (erases `ghost fn`) |
| `crates/axiom-cli` | `axiom` CLI binary, `audit-cert`, SARIF 2.1.0 output, stdio `axiom lsp`, and Unity bridge generator (`bridge.rs`) |

## 4. Agent Skills (`skills/`)

| Skill | Role |
| :--- | :--- |
| `skills/axiom-pipeline/SKILL.md` | End-to-end automated pipeline: Architect -> `extract-holes` -> Worker -> `verify --strict --check-contract-strength` -> Healer |
| `skills/axiom-interactive/SKILL.md` | Two-stage human-in-the-loop contract review and hole filling |
| `skills/axiom-architect/SKILL.md` | ADT, Record `invariant`, `ghost fn`, Effect, Contract, and `?hole` skeleton design |
| `skills/axiom-worker/SKILL.md` | Minimal-context single-expression `?hole` implementation |
| `skills/axiom-healer/SKILL.md` | Counterexample and per-obligation (`ObligationReport`) repair SOP |
| `skills/axiom-healer/errors.md` | Progressive-disclosure error lookup table (`DiagnosticStatus`, `ObligationKind`, `WeakContract`, `CasEvent`, ghost-call violations) |

See [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md) for the Trusted Computing Base and proof boundary.
