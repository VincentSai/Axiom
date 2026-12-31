# Offline checks

## Ordered match differential runner

```sh
python tools/ordered_differential.py --axiom target/release/axiom --seed 617 --cases 2 --depth 2 --timeout 120 --out target/ordered.json
python tools/ordered_differential.py --axiom target/release/axiom --replay target/ordered.json --out target/replayed.json
```

Each program has six valid inputs covering the complete Option of Bool and
outer guard domain. A truth table supplies the oracle. The contract uses a
different match shape. The runner requires a strict proof and normal export
before compiling and running both Rust profiles. Time is bounded across the
batch and shrink attempts. Size limits are 100 programs and five guard levels.

`--inject-fault` appends an element in the test harness after export. It should
produce a nonzero exit and a divergence. Replay with the same flag to reproduce.
Only numeric generation parameters are read from replay files. The reducer
tries removing redundant guards and replacing list operations with literals.
It retains a change only if strict proof, input, expected output and both
observations still match the original disagreement. Minimality is relative
to these reductions. `--known` takes a JSON array of confirmed signatures.
Known divergences are counted separately. No signatures are accepted by default.
Timeout, rejection, unknown proof, unsupported encoding and tool failures fail
the run.

The CI smoke test exercises normal runs, fault injection, shrinking and
replay. Run the following from the repository root after building the CLI.

```sh
AXIOM_BIN=target/release/axiom python -m unittest tools/test_ordered_differential.py examples/benchmark_hole_eval/test_protocol.py
```

See [the local MCP server](mcp_verify/README.md) for read-only verification.
