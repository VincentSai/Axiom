> **Languages / 语言 / 語言**: [English](en/SPECIFICATION.md) | [简体中文](zh-CN/SPECIFICATION.md) | [繁體中文](zh-TW/SPECIFICATION.md)

---

# Axiom 语言语法与语义规范 (Language Specification v1.1.0)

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

### 2.3 重复声明检查 (Duplicate-Declaration Rules)
静态类型检查器（`crates/axiom-diagnostics/src/typecheck.rs`）在验证前强制拒绝模块内的重复声明（返回 `TypeError`）：
- **类型命名空间**：`Record` 与 `Enum` 共享同一类型命名空间，不允许重名。
- **Record 字段**：同一 `Record` 内不允许重复字段名。
- **Enum 变体**：同一 `Enum` 内不允许重复变体名。
- **Effect 与操作**：模块内不允许重复 `effect` 名称，同一 `effect` 内不允许重复操作名。
- **函数与参数**：模块内不允许重复函数名，同一函数或 `effect` 操作内不允许重复参数名。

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
- **变异算子**：覆盖算术/比较运算符、字面量、取反、常量置零、`RecordInit`、`RecordUpdate` 与 `Call` 参数表达式变异，并优先调度 `"swap if/else branches"`（脱糖后的 `Bool` `match` 分支互换）与 `"drop logical negation (!)"` 高信号变异（排在 `MAX_MUTANTS` 截断之前）。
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

### 6.1 纯 `if / else if / else` 表达式
Axiom 支持纯函数式的 `if / else if / else` 表达式作为 `Bool` 穷尽匹配的语法糖：

```axiom
if acc.balance >= amount {
    { ...acc, balance: acc.balance - amount }
} else if amount == 0.0d {
    acc
} else {
    acc
}
```

- **解析脱糖规则**（见 `crates/axiom-parser/src/lib.rs`）：每个 `if cond { then_branch } else { else_branch }` 直接脱糖为 `Expr::Match`：
  ```rust
  Expr::Match {
      target: Box::new(cond),
      arms: vec![
          MatchArm { pattern: Pattern::Literal(Literal::Bool(true)), body: then_branch },
          MatchArm { pattern: Pattern::Literal(Literal::Bool(false)), body: else_branch },
      ],
  }
  ```
- **必需 `else` 分支**：纯表达式必须有返回值，省略 `else` 会报 `ParseError`（`expected \`else\` for pure \`if\` expression`）。
- **`else` 续接约束**：`else` 之后必须紧跟 `if`（链式 `else if`）或 `{`（分支代码块）；条件表达式中禁用裸 Record 字面量初始化（避免与分支 `{` 歧义），分支代码块内恢复允许。
- **注释保留格式化与规范化投影**：自 `v1.1.0` 起，`axiom fmt` 默认调用无损注释保留格式化器（`crates/axiom-vfs/src/fmt.rs` 中的 `axiom_vfs::format_source`），100% 保留 `//` 行注释与 `/* ... */` 块注释、声明顺序、有意保留的空行及惯用的 `if / else if / else` 语法，在解析错误时 Fail-Closed，并在仓库全部 `.ax` 文件上保持幂等与 AST 等价；仅在显式传入 `--canonical-ast` 时通过 `axiom_vfs::export_module_to_source` 执行无注释的规范化 AST 投影（同样将双分支 `Bool` `Expr::Match` 反向投影回惯用的 `if / else if / else`）。

---

## 7. CLI 验证与开发体验命令

以下为当前 `axiom-cli` 提供的核心开发与门禁命令（均支持 `cargo run -p axiom-cli -- <cmd>`）：

- `axiom doctor [--json] [--pin-solver-sha256 <hex>]`：检查 `axiom` 版本（`1.1.0`）、MSRV（Rust `1.82`）、当前验证 Profile（`axiom-smt-v11-functional-records-and-enum-datatypes`）、Z3 `5.x` 求解器可用性与 SHA-256（可选 `--pin-solver-sha256` 校验）、`rustc` 及 `cargo` 状态；Z3 不可用或摘要不匹配时以非零状态退出。
- `axiom fmt <paths>... [--check] [--canonical-ast]`：递归发现目标文件或目录下的 `.ax` 文件。默认调用无损格式化器（`axiom_vfs::format_source`），100% 保留 `//` 与 `/* ... */` 注释、声明顺序、空行及惯用的 `if / else if / else` 语法，并在解析错误时 Fail-Closed；传入 `--canonical-ast` 可显式切换为无注释的规范化 AST 投影（`axiom_vfs::export_module_to_source`）；`--check` 仅校验不改写，若存在需重排文件或解析错误则非零退出。
- `axiom verify <paths>... [--json] [--format <text|json|sarif>] [--strict] [--check-contract-strength] [--fail-on-weak] [--emit-cert <path>] [--pin-solver-sha256 <hex>]`：支持多文件或目录递归发现 `.ax` 文件。`--format sarif` 输出 SARIF 2.1.0（规则 `AX001`–`AX009`）；`--fail-on-weak` 隐式开启变异式契约强度检验（`--check-contract-strength`），检测到任意 `FalsificationStatus::WeakContract` 即非零退出；`--emit-cert <path>` 生成可离线审计的 `ProofCertificate`（schema `1.0.0`）；`--pin-solver-sha256 <hex>` 锁定预期 Z3 摘要。
- `axiom audit-cert <cert.json> [--base-dir <dir>] [--require-strong] [--pin-solver-sha256 <hex>] [--json]`：无需启动 Z3，离线审计 `ProofCertificate` 的自完整性 SHA-256、验证 Profile、求解器摘要、源文件哈希与证明/变异状态，由自举的 `cert_audit_allows` 内核（`crates/axiom-diagnostics/ax/gate_policy.ax`）裁决。
- `axiom pool solve <file> --hole <id> [--engine <mock|codex|openai|anthropic|gemini|ollama|openai-compat>] [--model <id>] [--base-url <url>] [--api-key-env <var>] [--temperature <f32>] [--timeout-secs <u64>] [--max-steps 3] [--db <path>] [--strict] [--json]`：调用内置零额外 Rust 依赖的通用 LLM 综合与自愈引擎（`crates/axiom-agent-pool/src/llm.rs`）填充 `?hole`。`openai` 默认 `gpt-4o-mini`（`OPENAI_API_KEY`）、`anthropic` 默认 `claude-sonnet-4-20250514`（`ANTHROPIC_API_KEY`）、`gemini` 默认 `gemini-2.5-flash`（`GEMINI_API_KEY` / `GOOGLE_API_KEY`，密钥严格通过 `x-goog-api-key` 请求头传递）、`ollama` 默认 `qwen2.5-coder:7b`（`http://127.0.0.1:11434/v1/chat/completions`，免密钥）、`openai-compat`（别名 `http`、`custom`）通过 `--base-url` / `AXIOM_LLM_BASE_URL` 与可选 `--api-key-env` / `AXIOM_LLM_API_KEY` 接入（其余云端提供方均支持 `AXIOM_LLM_API_KEY` 回退）。所有 LLM 生成候选均视为完全不可信输入，必须通过相同的 Z3 形式化证明与 Fail-Closed CAS 门禁（`--strict`）。
- `axiom lsp`：内置零依赖 JSON-RPC 2.0 stdio 语言服务器，提供打开/编辑时快速静态诊断、保存时完整 Z3 验证、含契约/不变式/效应的悬停提示（hover）以及保留注释的文档格式化（`textDocument/formatting`）。
