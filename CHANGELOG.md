# Changelog

All notable changes to Axiom are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Dates for unpublished versions record preparation on `master`.

## [Unreleased]

## [1.4.2] - 2027-01-01

Prepared locally for release. This entry covers changes since `v1.4.0`, including the work originally planned for `1.4.1`, which had no separate tag.

### Added
- The [read-only MCP server](tools/mcp_verify/README.md) now exposes `solver_info`, `extract_holes`, `check_candidate` and `explain_failure` alongside `verify`. Agents can inspect a counterexample and retry without granting the server write access. A candidate proof covers the named hole only.
- The [external Agent example](examples/mcp_credit_agent/README.md) demonstrates a rejected credit implementation, a repair and independent Rust acceptance across 500 cases. Five blind tasks report first proofs, repairs and host outcomes separately. The recorded walkthrough, offline search and blind runs remain distinct evidence sources.
- A shared lock pins Axiom and Z3 binaries by SHA-256. Windows and Linux CI exercise the MCP stdio client, toolchain checks, Rust host and offline evaluation regressions.
- `axiom pool inspect-candidate` exposes candidate AST inspection without submitting a proof. `pool solve` and the [hole evaluator](examples/benchmark_hole_eval/README.md) support compact feedback, with full feedback still the default.
- Paired comparisons cover feedback size, token usage, strict repairs and host acceptance. The four-arm replay varies the `mul_div_floor` hint and permission to call it independently. The historical `no_muldiv` run changed both controls together.

### Changed
- Bounded repair tracks rejected ASTs in context, counterexamples, repeated errors and stop reasons. Duplicate attempts consume the call budget and skip redundant submissions.
- Evaluation reports (schema `5`) distinguish provider usage, estimated input costs, refusals, budget stops and proof failures. The input estimate can differ from billed usage. Offline replays test the workflow only. Live T08 grades holes sequentially, so it cannot measure concurrent speedup.
- Rust callers constructing `HealStepRecord` or `AutoHealOutcome` with struct literals must supply the new fields. Existing serialized outcomes can still be read.
- Aligned workspace packages, the GitHub Action default and the VS Code extension at `1.4.2`. The verification profile remains `axiom-smt-v17-ordered-match-and-wrapped-invariants` and the proof certificate schema remains `1.0.0`.

### Build compatibility
- Raised the workspace minimum supported Rust version from `1.82` to `1.85` to match dependency requirements, including `clap 4.6.10`. CI now tests the workspace with Rust `1.85.0` and Z3 alongside stable Rust. See [local MSRV checks](CONTRIBUTING.md#minimum-supported-rust-version).

### Fixed
- The native survivor example builds on Rust 1.85.0 and preserves the empty event batch’s null pointer and zero length.
- `pool solve --apply` and `pool assemble --solutions` preserve the verified expression's precedence. Filling `2 * ?term` with `x + 1` produces `2 * (x + 1)`.
- Reject changed inputs, incomplete verification evidence and interrupted provider replies. Retain confirmed usage on failed requests and redact credentials in reports.
- Generated `axiom.json` files now take the version from the CLI package.

## [1.4.0] - 2026-12-31

### Added
- **Estimated Prompt Preflight & Ablation Controls (`examples/benchmark_hole_eval/`)**: Added `--budget-mode hard-preflight` (default, enforcing prompt preflight checks and provider `max_tokens`/`maxOutputTokens` caps, e.g. `t01_ns_settlement` `rust-monolith` `27,615 <= 30,000` vs. legacy soft-budget `41,655`), independently selectable ablation controls (`--disable-v3-context`, `--disable-mul-div-floor-hint`, `--forbid-mul-div-floor`, `--disable-repair-hint`), verbatim `failure_kind`/`reason`/`repair_hint` tracing, `summarize_runs.py`, `t06_split.ax`, `test_protocol.py`, and live redacted `gpt-4o-mini` ablation reports.
- **Runnable Pure-Function Wasm → TypeScript Demo (`examples/wasm_ts_demo/`)**: Added end-to-end `escrow_ledger.ax` → `axiom emit-rust` + `axiom export-wit --guest-rust` → `wasm32-wasip2` → `jco transpile` → `tsc --noEmit` → `node --test` pipeline, exercised in a dedicated CI job (`examples-and-benchmarks`).
- **Verification Tooling, Differential Checks & Standard Library Examples**: Added `tools/ordered_differential.py` (`test_ordered_differential.py`), `tools/mcp_verify/` verification MCP server and smoke test, `examples/stdlib/`, `docs/DECIMAL_TYPED_PILOT.md`, `docs/VERIFICATION_MEASUREMENTS.md`, offline `HoleTask` v2 vs. v3 prompt comparator (`examples/benchmark_ab_v13/compare_v2_v3_offline.py`), and atomic 12-asset release + fresh-runner Action verification workflow.
- **Incremental Editor Diagnostics & Proof Coverage Reporting**: Added `crates/axiom-diagnostics/src/editor.rs` with incremental `axiom lsp` diagnostics refreshes, shared batch analysis, and expanded proof coverage reporting.
- **Structured Repair Feedback & Healing-Kind Distinction**: Separated syntax/type repair from SMT counterexample repair (`HealFailureKind`, `HealingKind`), improved targeted repair hints, and rejected leaked credentials and incomplete proofs in `axiom-agent-pool`.

### Changed
- Bumped workspace crate version, VS Code extension version, and pinned GitHub Action default CLI tag to `1.4.0`.
- Bumped `CURRENT_VERIFICATION_PROFILE` to `axiom-smt-v17-ordered-match-and-wrapped-invariants` (invalidating `v16` and earlier receipts by design).

### Fixed
- **Ordered `match` Guards, Wrapped-Input Vacuity & Exact Typed Counterexamples**: Emitted ordered `match` branch guards with independent witness paths, enforced vacuity checks on wrapped invariant-bearing inputs (`Option`/`Result`/`Enum`), preserved exact typed counterexamples (`CounterExample::with_types`) bound to their failing obligation, enforced downstream invariants, and eliminated Rust binding-capture hazards in `axiom-transpiler`.
- **Ubuntu Z3 `4.13.3` `requires_wf` & Seq Lemma Compatibility**: Extended `emit_seq_indexing_lemma_with_guard` for `if/else` (`Bool` `Match`), empty blocks, and bare `Ok`/`Err`/`Some`, added structured `generate_structured_requires_well_formedness_smtlib2` with per-obligation splitting and sound quantifier-free-premise fallback (`weaken_query_to_qf_premises`), and unified `verify_function_in_module` to delegate directly to `verify_function_with_obligations`.
- **Linux `rustup` Symlink & `wit-bindgen` v0.41 Fixes**: Preserved symlink basenames via `os.path.abspath` in `examples/benchmark_hole_eval/run_eval.py` (`find_rustc_bin`/`find_axiom_bin`), capped provider `max_completion_tokens` (`16384` OpenAI/compat, `8192` Gemini), and resolved `wit-bindgen` v0.41 `E0255` type-import collisions in `crates/axiom-wit`.
- **Credential-Leak Rejection & Evaluation Outcome Preservation**: Rejected leaked credentials and incomplete proofs across `axiom-agent-pool`, `axiom-parser`, and `tools/mcp_verify/`, and preserved accurate evaluation outcomes across `examples/benchmark_hole_eval/`.

## [1.3.2] - 2026-12-30

### Added
- **`HoleTask` v3 (`doc_comment` + Reachable-Helper Pruning)**: Added `doc_comment` extraction (`extract_function_doc_comments` / `extract_holes_with_sources`) across `axiom-hole-extractor`, `axiom-cli extract-holes`, and `AgentTaskPool` without changing `axiom-ast::FunctionDecl` (`NodeHash` invariant), plus reachability and type-compatibility pruning for `available_helpers` (cutting `t01_ns_settlement` distractors from 31 to 0 and shrinking `HoleTask` JSON from 14.6 KB to 2.7 KB).
- **Overflow-Safe Built-In `mul_div_floor(a, b, c)`**: Added pure built-in floor multiply-divide across `axiom-ast`, `axiom-effects`, `axiom-diagnostics`, `axiom-smt` (`ObligationKind::DivByZero` for `c > 0`, exact `(div (* a b) c)`, guarded 64-bit `ObligationKind::Overflow`), `axiom-transpiler` (warning-free `i128::div_euclid` with `debug_assert!` guards), `axiom lsp` completions, and differential SMT-vs-Rust tests.
- **Structured `pool submit --json` Diagnostics & Repair Hints**: Added optional `error_kind` and single-line `repair_hint` fields on `SubmitOutcomeDto` (`SubmitOutcomeDto::from_pool_error`, `diagnose_pool_error_hint`) covering ghost calls, Rust `::` paths, tuple/guard `match`, trailing `..base` spread, `if ... then`, `Decimal`/`Int`/`Float` mixing, undeclared effects, and `?hole` / `return` / `fn` traps. Candidate failures now emit structured JSON to stdout while still exiting non-zero.

### Changed
- Bumped workspace crate version, VS Code extension version, and pinned GitHub Action default CLI tag to `1.3.2`.
- Bumped `CURRENT_VERIFICATION_PROFILE` to `axiom-smt-v16-holetask-v3-and-mul-div-floor` (invalidating `v15` and earlier receipts by design).

### Fixed
- **Symbolic `seq.nth` / `seq.len` Ground-Seq Witness Folding (Z3 4.13.3 Compatibility)**: Folded symbolic-index `seq.nth` into nested `ite` expressions and folded `(ite ...)` `seq.len` inside `generate_bounded_seq_precondition_witness_queries` (plus timeout-safe witness fallback in `check_precondition_vacuity_with_runner` / `check_precondition_vacuity_fail_closed`), fixing the `v1.3.1` Ubuntu CI/Release failure on `nested_cell::requires_sat` in `differential_list_seq_operations_match_z3_and_rust`.

## [1.3.1] - 2026-12-29

### Added
- **Independent SMT-vs-Rust Differential Soundness Suites (17 tests)**: Added reusable differential harness (`crates/axiom-transpiler/tests/common/mod.rs`) and 4 suites covering bounded `List<T>` (`differential_list_seq_test.rs`), bounded quantifiers (`differential_quantifier_test.rs`), cross-module `import ... as ...` namespaces & `Type { ...base }` updates (`differential_namespace_test.rs`), and nested `Option<T>`/`Result<T, E>` (`differential_option_result_test.rs`).
- **Fair Budget-Matched A/B Evaluation Suite (`examples/benchmark_ab_v13/`)**: Added 8 multi-constraint `v1.3` tasks with an independent hidden business acceptance suite, `validate_pack.py`, `run_ab.py`, `test_run_ab.py`, and live dual-model results in [`examples/benchmark_ab_v13/REPORT.md`](examples/benchmark_ab_v13/REPORT.md) (`gemini-3.5-flash-lite`: Rust 8/8 hidden vs. Axiom 8/8 hidden, 0 FP, −70.3% completion tokens; `gpt-4o-mini`: Rust 3/8 hidden with 4 false positives vs. Axiom 7/8 hidden with 0 false positives, +50.0 pp lift).
- **GitHub Action Release-Tag Drift Gate**: Added `Verify action.yml default version matches release tag` in `.github/workflows/release.yml` and pinned-version / `latest` drift-warning tests in `.github/actions/axiom-verify/test_run_action.py`.

### Changed
- **Pinned Official GitHub Action Default CLI Version**: Changed `action.yml` `inputs.version.default` and `.github/actions/axiom-verify/run_action.py` `DEFAULT_VERSION` from floating `'latest'` to pinned `'v1.3.1'`; explicit `version: 'latest'` now emits a `::warning::` annotation and Job Summary drift warning.
- Bumped workspace crate version and VS Code extension version to `1.3.1` (retaining `CURRENT_VERIFICATION_PROFILE` `axiom-smt-v15-option-result-list-and-bidirectional-let`).

### Fixed
- **11 Soundness, Transpiler, and SMT Fixes Caught by Differential Testing**:
  - Emitted runtime `debug_assert!` element invariant checks for `List<Record>` and recursive payload invariant checks for `Option<Record>` / `Result<Record, E>` in `axiom-transpiler`.
  - Parenthesized `push`/`concat` block expressions used as operands and fixed `concat(xs, [])` Rust `E0283` inference via `.append(&mut Vec::new())`.
  - Emitted explicit `core::ops::Range::<i64>` for bounded quantifier ranges (preventing silent `i32` overflow) and `|_|` for unused/shadowed binders under `-D warnings`.
  - Qualified user-defined enum `Ok`/`Err` patterns against Rust prelude shadowing and stopped falsely blocking declared `with [...]` effect operations as unknown external callees in `axiom-transpiler`.
  - Guarded `smtlib2.rs` `FieldAccess` datatype shortcut when flattened scalar paths coexist with `List<Record>`, added guarded `Seq` indexing lemmas for `Option`/`Result`-wrapped `push`/`concat`, and reserved a 500ms internal Z3 `-t:` timeout margin before the OS deadline in `z3_solver.rs`.

## [1.3.0] - 2026-12-27

### Added
- **Module Namespaces (`import "path.ax" as Alias;`)**: Added aliased module imports with 2-pass canonical lexical lowering, cycle and path-traversal checks, alias-aware `axiom lsp` support, and `examples/namespaced_demo/` (`common.ax`, `v1.ax`, `v2.ax`, `main.ax`).
- **Native Monomorphized `Option<T>` / `Result<T, E>` & Strict Generics**: Added monomorphized SMT-LIB2 datatypes for `Option<T>`, `Result<T, E>`, and `Unit` payloads — including `Option<List<T>>` and `Result<List<T>, E>` — with strict generic arity/unification checks, nested `match`/`is` support, recursive Record invariant propagation, non-`Copy` transpiler `debug_assert!` safety, and `examples/option_result_demo.ax`.
- **Bounded `List<T>` (Z3 `Seq`), Bounded Quantifiers & Bidirectional `let`**: Added `List<T>` literals (`[...]`), indexing (`xs[i]`), `len(xs)` / `xs.len()`, `push(xs, v)`, `concat(xs, ys)`, bounded `forall` / `exists i in start..end { pred }`, `ObligationKind::IndexOutOfBounds` safety obligations, refutation-only bounded-`Seq` witness fallback, bidirectional `let` type propagation (`let xs = []; xs`, `let x = Option.None; x`), LSP completions, and `examples/list_quantifier_demo.ax`.
- **Official Cross-Platform GitHub Action**: Added [`action.yml`](action.yml) and [`docs/GITHUB_ACTION.md`](docs/GITHUB_ACTION.md) (Ubuntu, macOS, Windows) with SHA-256 verified release downloads, safe archive extraction, fail-closed SARIF 2.1.0 upload (even on failing PRs), offline `ProofCertificate` auditing, and CI dogfooding.
- **15-Task Real LLM Self-Healing Benchmark Suite**: Added `examples/benchmark_llm/` (`tasks.json`, 15 tiered `.ax` templates, stdlib-only `run_benchmark.py` / `run_benchmark.ps1`) and recorded live 5-model results in [`examples/benchmark_llm/README.md`](examples/benchmark_llm/README.md): `gemini-3.5-flash-lite` (`15/15`), `gpt-5.4-mini` (`15/15`), `deepseek-chat` (`15/15`), `gpt-4o-mini` (`14/15`), and `gpt-4.1-mini` (`13/15`).
- **Type-Prefixed Record Updates & Strict Hole Parsing**: Added `Type { ...base, field: val }` record-update syntax (including qualified `Alias.Type { ...base, ... }`), `parse_strict_expr` (rejecting malformed `if`/`match` without `Expr::Raw` fallback), and sharper `match` record-pattern / tuple diagnostics.
- **`export-wit --guest-rust`**: Wired `axiom_wit::generate_wit_guest_rust_glue` to the `axiom export-wit` CLI behind `--guest-rust`.
- **`--unsafe-unverified` Override on Binding Generators**: Added explicit opt-in `--unsafe-unverified` flags to `export-ffi`, `export-wit`, and `bridge` after bringing them under the shared fail-closed code-emission gate.

### Changed
- Bumped workspace crate version to `1.3.0` (MSRV Rust `1.82`, Z3 `5.x`) and `CURRENT_VERIFICATION_PROFILE` to `axiom-smt-v15-option-result-list-and-bidirectional-let` (invalidating `v12`/`v13`/`v14` receipts by design).
- Updated `axiom pool solve --engine gemini` default model to `gemini-3.5-flash-lite` and enriched auto-heal prompts with an Axiom syntax cheat sheet.

### Fixed
- **`Expr::RecordUpdate` `ty_name` Soundness Validation**: Preserved and type-checked `ty_name` on `Type { ...base, field: val }` against `base`'s resolved type across AST, parser, typecheck, SMT, falsification, LSP, VFS, and transpiler, and added `List<T>` sort token handling.
- **`axiom fmt` Inline Contract Braces & CRLF Check**: Kept contract braces inline during lossless formatting and normalized CRLF line endings on `axiom fmt --check` for Windows parity.
- **`axiom-transpiler` Clean-Lint Emission**: Emitted `__` lint allows, dropped redundant index/`len` parens, borrowed string RHS on `+`, and avoided `non_fmt_panics` in generated assertions.
- **`axiom-ffi-gen` Fail-Closed 0-Export `rust-adapter`**: Rejected modules with zero exported functions in standalone C-ABI adapter generation and silenced `__` type lints.
- **Fail-Closed Code-Emission Gate Across All Backends**: Factored `enforce_code_emission_gate` and applied effect, typecheck, unresolved-hole, and SMT proof checks to `emit-rust`, `run`, `export-ffi`, `export-wit`, and `bridge`.
- **Multi-File & Non-Truncated Proof Certificates**: `axiom verify --emit-cert` now records transitive `imported_files` SHA-256 digests and merged `ast_module_hash`, defaults to uncapped mutation testing when `--max-mutants` is omitted, and records `mutants_equivalent` / `mutants_total_generated`. `axiom audit-cert --require-strong` rejects unrecorded/tampered imports and truncated mutation coverage.
- **Import Root-Dir Path-Traversal Containment**: `load_module_with_imports` rejects absolute and escaping relative `import` paths with `LoadError::PathTraversal`, surfaced with actionable hints in `axiom verify` and `axiom check`.
- **Z3 Persistent Worker Stderr Fail-Closed Guarantee**: `Z3PersistentWorker` now treats solver stderr errors fail-closed rather than accepting potentially corrupted responses.
- **Pool Multi-File, Comment-Preserving Assembly & Soundness Gates**: `axiom pool` loads multi-file `import`s via `AgentTaskPool::from_file`, enforces effect/typecheck gates across submissions and assembly, and preserves entry-file comments on `pool assemble --solutions` when patching applies cleanly.

## [1.2.0] - 2026-12-26

### Added
- **Multi-File `import` Resolution & Lossless Formatting**: Added `import "path/to/file.ax";` support in `axiom_parser::load_module_with_imports` (topological deduplication, diamond imports, cycle and path-traversal rejection) and comment-preserving import formatting in `axiom_vfs::format_source`. Added `examples/multi_file_ledger/` (`types.ax` + `ledger.ax`).
- **Recursive / Nested / Call-Site / Local Record Invariants, `Enum(Record)` Payloads & Structural Equality**: `axiom-smt` and `axiom-ast` propagate Record invariants recursively across nested Record fields, pure callee call sites, and local `let` bindings (`RecordInit` / `RecordUpdate`), encode `Enum` variants carrying `Record` payloads, and support structural `Record == Record` equality.
- **Persistent Parallel Z3 Execution (~14x Speedup)**: Added persistent Z3 interactive worker batching with parallel execution and mandatory `verify_post_integrity()` SHA-256 checks after batch completion (`crates/axiom-smt/src/z3_solver.rs`).
- **`HoleTask` v2 Context & Comment-Preserving `--apply`**: Extended `HoleTask` with `type_definitions`, `effect_signatures`, `available_helpers`, and `local_bindings`, enriched auto-heal prompts, and added comment-preserving hole patching (`--apply`).
- **`if`-Condition Falsification & `--max-mutants`**: Added high-priority `condition:` boundary/comparison flip mutants in `crates/axiom-smt/src/falsification.rs`, configurable `max_mutants` (`DEFAULT_MAX_MUTANTS = 10`), and explicit `mutants_total_generated` truncation notices in `summary`.
- **Zero-Shim Standalone C-ABI Adapter, `--ts-bigint` & WIT Guest Glue**: Added `generate_standalone_c_abi_rust_adapter`, `--ts-bigint` (`bigint` micros + `AXIOM_DECIMAL_SCALE = 1_000_000n`), WIT `type decimal = s64;` alias, and `generate_wit_guest_rust_glue`.
- **Async LSP Upgrades**: Extended `axiom lsp` with `textDocument/definition`, `textDocument/completion`, `textDocument/documentSymbol`, and live `AX003` effect-violation diagnostics.

### Changed
- Bumped `CURRENT_VERIFICATION_PROFILE` to `axiom-smt-v12-sound-records-invariants-and-decimal-discipline` (invalidating `v11` receipts by design).
- Rewrote `examples/transfer.ax` cleanly with zero `Expr::Raw`, splitting a Z3-proved pure core (`compute_transfer`) with `Account` invariants and ghost conservation law from the effectful `execute_transfer` shell.
- Added honest historical accuracy notices to `examples/benchmark_200/Benchmark_ax.md` and `examples/benchmark_eval/EVALUATION_REPORT.md` clarifying that `engine_200.ax` is an early-stage stress fixture (171 boilerplate + 29 distinct formulas under pre-v11/v12 discrete sampling), not a 200-function Z3 business benchmark.
- Synced `docs/SPECIFICATION.md`, `docs/THREAT_MODEL.md`, `README*.md`, `AGENTS.md`, and `skills/` to `v1.2.0` (fixing `0.0` → `0.0d`, `Float` contract examples → `Decimal`, removing unsupported generic `type Option<T>` declarations, updating `gate_policy.ax` killed mutant counts to `13/13`, `5/5`, and `15/15`, removing `--max-mutants 10` from the Quickstart `--emit-cert` command so `audit-cert --require-strong` passes exit 0, and documenting all LSP capabilities including go-to-definition, completion, document symbols, live `AX003`, and multi-file `import` support).

### Fixed
- **TCB Soundness Fixes**: Fixed recursive `Pattern::Variant` typing and scoped `RecordUpdate` in `axiom-transpiler`, rejected mixed `Decimal`/`Int` `+`/`-`/`%` (allowing `*`/`/` scaling only), enforced effect+typecheck gates before `emit-rust`/`run`, and rejected effect/external host calls inside `requires`, `ensures`, and `invariant` clauses.
- **Round 3 Hardening**:
  - **Fail-Closed Z3 Error & Encoding Path**: When Z3 is installed/sealed, execution errors return `SmtResult::Unknown` (never falling back to `Sampled` / `internal_solver`) and unsupported SMT encodings return `SmtResult::Skipped`; `verify_module` now delegates to `verify_module_with_obligations` to reuse the parallel persistent sealed Z3 worker pool.
  - **Unit-Only Enum 4-Byte C-ABI Parity**: `axiom-ffi-gen` emits `#[repr(u32)]` / C `typedef enum` (4 bytes) for unit-only enums matching Unity C# `uint` enums, preserving tagged-union layout for payload-carrying enums.
  - **Proof Certificate Completeness Audit**: `audit_certificate_with_policy` requires `ast_module_hash`, verifies every `merged_module.functions` entry appears in `file.functions` with matching `has_contracts`, and requires `mutants_total_generated` under `--require-strong`.
  - **`match` Exhaustiveness & `BinaryOperator::Is` Parity**: `typecheck.rs` rejects empty and non-exhaustive `match` expressions (`Bool`, enums, open types), while `BinaryOperator::Is` emits `(_ is Enum__Variant)` in SMT-LIB2 and `matches!` in transpiled Rust.
  - **CAS Rebase Effect/Type Recheck**: `AgentTaskPool` re-validates effects and types after `StaleRoot` 3-way merge rebase prior to `verify_dependent_closure`.
  - **Compilable `axiom-wit` `--guest-rust` Glue**: Emits scoped `use exports::...::types::{...}` imports, `wit-bindgen` PascalCase identifiers, and `todo!` trait stubs for effectful world exports.
  - **Fast Static-Only `axiom check` & Gate Consistency**: `axiom check` runs effect and type checks directly without discarding full Z3 proof runs, and `enforce_code_emission_gate` still type-checks hole-free siblings under `--unsafe-unverified`.
- **Round 4 CLI & VS Code Polish**:
  - **Canonical AST `import` Preservation**: `axiom fmt --canonical-ast` now parses with `axiom_parser::parse_file_with_imports` and prepends `import "...";` directives (separated by a blank line) before `export_module_to_source`.
  - **Invariant-Only Pure Exports in `axiom export-smt2`**: Pure functions returning a `Record` with an `invariant` are now exported even without explicit `ensures` clauses (uncontracted `ghost fn`s and effectful functions remain skipped).
  - **VS Code Extension Docs & Packaging**: Updated `editors/vscode-axiom/README.md` to `v1.2.0` (install paths, `.vsix` name, live `AX003`, Go-to-Definition, Completion, Document Symbols, and multi-file `import`) and excluded `extension_providers_test.js` in `.vscodeignore`.
- **Round 5 Decimal Formatting, Multi-File CLI & CI Parity**:
  - **Shared `format_decimal_micros` Helper**: Consolidated fixed-point `Decimal` micros formatting via `format_decimal_micros`.
  - **Multi-File `axiom db put` & `axiom pool solve --apply`**: `db put` resolves transitive `import`s via `load_module_for_cli` before inserting the merged module into `AstDatabase`; `pool solve --apply` scans deduplicated entry and imported files to atomically patch the uniquely matched file (preserving comments) and fails closed on zero or multiple matches.
  - **CI / Release Gate Parity**: Expanded `.github/workflows/ci.yml` certificate emit/audit checks (Ubuntu & Windows) to all 7 canonical release-gate modules and added Ubuntu LSP/VS Code provider smoke tests and standalone FFI C-ABI compile checks matching `release.yml`.
- Strict typecheck soundness and incremental diagnostics in `axiom-diagnostics`.

## [1.1.0] - 2026-12-25

### Added
- **Lossless Comment-Preserving Formatter (`axiom fmt` & `axiom lsp`)**: Added `axiom_vfs::format_source` (`crates/axiom-vfs/src/fmt.rs`), preserving 100% of `//` line comments and `/* ... */` block comments, declaration order, intentional blank lines, and idiomatic `if / else if / else` syntax by default. Fails closed on parse errors and is verified idempotent and AST-preserving across all 8 repository `.ax` files.
- **Opt-In Canonical AST Projection**: Added `axiom fmt <paths>... --canonical-ast` for explicit comment-free canonical AST projection (`axiom_vfs::export_module_to_source`).
- **Universal Zero-Dependency LLM Engine (`axiom pool solve`)**: Added `crates/axiom-agent-pool/src/llm.rs` supporting `--engine <mock|codex|openai|anthropic|gemini|ollama|openai-compat>` (with `http` / `custom` aliases for `openai-compat`), plus `--model <id>`, `--base-url <url>`, `--api-key-env <var>`, `--temperature <f32>`, and `--timeout-secs <u64>`.
  - Default models & env vars: `openai` (`gpt-4o-mini`, `OPENAI_API_KEY`), `anthropic` (`claude-sonnet-4-20250514`, `ANTHROPIC_API_KEY`), `gemini` (`gemini-2.5-flash`, `GEMINI_API_KEY` / `GOOGLE_API_KEY`, sent strictly via `x-goog-api-key` header), `ollama` (`qwen2.5-coder:7b` at `http://127.0.0.1:11434/v1/chat/completions`, no key required), and `openai-compat` (`--base-url` / `AXIOM_LLM_BASE_URL`, optional `--api-key-env` / `AXIOM_LLM_API_KEY`), with `AXIOM_LLM_API_KEY` fallback where applicable.
  - Zero new Rust dependencies: pure `std::net::TcpStream` HTTP/1.1 for `http://` and supervised OS `curl --config -` over `stdin` for `https://`. API keys are never passed in `argv` or URL query parameters and are redacted from all error outputs. Every generated candidate remains completely untrusted and must pass Z3 formal verification and the fail-closed CAS gate (`--strict`).

### Changed
- Promoted workspace crate version and VS Code extension manifest (`editors/vscode-axiom/`) to `1.1.0` (MSRV Rust `1.82`, Z3 `5.x`; verification profile unchanged: `axiom-smt-v11-functional-records-and-enum-datatypes`; `ProofCertificate` schema unchanged: `1.0.0`).
- Switched `axiom fmt` default mode and `axiom lsp` `textDocument/formatting` (including VS Code `Format Document`) to lossless comment-preserving formatting (`axiom_vfs::format_source`).

## [1.0.0] - 2026-12-25

### Added
- **Offline-auditable Proof Certificates**: `ProofCertificate` schema `1.0.0` (`crates/axiom-db/src/certificate.rs`), `axiom verify ... --emit-cert <path>`, and `axiom audit-cert <cert.json> [--base-dir <dir>] [--require-strong] [--pin-solver-sha256 <hex>] [--json]`, gated by the self-hosted `cert_audit_allows` kernel (`[PROVED]`, `6/6` mutants killed, 128-case exhaustive truth table).
- **Solver SHA-256 Pinning**: `--pin-solver-sha256 <hex>` on `axiom doctor`, `axiom verify`, and `axiom audit-cert`, mitigating unverified `AXIOM_Z3_PATH` residual risk documented in [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).
- **SARIF 2.1.0 CI Output**: `axiom verify ... --format <text|json|sarif>` emitting rules `AX001`–`AX009` for GitHub Code Scanning and IDE pipelines.
- **Built-in Language Server**: `axiom lsp` (zero-dependency JSON-RPC 2.0 over stdio) providing fast static diagnostics on open/change, full Z3 verification on save, hover with contracts/invariants/effects, and canonical formatting.
- **Sharpened Contract Falsification**: Added `"swap if/else branches"` (desugared `Bool` `match`) and `"drop logical negation (!)"` mutants in `crates/axiom-smt/src/falsification.rs`, prioritized ahead of `MAX_MUTANTS`.
- **Strict Duplicate-Declaration Typechecking**: `crates/axiom-diagnostics/src/typecheck.rs` rejects duplicate types (shared records + enums namespace), record fields, enum variants, effects, effect operations, functions, and parameters (functions + effect operations).
- CLI developer experience: `axiom doctor [--json]`, `axiom fmt <paths>... [--check]`, multi-path `axiom verify` with `--fail-on-weak` and source-annotated `ParseError` carets, and upgraded `axiom scaffold` starters.
- Pure `if / else if / else` expression parsing desugared to `Expr::Match` on `Bool`.
- VS Code extension (`editors/vscode-axiom/` `v1.0.0`) with zero-dependency built-in LSP client (`extension.js` + `lsp_client.js`), `.vsix` packaging (`vsce package --no-dependencies`), showcase examples (`escrow_ledger.ax`, `rbac_policy.ax`, `rate_limiter.ax`, `hole_quickstart.ax`), and open-source community hygiene (`CONTRIBUTING.md`, `CHANGELOG.md`, GitHub issue/PR templates, and CI dogfood gates).

### Changed
- Promoted workspace crate version and VS Code extension manifest to `1.0.0` with explicit Rust MSRV `1.82` (verification profile `axiom-smt-v11-functional-records-and-enum-datatypes`, Z3 `5.x`).
- Expanded the self-hosted gate policy kernel (`crates/axiom-diagnostics/ax/gate_policy.ax` → `crates/axiom-diagnostics/src/generated_gate_policy.rs`) to **3** Z3-proved, mutation-strong functions: `verify_status_passes` (`10/10` mutants killed), `emit_gate_allows` (`3/3` mutants killed), and `cert_audit_allows` (`6/6` mutants killed).
- Updated `axiom fmt` (via `axiom-vfs`) to project 2-arm `Bool` matches back as idiomatic `if / else if / else` while preserving exact AST round-trip (comments are still stripped).
- Hardened `.github/workflows/release.yml` with a `verify-before-release` gate (`fmt`, `clippy -D warnings`, `cargo test --workspace`, tag-vs-`--version` check, `gate_policy.ax` + showcase certificate generation + `audit-cert --require-strong`), `macos-15-intel` runner, `.sha256` checksums, and bundled `skills/`, `editors/vscode-axiom/`, `LICENSE`, and `README.md`.

### Fixed
- Escaped contract `debug_assert!` messages and derived `Copy` recursively in `axiom-transpiler` (`625807b`).

## [Milestone P5] - 2026-12-25

### Added
- Self-hosted fail-closed verification and emit gate policy kernel written in Axiom (`crates/axiom-diagnostics/ax/gate_policy.ax`, `dffcd48`).
- Non-recursive `Enum` datatype SMT-LIB2 encoding, unit-Enum sampling fallback, and mutation falsification (`25115d5`).

### Changed
- Bumped `CURRENT_VERIFICATION_PROFILE` to v11 (`axiom-smt-v11-functional-records-and-enum-datatypes`) and updated [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md) (`c8d3b06`).
- Switched `axiom-transpiler` to precedence-aware rendering with record shorthand to eliminate `unused_parens` warnings (`205d650`).

### Fixed
- Hygienically bound pattern variables in `Enum` safety obligations and guarded non-finite enum decimals (`e856172`).
- Guarded `can_level_up` call in `apply_gem_pickup` in the survivor example when `total_exp` exceeds `1e9` (`3e27e1f`).

## [Milestone P4] - 2026-12-24

### Added
- SMT-vs-Rust differential equivalence test suite in `axiom-transpiler` (`cf11ef7`).
- Pool cascade obligation reuse and surfaced failed obligations in CLI human-readable output (`5af2b37`).

### Fixed
- Functional `Record` SMT body encoding, parallel `let` binding, local record ID allocation from `child_ctx`, and self-referential `let` shadowing cycle guards (`e64286f`).

## [Milestone P3] - 2026-12-24

### Added
- Enriched `HoleTask` payloads with record invariants and `ghost fn` context, plus `failed_obligations` feedback in `axiom-agent-pool` (`5ab567a`).
- Deeper SMT cascade verification obligations, Record/Call contract falsification, and Windows timeout tolerance (`e7e30df`).
- Runtime `debug_assert!` parity for Record invariants in `axiom-transpiler` (`d6d7e02`).

### Changed
- Bumped `CURRENT_VERIFICATION_PROFILE` to v10 (`d6d7e02`).
- Aligned `ObligationReport` ID format, `HoleTask` examples, threat model, README, and worker skill across [docs/SPECIFICATION.md](docs/SPECIFICATION.md) and [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md) (`9f98ef7`).

## [Milestone P2] - 2026-12-21

### Added
- Record `invariant { ... }` clauses and `ghost fn` declarations across AST, parser, typecheck, effects, transpiler, FFI, WIT, and Unity bridge pipelines (erasing `ghost fn` from all codegen targets) (`bf0a276`).
- SMT bridge integrating Record invariants and `ghost fn` into verification obligations and diagnostics (`d9f769f`).

## [Milestone P1] - 2026-12-21

### Added
- Per-obligation verification diagnostics (`ObligationReport`), contract falsification / mutation testing (`FalsificationStatus::WeakContract`), and `axiom verify --check-contract-strength` (`e1f18f1`).

## [Milestone P0] - 2026-12-21

### Added
- Repository operating guide [AGENTS.md](AGENTS.md), threat model [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md), healer error lookup reference, and updated `skills/` workflows (`17df54e`).

## [Foundation] - Pre-P0

Highlights from the initial Axiom compiler and verification architecture prior to P0:

- Cargo workspace (`resolver = "2"`) covering AST, parser, effects, hole extractor, SMT verifier, diagnostics, content-addressed `AstDatabase`, VFS, agent pool, Rust transpiler, FFI/C/TS generator, WIT generator, CLI, and Unity bridge.
- `SealedSolverBinary` SHA-256 sealing, Z3 process watchdog (`ProcessSupervisor`), fail-closed `Float` taint analysis via `ModuleCapabilityMap`, and exact fixed-point `Decimal` (`i64` micros) arithmetic with overflow obligations.
- Alpha-renaming / hygienic ANF inlining, caller-verified callee preconditions, and verification profiles v4 through v8 invalidating stale receipts on SMT semantics changes.
- GitHub Actions CI pipeline for `fmt`, `clippy -D warnings`, and Ubuntu/Windows workspace tests with Z3.
