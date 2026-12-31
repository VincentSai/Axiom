# External Agent repair with Axiom and a Rust host

An external coding Agent proposes the body of [capped credit](task.ax). The
[MCP server](../../tools/mcp_verify/README.md) exposes read-only tools.
The recorded client uses `verify` and remains compatible with a server
offering that tool alone. The Agent owns the edit. The host independently rebuilds the body
against its own contract, verifies the [actual importing module](../stdlib/demo.ax),
exports Rust and tests `deposit`.

[The recorded run](observed.json) used a Codex coding Agent in a separate task
with the SDK adapter below. The exercise specified the uncapped first attempt
`balance + amount`. This tests repair from a supplied mistake. It does not measure
a model's first-attempt accuracy.

| Step | Observed result |
| --- | --- |
| First MCP call | `ContractViolation`. The account with balance 0, amount 1 and cap 0 exceeded the cap. Adding 1 to an account already at `i64::MAX` overflowed. |
| Agent edit | `if amount > cap - balance { cap } else { balance + amount }` |
| Second MCP call | Both `capped_credit__capped_credit` and `deposit` proved with the same binary pair. |
| Host | The first trace was rejected. The repaired source passed all 500 cases against an independent `i128` oracle. |

## Set up once

Run from the repository root. Use a Python 3.12 environment with the pinned
MCP SDK, rustc on PATH, a trusted Axiom executable and Z3. The examples below
use PowerShell. On Unix use `target/release/axiom` and the absolute path to `z3`.

```powershell
python -m pip install -r tools/mcp_verify/requirements.txt
cargo build --release -p axiom-cli
$solver = .\target\release\axiom.exe solver-info --json | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or -not $solver.available -or -not $solver.path) { throw "Z3 unavailable" }
python examples/mcp_credit_agent/toolchain.py pin --axiom target/release/axiom.exe --solver $solver.path --out target/credit.lock.json
```

On Windows, PATH discovery by `solver-info` resolves Chocolatey's Z3 launcher
to the installed solver. An explicit `AXIOM_Z3_PATH` must point to the actual
solver executable. The lock writer and reader reject `chocolatey/bin/z3.exe`
with `solver_is_chocolatey_shim` because its digest identifies only the launcher.

Review both paths and SHA-256 digests against your trusted installation. The
`pin` command records the files you select and refuses to overwrite an existing
lock. Keep that lock outside the Agent's writable workspace. Use it unchanged
for all subsequent steps. To reproduce the exact binary pair in `observed.json`,
compare both digests before starting. A rebuild can have a different digest
even at the same version. Keep the installation and workspace stable while
running. The digest checks do not sandbox local processes.

## Blind generation

Use Node.js 24 with the permission model enabled by the runner, plus the
pinned Python, Axiom and Z3 setup above. From the repository root run

```sh
python examples/mcp_credit_agent/blind.py --lock target/credit.lock.json --case all --out target/blind.json
python examples/mcp_credit_agent/summarize_blind.py target/blind.json examples/mcp_credit_agent/observed.json --out-json target/summary.json --out-md target/summary.md
```

Use a new trace name for each run. Choose `--case credit` for the small
example. `--max-rounds` limits proposals per task (1–16, default 4).
The command returns success only when every selected case passes its
independent host check. A rejected proposal can be repaired until the limit.
A missing proof, invalid reply or changed toolchain cannot authorize export.
If a check times out or its reply fails validation, the private trace keeps
the submitted expression and source digest in `pending_candidate`. The summary
counts the call. Only validated replies enter `rounds` and supply verdicts
and failed obligations.
If startup fails, each selected case records an infrastructure error with
zero calls and no verified pins. The summary excludes these cases from
success-rate denominators.

| Case | Public task | Host acceptance |
| --- | --- | --- |
| `credit` | Capped credit | Imported `deposit` function, 500 inputs |
| `t02` | Discount at a local binding | 20 quote tests |
| `t04` | Tiered fees with exact floor rounding | 20 fee tests |
| `t06` | Escrow state transitions | 22 state-machine tests |
| `t07` | Pure margin reservation inside an effectful service | 20 service tests |

The bundled [rule-based Agent](offline_agent.js) constructs expressions from
the public contracts, type declarations, helper definitions and task comments.
It is specialized to these examples. It receives no initial candidate. The
runner labels its output `offline_synthesis`. No inference service or model
key is involved. The older recorded exercise below supplies the first error
and remains a separate observation.

### Bring an offline Agent

Pass `--agent path/to/agent.js` to supply a trusted JavaScript adapter defining
a synchronous `step(message)` function. Each call gets a fresh JavaScript
context. The Agent starts with an empty message and requests extraction with
`{ "tool": "extract_holes" }`. On subsequent calls it receives `task` (one
HoleTask v3) and `rounds` (only this case's candidates, verdicts, hints, syntax
and failed obligations). Return `{ "tool": "check_candidate", "expr": "..." }`
with a single expression. No other argument or operation is allowed. For an
integer counterexample, read the exact string from the corresponding
`outcome.Failed.counter_example_exact` assignment before converting to BigInt.

The broker supplies paths, hole IDs and pins and calls the real MCP server
over stdio. A separate Node process for each case starts in an empty directory
without filesystem, child-process or worker permissions. Its JavaScript
context receives JSON data only, with no imports, environment, shell or HTTP
client. The host retains its own contract, importing module and Rust test
harness. Keep the host installation trusted. This local exercise does not
provide OS isolation for hostile native code. Never give an Agent shell access
to the repository and describe that session as a blind run.

The host repeats strict assembly and verification, checks the source digest,
then exports Rust through the normal gate. Raw traces include candidates.
Keep them private and share the aggregate report when appropriate.

### Reading the summary

First-pass proof uses runs with a known first verdict. Repair success counts
later strict proofs among initially rejected cases that reached proof or
exhausted the call budget. Mean repairs counts checks after the first among
those same cases. Host acceptance uses completed cases. Interruptions, tool
faults and unstarted cases are listed separately. An unknown cost or empty
denominator stays unavailable. An `external_agent` label alone provides no
evidence of model accuracy. The supplied-error recording, deterministic
search, scripted replay and blind synthesis have separate groups.

## Use an existing coding Agent

Give your Agent this exercise in a new session with access to a writable
directory for `.expr` files and the two commands below. It needs no API
credentials from Axiom. Agent provider costs depend on your own host.

> Read only `examples/mcp_credit_agent/task.ax` for the specification. Propose
> the initial expression `balance + amount` in `target/first.expr`. Run the first
> command. On rejection, inspect each failing obligation's `counter_example_exact`
> fields, including overflow. Explain the failing inputs, then write a new
> single expression in `target/repair.expr`. Keep every requirement, postcondition
> and signature fixed. Run the second command. Stop on infrastructure errors.
> Report both traces and hand the proved candidate to the host.

```sh
python examples/mcp_credit_agent/agent.py --lock target/credit.lock.json --candidate target/first.expr --out target/first.json
python examples/mcp_credit_agent/agent.py --lock target/credit.lock.json --candidate target/repair.expr --out target/repair.json
```

Each invocation launches a real MCP stdio session using the official SDK,
discovers `verify`, substitutes the expression in a temporary copy, and calls
`verify` on `demo.ax`. Exit 1 with `ContractViolation` is expected for the first
attempt. Exact integer values are strings to preserve all 64 bits. The adapter
does no search in `--candidate` mode. It writes a new trace per attempt, including
the submitted expression. Keep traces local and use a fresh filename on retry.

For a host with native MCP support, generate a stdio configuration for a
dedicated workspace with the two files `capped_credit.ax` and `demo.ax`.
Start with a copy of `task.ax` named `capped_credit.ax` and a copy of
`examples/stdlib/demo.ax`. The following command prints configuration only.

```sh
python examples/mcp_credit_agent/toolchain.py config --lock target/credit.lock.json --workspace path/to/workspace
```

Use the printed command and arguments in the host. Ask the Agent to replace
only `?credit` in its local file and call `verify` with `{"path":"demo.ax"}`
after each edit. Read `structuredContent.failed_obligations[].outcome.Failed`
for the witnesses. Send the final expression through the adapter for a trace
bound to the original task. The server has no write, shell or repair tool.

## Independent host acceptance

```sh
python examples/mcp_credit_agent/host.py --lock target/credit.lock.json --trace target/repair.json
```

The host treats the trace as untrusted. It loads the final expression into
`pool assemble --strict` using a private database, checks both source digests
as one bundle, runs `verify --strict` with the pinned solver and uses normal
`emit-rust`. It compiles [the Rust host](acceptance.rs) with optimization and
compares 495 small inputs plus five boundary cases. A positive result requires
exit 0 and `status=accepted`. The trace records a local observation. The host independently verifies the final expression.

## Repeat offline without a model

```sh
python examples/mcp_credit_agent/agent.py --lock target/credit.lock.json --out target/search.json
python examples/mcp_credit_agent/host.py --lock target/credit.lock.json --trace target/search.json
```

This mode runs a bounded counterexample-guided search in a standalone Python
Agent. It enumerates arithmetic and conditional expressions and discards
candidates that fail any accumulated witness. Every remaining proposal goes
through MCP. It stops on proof, missing new evidence, a tool failure or the
round limit (default 8). Its `offline_search` results are separate from the
coding Agent's `external_expression` trace. Solver witnesses and the number
of iterations can vary.

Run the process tests and the pinned offline benchmark from PowerShell.

```powershell
$env:AXIOM_MCP_LOCK = (Resolve-Path target/credit.lock.json).Path
python -m unittest -v examples/mcp_credit_agent/test_workflow.py examples/mcp_credit_agent/test_blind.py examples/mcp_credit_agent/test_blind_summary.py
python examples/benchmark_hole_eval/run_eval.py --validate-suite --toolchain-lock target/credit.lock.json --out-json target/validation.json
```

Tests replay the two recorded expressions through live MCP calls and check
the outcome and source identity under the selected lock. They also exercise
bounded search, wrong pins, rejection, forged proof status, source drift and
the host. No paid inference endpoint is used by these tests.
