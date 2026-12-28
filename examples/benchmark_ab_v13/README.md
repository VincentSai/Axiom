# Axiom v1.3.0 Complex A/B Benchmark Task Pack (`examples/benchmark_ab_v13`)

8 realistic, multi-constraint business tasks exercising Axiom v1.3.0 features with identical natural-language specifications shared by the **Rust + local unit tests** arm and the **Axiom + SMT** arm, graded against an independent **hidden business acceptance suite**.

## Layout & Isolation

- `tasks.json` — manifest describing all 8 tasks, paths, hole IDs, exported signatures, and module shim metadata for multi-file tasks (`05_cross_module_pricing`, `08_cross_module_escrow`).
- `specs/<id>.md` — identical natural-language specification shared by both arms (zero leakage of reference solutions or hidden tests).
- `rust_arm/<id>/` — unimplemented `todo!()` Rust templates (+ matching submodules for tasks 05 & 08) and representative nominal local tests (`local_tests.rs`).
- `axiom_arm/<id>/` — unimplemented `?hole` Axiom templates (+ matching imported modules for tasks 05 & 08).
- `hidden_acceptance/<id>.rs` — independent Rust acceptance test harness compiling cleanly against BOTH the Rust arm output AND `axiom emit-rust` output (with `-C debug-assertions=yes`). Never exposed to evaluated agents or repair loops.
- `reference_solutions/` — reference Rust files and Axiom hole expressions used **only** by `validate_pack.py`.
- `validate_pack.py` — stdlib-only validator checking fail-closed templates, strict + contract-strength Axiom verification, Rust transpilation, and hidden acceptance pass rates.

## Validation

```powershell
python examples/benchmark_ab_v13/validate_pack.py
```
