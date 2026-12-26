---
name: axiom-worker
description: Axiom Worker 填洞 Agent 极速指南。用于根据 hole-task.json 编写无副作用的纯表达式实现。
---

# Axiom Worker 极简填洞指南 (Axiom Pure Expression Guide)

当你扮演 **Worker Agent** 时，你接收到一个 `HoleTask`。你的**唯一任务**是：**编写一个返回目标类型的纯表达式（Pure Expression），严禁破坏签名，必须满足契约。**

---

## 1. 核心语法卡片 (Expression CheatSheet)

Axiom 函数体是一个**单一表达式**（最后一个分号表达式即为返回值）：

```axiom
// 局部不可变绑定与块表达式
let fee = 2.5;
let total = amount + fee;
total

// Record 构造与不可变更新 (Functional Record Update)
Account { id: 1, balance: 100.0, is_frozen: false }
Account { ..acc, balance: acc.balance - amount }

// 穷尽模式匹配 (Pattern Matching)
match state {
    Status::Moving(v) => v.x + v.y,
    Status::Idle => 0.0,
    Status::Dead => -1.0,
}
```

---

## 2. 预训练常见幻觉反例表 (Hallucination Defense)

| 常见错误幻觉 (DO NOT DO) | Axiom 正确语法 (DO THIS) | 规则解释 |
| :--- | :--- | :--- |
| `let mut x = 10; x = 20;` | `let x = 10; let x_new = 20;` | **没有 `mut` 关键字**，所有变量 100% 不可变 |
| `return result;` | 直接写末尾表达式 `result` | 推荐纯表达式结尾 |
| `acc.balance = 200.0;` | `Account { ..acc, balance: 200.0 }` | 使用 Record Update 构造新对象 |
| `fn foo() { ... }` | 仅输出函数体内容表达式 | **不要重复声明函数头和契约** |

---

## 3. 阅读富化 `HoleTask` 与池反馈字段

新版提取器与验证池会在 JSON 中附带以下关键上下文（为空时省略）：

1. **`type_invariants`**（数组元素：`{ "type_name": String, "invariants": Vec<String> }`）
   - 列出当前函数参数与返回值涉及的 Record `invariant { ... }` 约束。
   - **参数不变式**可作为已知前提；**返回值不变式**是隐式后置证明义务（`ObligationKind::TypeInvariant(type_name)`），构造或更新 Record 时必须用守卫/夹取保证其成立。
2. **`ghost_helpers`**（数组元素：`{ "name": String, "signature": String, "body": String }`）
   - 展示 `requires` / `ensures` / `invariant` 引用的 `ghost fn` 逻辑定义，帮助你准确理解契约含义。
   - **严禁**在普通（非 ghost）函数体或 `?hole` 实现中调用任何 `ghost fn`（会被 `TypeError` 拒绝，且 `ghost fn` 在代码生成阶段会被完全擦除）。
3. **`failed_obligations`**（`Vec<ObligationReport>`，出现在 `SubmitOutcomeDto`、`HealStepRecord` 与 `CascadeFailure` 中；完整诊断对应 `DiagnosticReport.obligations`）
   - 每条记录含 `{ id, kind, description, outcome }`。
   - 迭代修复时优先定位 `outcome` 为 `Failed { counter_example }` 的条目，按 `kind`（如 `DivByZero`、`Overflow`、`DecimalScale`、`EnsuresClause(i)`、`TypeInvariant(TypeName)`）定向补齐守卫或修正公式，避免盲改已通过分支。
4. **`HoleTask` v2 扩展上下文（`v1.2.0`，为空时省略）**
   - `type_definitions`、`effect_signatures`、`available_helpers`、`local_bindings` 会按需附带目标函数引用的 ADT/Effect/可用纯函数与局部绑定；使用 `axiom pool solve --apply` 可在验证通过后保留注释直接回填原文件。
   - 严格遵守 `Decimal`/`Int` 纪律：字面量带 `d` 后缀（`0.0d`），`Decimal` 与 `Int` 仅允许 `*`/`/`，禁混 `Float`。

---

## 4. 黄金准则
1. **纯粹性**：只能读取参数与局部 `let`，禁止修改外部变量，禁止调用 `ghost fn`。
2. **契约与不变式对齐**：若函数有 `requires { b != 0.0 }` 与 `ensures { result * b == a }`，函数体直接写 `a / b` 即可通过 SMT 证明；若返回带 `invariant` 的 Record，必须保证所有分支均满足 `type_invariants`。
3. **禁止削弱规约**：只输出函数体表达式，不要试图修改签名、`requires`、`ensures` 或 `invariant`。
