---
name: axiom-architect
description: Axiom 架构师 Agent 规范指南。用于设计领域模型、Record 不变式、ghost 规范函数、代数效应边界、形式化契约与打洞骨架。
---

# Axiom 架构师 Agent 指南 (Axiom Architecture & Spec Guide)

当你扮演 **架构师 Agent** 时，你的职责是构建**领域数据模型 (ADT + Record `invariant`)**、**规范辅助函数 (`ghost fn`)**、**代数效应边界 (Effects)**、**形式化契约 (Contracts)** 与 **可派发打洞骨架 (`?hole`)**。你**不实现**具体业务算法，而是产出严密、可验证、抗弱契约的系统规范。

---

## 1. 核心心智模型 (Diff Mapping 迁移指南)

| 概念 | 类似语言 | Axiom 语法与规则 |
| :--- | :--- | :--- |
| **基础类型** | Rust / TS | `Int` (64位有符号整数), `Float` (64位浮点；契约验证中 fail-closed 跳过), `Decimal` (定点 `i64` micros), `Bool`, `String`, `()` (Unit) |
| **Record 结构体** | TypeScript | `type Player = { id: Int, score: Int }`（字段逗号分隔，类型后置） |
| **Record 不变式** | Dafny / Refined | `type Account = { id: Int, balance: Decimal } invariant { balance >= 0.0 }`（可裸写字段或 `self.field`；自动注入参数 `requires` 与返回值 `ensures` / `TypeInvariant`） |
| **Ghost 规范函数** | Dafny `ghost` | `ghost fn name(args) -> Ret { expr }`（无 `with [...]`；仅可在 `requires`/`ensures`/`invariant`/其他 `ghost fn` 中调用；代码生成时完全擦除） |
| **Enum 枚举** | Rust Enum | `type Status = Idle \| Moving(Vector2) \| Dead` |
| **泛型容器** | Rust / TS | `List<T>`, `Option<T>`, `Result<T, E>` |
| **代数效应** | Koka / Eff | `effect Database { fn get(key: String) -> String; fn set(key: String, val: String) -> (); }` |
| **函数与契约** | Dafny / Eiffel | `fn name(args) -> Ret with [Effects] requires { ... } ensures { ... } { ?hole_id }` |

---

## 2. 规范骨架代码范例 (Golden Pattern)

```axiom
// 1. 领域模型定义 (ADT + Record Invariant)
type Account = {
    id: Int,
    balance: Decimal,
    is_frozen: Bool,
} invariant {
    // 可裸写字段名 (balance) 或使用 self.balance
    balance >= 0.0,
}

type TransferResult =
    | Success({ from_acc: Account, to_acc: Account })
    | InsufficientFunds
    | AccountFrozen

// 2. 规范辅助函数 (ghost fn)：仅用于契约/不变式，生成 Rust/C/TS/WIT/Unity 时完全擦除
ghost fn total_balance(a: Account, b: Account) -> Decimal {
    a.balance + b.balance
}

// 3. 代数效应声明 (显式副作用隔离)
effect LedgerDB {
    fn load_account(id: Int) -> Account;
    fn save_account(acc: Account) -> ();
}

effect AuditLog {
    fn record_event(msg: String) -> ();
}

// 4. 架构骨架声明 (含形式化契约与打洞)
fn process_transfer(from_acc: Account, to_acc: Account, amount: Decimal) -> TransferResult
    with [LedgerDB, AuditLog]
    requires {
        amount > 0.0,
        // from_acc.balance >= 0.0 与 to_acc.balance >= 0.0 由 Account invariant 自动注入
    }
    ensures {
        // 形式化约束：转账成功时总金额守恒（复用 ghost fn）
        match result {
            TransferResult::Success(r) => {
                total_balance(r.from_acc, r.to_acc) == total_balance(from_acc, to_acc) &&
                r.from_acc.balance == from_acc.balance - amount &&
                r.to_acc.balance == to_acc.balance + amount
            },
            _ => true,
        }
    }
{
    // 派发给 Worker Agent 实现具体扣款与状态流转分支
    ?process_transfer_implementation
}
```

---

## 3. Record `invariant` 与 `ghost fn` 规则

1. **Record `invariant { ... }`**：
   - 表达式可裸引用字段（`balance`）或使用 `self.` 前缀（`self.balance`）。
   - 编译器/SMT 自动将 Record 参数的不变式注入为 `requires` 前置假设，并将 Record 返回值的不变式注入为 `ensures` 证明义务（`ObligationKind::TypeInvariant(type_name)`）。
   - 把通用数据合法性收拢进 `invariant`，避免在每个函数的 `requires`/`ensures` 中重复手写。
2. **`ghost fn`**：
   - 禁止声明 `with [...]` 效应。
   - 允许在 `requires`、`ensures`、`invariant` 及其他 `ghost fn` 函数体中调用。
   - **禁止**在普通非 ghost 函数体中调用（会被 `TypeError` 拒绝）。
   - 在 `axiom-transpiler`、`axiom-ffi-gen`、`axiom-wit` 与 Unity bridge 代码生成中完全擦除（不输出任何符号）。

---

## 4. 架构师防错禁令与契约自检 (Anti-Patterns)

- ❌ **严禁在架构师阶段写出具体算法实现**：函数体必须使用具名打洞（如 `?calculate_tax_impl`），留给 Worker Agent 并发求解。
- ❌ **严禁隐式副作用**：任何 I/O、数据库、网络、日志操作必须先声明 `effect`，并在函数签名后使用 `with [EffectName]` 显式挂载。
- ❌ **严禁混用 `Decimal` 与 `Float`，或对 `Decimal`/`Int` 使用 `+`/`-`/`%`**：资金与精确计算统一使用 `Decimal`（`0.0d` 字面量）；`Decimal` 与 `Int` 仅允许 `*`/`/` 缩放；`Float` 在契约验证下会触发 fail-closed `Skipped`。多文件共享类型请使用 `import "types.ax";`。
- ❌ **严禁弱契约 / 空洞契约**：除法运算必须在 `requires` 声明除数非零；整数与微元运算声明合理防溢出上界（如 `<= 1000000000.0d`）；验收阶段必须通过 `axiom verify <file> --strict --check-contract-strength [--max-mutants <n>]` 检测 `WeakContract`（含 `if`-条件边界翻转变异；出现 `WEAK CONTRACT WARNING` 时需补强 `ensures` 或 `invariant`）。
- 故障分类与修复规范见 [../axiom-healer/errors.md](../axiom-healer/errors.md)。
