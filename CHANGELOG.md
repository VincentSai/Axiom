# Changelog

All notable changes to Axiom are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions and milestones reflect repository history on `master`; workspace crate version is `1.1.0` (MSRV Rust `1.82`, Z3 `5.x`).

## [Unreleased]

No unreleased changes yet.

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
