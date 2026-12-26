---
name: axiom-pipeline
description: Axiom 全自动打洞流水线。自动串联 Architect 骨架设计 -> extract-holes 任务拆解 -> 并发 Worker 纯表达式填洞 -> SMT 全域定理证明与契约强度检查 -> Healer 自愈。当用户要求全自动端到端实现 Axiom 功能、提到 /axiom-pipeline 或一键构建 Axiom 系统时使用。
---

# Axiom 全自动打洞流水线 (Axiom End-to-End Pipeline)

本 Skill 用于以 **最高 Token 效率 (节省 90%+)** 自动化端到端生成并通过 SMT 验证与契约强度检查的 Axiom 系统。

---

## ⚡ 标准执行流水线 (4 步闭环)

```mermaid
flowchart TD
    A["1. 需求分析与骨架设计 (axiom-architect)\n定义 ADT + invariant + ghost fn + requires/ensures + ?hole"] --> B["2. 机械化任务拆解 (Axiom CLI)\naxiom extract-holes 生成微型 hole-task.json"]
    B --> C["3. 并发 Worker 极速填洞 (axiom-worker)\n接收 O(1) 微型上下文，仅输出纯表达式"]
    C --> D["4. SMT 验证、强度检查与自愈 (axiom-healer)\naxiom verify --json --strict --check-contract-strength"]
```

---

## 🛠️ 流水线具体执行步骤

### 阶段 1：架构师骨架设计 (`axiom-architect`)
- 根据用户需求，设计代数数据类型（ADT）并为关键 Record 声明 `invariant { ... }`（字段可裸写或用 `self.`）；多文件项目使用 `import "path.ax";` 拆分共享类型。
- 严格遵守 `Decimal`/`Int` 纪律：金额与精确算术使用 `0.0d` / `Decimal`（禁混 `Float`；与 `Int` 仅允许 `*`/`/`）。
- 将可复用的数学规约提取为纯 `ghost fn`（无 `with [...]`，仅用于 `requires`/`ensures`/`invariant`，代码生成时自动擦除）；
- 为函数签名编写严密 `requires`/`ensures`，并将函数体显式置为 `?hole`；
- 输出 `.ax` 骨架文件，例如 `src/engine_holes.ax`。

### 阶段 2：提取微型 Hole 任务 (`Axiom CLI`)
- 执行提取命令将每个 Hole 拆分为独立的 `HoleTask` v2 微型上下文（含按需裁剪的 `type_definitions`、`effect_signatures`、`available_helpers`、`local_bindings`）：
  ```bash
  cargo run -p axiom-cli -- extract-holes <FILE_HOLES.ax> --out-dir .scratch/holes/
  ```

### 阶段 3：微型 Worker 极速填洞 (`axiom-worker`)
- 并发调用 Worker Agent 处理每个 `hole-task.json`；
- **Worker 黄金铁律**：只输出目标类型的单一纯表达式（~15 Tokens），绝对不写 `fn` 头部、不调用 `ghost fn`（会被 `TypeError` 拒绝）、不引入外部文件探索；
- 通过 `axiom pool solve --apply`（验证通过后保留注释原地回填）或 `axiom pool submit`（支持 CAS 与级联重验）写入骨架。

### 阶段 4：SMT 形式化验证、契约强度检查与自愈 (`axiom verify` + `axiom-healer`)
- 运行严格形式化证明 + 变异体契约强度检查（现已覆盖 `if`-条件边界翻转变异，默认 `--max-mutants 10`）：
  ```bash
  cargo run -p axiom-cli -- verify <FILLED_FILE.ax> --json --strict --check-contract-strength --max-mutants 10
  ```
  > Windows PowerShell 5.1 请使用 `;` 串联命令，不要使用 `&&`。
- **自愈闭环**：
  - 若出现非 `Proved` 状态（如 `ContractViolation`、`VacuousContract`、`TypeError`、`EffectViolation`），由 `axiom-healer` 按 `obligations[]` 逐条义务报告与 [../axiom-healer/errors.md](../axiom-healer/errors.md) 速查表定向修复，禁止放宽契约或 `invariant`。
  - 若并发提交出现 `CasEvent::AstMergeConflict` 或 `CasEvent::CascadeVerificationFailed`，按 [../axiom-healer/errors.md](../axiom-healer/errors.md) 第 4 节刷新基线并修复下游影响。
  - 若出现 `WEAK CONTRACT WARNING`（`falsification.status == "WeakContract"`），回退至 `axiom-architect` 或人类确认收紧 `ensures` / `invariant` 后重跑验证。
- **验收标准**：所有目标函数达成 `[PROVED]`（`--strict` 通过），无未解 `?hole`，且契约强度达到 `Strong`。
