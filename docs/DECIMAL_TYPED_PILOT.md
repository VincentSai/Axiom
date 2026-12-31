# Decimal type reuse pilot

Run the regression from the workspace root with Z3 and rustc installed.

```sh
cargo test -p axiom-cli --test cli_v12_e2e_test decimal_scale -- --nocapture
```

`TypedModule` borrows one immutable AST. It resolves whole Decimal bodies made
of scalar parameters, integer and Decimal literals, sequential unshadowed
bindings, multiplication and division. The type table uses the identity of
individual expression occurrences. Copies and mutants fall back to ordinary
inference. No addresses are persisted. Other operations, calls, ambiguous
bindings, contracts and Float expressions use the existing checks. Signature,
effect, hole, invariant, solver integrity and emission gates still run.

The differential test runs both modes against the same four functions and
compares the complete SMT queries and Rust output byte for byte. The measured
legacy mode builds the same eligibility index for counting and ignores its
answers. Each count below is a request for a type within the eligible bodies.
A legacy request can trigger further recursive requests. The counters exclude
index construction and untracked recursion inside the diagnostic checker.

| Stage | Legacy requests | Pilot legacy requests | Pilot resolved reads |
| --- | ---: | ---: | ---: |
| Body checks | 4 | 0 | 4 |
| SMT generation | 23 | 0 | 17 |
| Rust generation | 23 | 0 | 17 |

On Windows with Z3 5.5.0 all four functions proved. Queries and Rust matched.
Both compiled modes returned zero for minus one micro divided by two and
333333 micros for one divided by three Decimal units. The negative cases
compare legacy and pilot diagnostics and, for well-typed inputs, SMT queries.
Division by zero and unchecked doubling of an arbitrary Decimal gave
`ContractViolation`. Mixed addition, subtraction, remainder and scaling by
a Float binding gave `TypeError`. A contracted Float function gave `Skipped`
and failed strict verification.

Keep this bounded pilot. It eliminates repeat inference on this sample without
changing the encoding or receipt profile. Measure end-to-end cost and memory
before expanding it. The counters do not establish a speedup. Branches,
shadowing and user-defined calls need separate equivalence evidence.
