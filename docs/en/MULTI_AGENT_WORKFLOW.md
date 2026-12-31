> **Languages / 语言 / 語言**: [English](../en/MULTI_AGENT_WORKFLOW.md) | [简体中文](../zh-CN/MULTI_AGENT_WORKFLOW.md) | [繁體中文](../zh-TW/MULTI_AGENT_WORKFLOW.md)

---

# Axiom Multi-Agent Collaboration Protocol & Content-Addressed Codebase

---

## 1. Why Traditional Git Fails Multi-Agent Concurrency

Traditional software development relies on:
- Physical source files
- Lines of text
- Line-based Git Diff, branch merging, and rebasing

When 10 AI agents simultaneously implement features or fix bugs in the same module:
1. **Naming Collisions**: Agent A and Agent B introduce helper functions with the same name but different logic.
2. **Line-Level Merge Conflicts**: Multiple agents edit adjacent lines, producing conflicting Git markers that break automated pipelines.
3. **Dependency Drift**: Agent A alters a function signature without immediate notification to Agent B, causing compilation failures across the workspace.

---

## 2. Axiom's Content-Addressed AST Solution

Inspired by modern distributed version control and the Unison programming language, Axiom stores code as **immutable Abstract Syntax Tree (AST) hashes**.

```mermaid
graph TD
    A["Root Program (#root_89a)"] --> B["Module: Payment (#mod_41c)"]
    A --> C["Module: User (#mod_78e)"]
    B --> D["fn transfer (#fn_992a)"]
    B --> E["fn validate_balance (#fn_312f)"]
    D --> E
```

### Core Capabilities:
1. **Distinct revisions.** Different ASTs can have different hashes even when both functions are named `calculate_fee`. A single module still rejects duplicate function names.
2. **Three-way merge.** Axiom can combine independent changes. Incompatible edits to the same definition can produce a conflict report.
3. **Proof reuse.** A stored AST hash alone cannot establish proof. The pool checks the verification receipt against the current profile.

---

## 3. Standard Operating Procedure (SOP) for Multi-Agent Workflows

The diagram illustrates a possible schedule. The T08 offline fixture submits prepared candidates in parallel waves. Live T08 generates candidates one hole at a time. Neither run measures a speedup from six concurrent agents.

```mermaid
sequenceDiagram
    autonumber
    actor Arch as Architect Agent
    participant ASTDB as Axiom AST Codebase
    participant Engine as Axiom SMT / Type Engine
    actor W1 as Worker Agent 1 (Business Logic)
    actor W2 as Worker Agent 2 (Persistence)

    Arch->>ASTDB: 1. Commit top-level spec skeleton with ?hole placeholders
    ASTDB->>Engine: 2. Analyze AST and extract dispatchable hole tasks
    
    par Concurrent Task Execution
        Engine->>W1: Dispatch Task: ?transfer_impl (with contracts & bounds)
        W1->>W1: Synthesize pure expression
        W1->>ASTDB: Commit implementation node (#fn_w1_89)
    and
        Engine->>W2: Dispatch Task: ?db_adapter_impl
        W2->>W2: Implement SQLite Effect Handler
        W2->>ASTDB: Commit implementation node (#fn_w2_34)
    end

    ASTDB->>Engine: 3. Assemble complete AST graph
    Engine->>Engine: 4. Execute SMT verification and type checking
    alt Counterexample Detected (Bug)
        Engine-->>W1: Counterexample balance=100, amount=101
        W1->>W1: Self-heal based on concrete values
        W1->>ASTDB: Re-commit healed node (#fn_w1_90)
    else Verification Succeeded
        Engine->>ASTDB: Record module verification result
    end
```

---

## 4. Bounded automatic repair

### 4.1 Run `pool solve` locally

From the repository root, use the built-in `mock` engine with a local Z3 installation. It supplies fixed candidates without contacting a model service.

```sh
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3 --feedback-mode compact --strict --json
```

In the [absolute value example](../../examples/hole_quickstart.ax), the first candidate `x` violates the postcondition for negative inputs. Z3 proves the second candidate `match x < 0 { true => -x, false => x }` over the specified input range. Other tasks may stop early or exhaust their call budget.

- `--max-steps` includes the first call. The default feedback mode is `full`. Mode `compact` shortens only follow-up prompts. Each prompt carries up to four counterexamples. Read `history[].failed_obligations[].outcome.Failed.counter_example_exact` separately for each obligation. Preserve integer and decimal micro-unit values as strings.
- Within one solve and verification context, the loop skips resubmission of previously rejected ASTs. Compare `model_calls`, `strict_submissions` and `duplicate_candidates`. The `stop_reason` field reports `success`, `call_budget_exhausted`, `stalled`, `vacuous_contract` or `infrastructure_error`.
- Add `--apply` to write the verified expression back on success. The command above leaves the example unchanged.

### 4.2 External agents and acceptance

The [read-only MCP server](../../tools/mcp_verify/README.md) exposes tool identities via `solver_info` and tasks via `extract_holes`. Both `check_candidate` and `explain_failure` perform a fresh check of one candidate. The latter also explains each failed obligation. After candidate proof, the [independent host](../../examples/mcp_credit_agent/README.md) reassembles against its own contract, strictly verifies the entry module and imports, then tests the generated Rust.

[Paired evaluations](../../examples/benchmark_hole_eval/README.md#compare-repair-feedback) compare `full` and `compact` with the same task, initial rejection, toolchain, budget and round ID. Report strict repair and host acceptance separately. The `prompt_bytes` field counts UTF-8 bytes. Unknown provider token counts remain `null`. The [four-way offline replay](../../examples/benchmark_hole_eval/README.md#paired-mul_div_floor-ablation) varies the `mul_div_floor` hint and permission to call the function independently. Replay checks the workflow and cannot establish model performance or actual cost.
