# AGENTS.md

Onboarding and operating rules for AI agents working in the **Axiom** repository.

## 1. Repository Commands

The Cargo workspace uses `resolver = "2"` and requires Rust 1.85 or newer. CI runs the full workspace tests with Z3 on Ubuntu and Windows using Rust 1.85.0 and stable. Formatting and Clippy with `-D warnings` run on stable. See [.github/workflows/ci.yml](.github/workflows/ci.yml) and [local MSRV checks](CONTRIBUTING.md#minimum-supported-rust-version).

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
axiom verify <paths>... [--json] [--format <text|json|sarif>] [--strict] [--check-contract-strength] [--fail-on-weak] [--max-mutants <n>] [--emit-cert <path>] [--pin-solver-sha256 <hex>]
axiom audit-cert <cert.json> [--base-dir <dir>] [--require-strong] [--pin-solver-sha256 <hex>] [--json]
axiom lsp
axiom export-smt2 <file> [-o <output>]
axiom extract-holes <file> [--out-dir <dir>]
axiom emit-rust <file> [-o <output>] [--unsafe-unverified]
axiom run <file> [--unsafe-unverified]
axiom export-wit <file> [-o <output>] [--package <pkg>] [--guest-rust] [--unsafe-unverified]
axiom export-ffi <file> --lang <ts|c|rust|rust-adapter> [-o <output>] [--guard <name>] [--self-contained] [--ts-bigint] [--unsafe-unverified]
axiom scaffold <name> [--target <web|native|ffi>] [--out-dir <dir>]
axiom bridge <source> --target unity --out <dir> [--library-name <name>] [--unsafe-unverified]
axiom db put <file> [--db .axiom/astdb.json]
axiom db export <hash> [--db .axiom/astdb.json] [--out <file>]
axiom pool status <file> [--db <path>] [--strict] [--json]
axiom pool inspect-candidate <file> --hole <id> --expr <path> [--db <path>] [--strict] [--json]
axiom pool submit <file> --hole <id> --expr <expr_or_path> [--db <path>] [--strict] [--json]
axiom pool assemble <file> [--solutions <json>] [--db <path>] [-o <file>] [--strict]
axiom pool solve <file> --hole <id> [--engine <mock|codex|openai|anthropic|gemini|ollama|openai-compat>] [--model <id>] [--base-url <url>] [--api-key-env <var>] [--temperature <f32>] [--timeout-secs <u64>] [--max-steps 3] [--feedback-mode <full|compact>] [--no-repeat-hints] [--db <path>] [--strict] [--apply] [--json]
axiom solver-info [--json]
```

## 2. Hard Engineering Rules

1. **Contract Lock (No Spec Weakening)**: When fixing a failing proof or counterexample, do **not** weaken `requires`, `ensures`, or `invariant` clauses or alter function signatures unless the user explicitly asks to change the specification. Fix the function body or report the specification conflict.
2. **Fail-Closed Verification**:
   - `axiom verify` hard-fails on `ParseError`, `TypeError` (including duplicate types across records+enums, duplicate record fields, enum variants, effects, effect ops, functions, and params), `EffectViolation`, `UnresolvedHole`, `ContractViolation`, `VacuousContract`, `Unknown`, and `Skipped` (when `has_contracts == true`).
   - Pass `--strict` to require `Proved` (reject `Sampled`).
   - Pass `--check-contract-strength` (or `--fail-on-weak`) and optional `--max-mutants <n>` (default `10`) to run contract falsification / mutation testing (prioritizing `"swap if/else branches"`, `"drop logical negation (!)"`, and `if`-`condition:` boundary flips, with truncation notice in `summary`) and catch weak specifications (`FalsificationStatus::WeakContract`).
   - Pass `--format sarif` for SARIF 2.1.0 CI output (rules `AX001`–`AX009`), `--emit-cert <path>` to emit an offline-auditable `ProofCertificate` (schema `1.0.0`) recording transitive `imported_files` digests and uncapped mutation counts (`mutants_equivalent`, `mutants_total_generated`) by default, and `--pin-solver-sha256 <hex>` on `doctor`, `verify`, and `audit-cert` to pin the expected Z3 binary digest.
   - Use `axiom audit-cert <cert.json> [--base-dir <dir>] [--require-strong] [--pin-solver-sha256 <hex>] [--json]` to audit certificates offline via the self-hosted `cert_audit_allows` kernel (fails closed on unrecorded/tampered `imported_files` or truncated `mutants_total_generated` coverage under `--require-strong`).
   - Multi-file projects use `import "path.ax";` or aliased `import "path.ax" as Alias;` (resolved via `axiom_parser::load_module_with_imports` with 2-pass canonical lowering, cycle checks, and root-dir `LoadError::PathTraversal` checks rejecting absolute and escaping relative imports).
   - Never pass `--unsafe-unverified` to `emit-rust`, `run`, `export-ffi`, `export-wit`, or `bridge` in production workflows (all five share the fail-closed effect, typecheck, hole, and SMT verification gate).
   - `pool inspect-candidate` only inspects the candidate AST. Check `parse_rejection` and `ast_digest` in the JSON response and require a separate strict submission for proof.
   - `axiom pool` enforces effect and typecheck gates on `submit`, `assemble`, and auto-heal candidates and supports multi-file `import`s via `AgentTaskPool::from_file` (comment-preserving `pool assemble --solutions` when entry-file patching applies).
3. **Fail-Closed Floats & Decimal Discipline**:
   - IEEE-754 `Float` is **not** verified soundly under Z3's `Real` theory. Contracted functions transitively tainted by `Float` return `SmtResult::Skipped` (fail-closed) rather than emitting a false proof.
   - `Decimal` is fixed-point (`i64` micros, scale `1_000_000`; use `0.0d` / `d` suffix literals). Mixing `Decimal` and `Float`, or mixing `Decimal` and `Int` with `+`, `-`, or `%`, is rejected with `TypeError` (only `*` and `/` allow `Decimal`/`Int` scaling). Use `Decimal` for monetary or exact-precision contracted logic.
4. **No `Expr::Raw` in Contracted Functions**: `check_function_types_with_ctx` forbids `Expr::Raw` inside functions with `requires` or `ensures`.
5. **Explicit Effects Only**: Side effects require module-level `effect` declarations and `with [EffectName]` on every caller. Direct calls to `std::`, `core::`, or `alloc::` are rejected as `EffectError::DisallowedExternalCall`.
6. **Record Invariants**:
   ```axiom
   type Account = {
       id: Int,
       balance: Decimal,
   } invariant {
       balance >= 0.0d,
   }
   ```
   - `invariant { ... }` clauses may reference fields bare (`balance`) or via `self.` (`self.balance`).
   - Propagated recursively across nested Record fields and `List<Record>` elements, auto-injected as `requires` assumptions for Record parameters, and checked as `ObligationKind::TypeInvariant(type_name)` proof obligations for Record return values, pure call-site arguments, and local `let` Record constructions/updates (incl. type-prefixed `Type { ...base, field: val }` whose `ty_name` is strictly validated against `base`). Supports `Enum(Record)` payloads and structural `Record == Record`.
   - Bounded `List<T>` literals (`[...]`), indexing (`xs[i]`), `len(xs)` / `xs.len()`, `push(xs, v)`, `concat(xs, ys)`, `Option<List<T>>` / `Result<List<T>, E>`, bidirectional `let` type propagation (`let xs = []; xs`, `let x = Option.None; x`), and bounded quantifiers (`forall` / `exists i in start..end { pred }`) encode via Z3 `Seq` theory with `ObligationKind::IndexOutOfBounds` safety obligations; `List<Float>` and `List<String>` fail closed (`Skipped`).
   - Overflow-safe scaled division built-in `mul_div_floor(a, b, c)` computes exact `floor(a * b / c)` for `Int` or `Decimal` `a` (with `Int` `b`, `c`, requiring `c > 0` and returning the same type as `a`), emitting `ObligationKind::DivByZero` and guarded `i64` `ObligationKind::Overflow` checks in Z3 and `i128::div_euclid` in transpiled Rust.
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
   - Never bypass `SealedSolverBinary` SHA-256 sealing (incl. `verify_post_integrity()` after persistent parallel Z3 batches) or `VerificationReceipt::is_currently_valid_proved` checks.
   - Current profile: `axiom-smt-v17-ordered-match-and-wrapped-invariants`. When SMT encoding semantics change, update `CURRENT_VERIFICATION_PROFILE` in `crates/axiom-db/src/lib.rs` so stale receipts are invalidated and re-verified.
9. **Respect Scoped Work**: Only modify files required for your task. Do not commit untracked temp files or unrelated `graphify-out/` churn.

## 3. Workspace Map

| Crate | Purpose |
| :--- | :--- |
| `crates/axiom-ast` | AST types, `TypeEnv`, `ModuleCapabilityMap` (float/external taint), `CallGraph`, 3-way AST merge |
| `crates/axiom-parser` | Lexer, parser, and multi-file `import` resolver (`load_module_with_imports`) for `.ax` source files |
| `crates/axiom-effects` | Effect checking (`UndefinedEffect`, `UndeclaredEffect`, `DisallowedExternalCall`, pure contract enforcement) and handlers |
| `crates/axiom-hole-extractor` | Extracts `?hole` definitions into isolated `HoleTask` v3 JSON contexts (`doc_comment`, reachable-helper pruning, `type_definitions`, `effect_signatures`, `available_helpers`, `local_bindings`) |
| `crates/axiom-smt` | SMT-LIB2 encoder (recursive/nested/call-site/local Record invariants, `Enum(Record)`, structural `Record == Record`, monomorphized `Option<T>`/`Result<T, E>` incl. `Option<List<T>>`/`Result<List<T>, E>`, bounded `List<T>` via Z3 `Seq`, `List<Record>` element invariants, bounded `forall`/`exists`, `mul_div_floor`, `ObligationKind::IndexOutOfBounds`), persistent parallel `SealedSolverBinary` Z3 runner, process watchdog, `if`-condition falsification, and cascade verifier |
| `crates/axiom-diagnostics` | Strict `typecheck` (incl. duplicate-declaration, `Decimal`/`Int` discipline, `mul_div_floor` arity/type checks, strict generic `Option<T>`/`Result<T, E>`/`List<T>`, `RecordUpdate` `ty_name` checks, and bidirectional `let` propagation), 3-function self-hosted `generated_gate_policy.rs`, incremental diagnostics, and pipeline orchestrator returning `DiagnosticReport` |
| `crates/axiom-db` | Content-addressed AST DB (`NodeHash`), commit DAG, task envelopes, receipts, verification profile (`v17`), and `ProofCertificate` (`certificate.rs`) |
| `crates/axiom-vfs` | Lossless comment-preserving formatter (`format_source` in `fmt.rs`, incl. `import` lines, inline contract braces, CRLF normalization on `--check`) and deterministic sync/export between `.ax` source files and `AstDatabase` (`--canonical-ast` idiomatic `if / else if / else` projection) |
| `crates/axiom-agent-pool` | `AgentTaskPool`, `VerifiedWorkspace`, CAS rebase, `CasEvent`, auto-heal loop with comment-preserving `--apply` patcher, `parse_strict_expr` gating, and zero-dep universal LLM engine (`llm.rs`: `openai`, `anthropic`, `gemini`, `ollama`, `openai-compat`) |
| `crates/axiom-transpiler` | Transpiles verified, hole-free Axiom AST to Rust (recursive `Pattern::Variant` typing, scoped `RecordUpdate`, strict `Decimal`/`Int`, `Vec<T>` lists & bounded `forall`/`exists` quantifiers, `non_fmt_panics`-safe assertions, warning-free `__` lint allows, erases `ghost fn`) |
| `crates/axiom-ffi-gen` | Generates TypeScript declarations (incl. `--ts-bigint`), C headers, Rust C-ABI glue, and fail-closed zero-shim standalone C-ABI adapter (rejects 0-export modules, erases `ghost fn`) |
| `crates/axiom-wit` | Generates WebAssembly Component Model (`.wit`) interfaces (`type decimal = s64;`) and guest Rust glue (erases `ghost fn`) |
| `crates/axiom-cli` | `axiom` CLI binary, `audit-cert`, SARIF 2.1.0 output (also integrated in official `action.yml`), async stdio `axiom lsp` (`definition`, `completion`, `documentSymbol`, live `AX003`), and Unity bridge generator (`bridge.rs`) |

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
