# Changelog

All notable changes to Axiom are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions and milestones reflect repository history on `master`; crate version is currently `0.1.0`.

## [Unreleased]

Planned / in-progress work not yet merged to `master` (marked unreleased):

### Added
- *(Unreleased)* CLI developer experience polish: `axiom doctor [--json]`, `axiom fmt <paths>... [--check]`, multi-path `axiom verify` with `--fail-on-weak` and source-annotated `ParseError` carets, and upgraded `axiom scaffold` starters.
- *(Unreleased)* Pure `if / else if / else` expression parsing desugared to `Expr::Match` on `Bool`.
- *(Unreleased)* VS Code extension, showcase examples, and open-source community hygiene (`CONTRIBUTING.md`, `CHANGELOG.md`, GitHub issue/PR templates, and CI dogfood gates).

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
