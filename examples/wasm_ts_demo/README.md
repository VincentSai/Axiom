# Axiom → Wasm Component (WIT) → TypeScript Demo

Runnable end-to-end example compiling the verified pure-function module [`examples/escrow_ledger.ax`](../escrow_ledger.ax) into a **WebAssembly Component** (`wasm32-wasip2`) via `axiom export-wit --guest-rust`, transpiling it to ESM + TypeScript declarations with [`@bytecodealliance/jco`](https://github.com/bytecodealliance/jco), and executing real Node.js tests against the generated component.

## Scope & Current Status

- **Pure functions (`escrow_ledger.ax`)**: Verified end-to-end (`axiom verify --strict --check-contract-strength --fail-on-weak` → `emit-rust` → `export-wit` → `export-wit --guest-rust` → `cargo build --target wasm32-wasip2 --release` → `jco transpile` → `tsc --noEmit` → `node --test`).
- **`ghost fn` erasure**: Specification-only helper `total_funds` is erased before Rust/WIT/Wasm codegen and does not appear in the generated TypeScript exports.
- **Boundary checks in release Wasm**: `wasm-guest/Cargo.toml` sets `[profile.release] debug-assertions = true` so `axiom_transpiler`'s `debug_assert!` precondition and invariant guards trap when an untrusted TypeScript caller passes invalid inputs.
- **Effectful functions (future work)**: Functions with `with [Effect]` currently emit `todo!("wire effectful host handler for ...")` placeholders in `axiom export-wit --guest-rust`. Automatic host-handler wiring for effectful exports is not included yet.

## Prerequisites

- Rust toolchain with `wasm32-wasip2` target:
  ```powershell
  rustup target add wasm32-wasip2
  ```
- Node.js 22+ (tested on Node 24) and npm
- Z3 SMT Solver on `PATH`
- Axiom CLI built (`cargo build -p axiom-cli` from repository root)

## Quick Start

```powershell
cd examples/wasm_ts_demo
npm install
npm run build:wasm
npm run typecheck
npm test
```

## Pipeline Flow

```text
examples/escrow_ledger.ax
  ├─ axiom verify --strict --check-contract-strength --fail-on-weak
  ├─ axiom emit-rust ───────────────────────► wasm-guest/src/axiom_core.rs
  ├─ axiom export-wit ──────────────────────► wasm-guest/wit/escrow-ledger.wit
  └─ axiom export-wit --guest-rust ─────────► wasm-guest/src/wit_guest.rs
                                                    │
             cargo build --target wasm32-wasip2 --release
                                                    ▼
                    wasm-guest/target/wasm32-wasip2/release/axiom_escrow_wasm.wasm
                                                    │
                                              jco transpile
                                                    ▼
                   generated/axiom_escrow_wasm.{js,d.ts,core*.wasm}
                                                    │
                              src/escrow.ts + test/escrow.test.ts
```

Note: `wasm-guest/Cargo.toml` defines an empty `[workspace]` table so it stays isolated from the root Cargo workspace.
