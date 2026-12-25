# Axiom

**An AI-native, pure-function DSL with Z3 formal verification, contract falsification, and multi-agent `?hole` synthesis.**

> **Languages / 语言 / 語言**: [English](README.en.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md)
>
> *This file mirrors [`README.md`](README.md).* · **Status**: Pre-1.0 (`v0.1.0`) · **Profile**: `axiom-smt-v11-functional-records-and-enum-datatypes` · **License**: [MIT](LICENSE)

---

Axiom does **not** replace Rust, C#, or TypeScript. It isolates the small, deterministic core of a system — ledgers, state transitions, permission policies, gameplay rules — where AI agents can fill typed `?hole` expressions under SMT contracts, prove safety with Microsoft Z3, and emit verified code to Rust, TypeScript/C FFI, WebAssembly (WIT), or Unity C#.

```axiom
type Account = { id: Int, balance: Decimal }
    invariant { balance >= 0.0d }

fn withdraw(acc: Account, amount: Decimal) -> Account
    requires { amount > 0.0d }
    ensures {
        result.id == acc.id,
        (acc.balance >= amount && result.balance == acc.balance - amount)
            || (acc.balance < amount && result.balance == acc.balance),
    }
{
    if acc.balance >= amount {
        { ...acc, balance: acc.balance - amount }
    } else {
        acc
    }
}
```

In 17 lines, Axiom enforces immutable records, exact fixed-point `Decimal` (`0.0d`, `i64` micros), automatic input/output `invariant` obligations, pure `if / else` expressions (desugared to `match` on `Bool`), and Z3-verified postconditions covering both branches.

---

## Why Axiom

| Capability | Axiom | Rust + Kani | Dafny / F* | Unit Tests |
| :--- | :--- | :--- | :--- | :--- |
| **Z3 / SMT proof** | Built-in SMT-LIB2 + sealed Z3 (`unsat`, vacuity & overflow checks) | Bounded model checking (CBMC) on full Rust | Full SMT/dependent-type theorem proving | None (sampled inputs only) |
| **Contract falsification** | Built-in `--check-contract-strength` & `--fail-on-weak` mutation testing | External tooling | External / manual | Manual mutation testing |
| **Agent `?hole` synthesis & self-healing** | First-class `?hole`, isolated `HoleTask` JSON, `axiom pool solve`, per-obligation feedback | Not built in | Not built in | Manual retry loop |
| **Explicit side effects** | Module `effect` declarations + `with [...]`; forbids `std::`/`core::`/`alloc::` | Full Rust (unsafe/IO allowed unless restricted) | Pure / effectful depending on dialect | Unconstrained |
| **Codegen targets** | Rust, TypeScript `.d.ts`, C `.h`, Rust C-ABI, WIT, Unity C# double-buffer bridge | Native Rust binary/crate | C#/Go/JS/Python/Rust/C extraction | Host language only |
| **Maturity & caveats** | Pre-1.0 prototype; pure non-recursive subset, fail-closed `Float` skip | Active, production-leaning verifier for Rust | Mature, battle-tested research/industry systems | Universal baseline |

> **Honest framing**: Axiom explores a lightweight, LLM-friendly verification loop alongside mature verifiers like Dafny, F*, and Kani. Formal proof only guarantees compliance with the **written** contract — not that the contract matches human intent.

---

## Self-Hosted Verification Proof

Axiom verifies its own fail-closed verification and emit gate policy in [`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax):

- Defines the 11-variant `GateStatus` algebraic enum (`Proved`, `Tested`, `Sampled`, `ContractViolation`, `VacuousContract`, `Skipped`, `Unknown`, `TypeError`, `EffectViolation`, `ParseError`, `UnresolvedHole`).
- `verify_status_passes` — **Z3-proved**, **10/10 mutants killed** under mutation falsification.
- `emit_gate_allows` — **Z3-proved**, **2/2 mutants killed** under mutation falsification.
- Transpiled verbatim to [`crates/axiom-diagnostics/src/generated_gate_policy.rs`](crates/axiom-diagnostics/src/generated_gate_policy.rs) and enforced directly by `axiom-diagnostics` and `axiom verify`.

---

## 60-Second Quickstart

**Prerequisites**: Rust (stable) and Z3 on `PATH` (see [CONTRIBUTING.md](CONTRIBUTING.md#installing-z3) for install commands).

```bash
# 1. Check toolchain health & sealed Z3 SHA-256 provenance
cargo run -p axiom-cli -- doctor
cargo run -p axiom-cli -- doctor --json
cargo run -p axiom-cli -- solver-info --json

# 2. Strictly verify the self-hosted gate policy + showcase modules with mutation falsification
cargo run -p axiom-cli -- verify \
  crates/axiom-diagnostics/ax/gate_policy.ax \
  examples/escrow_ledger.ax \
  examples/rbac_policy.ax \
  examples/rate_limiter.ax \
  --strict --check-contract-strength --fail-on-weak

# 3. Extract a ?hole task and run the built-in self-healing loop
cargo run -p axiom-cli -- extract-holes examples/hole_quickstart.ax
cargo run -p axiom-cli -- pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3

# 4. Emit verified Rust, TypeScript FFI declarations, and WebAssembly Component WIT
cargo run -p axiom-cli -- emit-rust examples/escrow_ledger.ax -o escrow_ledger.rs
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang ts
cargo run -p axiom-cli -- export-wit examples/escrow_ledger.ax

# 5. Canonically format a new/scratch file and verify it (strips comments and desugars if/else to match;
#    running --check on commented showcase files like examples/escrow_ledger.ax exits 1)
cargo run -p axiom-cli -- fmt path/to/my_module.ax
cargo run -p axiom-cli -- fmt path/to/my_module.ax --check
```

> **Windows PowerShell 5.1**: Put multi-line commands on one line (PowerShell uses `` ` `` rather than `\`) and chain separate commands with `;` plus `if ($LASTEXITCODE -eq 0) { ... }` instead of `&&`.

---

## Showcase Examples

| Example | Domain | Highlights |
| :--- | :--- | :--- |
| [`examples/escrow_ledger.ax`](examples/escrow_ledger.ax) | Financial escrow | `Decimal`, Record `invariant`, `Enum`, `ghost fn`, `if / else` |
| [`examples/rbac_policy.ax`](examples/rbac_policy.ax) | Access control (RBAC) | Non-recursive `Enum`, Record `invariant`, `match` / `if / else` |
| [`examples/rate_limiter.ax`](examples/rate_limiter.ax) | Token-bucket rate limiter | Record `invariant`, `ghost fn`, `if / else` |
| [`examples/hole_quickstart.ax`](examples/hole_quickstart.ax) | Hole synthesis quickstart | `safe_abs(x: Int) -> Int` with `?abs_hole`, solved via `pool solve --engine mock` |
| [`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax) | Self-hosted gate policy | 11-variant `GateStatus`, proved + mutation-tested compiler gate |
| [`examples/transfer.ax`](examples/transfer.ax) | Account transfer service | Explicit `effect` declarations (`Database`, `Clock`, `AuditLog`) |
| [`examples/game_loop.ax`](examples/game_loop.ax) | Frame-stepping game loop | Immutable state updates + `Render` / `Input` effects |
| [`examples/game_survivor/ax/survivor_core.ax`](examples/game_survivor/ax/survivor_core.ax) | Axiom Survivors (Unity) | 15-function game core + zero-GC double-buffer C# bridge ([README](examples/game_survivor/README.md)) |
| [`examples/benchmark_200/ax/engine_200.ax`](examples/benchmark_200/ax/engine_200.ax) | 200-function stress suite | Large-module verification & hole-pool benchmark ([report](examples/benchmark_200/Benchmark_ax.md)) |

---

## Architecture at a Glance

```text
Host Layer:  Unity / C#  ·  Web / TypeScript  ·  Native Rust / C  ·  WASM (WIT)
                              ▲  FFI / WIT / Double-Buffer Bridge
                              │
Axiom Core:  Pure Functions · Explicit Effects · Decimal · Record Invariants · ghost fn
             Sealed Z3 SMT-LIB2 Verifier · Contract Falsification · AST CAS & 3-Way Merge
                              ▲  HoleTask JSON / ObligationReport feedback
                              │
Agent Loop:  Architect (?hole skeleton) -> Worker (expression) -> Verify -> Healer
```

Additional documentation:
- [Language Specification Draft](docs/SPECIFICATION.md)
- [Multi-Agent Workflow & AST Storage](docs/MULTI_AGENT_WORKFLOW.md)
- [Architecture Overview](docs/ARCHITECTURE.md)
- [Evaluation Report (A/B Benchmark Suite)](examples/benchmark_eval/EVALUATION_REPORT.md)
- [Research Language Comparison](docs/RESEARCH_LANGUAGE_COMPARISON.md)

---

## IDE & Agent Skills

- **VS Code extension** ([`editors/vscode-axiom/`](editors/vscode-axiom/README.md)): Ready to install locally with TextMate syntax highlighting for `.ax` files, bracket/comment configuration, and **8 snippets** (`fn-contract`, `type-inv`, `ghost-fn`, `enum-match`, `effect-fn`, `hole`, `effect-def`, `enum-def`). Full LSP diagnostics (inline type/effect/SMT counterexamples) are on the roadmap; use `axiom check` / `axiom verify` from the terminal or a VS Code build task today.
- **Agent skills** ([`skills/README.md`](skills/README.md)): Drop-in workflows for coding agents:
  - [`skills/axiom-pipeline/SKILL.md`](skills/axiom-pipeline/SKILL.md) — end-to-end Architect → Worker → Verify → Healer pipeline
  - [`skills/axiom-interactive/SKILL.md`](skills/axiom-interactive/SKILL.md) — two-stage human-in-the-loop contract review and hole filling
  - [`skills/axiom-architect/SKILL.md`](skills/axiom-architect/SKILL.md) — ADT, Record `invariant`, `ghost fn`, Effect, Contract, and `?hole` design
  - [`skills/axiom-worker/SKILL.md`](skills/axiom-worker/SKILL.md) — minimal-context single-expression `?hole` implementation
  - [`skills/axiom-healer/SKILL.md`](skills/axiom-healer/SKILL.md) — counterexample and per-obligation (`ObligationReport`) repair guide

---

## Honest Boundaries & TCB

Axiom is a **pre-1.0 research and engineering tool**. Know its exact boundaries before relying on it (full details in [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md)):

- **Fail-closed `Float` skip**: IEEE-754 `Float` is not soundly modeled by Z3's `Real` theory. Contracted functions transitively tainted by `Float` return `Skipped` (and fail `axiom verify`). Use fixed-point `Decimal` (`0.0d`, `i64` micros) for exact contracted math; mixing `Decimal` and `Float` is a `TypeError`.
- **Non-recursive `Enum` payloads only**: `Enum` definitions with recursive cycles, `Float`, `String`, or other unsupported payload sorts are skipped fail-closed rather than emitting unsound SMT encodings.
- **`axiom fmt` does not preserve comments**: Formatting regenerates source canonically from the parsed AST. Run `--check` first or keep comments in separate docs if needed.
- **No full LSP yet**: The VS Code extension provides highlighting, editor config, and snippets only — not live diagnostics, hover, or go-to-definition.
- **Spec-vs-intent gap**: Z3 proves your code matches the written contract, not that the contract captures business intent. Use `--check-contract-strength --fail-on-weak` and human review to catch weak specs.
- **Host/FFI boundaries**: Declared `effect` implementations and host runtime code outside the Axiom module sit outside the SMT proof boundary. `ghost fn` declarations and ghost-calling contract clauses are erased from all codegen targets.
- **Solver sealing**: `SealedSolverBinary` guards against TOCTOU swapping and records SHA-256 provenance, but does not verify upstream vendor signatures on arbitrary `AXIOM_Z3_PATH` binaries.

---

## Contributing & License

- **Contributing**: See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup, CI gates, and contract-lock rules.
- **Agent operating rules**: See [AGENTS.md](AGENTS.md) for repository commands, hard engineering rules, and the workspace crate map.
- **Changelog**: See [CHANGELOG.md](CHANGELOG.md) for milestone history (`v0.1.0`, verification profile `v11`).
- **License**: Released under the [MIT License](LICENSE).
