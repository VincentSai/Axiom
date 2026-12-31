# Axiom

**An AI-native, pure-function DSL with Z3 formal verification, contract falsification, and multi-agent `?hole` synthesis.**

> **Languages / 语言 / 語言**: [English](README.en.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md)
>
> *This file mirrors [`README.md`](README.md).* · **Status**: `v1.4.2` (unreleased source tree) · **Rust stable** · **Z3**: `5.x` · **Profile**: `axiom-smt-v17-ordered-match-and-wrapped-invariants` · **License**: [MIT](LICENSE)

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

### Live Demo (real `axiom` + `z3 5.5.0` execution)

![Axiom v1.0.0 live demo](docs/demo/axiom_demo.gif)

*Recorded with [VHS](docs/demo/axiom_demo.tape) against the real `axiom 1.0.0` release binary and Z3 `5.5.0` (zero mocked output): `doctor` → `?abs_hole` counterexample self-healing → `gate_policy.ax` + `escrow_ledger.ax` (`7/7 [PROVED]`, `58/58` mutants killed) → `audit-cert PASS` → tampered certificate rejected fail-closed.*

---

## Why Axiom

| Capability | Axiom | Rust + Kani | Dafny / F* | Unit Tests |
| :--- | :--- | :--- | :--- | :--- |
| **Z3 / SMT proof** | Built-in SMT-LIB2 + sealed Z3 (`unsat`, vacuity & overflow checks) | Bounded model checking (CBMC) on full Rust | Full SMT/dependent-type theorem proving | None (sampled inputs only) |
| **Contract falsification** | Built-in `--check-contract-strength` & `--fail-on-weak` mutation testing | External tooling | External / manual | Manual mutation testing |
| **Agent `?hole` synthesis & self-healing** | First-class `?hole`, isolated `HoleTask` JSON, universal `axiom pool solve` (`openai`, `anthropic`, `gemini`, `ollama`, `openai-compat`, `codex`, `mock`), per-obligation feedback | Not built in | Not built in | Manual retry loop |
| **Explicit side effects** | Module `effect` declarations + `with [...]`; forbids `std::`/`core::`/`alloc::` | Full Rust (unsafe/IO allowed unless restricted) | Pure / effectful depending on dialect | Unconstrained |
| **Codegen targets** | Rust, TypeScript `.d.ts`, C `.h`, Rust C-ABI, WIT, Unity C# double-buffer bridge | Native Rust binary/crate | C#/Go/JS/Python/Rust/C extraction | Host language only |
| **Maturity & caveats** | Pure, non-recursive subset with fail-closed checks for `Float`, `List<Float>` and `List<String>` | Active, production-leaning verifier for Rust | Mature, battle-tested research/industry systems | Universal baseline |

> **Honest framing**: Axiom explores a lightweight, LLM-friendly verification loop alongside mature verifiers like Dafny, F*, and Kani. Formal proof only guarantees compliance with the **written** contract — not that the contract matches human intent.

---

## Stability & Scope (1.4.2)

- **Modules** support multi-file `import "path.ax";` or `import "path.ax" as Alias;` with two-pass name resolution. Record invariants apply to nested records, local bindings, call arguments and results. Axiom supports `Type { ...base, field: val }` updates, `Enum(Record)` payloads and structural `Record == Record` equality.
- **Monomorphized types** such as `Option<T>` and `Result<T, E>` can wrap bounded lists. Z3 `Seq` models `List<T>` with bounded `forall`/`exists` and `IndexOutOfBounds` checks. Bidirectional inference handles `let xs = []; xs` and `let x = Option.None; x`. The [changelog](CHANGELOG.md) records the 17 SMT-vs-Rust differential tests and the historical ~14× speedup from persistent parallel Z3 batches with post-batch SHA-256 checks.
- **`HoleTask` v3** includes `doc_comment` and reachable helpers. Axiom supports `mul_div_floor` and checks candidate syntax with `parse_strict_expr`. Both `pool solve --apply` and `pool assemble --solutions` preserve expression precedence when patching source. Filling `2 * ?term` with `x + 1` produces `2 * (x + 1)`.
- **`axiom fmt` and `axiom lsp`** preserve comments. The formatter normalizes CRLF for `--check`. The async LSP understands import aliases and supports definition, completion, document symbols and live `AX003` diagnostics. Generate TypeScript bindings with `--ts-bigint` or standalone C-ABI adapters with `--lang rust-adapter`, which rejects modules with no exports.
- The **[GitHub Action](action.yml)** supports mutation checks including `if` condition flips (`--max-mutants`), offline `ProofCertificate` audits (schema `1.0.0`), SARIF 2.1.0 (`AX001`–`AX009`) and Z3 pinning (`--pin-solver-sha256`). The verification profile stays at `v17`. Changes to SMT encoding semantics require a new `CURRENT_VERIFICATION_PROFILE` and invalidate older receipts.

The verifier targets a **pure, non-recursive core**. IEEE-754 `Float`, `List<Float>`, `List<String>` and unsupported or recursive `Enum` payloads fail closed as `Skipped`, which fails verification for contracted functions. Uncontracted effect wrappers and host implementations are outside the proof boundary.

---

## Self-Hosted Verification Proof

Axiom verifies its own fail-closed verification, emit, and certificate-audit gate policy in [`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax):

- Defines the 11-variant `GateStatus` algebraic enum (`Proved`, `Tested`, `Sampled`, `ContractViolation`, `VacuousContract`, `Skipped`, `Unknown`, `TypeError`, `EffectViolation`, `ParseError`, `UnresolvedHole`).
- `verify_status_passes` — **Z3-proved**, **13/13 mutants killed** under mutation falsification.
- `emit_gate_allows` — **Z3-proved**, **5/5 mutants killed** under mutation falsification.
- `cert_audit_allows` — **Z3-proved**, **15/15 mutants killed** under mutation falsification, verified against a 128-case exhaustive truth table.
- Transpiled verbatim to [`crates/axiom-diagnostics/src/generated_gate_policy.rs`](crates/axiom-diagnostics/src/generated_gate_policy.rs) and enforced directly by `axiom-diagnostics`, `axiom verify`, and `axiom audit-cert`.

---

## 60-Second Quickstart

Run these commands from the root of a **source checkout**. The binary archives omit `examples/` and `tools/mcp_verify/`. Build with the current stable Rust toolchain and put [Z3 `5.x`](CONTRIBUTING.md#installing-z3) on `PATH`. The workspace declares Rust `1.82`, but resolving `clap 4.6.10` for the CLI requires Rust `1.85` or newer.

```bash
# 1. Check toolchain health & sealed Z3 SHA-256 provenance (optionally add --pin-solver-sha256 <hex>)
cargo run -p axiom-cli -- doctor
cargo run -p axiom-cli -- doctor --json
cargo run -p axiom-cli -- solver-info --json

# 2. Strictly verify the self-hosted gate policy + showcase modules with mutation falsification,
#    emit an offline-auditable ProofCertificate, and audit it
cargo run -p axiom-cli -- verify \
  crates/axiom-diagnostics/ax/gate_policy.ax \
  examples/escrow_ledger.ax \
  examples/multi_file_ledger/ledger.ax \
  examples/rbac_policy.ax \
  examples/rate_limiter.ax \
  --strict --check-contract-strength --fail-on-weak \
  --emit-cert release_gate.cert.json
cargo run -p axiom-cli -- audit-cert release_gate.cert.json --require-strong

# (Optional) Emit SARIF 2.1.0 (rules AX001–AX009) for GitHub Code Scanning / CI
cargo run -p axiom-cli -- verify examples/escrow_ledger.ax --strict --format sarif

# 3. Extract a HoleTask v3 and try a strict repair offline. Add --apply to edit the source.
cargo run -p axiom-cli -- extract-holes examples/hole_quickstart.ax
cargo run -p axiom-cli -- pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3 --strict --feedback-mode compact --json

# 4. Emit verified Rust, TypeScript FFI declarations (--ts-bigint), standalone C-ABI adapter, and WIT
cargo run -p axiom-cli -- emit-rust examples/escrow_ledger.ax -o escrow_ledger.rs
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang ts --ts-bigint
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang rust-adapter
cargo run -p axiom-cli -- export-wit examples/escrow_ledger.ax

# 5. Format .ax files while preserving 100% of // and /* ... */ comments, blank lines,
#    declaration order, and idiomatic if/else (pass --canonical-ast for comment-free AST projection)
cargo run -p axiom-cli -- fmt examples/escrow_ledger.ax --check
# cargo run -p axiom-cli -- fmt path/to/my_module.ax
```

### Repair a hole offline

In step 3, the mock agent tries `x` first. Z3 finds a negative input, and the mock agent submits a corrected expression. The default `--feedback-mode full` and opt-in `compact` use the same first prompt and proof rules. Only the follow-up prompts change. `--max-steps` limits model calls. Repeated rejected expressions in the same context count as calls even when Axiom skips resubmission. Inspect `stop_reason`, `model_calls`, `strict_submissions` and `prompt_bytes` in the JSON report.

To try an external agent, follow the [toolchain setup](examples/mcp_credit_agent/README.md#set-up-once) to pin Axiom and Z3. With Python 3.12, the MCP SDK and Node.js 24 installed, run this from the repository root with a fresh output path.

```sh
python examples/mcp_credit_agent/blind.py --lock target/credit.lock.json --case credit --out target/credit-blind.json
```

The [read-only MCP server](tools/mcp_verify/README.md) exposes `solver_info`, `extract_holes`, `check_candidate`, `explain_failure` and `verify`. A candidate proof covers one hole. The host reassembles the module, verifies it with its imports and runs independent Rust tests. Use `--case all` for [all five blind tasks](examples/mcp_credit_agent/README.md#blind-generation). The bundled agent uses local rules and needs no model key.

The [feedback comparison](examples/benchmark_hole_eval/README.md#compare-repair-feedback) separates offline replay estimates from provider usage, strict proofs and host acceptance. The evaluator's default `hard-preflight` estimates prompt tokens and limits requested output. Actual usage and costs can exceed the target. Offline replay tests the workflow and provides no measure of model accuracy.

### GitHub Action (CI Gate)

The example pins the Action and CLI to the last tagged release, `v1.4.0`. To test this checkout of Axiom at the workflow root, use `uses: ./` with `version: source` after checkout. See the [Action guide](docs/GITHUB_ACTION.md) for verification, mutation testing, certificate audits and SARIF uploads.

```yaml
- uses: VincentSai/Axiom@v1.4.0
  with:
    paths: |
      src/core/ledger.ax
    version: 'v1.4.0'
    strict: 'true'
    check-contract-strength: 'true'
    fail-on-weak: 'true'
    upload-sarif: 'true'
```

### Optional model providers (`axiom pool solve`)

The examples below use an `axiom` binary on `PATH`. Cloud requests may incur charges. Axiom connects to these providers without adding Rust dependencies. Use `--strict` to require a Z3 proof before accepting a generated expression.

```bash
# OpenAI (default: gpt-4o-mini, uses OPENAI_API_KEY or AXIOM_LLM_API_KEY)
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine openai --strict

# Anthropic (default: claude-sonnet-4-20250514, uses ANTHROPIC_API_KEY)
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine anthropic --strict

# Google Gemini (default: gemini-3.5-flash-lite, uses GEMINI_API_KEY / GOOGLE_API_KEY via x-goog-api-key header)
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine gemini --strict

# Local Ollama (default: qwen2.5-coder:7b at http://127.0.0.1:11434/v1/chat/completions, no API key required)
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine ollama --strict

# Any OpenAI-compatible server (vLLM, LM Studio, DeepSeek, Groq, etc.)
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine openai-compat --base-url https://api.example.com/v1/chat/completions --model my-model --strict
```

> **Windows PowerShell 5.1**: Put multi-line commands on one line (PowerShell uses `` ` `` rather than `\`) and chain separate commands with `;` plus `if ($LASTEXITCODE -eq 0) { ... }` instead of `&&`.

---

## Showcase Examples

The benchmark rows below report historical runs. Their linked reports describe the models, tasks and budgets used.

| Example | Domain | Highlights |
| :--- | :--- | :--- |
| [`examples/mcp_credit_agent/`](examples/mcp_credit_agent/README.md) | External Agent repair | Read-only MCP, exact counterexamples, pinned verification and Rust host acceptance |
| [`examples/option_result_demo.ax`](examples/option_result_demo.ax) | Safe division & wallet ops | Native monomorphized `Option<T>` / `Result<T, E>`, `Unit ()` payloads, `Option<Wallet>` invariants, `is Some`/`is Ok` |
| [`examples/list_quantifier_demo.ax`](examples/list_quantifier_demo.ax) | Bounded lists & quantifiers | Z3 `Seq` `List<T>`, `len`/`push`/`concat`, `forall`/`exists`, `IndexOutOfBounds`, `List<Account>` invariants |
| [`examples/namespaced_demo/main.ax`](examples/namespaced_demo/main.ax) | Aliased multi-file modules | `import "v1.ax" as V1;`, `import "v2.ax" as V2;`, 2-pass lexical lowering, qualified types/enums/effects |
| [`examples/benchmark_llm/README.md`](examples/benchmark_llm/README.md) | 15-task real LLM benchmark | Live 5-model `pass@1` & healing breakdown (`gemini-3.5-flash-lite` 15/15, `gpt-5.4-mini` 15/15, `deepseek-chat` 15/15, `gpt-4o-mini` 14/15 [+1 syntax], `gpt-4.1-mini` 13/15 [+1 syntax]) |
| [`examples/benchmark_ab_v13/REPORT.md`](examples/benchmark_ab_v13/REPORT.md) | Fair A/B eval (`Rust + tests` vs. `Axiom + SMT`) | Budget-matched 8-task `v1.3` suite with independent hidden acceptance tests (`gemini-3.5-flash-lite` 8/8 vs. 8/8; `gpt-4o-mini` 3/8 with 4 FP vs. 7/8 with 0 FP) |
| [`examples/benchmark_hole_eval/README.md`](examples/benchmark_hole_eval/README.md) | 3-arm `HoleTask` v3 eval (`T01`–`T10`) | `rust-monolith` vs. `rust-micro` vs. `axiom-hole`; bundled upgrade logs (`v3 context + mul_div_floor + repair_hint`, `30k` soft cap: `gemini-3.5-flash-lite` 7/8→8/8, -22.8% tok; `gpt-4o-mini` 3/8→5/8, -31.8% tok; 0 FP / 0 OOS) |
| [`examples/escrow_ledger.ax`](examples/escrow_ledger.ax) | Financial escrow | `Decimal`, Record `invariant`, `Enum`, `ghost fn`, `if / else` |
| [`examples/multi_file_ledger/ledger.ax`](examples/multi_file_ledger/ledger.ax) | Multi-file ledger | `import "types.ax";`, nested Record invariants, `Enum(Decimal)`, `Record == Record`, condition flips |
| [`examples/rbac_policy.ax`](examples/rbac_policy.ax) | Access control (RBAC) | Non-recursive `Enum`, Record `invariant`, `match` / `if / else` |
| [`examples/rate_limiter.ax`](examples/rate_limiter.ax) | Token-bucket rate limiter | Record `invariant`, `ghost fn`, `if / else` |
| [`examples/hole_quickstart.ax`](examples/hole_quickstart.ax) | Hole synthesis quickstart | `safe_abs(x: Int) -> Int` with `?abs_hole`, solved via `pool solve --engine mock` |
| [`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax) | Self-hosted gate policy | 11-variant `GateStatus`, proved + mutation-tested compiler gate |
| [`examples/transfer.ax`](examples/transfer.ax) | Account transfer service | Z3-proved `compute_transfer` core + effectful `execute_transfer` shell (`Database`, `Clock`, `AuditLog`, zero `Expr::Raw`) |
| [`examples/game_loop.ax`](examples/game_loop.ax) | Frame-stepping game loop | Immutable state updates + `Render` / `Input` effects |
| [`examples/wasm_ts_demo/`](examples/wasm_ts_demo/README.md) | Pure Wasm Component → TypeScript | Runnable `escrow_ledger.ax` via `axiom export-wit --guest-rust` + `wasm32-wasip2` + `jco` (`node --test`) |
| [`examples/game_survivor/ax/survivor_core.ax`](examples/game_survivor/ax/survivor_core.ax) | Axiom Survivors (Unity) | 15-function game core + zero-GC double-buffer C# bridge ([README](examples/game_survivor/README.md)) |
| [`examples/benchmark_200/ax/engine_200.ax`](examples/benchmark_200/ax/engine_200.ax) | Historical stress fixture | 171 boilerplate + 29 distinct RPG formulas from pre-v11/v12 sampling ([accuracy notice](examples/benchmark_200/Benchmark_ax.md)) |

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

- **Built-in Language Server (`axiom lsp`)**: Zero-dependency JSON-RPC 2.0 server over stdio with fast static diagnostics on open/change, full Z3 verification and live `AX003` effect diagnostics on save, hover with contracts/invariants/effects, lossless comment-preserving formatting, go-to-definition, completion, document symbols, and multi-file `import` support. Ready-to-copy configs for Neovim, Helix, Zed, and VS Code are in [`editors/vscode-axiom/README.md`](editors/vscode-axiom/README.md).
- **VS Code extension** ([`editors/vscode-axiom/`](editors/vscode-axiom/README.md)): Ready to install locally or package as a `.vsix` (`v1.4.2`, `vsce package --no-dependencies`) with a **zero-dependency built-in LSP client** (`extension.js` + `lsp_client.js` launching `axiom lsp` for diagnostics, hover contracts, comment-preserving formatting, go-to-definition, completion, document symbols, and multi-file `import` support), TextMate syntax highlighting for `.ax` files, bracket/comment configuration, and **8 snippets** (`fn-contract`, `type-inv`, `ghost-fn`, `enum-match`, `effect-fn`, `hole`, `effect-def`, `enum-def`).
- **Agent skills** ([`skills/README.md`](skills/README.md)): Drop-in workflows for coding agents:
  - [`skills/axiom-pipeline/SKILL.md`](skills/axiom-pipeline/SKILL.md) — end-to-end Architect → Worker → Verify → Healer pipeline
  - [`skills/axiom-interactive/SKILL.md`](skills/axiom-interactive/SKILL.md) — two-stage human-in-the-loop contract review and hole filling
  - [`skills/axiom-architect/SKILL.md`](skills/axiom-architect/SKILL.md) — ADT, Record `invariant`, `ghost fn`, Effect, Contract, and `?hole` design
  - [`skills/axiom-worker/SKILL.md`](skills/axiom-worker/SKILL.md) — minimal-context single-expression `?hole` implementation
  - [`skills/axiom-healer/SKILL.md`](skills/axiom-healer/SKILL.md) — counterexample and per-obligation (`ObligationReport`) repair guide

---

## Honest Boundaries & TCB

Axiom is explicit about its trust boundaries. Know them before relying on a proof (full details in [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md)):

- **Fail-closed `Float` skip**: IEEE-754 `Float` is not soundly modeled by Z3's `Real` theory. Contracted functions transitively tainted by `Float` return `Skipped` (and fail `axiom verify`). Use fixed-point `Decimal` (`0.0d`, `i64` micros) for exact contracted math; mixing `Decimal` and `Float` is a `TypeError`.
- **Non-recursive `Enum` & bounded `List<T>` payloads only**: `Enum` definitions with recursive cycles, `Float`, `String`, or other unsupported payload sorts — as well as `List<Float>` and `List<String>` — are skipped fail-closed rather than emitting unsound SMT encodings.
- **Untrusted LLM synthesis**: LLM engines (`openai`, `anthropic`, `gemini`, `ollama`, `openai-compat`, `codex`) sit outside the TCB — every generated candidate must pass Z3 formal verification and the fail-closed CAS gate (`--strict`). API keys are passed via `stdin` (`curl --config -`) and HTTP headers (`x-goog-api-key` for Gemini), never in `argv` or URL query strings, and are redacted from error outputs.
- **VS Code Marketplace publishing**: The extension (`editors/vscode-axiom/`) includes a zero-dependency built-in LSP client and packages cleanly to `.vsix` locally via `vsce package --no-dependencies`, though it is not yet published to the VS Code Marketplace.
- **Spec-vs-intent gap**: Z3 proves your code matches the written contract, not that the contract captures business intent. Use `--check-contract-strength --fail-on-weak` (now prioritizing `"swap if/else branches"` and `"drop logical negation (!)"` mutants) and human review to catch weak specs.
- **Host/FFI boundaries**: Declared `effect` implementations and host runtime code outside the Axiom module sit outside the SMT proof boundary (uncontracted `effect` shells calling contracted pure helpers are skipped by SMT unless contracts are attached). `ghost fn` declarations and ghost-calling contract clauses are erased from all codegen targets.
- **Solver sealing & pinning**: `SealedSolverBinary` guards against TOCTOU swapping and records SHA-256 provenance, but does not verify upstream vendor signatures on arbitrary `AXIOM_Z3_PATH` binaries. Pass `--pin-solver-sha256 <hex>` to `axiom doctor`, `axiom verify`, and `axiom audit-cert` in CI/release pipelines to pin an expected Z3 digest.

---

## Contributing & License

- **Contributing**: See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup, CI gates, and contract-lock rules.
- **Agent operating rules**: See [AGENTS.md](AGENTS.md) for repository commands, hard engineering rules, and the workspace crate map.
- See the [changelog](CHANGELOG.md) for changes since `v1.4.0`, including those originally planned for `v1.4.1` and now included in `v1.4.2`.
- **License**: Released under the [MIT License](LICENSE).
