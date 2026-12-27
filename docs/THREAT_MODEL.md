# Axiom Threat Model & Trusted Computing Base

This document defines Axiom's **Trusted Computing Base (TCB)**, security invariants, residual risks, and an explicit boundary of what formal verification **does** and **does not** prove.

---

## 1. Security Objectives

1. **No False Proofs**: A function MUST NOT be marked `Proved` if its verification used unsound approximations, an unsatisfiable precondition (vacuity), an ill-formed specification, a crashed/tampered solver binary, or unverified external calls.
2. **Evidence Provenance & Freshness**: Every committed proof receipt MUST be cryptographically bound to the exact AST candidate, obligation hash, solver binary SHA-256, solver version, and `CURRENT_VERIFICATION_PROFILE`.
3. **Fail-Closed Gates**: Missing solvers, timeouts, non-zero exit codes, floating-point taint, unknown external calls, and stale receipts MUST block promotion instead of silently succeeding.
4. **Effect & Boundary Containment**: Pure contracted logic cannot invoke undeclared side effects or raw host namespaces (`std::`, `core::`, `alloc::`).
5. **Spec Strength Visibility**: Detect trivially weak or vacuous-feeling contracts where mutated bodies still pass verification.

---

## 2. Trusted Computing Base (TCB)

Any bug in the components below can compromise soundness or integrity even when Z3 returns `unsat`:

| Component | Location | Trust Assumption & Implemented Controls |
| :--- | :--- | :--- |
| **Parser & AST** | `crates/axiom-parser`, `crates/axiom-ast` | Correctly lowers `.ax` syntax (including `requires`, `ensures`, `invariant`, `ghost fn`, and aliased `import "path.ax" as Alias;` via 2-pass canonical lowering) into unambiguous AST nodes without silently dropping clauses or types. `load_module_with_imports` enforces cycle checks and root-dir path-traversal containment (`LoadError::PathTraversal`), rejecting absolute and escaping relative `import` paths. |
| **Static Type & Effect Checkers** | `crates/axiom-diagnostics/src/typecheck.rs`, `crates/axiom-effects/src/checker.rs` | Rejects duplicate declarations (types across shared records+enums namespace, record fields, enum variants, effects, effect operations, functions, and parameters on functions/effect ops), enforces strict `Option<T>` / `Result<T, E>` / `List<T>` generic arity, typed constructor inference, bidirectional `let` type propagation (`let xs = []; xs`, `let x = Option.None; x`), recursive wildcard unification, `RecordUpdate` `ty_name` validation for `Type { ...base, field: val }` against `base`, nested `match` pattern binding/exhaustiveness, and strict `BinaryOperator::Is` typing (preserving user-defined enum shadowing), rejects `Expr::Raw` in contracted functions, rejects `Decimal` + `Float` mixing and mixed `Decimal`/`Int` `+`/`-`/`%` (allowing `*`/`/` scaling only), forbids calling `ghost fn` from non-ghost bodies, forbids effects on `ghost fn` and inside `requires`/`ensures`/`invariant` clauses, and rejects undefined/undeclared effects and `std::`/`core::`/`alloc::` host calls. `emit-rust`, `run`, `export-ffi`, `export-wit`, `bridge`, and `axiom pool` enforce both effect and typecheck gates (code emission also enforces unresolved-hole and SMT proof gates unless `--unsafe-unverified` is explicitly supplied). |
| **SMT-LIB2 Encoder** | `crates/axiom-smt/src/smtlib2.rs` | Faithfully encodes Axiom semantics into SMT-LIB2: 64-bit signed `Int` bounds (`I64_MIN..=I64_MAX`), fixed-point `Decimal` scale guards (`1_000_000` micros), functional Record encoding (flattening, structural `Record == Record`, `RecordUpdate`, `Match`, local `let` with parallel shadowing groups and cycle guard), recursive/nested/call-site/local `let` Record invariants, topologically ordered non-recursive `Enum` datatype encoding (including `Enum(Record)` payloads, namespaced constructors/accessors, and guarded `i64` payload bounds; fail-closed skip for recursive / `Float` / `String` payloads), monomorphized `Option<T>` / `Result<T, E>` (including `Option<List<T>>` / `Result<List<T>, E>`), bounded `List<T>` via Z3 `Seq` theory (literals, `xs[i]`, `len(xs)` / `xs.len()`, `push(xs, v)`, `concat(xs, ys)`, `List<Record>` element invariants, refutation-only bounded-`Seq` witness fallback; fail-closed skip for `List<Float>` / `List<String>`), bounded `forall` / `exists i in start..end { pred }` quantifiers, hygienic call inlining, `RequiresWellFormedness`, `PreconditionSatisfiability`, arithmetic safety (`DivByZero`, `Overflow`, `DecimalScale`), `IndexOutOfBounds`, `EnsuresClause(i)`, and `TypeInvariant(type_name)`. |
| **Z3 Binary Sealing & TOCTOU Sandbox** | `crates/axiom-smt/src/z3_solver.rs`, `crates/axiom-smt/src/process_supervisor.rs` | Copies Z3 into `<temp_dir>/axiom_sealed_solvers/<sha256>/z3[.exe]`, marks it read-only (`0o500` on Unix, `readonly` on Windows), coordinates creation with an OS kernel exclusive file lock (`LockFileEx` / `flock`), verifies SHA-256 before and after execution (`verify_post_integrity()`, including after persistent parallel Z3 batches), enforces hard deadline watchdogs, and fails closed on any non-zero exit code or stderr error (including in `Z3PersistentWorker`). |
| **Verification Receipts, Certificates & Profile Hashing** | `crates/axiom-db/src/lib.rs`, `crates/axiom-db/src/certificate.rs`, `crates/axiom-diagnostics/ax/gate_policy.ax` | Content-addressed receipts (`#rcpt_<sha256>`) bind `candidate_hash`, `proof_level`, `solver`, `solver_version`, `solver_sha256` (64 hex chars), `obligations_checked`, `proof_obligation_hash`, `verification_profile_hash`, and `attested_commit_hash`. Offline-auditable `ProofCertificate` artifacts (schema `1.0.0`) seal canonical JSON digests and source hashes, enforced by the self-hosted `cert_audit_allows` kernel (`generated_gate_policy.rs`). Current profile: `axiom-smt-v15-option-result-list-and-bidirectional-let` (bumped from `v14`). Receipts failing `is_currently_valid_proved` are downgraded to `Unverified` and re-queued. |
| **Transpiler & Codegen Backends** | `crates/axiom-transpiler`, `crates/axiom-ffi-gen`, `crates/axiom-wit`, `crates/axiom-cli/src/bridge.rs` | Preserves semantic equivalence between verified Axiom AST and generated Rust/C/TS/WIT/Unity artifacts (including `i64` micro-scaled `Decimal` representation, recursive `Pattern::Variant` typing, scoped `RecordUpdate`, strict rejection of mixed `Decimal`/`Int` `+`/`-`/`%`, fail-closed 0-export standalone zero-shim C-ABI Rust adapter, `--ts-bigint` TS output, warning-free `__` lint allows, and WIT `decimal` alias/guest glue), emits runtime `debug_assert!` checks for non-ghost-calling Record parameter and return invariants in Rust, and completely erases `ghost fn` declarations and any contract clauses that call `ghost fn` from all emitted targets. |
| **Host OS, Rust Compiler & Hardware** | External | Kernel process isolation, filesystem permissions, `rustc`, and target CPU execution are outside Axiom's control. |

### Defense-in-Depth Details

#### 2.1 Solver Binary Integrity & TOCTOU Mitigation
- `SealedSolverBinary::seal_from_path` hashes the source executable, acquires an OS-level lock (failing closed on timeout), publishes via temp-file + atomic rename with a "never clobber a valid winner" check, and executes version probe, well-formedness check, vacuity check, and proof query against the **sealed** path.
- After Z3 returns `unsat`, `verify_post_integrity()` re-hashes the sealed binary; any mismatch returns `SmtResult::Unknown` rather than `Proved`.
- `axiom-smt` invokes Z3 with `-in -smt2 -model -t:<timeout_ms>` and strips explicit `(get-model)` so `unsat` exits cleanly with status `0` and any non-zero exit (OOM, SIGSEGV, crash) is rejected fail-closed.
- When Z3 is installed/sealed, solver execution errors never fall back to `internal_solver` (`Sampled`): they return `SmtResult::Unknown` (preserving stderr/crash/timeout diagnostics and recording `ObligationOutcome::Unknown`), while unsupported SMT encodings return `SmtResult::Skipped`. `internal_solver` is strictly reserved for environments where no Z3 executable is found. `verify_module` delegates to the parallel persistent sealed Z3 worker pool (`verify_module_with_obligations`) so code-emission gates share the single binary seal and post-batch integrity verification.

#### 2.2 Residual Risk: Unverified `AXIOM_Z3_PATH` Trust (Mitigated via Pinning)
- Sealing guarantees the binary did not change *between* hashing and execution (TOCTOU) and records its SHA-256 digest in receipts and `ProofCertificate` artifacts. It does **not** by itself verify an upstream vendor signature on an arbitrary binary supplied via `AXIOM_Z3_PATH`.
- **Mitigation (`1.0.0`)**: Production CI and release environments can enforce an expected Z3 SHA-256 digest directly with `--pin-solver-sha256 <hex>` on `axiom doctor`, `axiom verify`, and `axiom audit-cert`. Discover the sealed digest with `axiom solver-info --json`; any mismatch fails closed.

#### 2.3 Float Fail-Closed & Decimal Isolation
- IEEE-754 floating-point arithmetic (NaN, Inf, `-0.0`, rounding, non-associativity) diverges from Z3's mathematical `Real` theory.
- `ModuleCapabilityMap` computes transitive float taint across call graphs. Contracted functions that transitively touch `Float` return `SmtResult::Skipped` (fail-closed), blocking false `Proved` results.
- `Decimal` is modeled and transpiled as exact 64-bit integer micros (`1_000_000`). Contextual literal refinement allows finite float literals directly adjacent to a `Decimal` operand to refine to fixed-point micros, whereas `Float` variables or non-literal `Float` expressions remain strictly forbidden with `Decimal` (hard `TypeError`). Mixing `Decimal` and `Int` with `+`, `-`, or `%` is likewise rejected (only `*` and `/` allow `Decimal`/`Int` scaling).

#### 2.4 Verification Receipt Integrity
- Receipt validity (`VerificationReceipt::is_currently_valid_proved`) requires all four conditions:
  1. `proof_level == ProofLevel::Proved`
  2. `verification_profile_hash == current_verification_profile_hash()`
  3. `solver_sha256` is present and consists of 64 valid hex digits
  4. `solver_version` is non-empty and not `"unknown"`
- Legacy receipts (e.g., Schema v3 without `solver_sha256` or receipts from older verification profiles) are invalidated and re-added to `pending_holes` for re-verification.

#### 2.5 Effect & FFI Boundaries
- `axiom-effects` rejects undefined effects, undeclared transitive effect calls, and raw `std::` / `core::` / `alloc::` calls in Axiom bodies.
- Foreign code invoked through declared `effect` handlers, generated C-ABI/FFI glue, WIT components, or Unity P/Invoke bridges sits **outside** the SMT proof boundary. Axiom enforces the signature and type marshaling generated at the boundary, not the internal behavior of host implementations.
- `ghost fn` declarations are proof-only: they cannot declare effects, cannot be called from runtime function bodies, and are erased (along with any contract clauses that call `ghost fn`) from transpiled/FFI/WIT/Unity outputs so they cannot introduce runtime side effects or ABI drift.
- In `axiom-transpiler`, non-ghost-calling Record parameter and return `invariant` clauses are emitted as runtime `debug_assert!` checks, providing defense-in-depth parity between SMT proof obligations and debug/test Rust execution.

#### 2.6 Spec-vs-Intent Gap & `--check-contract-strength`
- A mathematically sound proof only verifies that the implementation satisfies the **written** contract — not that the written contract captures human/business **intent**. Overly weak postconditions (e.g., `ensures { result == result }` or `ensures { true }`) or redundant checks can produce a genuine `Proved` status while allowing buggy implementations.
- **Defense**: Run `axiom verify <file> --check-contract-strength [--max-mutants <n>]` (combinable with `--json`, `--format sarif`, `--fail-on-weak`, and `--strict`). It mutates the function body — including arithmetic, comparison, literal, negation, constant-zero, unit-`Enum` variant substitutions (including inside `Match` arm bodies), `RecordInit`, `RecordUpdate`, `Call` argument expressions, plus high-priority `"swap if/else branches"` (desugared `Bool` `match`), `"drop logical negation (!)"`, and **`if`-condition boundary/comparison flips (`condition: ...`)** prioritized ahead of `max_mutants` (default `10`, with explicit `(truncated from N generated)` notice in `summary` and `mutants_total_generated`) — and re-verifies each mutant against the contract:
  - `FalsificationStatus::Strong`: every tested mutant was killed (rejected by verification).
  - `FalsificationStatus::WeakContract`: one or more mutants survived (`surviving_mutants: Vec<SurvivingMutant>` with `{ mutation, mutated_expr, proof_level }`), printing a `WEAK CONTRACT WARNING` in human output.
  - `FalsificationStatus::Skipped`: falsification could not run (e.g., no contracts or unsupported construct).
- Mutation falsification improves confidence that contracts are non-trivial, but it is heuristic (bounded by the generated mutant set) and cannot replace human specification review.

#### 2.7 Offline-Auditable Proof Certificates (`ProofCertificate` & `cert_audit_allows`)
- `axiom verify ... --emit-cert <path>` writes a deterministic `ProofCertificate` JSON artifact (schema `1.0.0`, defined in `crates/axiom-db/src/certificate.rs`) recording `axiom_version`, `verification_profile`, `verification_profile_hash`, solver provenance (`name`, `version`, `sha256`), per-file `source_sha256`, transitive `imported_files` digests, merged `ast_module_hash`, per-function verification and falsification summaries (including `mutants_equivalent` and `mutants_total_generated`, with uncapped mutation testing by default when `--max-mutants` is omitted), and a canonical self-integrity `certificate_sha256` (computed with `certificate_sha256` cleared).
- `axiom audit-cert <cert.json> [--base-dir <dir>] [--require-strong] [--pin-solver-sha256 <hex>] [--json]` audits the certificate offline without re-running Z3, feeding 7 boolean facts (`integrity_ok`, `profile_matches`, `solver_hash_ok`, `files_match`, `all_proved`, `require_strong`, `all_strong`) into the self-hosted `cert_audit_allows` gate policy (`crates/axiom-diagnostics/ax/gate_policy.ax`, Z3-proved with `15/15` mutants killed and verified against a 128-case exhaustive truth table).
- Completeness checks require every recorded file to include `ast_module_hash`, require every function in `merged_module.functions` to appear in `file.functions` with matching `has_contracts` (rejecting empty function lists, omitted functions, and `has_contracts: false` downgrades), and require `mutants_total_generated` to be present for every contracted function under `--require-strong`.
- Any tampered digest, unrecorded/modified imported dependency, missing `ast_module_hash`, omitted or downgraded function entry, stale profile, unpinned/mismatched solver SHA-256, modified source file, non-`Proved` function, or missing/weak/truncated (`mutants_tested + mutants_equivalent < mutants_total_generated`) contract-strength result under `--require-strong` fails closed with a non-zero exit code.
- **Note**: Offline auditing proves artifact integrity and consistency with the recorded Z3 run against the current source files; it does **not** independently re-check the SMT proof without Z3 or eliminate trust in the original solver binary (use `--pin-solver-sha256` to bind it).

#### 2.8 Untrusted LLM Synthesis & Secret-Safe Transport (`v1.1.0`)
- **Strict TCB Separation**: Universal LLM synthesis engines (`openai`, `anthropic`, `gemini`, `ollama`, `openai-compat`, `codex`) in `crates/axiom-agent-pool/src/llm.rs` sit strictly **outside** the Trusted Computing Base. Every candidate expression returned by an LLM is treated as completely untrusted input and must pass the exact same parser, static type/effect checker, Z3 formal proof, and fail-closed CAS commit gate (`--strict`). A hallucinating, prompt-injected, or compromised model can cause synthesis retries or failure, but cannot forge a `Proved` receipt or weaken a contract.
- **Zero-Dependency Secret-Safe Transport**: Plain `http://` endpoints (such as local Ollama) use pure Rust `std::net::TcpStream` HTTP/1.1; `https://` endpoints use a supervised OS `curl --config -` subprocess fed exclusively over `stdin` with hard timeouts.
- **No Secret Leakage**: API keys (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY` / `GOOGLE_API_KEY`, `AXIOM_LLM_API_KEY`, or custom `--api-key-env`) are **never** passed in process `argv` (avoiding process-table exposure) and **never** placed in URL query strings (`gemini` authenticates exclusively via the `x-goog-api-key` HTTP header). Configured secret values are redacted from all error messages and diagnostic output before display.

#### 2.9 `v1.2.0` Soundness Hardening Summary
- **Transpiler & Gate Parity**: Fixed recursive `Pattern::Variant` typing and scoped `RecordUpdate` in `axiom-transpiler`, rejected mixed `Decimal`/`Int` `+`/`-`/`%` across typecheck and transpiler, and gated `emit-rust`/`run` on both effect and type checks.
- **Recursive / Nested / Call-Site / Local Record Invariants**: Invariants propagate recursively through nested Record fields, pure callee call sites, and local `let` Record constructions/updates (including `Enum(Record)` payloads and structural `Record == Record` equality).
- **Persistent Parallel Z3 Integrity**: Batched persistent Z3 worker execution enforces `verify_post_integrity()` SHA-256 verification after batch completion; any tamper or error fails closed as `Unknown`.
- **Zero-Shim Standalone C-ABI Adapter**: `axiom-ffi-gen` emits self-contained Rust C-ABI adapters (`generate_standalone_c_abi_rust_adapter`) alongside `--ts-bigint` TypeScript bindings and WIT `decimal` alias/guest glue without runtime shims (failing closed on 0-export modules in `v1.3.0`).
- **Pure Contract Effects**: `axiom-effects` rejects effect calls and `std::`/`core::`/`alloc::` host calls inside `requires`, `ensures`, and `invariant` clauses.
- **Round 3 Hardening**:
  - **Fail-Closed Z3 Error & Encoding Path**: When Z3 is present/sealed, execution errors return `SmtResult::Unknown` (never falling back to `Sampled`), unsupported SMT encodings return `SmtResult::Skipped`, and `verify_module` reuses the parallel persistent sealed Z3 worker pool with post-batch integrity verification.
  - **Unit-Only Enum 4-Byte C-ABI Parity**: `axiom-ffi-gen` emits `#[repr(u32)]` / C `typedef enum` (4 bytes) for unit-only enums matching Unity C# `uint` enums, while retaining tagged-union layout for payload-carrying enums.
  - **`match` Exhaustiveness & `BinaryOperator::Is` Parity**: `axiom-diagnostics/src/typecheck.rs` rejects empty matches and non-exhaustive `Bool`/enum/open-type matches; `BinaryOperator::Is` emits `(_ is Enum__Variant)` in SMT-LIB2 and `matches!` in transpiled Rust for both unit and payload enum variants.
  - **CAS Rebase Effect & Type Recheck**: `AgentTaskPool` re-runs `check_module_effects` and `check_module_types_skip_holes` after `StaleRoot` 3-way merge rebase before `verify_dependent_closure`.
  - **Compilable WIT `--guest-rust` Glue**: `axiom-wit` emits scoped `use exports::...::types::{...}` imports, exact `wit-bindgen` PascalCase Rust type names, and `todo!` trait stubs for effectful world exports.
  - **Fast Static-Only `axiom check` & Code-Emission Gate Consistency**: `axiom check` executes effect and type checks directly without discarding full Z3 runs, and `enforce_code_emission_gate` still runs `check_module_types_skip_holes` when `?hole`s are bypassed with `--unsafe-unverified`.

#### 2.10 `v1.3.0` Soundness & Supply-Chain Hardening Summary
- **Verification Profile `v15`**: Bumped `CURRENT_VERIFICATION_PROFILE` to `axiom-smt-v15-option-result-list-and-bidirectional-let` to invalidate stale `v12`/`v13`/`v14` receipts across monomorphized `Option`/`Result` (including `Option<List<T>>` and `Result<List<T>, E>`), bounded `List<T>` (`Seq` + quantifiers), and bidirectional `let` type propagation (`let xs = []; xs`, `let x = Option.None; x`).
- **Type-Prefixed `RecordUpdate` Validation**: `Expr::RecordUpdate` preserves `ty_name` across the compiler pipeline; `typecheck` strictly validates `Type { ...base, field: val }` against `base`'s resolved type (rejecting mismatched record type annotations).
- **Strict Hole Parsing**: `axiom-agent-pool` parses candidate expressions via `parse_strict_expr`, rejecting malformed `if`/`match` syntax without `Expr::Raw` fallback.
- **Fail-Closed 0-Export `rust-adapter`**: `axiom-ffi-gen` rejects standalone C-ABI adapter generation when a module exposes zero exported functions.
- **Uncontracted Effect Shells**: Effectful shell functions without contracts (`requires`/`ensures`) that invoke contracted pure helpers are skipped by SMT unless contracts are attached directly to the shell; only the pure helpers (and any explicit contracts) sit inside the SMT proof boundary.
- **Official GitHub Action Supply-Chain Controls (`action.yml`)**: Action inputs flow strictly through `env:` (no shell interpolation, no `shell=True`), release archives are verified against published `.sha256` digests, and archive extraction rejects path traversal and escaping symlinks.

---

## 3. What IS Covered by Axiom Proofs

For a pure, hole-free, `Float`-free, `Expr::Raw`-free function with status `Proved` under Microsoft Z3:

- **Precondition Well-Formedness (`RequiresWellFormedness`)**: `requires` clauses are themselves free of undefined operations (e.g., division by zero or overflow inside `requires`).
- **Precondition Satisfiability (`PreconditionSatisfiability`)**: `requires` clauses are logically satisfiable (`sat`), preventing vacuous pseudo-proofs.
- **Postcondition Satisfaction (`EnsuresClause(usize)`)**: For all inputs satisfying `requires` and parameter type invariants (within 64-bit signed `Int` bounds), every `ensures` clause holds.
- **Record Type Invariants (`TypeInvariant(String)`)**: Invariants on Record parameters (and `List<Record>` elements) are assumed as preconditions, and invariants on Record return values (and constructed/updated `List<Record>` elements) are proved as postconditions.
- **Monomorphized `Option<T>` / `Result<T, E>` & Bounded `List<T>` (`v15`)**: Monomorphized `Option<T>` / `Result<T, E>` (including `Option<List<T>>` and `Result<List<T>, E>`), bidirectional `let` type propagation (`let xs = []; xs`, `let x = Option.None; x`), bounded `List<T>` literals (`[...]`), indexing (`xs[i]`), `len(xs)` / `xs.len()`, `push(xs, v)`, and `concat(xs, ys)` are encoded with Z3's `Seq` theory (with refutation-only bounded-`Seq` witness fallback), along with bounded integer quantifiers `forall` / `exists i in start..end { pred }`. Every list indexing operation emits an `ObligationKind::IndexOutOfBounds` safety obligation (`0 <= i && i < len(xs)`).
- **Non-Recursive `Enum` Datatypes**: Enums whose payloads are limited to `Int`, `Decimal`, `Bool`, or other supported non-recursive `Enum`s are encoded as topologically ordered SMT-LIB2 algebraic datatypes (`declare-datatype`) with namespaced constructor/accessor symbols, guarded 64-bit bounds on `Int`/`Decimal` payload fields (both parameters and `Enum`-typed Record fields), and exhaustive `Pattern::Variant` matching (without requiring `_`).
- **Arithmetic Safety**: Absence of division/modulo by zero (`DivByZero`), 64-bit signed integer overflow (`Overflow`), and fixed-point micro-scale hazards (`DecimalScale`) across body, contracts, and transitively inlined pure callees.
- **Call-Site Preconditions**: Pure callees invoked within the function satisfy their own declared `requires` clauses at the call site.
- **Dependent-Closure Cascade Safety**: In `AgentTaskPool` / `VerifiedWorkspace`, concurrent 3-way AST merges re-verify the downstream contracted closure (`verify_dependent_closure`) before committing.

## 4. What IS NOT Covered by Axiom Proofs

- **Specification-to-Intent Equivalence**: Whether `requires` / `ensures` / `invariant` actually express the desired business rules (mitigated partly by `--check-contract-strength` and human review).
- **Floating-Point (`Float`) Contracted Functions**: Fail-closed (`Skipped`) due to IEEE-754 vs. `Real` divergence.
- **Recursive or Unsupported `Enum` / `List` Payloads**: `Enum` definitions containing recursive cycles, `Float`, `String`, or other unsupported payload sorts — as well as `List<Float>` and `List<String>` — are skipped fail-closed rather than emitting unsound SMT encodings.
- **Sampled / Heuristic Results**: `DiagnosticStatus::Sampled` / `ProofLevel::Sampled` only checks a bounded discrete grid. It is **not** a proof and is rejected by `--strict` and `assemble_verified_module()`.
- **Effectful Functions & External Host Code**: Functions performing declared `effect` operations (in particular, **uncontracted `effect` shells calling contracted pure helpers are skipped by SMT unless contracts are attached**), unknown external callees (fail-closed `Skipped` if contracted), and host runtime implementations behind FFI/WIT/Unity boundaries.
- **Non-Linear / Timeout-Bound Formulas**: Queries returning `Unknown` fail closed and carry no proof guarantee.
- **Unverified Overrides**: Artifacts emitted with `--unsafe-unverified` bypass the verification gate entirely.
- **Runtime Resource & Side-Channel Properties**: Memory usage, latency, timing side channels, OS scheduling, power loss, and hardware faults.
- **External LLM Provider Trust & Privacy**: When invoking remote providers via `axiom pool solve`, model availability, endpoint telemetry, and prompt/code confidentiality follow the chosen provider's terms; Axiom verifies only that the returned candidate satisfies the written contract.
- **Compiler / Solver Bugs**: Soundness defects in `axiom-parser`, `axiom-smt`, `axiom-transpiler`, Z3 itself, or `rustc`.
