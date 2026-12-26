# Axiom 诊断与错误查表手册 (Healer Error Reference)

本手册为 `axiom-healer` 的渐进式披露（Progressive Disclosure）速查表。遇到 `DiagnosticReport`、`ObligationReport`、`FalsificationReport`、`CasEvent` 或 `ghost fn` 相关错误时，按精确枚举名定位根因与确定性修复 SOP。

> **通用铁律**：修复契约违背时 **严禁** 放宽 `requires` / `ensures` / `invariant` 或改动函数签名；仅修复函数体、补充守卫分支或报告规范矛盾。PowerShell 5.1 下串联命令请使用 `;` 而非 `&&`。

---

## 1. `DiagnosticStatus` 全局诊断状态

| `DiagnosticStatus` | CLI 输出标记 | 根因 (Root Cause) | 确定性修复 SOP |
| :--- | :--- | :--- | :--- |
| `Proved` | `[PROVED]` | 所有形式化义务均由 Z3 证明为 `unsat`，收据含有效 `solver_sha256` 与 `solver_version`。 | 无需修复；若需检查契约强度，补跑 `axiom verify <file> --strict --check-contract-strength`。 |
| `Tested` | `[TESTED]` | 通过确定性测试向量验证。 | 若要求数学证明，使用 `--strict` 并确保函数可由 Z3 证明。 |
| `Sampled` | `[SAMPLED]` / `[SAMPLED_FAIL]` | 未找到 Z3 或回退到内部离散网格采样（非数学证明）。`--strict` 下硬失败。 | 1. 运行 `axiom solver-info --json` 检查 Z3 可用性；<br>2. 安装 Z3 或设置 `AXIOM_Z3_PATH`；<br>3. 重新执行 `axiom verify <file> --strict`。 |
| `ContractViolation` | `[VIOLATION]` | Z3 找到具体反例输入（`counter_example`），至少一条义务为 `Failed`。 | 1. 查看 `obligations[]` 中 `outcome` 为 `Failed` 的条目；<br>2. 按下表第 2 节 `ObligationKind` 定位具体违背点；<br>3. 将反例代入函数体演算，注入守卫分支或修正计算逻辑；<br>4. 重跑 `axiom verify <file> --json --strict`。 |
| `VacuousContract` | `[VACUOUS_FAIL]` | `requires` 前置条件自身逻辑不可满足（`unsat`），导致任意实现都会空洞通过。 | 1. 列出 `requires` 中的所有约束（含参数 Record 的 `invariant`）；<br>2. 找出互相矛盾的边界（如 `x > 10, x < 5`）；<br>3. 停止自动改函数体，向架构师/用户报告矛盾并修正前置规范。 |
| `Skipped` | `[SKIPPED]` / `[SKIPPED_FAIL]` | 函数无契约（放行），或有契约但因不健全原因被 fail-closed 跳过（如传递 `Float` 污染、未知外部调用、类型不匹配）。 | 1. 阅读 `diagnosis`；<br>2. 若涉及 `Float` 污染：将金额/精确计算改为 `Decimal`，避免与 `Float` 混用；<br>3. 若涉及未知外部调用：将其抽象为 `effect` 或纯 Axiom 函数；<br>4. 若涉及返回/参数类型不匹配：先修复类型错误。 |
| `Unknown` | `[UNKNOWN]` | Z3 超时、返回 `unknown`、进程异常退出或密封沙箱 TOCTOU 校验失败。 | 1. 阅读 `diagnosis` 区分超时与沙箱错误；<br>2. 若为非线性复杂表达式：拆分为简单纯辅助函数或收窄合理域边界（不得放宽业务语义）；<br>3. 若为 TOCTOU / 锁超时 / Z3 崩溃：重跑 `axiom solver-info --json` 并检查 Z3 安装完整性。 |
| `TypeError` | `[TYPE_ERROR]` | 静态类型检查失败（如返回值类型不符、混用 `Decimal` 与 `Float`、混用 `Decimal`/`Int` 的 `+`/`-`/`%`、`match` 非完备或为空、契约函数含 `Expr::Raw`、非 ghost 函数体调用 `ghost fn`）。 | 1. 对照 `diagnosis` 修复类型不匹配或补齐缺失的 `match` 分支；<br>2. 禁止在契约函数中使用 `Expr::Raw`；<br>3. 禁止混用 `Decimal` 与 `Float`（`Decimal`/`Int` 仅允许 `*`/`/`）；<br>4. 若为 `ghost fn` 调用违规，见第 5 节。 |
| `EffectViolation` | `[EFFECT_ERROR]` | 存在 `UndefinedEffect`、`UndeclaredEffect` 或 `DisallowedExternalCall`（如直接调用 `std::` / `core::` / `alloc::`）。 | 1. `UndefinedEffect`：在模块顶层补声明 `effect <Name> { ... }` 或从 `with [...]` 移除；<br>2. `UndeclaredEffect`：在函数签名 `with [...]` 中显式补充传播效应（注意：`ghost fn` **禁止** 声明 `with`）；<br>3. `DisallowedExternalCall`：删除原始宿主调用，改为 `effect` 操作包装。 |
| `ParseError` | `[PARSE_ERROR]` | `.ax` 源码语法错误。 | 定位 `diagnosis` / `suggested_action` 给出的行号与列号，修正语法（如 Record 字段逗号分隔、`invariant { ... }` 位置、`ghost fn` 关键字）后重验。 |
| `UnresolvedHole` | `[UNRESOLVED_HOLE]` | 模块仍包含未填充的 `?hole_id`。 | 运行 `axiom extract-holes <file>` 派发任务，使用 `axiom pool submit` 或填入纯表达式后重验。 |

---

## 2. `ObligationKind` 与 `ObligationOutcome` 逐条义务查表

`DiagnosticReport.obligations` 包含 `Vec<ObligationReport>`（为空时 JSON 省略），每项结构为：

```json
{
  "id": "obl_0",
  "kind": "DivByZero",
  "description": "Divisor must be non-zero",
  "outcome": {
    "Failed": {
      "counter_example": { "b": 0.0 }
    }
  }
}
```

### `ObligationOutcome` 状态处理

| `ObligationOutcome` | 含义 | 修复动作 |
| :--- | :--- | :--- |
| `Proved` | 单条义务已由 Z3 证明成立。 | 跳过，聚焦其他非 `Proved` 义务。 |
| `Failed { counter_example }` | 找到破坏该义务的具体反例。 | 以该义务的 `kind` + `counter_example` 执行定向修复，避免盲改已 `Proved` 分支。 |
| `Unknown(reason)` | 求解器对该义务返回未知或超时。 | 拆分复杂子表达式、消除不必要的非线性项或检查 Z3 状态。 |
| `Skipped(reason)` | 该义务因前置条件/不健全限制未证明。 | 先解决上游 `Skipped` / `TypeError` 原因（如 `Float` 污染）。 |

### `ObligationKind` 定向修复 SOP

| `ObligationKind` | 触发场景 / 根因 | 确定性修复 SOP |
| :--- | :--- | :--- |
| `RequiresWellFormedness` | `requires` 子句自身包含未定义操作（如前置条件里除以可能为零的变量、或计算溢出）。 | 调整 `requires` 断言顺序或先补充保护前提（例如在 `a / b > 0` 前加 `b != 0`）；此项属规范缺陷，需升级由架构师确认。 |
| `PreconditionSatisfiability` | `requires`（合并参数 Record 的 `invariant` 后）无任何输入可同时满足。 | 同 `VacuousContract`：检查矛盾约束，报告架构师修正规范，切勿改函数体。 |
| `DivByZero` | 函数体、契约或内联被调函数中出现除数/取模数为 `0` 的路径。 | 在除法/取模前注入显式守卫：`if d != 0 { n / d } else { <safe_default> }`（`Decimal` 用 `0.0d`），并核对默认分支是否仍满足 `ensures` 与 `TypeInvariant`。 |
| `Overflow` | 64 位有符号整数（`i64`）运算结果或中间值超出 `[-9223372036854775808, 9223372036854775807]`。 | 1. 改写表达式避免中间溢出（如用 `a <= max - b` 而非 `a + b <= max`）；<br>2. 对函数体增加饱和/边界夹取分支；<br>3. 若确为调用方输入域过宽，仅在架构师批准后收紧 `requires`。 |
| `DecimalScale` | 定点数 `Decimal`（`i64` micros，缩放因子 `1_000_000`）乘除或转换导致精度缩放溢出/失配。 | 1. 检查是否把 `Decimal` 与 `Float` 混用或写了未缩放的大数运算；<br>2. 避免连续放大乘法（如 `(a * b) / c` 中先确保中间值不溢出）；<br>3. 确保字面量与上下文类型一致（`Decimal` 字段/返回值）。 |
| `EnsuresClause(usize)` | 第 `i` 条（0-based 索引）`ensures` 后置条件被反例破坏。 | 1. 按索引 `i` 精确锁定目标 `ensures` 子句；<br>2. 将 `counter_example` 代入函数体逐步演算；<br>3. 在触发路径注入 `if`/`match` 守卫或修正算术公式；<br>4. 若与参数域确实冲突，汇报架构师确认规范。 |
| `TypeInvariant(String)` | 返回的 Record 值（类型名为 `String` 参数，如 `Account`）破坏了其声明的 `invariant { ... }`（含 `List<Record>` 元素不变式）。 | 1. 打开目标 `type <TypeName> = { ... } invariant { ... }` 查看所有约束（字段可裸写或 `self.field`）；<br>2. 将 `counter_example` 代入返回 Record 构造/更新表达式或列表元素构造；<br>3. 在构造或更新 Record 前夹取/守卫字段值（如 `balance >= 0.0d`），确保所有返回分支与列表元素都保持不变式。 |
| `IndexOutOfBounds` | 列表索引 `xs[i]` 存在 `i < 0` 或 `i >= len(xs)` 的越界路径（含空列表索引）。 | 1. 将 `counter_example` 中的索引 `i` 与列表长度 `len(xs)` 对照核查；<br>2. 在索引访问前注入显式边界守卫：`if i >= 0 && i < len(xs) { xs[i] } else { <safe_default> }`；<br>3. 若函数契约本身要求调用方保证有效索引，仅在架构师批准后于 `requires` 中补充 `i >= 0, i < len(xs)`（严禁放宽 `ensures`）。 |

---

## 3. 契约强度检查 (`--check-contract-strength` / `FalsificationReport`)

当运行 `axiom verify <file> --check-contract-strength` 时，结果附带 `DiagnosticReport.falsification`（无时 JSON 省略），包含 `status`、`mutants_tested`、`mutants_killed`、`mutants_equivalent`、`mutants_total_generated`、`surviving_mutants`、`summary`。`--emit-cert` 默认不截断变异；若显式 `--max-mutants` 导致 `mutants_tested + mutants_equivalent < mutants_total_generated`，`audit-cert --require-strong` 会 fail-closed 拒审。

| `FalsificationStatus` | 现象 | 根因 | 确定性修复 SOP |
| :--- | :--- | :--- | :--- |
| `Strong` | 全部变异体均被契约杀死（`mutants_killed == mutants_tested`）。 | 契约具备实质约束力。 | 无需修改。 |
| `WeakContract` | 人类输出含 `WEAK CONTRACT WARNING`；`surviving_mutants: Vec<SurvivingMutant>` 列出 `{ mutation, mutated_expr, proof_level }`。 | 契约过于宽松（如 `ensures { true }`、`result >= 0` 漏掉守恒/精确等式），导致错误变异体仍通过验证。 | 1. 逐条检查 `surviving_mutants` 的 `mutated_expr`；<br>2. 判断该变异体在业务语义上是否应被拒绝；<br>3. 在架构师/人类确认后 **收紧** `ensures` 或补全 Record `invariant`（可借助 `ghost fn` 表达守恒关系）；<br>4. 重跑 `axiom verify <file> --strict --check-contract-strength` 直到 `Strong`。 |
| `Skipped` | 变异检验未执行。 | 无契约或函数不支持验证（如 `Float` 污染）。 | 若为重要业务函数，补齐契约并排除阻断原因后重跑。 |

---

## 4. 并发池与 CAS 事件 (`CasEvent`) / `PoolError`

| 事件 / 错误 | 根因 | 确定性修复 SOP |
| :--- | :--- | :--- |
| `CasEvent::StaleRootDetected { expected, current }` | 并发 Agent 在你提交期间已推进了 CAS `root_ref`。 | 属于乐观并发信号；等待自动 rebase 结果（`RebaseSucceeded` / `Ast3WayRebaseSucceeded`）。若后续失败，先运行 `axiom pool status --db <path> --json` 刷新基线。 |
| `CasEvent::RebaseSucceeded { rebased_root, attempts }` | 自动变基成功，无冲突。 | 信息事件，无需操作。 |
| `CasEvent::Ast3WayRebaseSucceeded { rebased_root, cascade_verified_count }` | AST 3-Way 合并成功且下游闭包已级联重验通过。 | 信息事件，无需操作。 |
| `CasEvent::AstMergeConflict { conflict_count, summary }` | 两个并发提交修改了同一 AST 节点或冲突字段/签名。 | 1. 阅读 `summary` 中的冲突节点；<br>2. 同步最新 `root` 并检查目标洞是否已被他人修改；<br>3. 基于最新基线重新构造纯表达式提交，不要强行覆盖。 |
| `CasEvent::CascadeVerificationFailed { failed_functions, reasons }` | 当前洞自身通过了局部验证，但破坏了下游依赖闭包中的契约函数。 | 1. 逐个检查 `failed_functions` 与 `reasons`；<br>2. 通常说明当前实现虽然满足自身弱契约，但违背了下游调用方依赖的行为（或下游契约已过期）；<br>3. 修正当前洞实现以保持上游契约语义，或升级交由架构师协调上下游契约。 |
| `PoolError::CandidateContainsHole` | 提交的候选表达式内仍含 `?hole`。 | 输出封闭的纯表达式，移除所有 `?hole`。 |
| `PoolError::AlreadyResolved` | 目标洞已处于 `Verified`。 | 勿重复提交；核对 `axiom pool status`。 |
| `PoolError::InsufficientEvidence` | 组装时某洞仅达 `Sampled` / `Unverified` 而未达 `Proved`。 | 在安装 Z3 的环境下使用 `--strict` 重新验证并提交以换发有效收据。 |

---

## 5. `ghost fn` 与 Record `invariant` 专项违规

| 违规模式 | 报错位置 | 根因 | 确定性修复 SOP |
| :--- | :--- | :--- | :--- |
| 在非 ghost 函数体中调用 `ghost fn` | `TypeError` | `ghost fn` 仅用于规约验证，在 transpiler / FFI / WIT / Unity bridge 中会被完全擦除，运行时不存在。 | 将该调用从函数体移除，替换为可编译的普通纯函数；仅在 `requires`、`ensures`、`invariant` 或其他 `ghost fn` 函数体中保留对 `ghost fn` 的调用。 |
| `ghost fn` 声明 `with [...]` 效应 | `ParseError` / `TypeError` / `EffectViolation` | `ghost fn` 必须纯净无副作用，严禁声明 `with [...]` 或调用有效应操作。 | 移除 `ghost fn` 上的 `with [...]` 及内部效应调用；若确需 I/O，改用普通 `fn`。 |
| Record `invariant` 字段引用错误 | `TypeError` / `ParseError` | 引用了不存在的字段或类型不匹配。 | 检查 Record 定义字段名（`invariant` 内可裸写字段名如 `balance`，也可写 `self.balance`），确保表达式求值类型为 `Bool`。 |
| 修改了 Record 但未保持 `invariant` | `ContractViolation`（`ObligationKind::TypeInvariant(TypeName)`） | 函数返回的 Record 某字段越界（如更新后 `balance < 0.0d`）。 | 在构造或更新 Record 前加入守卫分支/夹取逻辑；不要删除或放宽 `invariant`。 |
