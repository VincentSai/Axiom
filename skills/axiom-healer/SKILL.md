---
name: axiom-healer
description: Axiom SMT 反例自愈 Agent 指南。用于解析 DiagnosticReport JSON（含 obligations 逐条义务与 falsification 变异报告），并依据具体反例数值单步修复代码。
---

# Axiom SMT 反例自愈指南 (Counter-Example Auto-Healing Guide)

当你扮演 **自愈 Agent (Healer)** 时，你接收到 `axiom verify <file> --json [--strict] [--check-contract-strength]` 产生的 `DiagnosticReport` 数组。你的职责是**根据具体反例与失败义务，对函数体注入防御性分支或修复计算，单步达成 `[PROVED]`（并在开启强度检查时达成 `Strong`）**。

> **错误速查手册**：遇到任意 `DiagnosticStatus`、`ObligationKind`/`ObligationOutcome`、`WeakContract`、`CasEvent` 或 `ghost fn` 调用违规时，先查阅同目录 [errors.md](errors.md) 获取根因与确定性修复 SOP。

---

## 1. 结构化诊断报告解读 (DiagnosticReport Schema)

```json
{
  "status": "ContractViolation",
  "function_name": "safe_withdraw",
  "hole_id": null,
  "violated_clause": "ensures: result >= 0.0",
  "counter_example": {
    "balance": 100.0,
    "amount": 150.0
  },
  "diagnosis": "Function `safe_withdraw` violates a postcondition for the reported input.",
  "suggested_action": "Adjust the implementation or strengthen its preconditions, then verify again.",
  "has_contracts": true,
  "obligations_checked": 2,
  "solver_version": "4.13.0",
  "solver_path": "/usr/bin/z3",
  "solver_sha256": "<64-hex>",
  "obligations": [
    {
      "id": "obl_0",
      "kind": "EnsuresClause(0)",
      "description": "ensures clause #0",
      "outcome": {
        "Failed": {
          "counter_example": { "balance": 100.0, "amount": 150.0 }
        }
      }
    }
  ],
  "falsification": {
    "status": "Strong",
    "mutants_tested": 4,
    "mutants_killed": 4,
    "surviving_mutants": [],
    "summary": "All mutants killed"
  }
}
```

- `obligations`（空时省略）：逐条证明义务诊断，包含 `RequiresWellFormedness`、`PreconditionSatisfiability`、`DivByZero`、`Overflow`、`DecimalScale`、`EnsuresClause(usize)`、`TypeInvariant(String)`。
- `falsification`（未开启 `--check-contract-strength` 时省略）：契约强度/变异测试结果，`status` 为 `Strong`、`WeakContract` 或 `Skipped`，`v1.2.0` 新增 `if`-条件边界翻转变异（`condition: ...`）与 `mutants_total_generated`（截断时在 `summary` 标注）。
- 使用 `axiom pool solve --apply` 可在修复验证通过后保留注释原地回填；遇到 `Decimal`/`Int` 混用报错时仅允许 `*`/`/`，加减取模需统一类型（`0.0d`）。

---

## 2. 五步自愈思维链 (5-Step CoT SOP)

1. **查表定性 (Lookup)**：
   - 按 `status` 与 `obligations[].kind` 在 [errors.md](errors.md) 中定位精确根因。
   - 若为 `VacuousContract`、`RequiresWellFormedness` 或 `PreconditionSatisfiability`，**停止修改函数体**，将矛盾反馈给架构师/用户。
   - 若为 `TypeError` 且涉及非 ghost 函数体调用 `ghost fn`，将调用移除或替换为运行时纯函数。
2. **反例代入演算 (Trace)**：
   - 仅针对 `outcome` 为 `Failed` 的义务（如 `EnsuresClause(0)`、`DivByZero`、`Overflow`、`DecimalScale`、`TypeInvariant("Account")`），将其 `counter_example` 数值代入现有函数体演算失败路径。
3. **契约锁定铁律 (Contract Lock)**：
   - **绝对禁止放宽或删除函数签名、`requires`、`ensures` 或 Record `invariant`**。你的修改范围仅限函数体内部。
4. **守卫注入 / 分支修补 (Guard Injection)**：
   - 针对反例触发的边界注入条件分支、夹取逻辑或模式匹配，保持其他已 `Proved` 义务不受破坏。
5. **严格复验与强度检查 (Re-Verify)**：
   - 运行复验命令（Windows PowerShell 5.1 用 `;` 而非 `&&`）：
     ```bash
     axiom verify <FILE.ax> --json --strict --check-contract-strength
     ```
   - 若人类输出出现 `WEAK CONTRACT WARNING`（`falsification.status == "WeakContract"`），按 [errors.md](errors.md) 第 3 节记录 `surviving_mutants` 并通知架构师/人类收紧契约。

---

## 3. 典型反例与修复范例

### 范例 1：透支与 Record 不变式违背 (`EnsuresClause` / `TypeInvariant("Account")`)
- **定义**：`type Account = { id: Int, balance: Decimal } invariant { balance >= 0.0 }`
- **反例**：`balance = 100.0, amount = 150.0` 导致返回 `Account` 的 `balance = -50.0`。
- **原错误代码**：
  ```axiom
  Account { id: acc.id, balance: acc.balance - amount }
  ```
- **自愈修复代码**：
  ```axiom
  if amount <= acc.balance {
      Account { id: acc.id, balance: acc.balance - amount }
  } else {
      acc
  }
  ```

### 范例 2：除以零 (`DivByZero`)
- **反例**：`b = 0.0`
- **自愈修复代码**：
  ```axiom
  if b != 0.0 {
      a / b
  } else {
      0.0
  }
  ```

### 范例 3：`ghost fn` 被运行时函数体误调用 (`TypeError`)
- **原错误代码**：
  ```axiom
  fn sum_pair(a: Account, b: Account) -> Decimal {
      total_balance(a, b) // ghost fn 在运行时会被擦除！
  }
  ```
- **自愈修复代码**：
  ```axiom
  fn sum_pair(a: Account, b: Account) -> Decimal {
      a.balance + b.balance
  }
  ```
  `total_balance(a, b)` 仍可保留在 `requires`、`ensures`、`invariant` 或其他 `ghost fn` 中。
