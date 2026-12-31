> **Languages / 语言 / 語言**: [English](en/SPECIFICATION.md) | [简体中文](zh-CN/SPECIFICATION.md) | [繁體中文](zh-TW/SPECIFICATION.md)

---

# Axiom 语言语法与语义规范 (Language Specification v1.4.2)

---

## 1. 基础语法与词法规则

- **注释**：单行 `//`，多行 `/* ... */`
- **标识符**：小写驼峰或蛇形命名 `variable_name`，类型与 Effect 采用大驼峰 `TypeName`
- **代码块**：强制使用大括号 `{ ... }`，分号 `;` 为语句分隔符（代码块最后一个表达式自动作为返回值）。
- **多文件模块导入 (`import`)**：文件顶层或声明之间支持 `import "path/to/types.ax";` 或带别名 `import "path/to/types.ax" as Alias;`（分号可选），由 `axiom_parser::load_module_with_imports` 按拓扑顺序递归解析并去重（支持菱形依赖），自动检测循环导入与路径越界并 Fail-Closed 报错；带别名的导入通过两阶段规范化降级展开限定名称；无损格式化器 `axiom fmt` 会完整保留 `import` 行及其周围注释。

---

## 2. 类型系统 (Type System)

Axiom 拥有严格的静态类型系统，所有数据均为**不可变（Immutable）**。

### 2.1 原生类型 (Primitive Types)
- `Int` (64位有符号整数)
- `Float` (64位浮点数；在契约验证下 Fail-Closed 跳过，不可与 `Decimal` 混用)
- `Decimal` (高精度定点/货币数，底层为 `i64` 微元，`scale = 1_000_000`；字面量使用 `d` / `m` 后缀，如 `0.0d`、`10.5d`)
- `Bool` (`true` | `false`)
- `String` (UTF-8 不可变文本)
- `()` (Unit 类型)

#### 严格的 `Decimal` / `Int` 运算纪律 (`v1.2.0`)
- **禁止混用 `Decimal` 与 `Float`**：任何运算、比较或赋值混用都会被静态类型检查拒绝（`TypeError`）。
- **禁止混用 `Decimal` 与 `Int` 的加/减/取模**：`+`、`-`、`%` 以及比较运算符要求两侧同为 `Decimal` 或同为 `Int`。
- **仅允许 `Decimal` 与 `Int` 的 `*` / `/`（缩放/除权）**：乘法与除法允许 `Decimal * Int`、`Int * Decimal` 与 `Decimal / Int`（转译器与 SMT 编码器严格保持 `i64` 微元缩放语义与防溢出检查）。

### 2.2 代数数据类型 (ADT)

#### 记录类型 (Product Type / Record)、嵌套不变式与结构相等
```rust
type Point = {
    x: Decimal,
    y: Decimal,
}

// 不可变更新 (Record Update)：支持省略类型名或显式类型前缀（严格校验与 base 类型一致）
let p1 = Point { x: 1.0d, y: 2.0d };
let p2 = { ...p1, x: 3.0d }; // 生成新对象，不修改 p1
let p3 = Point { ...p1, y: 4.0d }; // v1.3.0：ty_name 严格校验必须匹配 p1 的解析类型

// 带类型不变式 (Record Invariant)
type Account = {
    id: Int,
    balance: Decimal,
} invariant {
    balance >= 0.0d,
    self.id > 0,
}

// 嵌套 Record：Wallet 自动继承 primary 与 reserve 各自的 Account invariant
type Wallet = {
    primary: Account,
    reserve: Account,
} invariant {
    primary.id != reserve.id,
}
```
- `invariant { ... }` 子句求值类型必须为 `Bool`，字段支持裸写（`balance`）或通过 `self.` 引用（`self.id`）。
- **递归 / 嵌套 / 调用点 / 局部不变式 (`v1.2.0`)**：
  - Record 参数与嵌套字段的 `invariant` 自动递归注入为前置假设（`requires`）。
  - Record 返回值、局部 `let` 绑定（`RecordInit` 与 `RecordUpdate`）以及纯函数调用点传入的 Record 实参，均会生成 `ObligationKind::TypeInvariant(type_name)` 证明义务。
- **结构相等 (`Record == Record`)**：`v1.2.0` 的 SMT 编码器与类型检查器支持相同 Record 类型的结构化 `==` / `!=` 比较（递归展开到所有支持字段）。
- 在 Rust 转译（`axiom-transpiler`）中，不含 `ghost fn` 调用的参数与返回值 Record 不变式会生成对应的运行时 `debug_assert!` 断言；含 `ghost fn` 调用的子句在代码生成阶段被擦除。

#### 和类型 (Sum Type / Enum) 与 Record 载荷
```rust
type Fee =
    | Flat(amount: Decimal)
    | Free

type Event =
    | Transfer(pair: Account)
    | Cancelled
```
- 支持无递归、载荷为 `Int`、`Decimal`、`Bool`、其他受支持 `Enum` 或受支持 **`Record`** 的代数枚举（`declare-datatype` 拓扑序编码）。
- 递归定义或包含 `Float` / `String` 等不支持载荷的 `Enum` 一律 Fail-Closed 跳过。

#### 内置泛型容器类型
语言内置 `Option<T>`（`Some(value)` / `None`）、`Result<T, E>`（`Ok(value)` / `Err(error)`）与 `List<T>` 泛型容器类型供签名、字段与 `effect` 操作使用。用户源码**不支持**声明自定义泛型类型（例如暂不支持 `type MyOption<T> = ...` 语法）。

自 `v1.3.0`（Profile `v15`）起，类型检查器与 SMT 验证器对内置泛型提供严格支持：
- **精确类型参数与实参 arity 检查**：拒绝裸 `Option`/`Result`/`List` 与错误元数（如 `Option<Int, Bool>`、`Result<Int>`）；拒绝裸 `Some`/`Ok`/`Err` 标识符（用户自定义枚举同名单元变体除外）与错误构造/模式 arity。
- **泛型统一与模式绑定**：通过 `Option<T>` / `Result<T, E>` 构造推断与递归统一检查返回类型、调用参数、`match` 分支与 `==`/`!=`；`match` 与 `is` 支持嵌套泛型（如 `Result<Result<Int, Bool>, Decimal>`）及 `Option.Some`/`Option.None`/`Result.Ok`/`Result.Err` 限定形式。
- **原生单态化 SMT 编码（含 `Option<List<T>>` / `Result<List<T>, E>`）**：SMT 编码器支持可表示类型参数的单态化 `Option<T>` / `Result<T, E>`（包含 `Option<List<T>>`、`Result<List<T>, E>` 与 `Unit` 载荷）并递归传播嵌套 `Record` 不变式。
- **双向 `let` 类型传播**：`let` 绑定支持从预期返回/上下文类型向下推断空列表与泛型空构造器（例如 `let xs = []; xs` 与 `let x = Option.None; x`）。

#### 有界列表 `List<T>` 与有界量词 (`v1.3.0` / Profile `v15`)
- **列表字面量与核心操作**：支持 `[]`、`[e1, e2, ...]`、索引访问 `xs[i]`、长度查询 `len(xs)` / `xs.len()`、不可变追加 `push(xs, v)` 以及不可变拼接 `concat(xs, ys)`。Rust 转译分别映射为 `Vec::new()` / `vec![...]`、`Vec` 下标访问（对已知 `Copy` 元素省略 `.clone()`，非 `Copy` 或未知元素自动 `.clone()` 防止 `E0507`）、`((xs).len() as i64)`、`clone`+`push` 与 `clone`+`extend`。
- **有界量词 (`forall` / `exists`)**：支持在 `requires`、`ensures`、`invariant` 与函数体内编写半开区间 `[start, end)` 上的有界量词：
  ```axiom
  forall i in 0..len(xs) { xs[i] >= 0 }
  exists i in 0..len(xs) { xs[i] == target }
  ```
  Rust 转译映射为 `((start)..(end)).all(|i| pred)` / `((start)..(end)).any(|i| pred)`，绑定变量 `i` 类型为 `Int`（`i64`）。
- **Z3 `Seq` 理论编码与 `List<Record>` 不变式**：SMT 编码器使用 Z3 `Seq` 理论对有界 `List<T>` 进行编码，自动将 `Record` 类型不变式递归传播到 `List<Record>` 元素，并为每次 `xs[i]` 索引生成 `ObligationKind::IndexOutOfBounds` 证明义务（`0 <= i && i < len(xs)`）。
- **Fail-Closed 限制**：`List<Float>` 与 `List<String>` 在契约验证下 Fail-Closed 跳过（`Skipped`）。

#### 溢出安全缩放除法内建 `mul_div_floor` (Profile `v16`)
- `mul_div_floor(a, b, c)` 计算精确的 `floor(a * b / c)`，签名支持 `(Int, Int, Int) -> Int` 与 `(Decimal, Int, Int) -> Decimal`（返回类型与首个参数 `a` 相同，要求 `c > 0`），可在纯函数体、`requires`、`ensures`、`invariant` 与 `ghost fn` 中使用（若用户函数或局部变量同名则按遮蔽处理）。
- SMT-LIB2 编码为精确数学整数除法 `(div (* a_smt b_smt) c_smt)`，并发出 `ObligationKind::DivByZero`（`c > 0`）与受 `c > 0` 保护的 64 位 `ObligationKind::Overflow` 安全义务；Rust 转译为无警告的 `i128::div_euclid` 计算块并附带 `debug_assert!` 保护。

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
fn load_config(path: String) -> Result<Config, ConfigError>
    with [FileSystem]
{
    match FileSystem.read_file(path) {
        Ok(c) => parse_config(c),
        Err(e) => Err(ConfigError.IoFailure(e)),
    }
}
```

---

## 4. 契约驱动设计 (Design by Contract)

函数可包含形式化断言：
- `requires { ... }`：前置条件，调用者必须保证；
- `ensures { ... }`：后置条件，函数实现必须保证，可访问特殊变量 `result`。

```rust
fn divide_decimal(numerator: Decimal, denominator: Decimal) -> Decimal
    requires {
        numerator >= 0.0d,
        numerator <= 1000000.0d,
        denominator >= 1.0d,
        denominator <= 1000000.0d,
    }
    ensures {
        result >= 0.0d,
        result <= numerator,
        result * denominator <= numerator,
    }
{
    numerator / denominator
}
```

> 注：IEEE-754 `Float` 在契约验证下会触发 Fail-Closed `Skipped`；需要 Z3 形式化证明的精确算术与货币计算请统一使用定点 `Decimal`（`0.0d`）。

### 4.1 幽灵辅助函数 (`ghost fn`)
`ghost fn` 用于封装仅在规约验证中使用的纯逻辑（如守恒关系或抽象状态计算）：

```rust
ghost fn total_balance(a: Account, b: Account) -> Decimal {
    a.balance + b.balance
}

fn transfer(from: Account, to: Account, amount: Decimal) -> TransferResult
    requires {
        amount > 0.0d,
        from.balance >= amount,
        to.balance + amount <= 1000000000.0d,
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
- `kind: ObligationKind` — `RequiresWellFormedness` | `PreconditionSatisfiability` | `DivByZero` | `Overflow` | `DecimalScale` | `IndexOutOfBounds` | `EnsuresClause(usize)` | `TypeInvariant(String)`
- `description: String` — 人类可读的义务说明
- `outcome: ObligationOutcome` — `Proved` | `Failed { counter_example }` | `Unknown(String)` | `Skipped(String)`

`ObligationReport` 统一透出至：
- `DiagnosticReport.obligations`
- `SubmitOutcomeDto.failed_obligations`
- `HealStepRecord.failed_obligations`
- `CascadeFailure.failed_obligations`

#### 精确反例与旧报告

函数报告、失败义务和提交结果通过 `counter_example_exact` 按变量名提供模型值。每个义务可能由不同查询产生，重放时按义务 ID 单独取值。下面的模型包含超出 JavaScript 安全整数范围的输入和金额 −1.234567。

```json
{
  "counter_example_exact": {
    "x": { "kind": "Int", "value": "9007199254740993" },
    "money": { "kind": "DecimalMicros", "value": "-1234567" }
  }
}
```

整数和定点微元使用十进制字符串。JavaScript 可用 `BigInt` 读取，Rust 可用 `CounterExample::assignments` 查看类型，或用 `exact_i64` 取得整数和微元。`Bool` 使用布尔值，`Real` 保留十进制或分数文本。`Unavailable` 表示缺失、无法解析或尚不支持的复合值。内部采样值和仅有历史数字的报告标为 `Approximate`，不能据此重建精确输入。缺少模型值不会改变求解结果。

旧字段 `counter_example` 对诊断和义务仍是数值对象，对提交结果仍是文本。旧版 Rust 调用方可继续用 `get` 或索引读取近似的 `f64` 视图。构造历史数据时可将 `HashMap<String, f64>` 通过 `.into()` 转换。新代码应使用带类型的值。CLI 文本、SARIF、LSP、自愈提示、级联及数据库拒绝消息统一显示数值与单位。证明收据、离线证书和仅返回状态的门禁不存放模型，无需迁移。

### 4.3 契约强度检查 (`--check-contract-strength` / `--max-mutants`)
运行 `axiom verify <file> --check-contract-strength [--max-mutants <n>]`（可与 `--json`、`--strict`、`--fail-on-weak` 组合）会对函数体执行确定性 AST 变异检验（Contract Falsification），防止过于宽松的契约（如 `ensures { true }`）伪装成有效证明：
- **变异算子**：覆盖算术/比较运算符、字面量、取反、常量置零、单位 `Enum` 变体替换、`RecordInit`、`RecordUpdate` 与 `Call` 参数表达式变异；`v1.2.0` 新增 **`if`-条件边界翻转变异（`condition: ...`）**，并将 `"swap if/else branches"`（脱糖后的 `Bool` `match` 分支互换）、`"drop logical negation (!)"` 与高信号 `condition:` 翻转排在 `max_mutants`（默认 `DEFAULT_MAX_MUTANTS = 10`）截断之前。
- **报告结构 (`FalsificationReport`)**：包含 `status`（`Strong` | `WeakContract` | `Skipped`）、`mutants_tested`、`mutants_killed`、`mutants_total_generated`（截断时 `summary` 会显式标注 `(truncated from N generated)`）、`surviving_mutants`（`{ mutation, mutated_expr, proof_level }`）与 `summary`。
- 若存在存活变异体，输出 `FalsificationStatus::WeakContract` 并在人类可读日志中打印 `WEAK CONTRACT WARNING`。

---

## 5. 打洞协同语法 (Hole-Driven Syntax)

在函数实现未完成时，使用 `?hole_identifier` 占位：

```rust
fn calculate_tax(income: Decimal, rate: Decimal) -> Decimal
    requires {
        income >= 0.0d,
        rate >= 0.0d && rate <= 1.0d,
    }
    ensures {
        result >= 0.0d
    }
{
    ?tax_calculator_logic
}
```

### 编译器生成的打洞任务描述协议 (`HoleTask` v3 JSON Schema)
自 `v1.2.0` 起，`HoleTask`（由 `axiom-hole-extractor` 生成）扩展了按需填充的可选上下文数组（为空时省略）；在 Profile `v16`（`HoleTask` v3）中新增 `doc_comment`（从源码前导注释提取并安全截断至 1,200 字符，支持多文件 `extract_holes_with_sources`）以及基于可达性与类型兼容性的 `available_helpers` 剪枝：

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
    "requires": ["amount > 0.0d", "from.balance >= amount"],
    "ensures": ["total_balance(result.from, result.to) == total_balance(from, to)"]
  },
  "type_invariants": [
    {
      "type_name": "Account",
      "invariants": ["balance >= 0.0d", "self.id > 0"]
    }
  ],
  "ghost_helpers": [
    {
      "name": "total_balance",
      "signature": "ghost fn total_balance(a: Account, b: Account) -> Decimal",
      "body": "a.balance + b.balance"
    }
  ],
  "type_definitions": [
    { "name": "Account", "kind": "record", "definition": "type Account = { id: Int, balance: Decimal }" }
  ],
  "effect_signatures": [],
  "available_helpers": [],
  "local_bindings": [],
  "doc_comment": "Optional leading specification comment extracted from source"
}
```
> 注：`type_invariants`、`ghost_helpers`、`type_definitions`、`effect_signatures`、`available_helpers`、`local_bindings` 与 `doc_comment` 均为可选字段（为空或缺失时通过 `skip_serializing_if` 省略）。

---

## 6. 模式匹配与控制流 (Pattern Matching)

所有的分支判断优先采用穷尽模式匹配（Exhaustive Matching）：

```rust
fn area(shape: Shape) -> Decimal {
    match shape {
        Shape.Circle(r) => 3.141592d * r * r,
        Shape.Rectangle(w, h) => w * h,
        Shape.Point => 0.0d,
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

- `axiom doctor [--json] [--pin-solver-sha256 <hex>]` 报告 `axiom` 版本（`1.4.2`）、当前验证 Profile（`axiom-smt-v17-ordered-match-and-wrapped-invariants`）、Z3 可用性与 SHA-256、`rustc` 及 `cargo` 版本。Z3 不可用或摘要与指定值不匹配时以非零状态退出。
- `axiom fmt <paths>... [--check] [--canonical-ast]`：递归发现目标文件或目录下的 `.ax` 文件。默认调用无损格式化器（`axiom_vfs::format_source`），100% 保留 `//` 与 `/* ... */` 注释、`import` 声明、声明顺序、空行及惯用的 `if / else if / else` 语法，并在解析错误时 Fail-Closed；传入 `--canonical-ast` 可显式切换为无注释的规范化 AST 投影（`axiom_vfs::export_module_to_source`）；`--check` 仅校验不改写，若存在需重排文件或解析错误则非零退出。
- `axiom verify <paths>... [--json] [--format <text|json|sarif>] [--strict] [--check-contract-strength] [--fail-on-weak] [--max-mutants <n>] [--emit-cert <path>] [--pin-solver-sha256 <hex>]`：支持多文件（含 `import` 依赖解析）或目录递归发现 `.ax` 文件。`--format sarif` 输出 SARIF 2.1.0（规则 `AX001`–`AX009`）；`--fail-on-weak` 隐式开启变异式契约强度检验（`--check-contract-strength`），检测到任意 `FalsificationStatus::WeakContract` 即非零退出；`--max-mutants <n>` 控制每个函数的最大变异测试数（默认 `10`）；`--emit-cert <path>` 生成可离线审计的 `ProofCertificate`（schema `1.0.0`）；`--pin-solver-sha256 <hex>` 锁定预期 Z3 摘要。
- `axiom audit-cert <cert.json> [--base-dir <dir>] [--require-strong] [--pin-solver-sha256 <hex>] [--json]`：无需启动 Z3，离线审计 `ProofCertificate` 的自完整性 SHA-256、验证 Profile、求解器摘要、源文件哈希与证明/变异状态，由自举的 `cert_audit_allows` 内核（`crates/axiom-diagnostics/ax/gate_policy.ax`）裁决。
- `axiom export-ffi <file> --lang <ts|c|rust|rust-adapter> [-o <output>] [--guard <name>] [--self-contained] [--ts-bigint]`：生成 TypeScript `.d.ts`（`--ts-bigint` 输出 `bigint` 微元类型与 `AXIOM_DECIMAL_SCALE = 1_000_000n`）、C `.h`、Rust C-ABI 胶水或零 shim 独立 C-ABI 适配器（`--lang rust-adapter` / `--self-contained`，若模块导出函数数量为 0 则 Fail-Closed 拒绝）。
- `axiom export-wit <file> [-o <output>] [--package <pkg>] [--guest-rust]`：生成 WebAssembly Component Model (`.wit`) 接口（自动生成 `type decimal = s64;` 别名）及可选 Rust guest 绑定胶水。
- `axiom pool inspect-candidate <file> --hole <id> --expr <path> [--db <path>] [--strict] [--json]` 只读取候选表达式文件和验证上下文。JSON 返回 `context_digest`、`ast_digest`、`uses_mul_div_floor` 和 `parse_rejection`。解析失败时 `ast_digest` 为 `null`。即使指定 `--strict`，此命令也只把策略计入上下文摘要，不提交候选、不签发证明。
- `axiom pool solve <file> --hole <id> [--engine <mock|codex|openai|anthropic|gemini|ollama|openai-compat>] [--model <id>] [--base-url <url>] [--api-key-env <var>] [--temperature <f32>] [--timeout-secs <u64>] [--max-steps <n>] [--feedback-mode <full|compact>] [--no-repeat-hints] [--db <path>] [--strict] [--apply] [--json]` 默认使用 `mock`，最多调用 3 次（含首次）。默认反馈为 `full`，`compact` 只压缩后续修复提示。`--no-repeat-hints` 在重复语法错误时保留常规诊断。成功要求严格证明及有效收据，详见[多 Agent 工作流](MULTI_AGENT_WORKFLOW.md)。
  - `--apply` 写回前重新核对入口和导入文件。它与 `pool assemble --solutions` 的源码补丁都会保留注释，必要时加括号并重新解析以核对 AST。例如用 `x + 1` 替换 `2 * ?term` 中的洞，结果为 `2 * (x + 1)`。
- `axiom lsp`：内置零依赖异步 JSON-RPC 2.0 stdio 语言服务器，提供打开/编辑时快速静态诊断、**实时 `AX003` 效应违例诊断**、保存时完整 Z3 验证、含契约/不变式/效应的悬停提示（hover）、**跳转到定义（`textDocument/definition`）**、**自动补全（`textDocument/completion`）**、**文档符号大纲（`textDocument/documentSymbol`）**以及保留注释的文档格式化（`textDocument/formatting`）。
