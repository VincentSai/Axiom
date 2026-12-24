> **Languages / 语言 / 語言**: [English](en/SPECIFICATION.md) | [简体中文](zh-CN/SPECIFICATION.md) | [繁體中文](zh-TW/SPECIFICATION.md)

---

# Axiom 语言语法与语义规范草案 (Language Specification v0.1)

---

## 1. 基础语法与词法规则

- **注释**：单行 `//`，多行 `/* ... */`
- **标识符**：小写驼峰或蛇形命名 `variable_name`，类型与 Effect 采用大驼峰 `TypeName`
- **代码块**：强制使用大括号 `{ ... }`，分号 `;` 为语句分隔符（代码块最后一个表达式自动作为返回值）。

---

## 2. 类型系统 (Type System)

Axiom 拥有严格的静态类型系统，所有数据均为**不可变（Immutable）**。

### 2.1 原生类型 (Primitive Types)
- `Int` (64位有符号整数)
- `Float` (64位浮点数)
- `Decimal` (高精度定点/货币数)
- `Bool` (`true` | `false`)
- `String` (UTF-8 不可变文本)
- `()` (Unit 类型)

### 2.2 代数数据类型 (ADT)

#### 记录类型 (Product Type / Record) 与类型不变式 (`invariant`)
```rust
type Point = {
    x: Float,
    y: Float,
}

// 不可变更新 (Record Update)
let p1 = Point { x: 1.0, y: 2.0 };
let p2 = { ...p1, x: 3.0 }; // 生成新对象，不修改 p1

// 带类型不变式 (Record Invariant)
type Account = {
    id: Int,
    balance: Decimal,
} invariant {
    balance >= 0.0,
    self.id >= 0,
}
```
- `invariant { ... }` 子句求值类型必须为 `Bool`，字段支持裸写（`balance`）或通过 `self.` 引用（`self.id`）。
- 在形式化验证中，Record 参数的 `invariant` 自动注入为前置假设（`requires`），Record 返回值的 `invariant` 自动注入为后置证明义务（`ObligationKind::TypeInvariant(type_name)`）。
- 在 Rust 转译（`axiom-transpiler`）中，不含 `ghost fn` 调用的参数与返回值 Record 不变式会生成对应的运行时 `debug_assert!` 断言；含 `ghost fn` 调用的子句在代码生成阶段被擦除。

#### 和类型 (Sum Type / Enum)
```rust
type Shape =
    | Circle(radius: Float)
    | Rectangle(width: Float, height: Float)
    | Point
```

#### 泛型标准库类型
```rust
type Option<T> =
    | Some(value: T)
    | None

type Result<T, E> =
    | Ok(data: T)
    | Err(error: E)
```

---

## 3. 代数效应系统 (Algebraic Effect System)

Axiom 的所有外部交互必须通过显式定义的 `effect` 进行。

### 3.1 定义 Effect
```rust
effect FileSystem {
    fn read_file(path: String): Result<String, IoError>
    fn write_file(path: String, content: String): Result<(), IoError>
}
```

### 3.2 声明函数依赖的 Effect
```rust
fn load_config(path: String): Result<Config, ConfigError> 
    with [FileSystem] 
{
    let content = match FileSystem.read_file(path) {
        Ok(c) => c,
        Err(e) => return Err(ConfigError.IoFailure(e)),
    };
    parse_config(content)
}
```

---

## 4. 契约驱动设计 (Design by Contract)

函数可包含形式化断言：
- `requires { ... }`：前置条件，调用者必须保证；
- `ensures { ... }`：后置条件，函数实现必须保证，可访问特殊变量 `result`。

```rust
fn divide(numerator: Float, denominator: Float) -> Float
    requires {
        denominator != 0.0,
    }
    ensures {
        // 后置检查
        result * denominator == numerator
    }
{
    numerator / denominator
}
```

### 4.1 幽灵辅助函数 (`ghost fn`)
`ghost fn` 用于封装仅在规约验证中使用的纯逻辑（如守恒关系或抽象状态计算）：

```rust
ghost fn total_balance(a: Account, b: Account) -> Decimal {
    a.balance + b.balance
}

fn transfer(from: Account, to: Account, amount: Decimal) -> TransferResult
    requires {
        amount > 0.0,
        from.balance >= amount,
    }
    ensures {
        total_balance(result.from, result.to) == total_balance(from, to),
    }
{
    ?transfer_logic
}
```
- **纯洁性约束**：`ghost fn` **严禁** 声明 `with [...]` 效应或调用带副作用的操作。
- **调用边界**：仅允许在 `requires`、`ensures`、`invariant` 或其他 `ghost fn` 函数体内调用 `ghost fn`；在普通（非 ghost）函数体内调用会被静态类型检查拒绝（`TypeError`）。
- **零运行时开销与擦除**：`ghost fn` 定义以及任何调用了 `ghost fn` 的契约子句，会在 `axiom-transpiler`、`axiom-ffi-gen`、`axiom-wit` 与 Unity Bridge 代码生成阶段被完全擦除。

### 4.2 逐条证明义务反馈 (`ObligationReport`)
验证器对每条独立形式化义务输出结构化 `ObligationReport`：
- `id: String` — 义务标识，采用 `<fn>::<kind>` 格式（如 `"transfer::requires_wf"`、`"transfer::requires_sat"`、`"transfer::ensures_0"`、`"transfer::inv_Account_0"`、`"transfer::overflow_result"`）
- `kind: ObligationKind` — `RequiresWellFormedness` | `PreconditionSatisfiability` | `DivByZero` | `Overflow` | `DecimalScale` | `EnsuresClause(usize)` | `TypeInvariant(String)`
- `description: String` — 人类可读的义务说明
- `outcome: ObligationOutcome` — `Proved` | `Failed { counter_example }` | `Unknown(String)` | `Skipped(String)`

`ObligationReport` 统一透出至：
- `DiagnosticReport.obligations`
- `SubmitOutcomeDto.failed_obligations`
- `HealStepRecord.failed_obligations`
- `CascadeFailure.failed_obligations`

### 4.3 契约强度检查 (`--check-contract-strength`)
运行 `axiom verify <file> --check-contract-strength`（可与 `--json`、`--strict` 组合）会对函数体执行确定性 AST 变异检验（Contract Falsification），防止过于宽松的契约（如 `ensures { true }`）伪装成有效证明：
- **变异算子**：覆盖算术/比较运算符、字面量、取反、常量置零，以及 `RecordInit`、`RecordUpdate` 和 `Call` 参数表达式变异。
- **报告结构 (`FalsificationReport`)**：包含 `status`（`Strong` | `WeakContract` | `Skipped`）、`mutants_tested`、`mutants_killed`、`surviving_mutants`（`{ mutation, mutated_expr, proof_level }`）与 `summary`。
- 若存在存活变异体，输出 `FalsificationStatus::WeakContract` 并在人类可读日志中打印 `WEAK CONTRACT WARNING`。

---

## 5. 打洞协同语法 (Hole-Driven Syntax)

在函数实现未完成时，使用 `?hole_identifier` 占位：

```rust
fn calculate_tax(income: Decimal, rate: Decimal) -> Decimal
    requires {
        income >= 0.0,
        rate >= 0.0 && rate <= 1.0,
    }
    ensures {
        result >= 0.0
    }
{
    ?tax_calculator_logic
}
```

### 编译器生成的打洞任务描述协议 (JSON Schema)
以第 4.1 节中引用 Record `invariant` 与 `ghost fn` 的 `transfer` 打洞任务为例：

```json
{
  "$schema": "https://axiom-lang.org/schemas/hole-task.json",
  "hole_id": "transfer_logic",
  "target_function": "transfer",
  "parameters": [
    { "name": "from", "type": "Account" },
    { "name": "to", "type": "Account" },
    { "name": "amount", "type": "Decimal" }
  ],
  "return_type": "TransferResult",
  "allowed_effects": [],
  "contracts": {
    "requires": ["amount > 0.0", "from.balance >= amount"],
    "ensures": ["total_balance(result.from, result.to) == total_balance(from, to)"]
  },
  "type_invariants": [
    {
      "type_name": "Account",
      "invariants": ["balance >= 0.0", "self.id >= 0"]
    }
  ],
  "ghost_helpers": [
    {
      "name": "total_balance",
      "signature": "ghost fn total_balance(a: Account, b: Account) -> Decimal",
      "body": "a.balance + b.balance"
    }
  ]
}
```
> 注：`type_invariants` 与 `ghost_helpers` 为可选字段（为空时通过 `skip_serializing_if = "Vec::is_empty"` 省略）。当目标函数不涉及带 `invariant` 的 Record 或未在契约中引用 `ghost fn`（如上文 `calculate_tax`）时，这两个字段不会出现在序列化 JSON 中。

---

## 6. 模式匹配与控制流 (Pattern Matching)

所有的分支判断优先采用穷尽模式匹配（Exhaustive Matching）：

```rust
fn area(shape: Shape) -> Float {
    match shape {
        Shape.Circle(r) => 3.14159265 * r * r,
        Shape.Rectangle(w, h) => w * h,
        Shape.Point => 0.0,
    }
}
```
