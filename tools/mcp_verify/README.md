# Read-only local Axiom verification over MCP

Follow the [external Agent repair walkthrough](../../examples/mcp_credit_agent/README.md)
to generate a native stdio configuration, inspect an exact counterexample and
accept the corrected module in Rust.

Use a trusted Python 3.12 environment, a built Axiom CLI and Z3. Install the
pinned SDK in that environment. The server and smoke client work offline
once the dependencies are available.

```sh
python -m pip install -r tools/mcp_verify/requirements.txt
python -I tools/mcp_verify/server.py --workspace examples/stdlib --axiom target/release/axiom --timeout 60
```

Configure the MCP host to run the second command over stdio, using absolute
paths. The operator may set `--solver` to a trusted local Z3 executable.
The client cannot change these settings.

For reproducible calls, pass `--pin-axiom-sha256` and `--pin-solver-sha256`
with the two expected 64-digit hex digests. Pinning Z3 also requires `--solver`
or `AXIOM_Z3_PATH` so the server can check the selected file before discovery.
The server checks the files before execution and again before returning proof
results. `axiom` and `solver` include `sha256` and `pinned`. A pinned
client should require both flags and compare both hashes to its own lock.
Unpinned discovery remains available. `axiom_pin_mismatch` or
`solver_pin_mismatch` discards the result.

For Chocolatey installations, use the real Z3 path reported by
`axiom solver-info --json` with PATH discovery. The server rejects
`chocolatey/bin/z3.exe` with `solver_is_chocolatey_shim`, even if the launcher
matches the supplied digest. Both `--solver` and `AXIOM_Z3_PATH` select an
explicit file and bypass PATH discovery.

## Read-only tools

Discover the tools by name. The shared client helper in [discovery.py](discovery.py)
requires one read-only match per requested name, including when a legacy server
only advertises `verify`. Each tool accepts exactly the keys shown below.
The first path uses the workspace above. For the hole examples, start the
server with `--workspace examples/mcp_credit_agent`.

| Tool | Arguments | Meaning of a successful call |
| --- | --- | --- |
| `solver_info` | `{}` | `available` with the observed Axiom and Z3 versions, digests and pin flags |
| `verify` | `{"path":"demo.ax"}` | Strict verification of the entry and imports |
| `extract_holes` | `{"path":"task.ax"}` | `extracted` with the CLI's HoleTask v3 `tasks` list, empty for a complete module |
| `check_candidate` | `{"path":"task.ax","hole":"credit","expr":"balance + amount"}` | A strict proof for the named hole only |
| `explain_failure` | `{"path":"task.ax","hole":"credit","expr":"balance + amount"}` | A fresh candidate check with structured `failures` |

The last two examples deliberately fail to demonstrate an overflow. Use
`structuredContent.ok` and `status` to inspect the result. Additional keys, absolute
paths, parent traversal, non-files and links resolving outside the root are
rejected. Axiom's import loader additionally confines imports to the entry
file's directory tree. Use a local workspace with stable files and trusted
tool paths. This service does not isolate concurrent filesystem changes.

### Verify

A strict pass with uncontracted functions uses `strict_pass_with_skips`.
An empty module is incomplete.
`reports` contains the CLI diagnostics and `failed_obligations` lists
non-proved obligations. `solver` carries the available binary identity.
The server checks the digest using the CLI pin option. This original tool
preserves binary paths and raw CLI reports for compatibility. The four newer
tools omit local binary paths and include versions. Verification failures
use CLI status names.

### Candidate decisions

Supply a hole ID without the question mark (up to 256 ASCII letters, digits or
underscores) and one expression (up to 32,768 characters). The server writes the
text to a private temporary file so the CLI can never interpret client text as
a filename. Each request uses `pool status --strict` to snapshot the module in a
new temporary database, runs `pool submit --strict` and checks the imported
module hash again against a fresh load. It cleans up the private pool, receipts
and candidate file on completion, timeout or cancellation.

Only `ok: true`, `proved: true`, `status: "proved"` and `scope: "candidate"`
together indicate a strict candidate proof. Reassemble against the original
contracts and verify the entire module separately before export. Compare
`module_hash` (the CLI's canonical AST with imports), `expression_sha256`,
`hole` and both tool digests across calls. No tool accepts a previous verdict.

* `category: "candidate"` includes a reason and a repair hint. Syntax
  diagnostics include a local position. Each failed proof obligation has its
  own `outcome.Failed.counter_example_exact`. Preserve the integer strings
  for `Int` and `DecimalMicros` to avoid losing precision.
* `explain_failure` attaches a function, obligation ID, kind and repair hint to
  each failure. Static diagnostics have null obligation IDs and witnesses.
  A proved candidate has an empty `failures` list and category `success`.
* `category: "unproved"` covers sampling, skipped checks, vacuous contracts and
  unknown solver results. None establish candidate correctness.
* `category: "infrastructure"` indicates an invalid request target, unavailable
  toolchain or unusable result. Statuses include `path_denied`, `load_error`,
  `source_changed`, `unknown_hole`, `ambiguous_hole`, `timeout`,
  `solver_unavailable` and `incomplete`.

Treat cancellation, protocol errors and missing responses as failure.
The server makes no model requests, runs
no submitted commands and never writes to the workspace source, pool or receipts.

## Offline protocol tests

```sh
python tools/mcp_verify/smoke.py --axiom target/release/axiom
```

The official SDK client starts temporary servers, checks legacy discovery and
compares extraction, strict submission and per-obligation witnesses with CLI
results. It sends cancellation notifications and uses rustc to build a
temporary fixture that simulates incomplete results, binary replacement and
a cancelled candidate submission. The link test needs
permission to create a symlink or a Windows directory junction in a temporary directory.

## Windows and Linux CI

The [MCP job](../../.github/workflows/ci.yml) builds the checked-out CLI on
Windows 2025 and Ubuntu 24.04 with Python 3.12.10, MCP 1.30.0 and Node 24.19.0.
The [wheel pins](ci-wheels.txt) cover the SDK and both official x64
[Z3 5.5.0 wheels](https://github.com/Z3Prover/z3/releases/expanded_assets/z3-5.5.0).
Before execution, [CI](ci.py) checks the extracted solver's SHA-256. It then
checks the path, digest and version reported by `solver-info`. When updating
Z3, verify the upstream wheel and executable digests for both platforms.

Each job keeps one private toolchain lock in runner temp. Logs retain versions
and digests. Separate steps run the real stdio smoke, the Agent repair and
500-case Rust host checks, and offline evaluation regressions. Discovery runs
all `test_*.py` files in `examples/mcp_credit_agent` and
`examples/benchmark_hole_eval`. Missing tools, a missing or changed lock,
an empty suite, skipped tests or a missing required success fail the job.
No model service, API key or publishing permission is needed.

To regression-test the job itself, replay its Python steps in a disposable
checkout after setup. Start each case from the same clean build and lock.
Each of the following nine runs must exit nonzero.

| Change in the disposable copy | Steps to replay separately | Expected failure |
| --- | --- | --- |
| Remove `mcp.lock.json` from runner temp | stdio, Agent, evaluation | Missing build lock |
| Append a space to the lock, keeping its original digest | stdio, Agent, evaluation | Lock digest mismatch |
| Leave the evaluation test directory empty | evaluation | Zero cases |
| Keep only `test_blind_summary.py` among Agent tests | Agent | Required host checks missing even when every remaining test passes |
| Keep only `test_feedback.py` among evaluation tests and unset `AXIOM_BIN` inside the locked block before discovery | evaluation | Skipped cases |
