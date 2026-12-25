# Axiom

**面向 AI 协作的受限纯函数 DSL：内置 Z3 形式化证明、契约变异检验与多 Agent `?hole` 综合自愈。**

> **Languages / 语言 / 語言**: [English](README.en.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md)
>
> **状态**: 1.0 之前的工程研究工具 (`v0.1.0`) · **验证 Profile**: `axiom-smt-v11-functional-records-and-enum-datatypes` · **许可**: [MIT](LICENSE)

---

Axiom **不替代** Rust、C# 或 TypeScript。它将系统中最关键、最适合 AI 生成的确定性核心层（账本结算、状态转移、权限策略、游戏核心规则）隔离出来：由 Agent 在 SMT 契约约束下填充强类型 `?hole` 表达式，经 Microsoft Z3 形式化证明与变异检验后，转译输出至 Rust、TypeScript/C FFI、WebAssembly (WIT) 或 Unity C#。

```axiom
type Account = { id: Int, balance: Decimal }
    invariant { balance >= 0.0d }

fn withdraw(acc: Account, amount: Decimal) -> Account
    requires { amount > 0.0d }
    ensures {
        result.id == acc.id,
        (acc.balance >= amount && result.balance == acc.balance - amount)
            || (acc.balance < amount && result.balance == acc.balance),
    }
{
    if acc.balance >= amount {
        { ...acc, balance: acc.balance - amount }
    } else {
        acc
    }
}
```

仅用 17 行，Axiom 就表达了不可变 Record、精确微元定点 `Decimal`（`0.0d`，`i64` 微元）、自动注入的输入/输出 `invariant` 义务、纯表达式 `if / else`（语法糖脱糖为 `Bool` 上的 `match`），以及覆盖双分支的 Z3 证明后置条件。

---

## 为什么选择 Axiom

| 能力维度 | Axiom | Rust + Kani | Dafny / F* | 单元测试 |
| :--- | :--- | :--- | :--- | :--- |
| **Z3 / SMT 证明** | 内置 SMT-LIB2 + 封存 Z3（`unsat`、空洞前提与溢出检查） | 基于 CBMC 的有界模型检测 | 完整 SMT/依赖类型定理证明 | 无（仅离散抽样） |
| **契约强度检验** | 内置 `--check-contract-strength` 与 `--fail-on-weak` 变异检验 | 需外部工具 | 需外部工具/人工 | 需手动变异测试 |
| **Agent `?hole` 与自愈** | 一等 `?hole`、隔离 `HoleTask` JSON、`axiom pool solve`、逐条义务反馈 | 非内置 | 非内置 | 手动重试循环 |
| **显式副作用** | 模块级 `effect` + `with [...]`，禁止 `std::`/`core::`/`alloc::` | 完整 Rust（默认允许 IO/unsafe） | 视方言而定 | 无约束 |
| **代码生成目标** | Rust、TypeScript `.d.ts`、C `.h`、Rust C-ABI、WIT、Unity C# 双缓冲桥接 | 原生 Rust | C#/Go/JS/Python/Rust/C | 仅宿主语言 |
| **成熟度与边界** | pre-1.0 原型；纯无递归子集，Fail-Closed 跳过 `Float` | 活跃且偏生产级 | 成熟、经过广泛检验 | 通用基线 |

> **坦诚定位**：Axiom 与 Dafny、F*、Kani 等成熟验证框架并立，探索轻量化、面向 LLM 的验证闭环。形式化证明只能保证代码满足**已写明的契约**，无法自动保证契约等同于人类真实业务意图。

---

## 自举验证证明 (Self-Hosted Gate Policy)

Axiom 使用自身编写并验证了 Fail-Closed 验证门禁与转译门禁策略（[`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax)）：

- 定义 11 变体代数枚举 `GateStatus`（`Proved`、`Tested`、`Sampled`、`ContractViolation`、`VacuousContract`、`Skipped`、`Unknown`、`TypeError`、`EffectViolation`、`ParseError`、`UnresolvedHole`）。
- `verify_status_passes` — **Z3 形式化证明通过**，变异检验击杀率 **10/10**。
- `emit_gate_allows` — **Z3 形式化证明通过**，变异检验击杀率 **2/2**。
- 原样转译为 [`crates/axiom-diagnostics/src/generated_gate_policy.rs`](crates/axiom-diagnostics/src/generated_gate_policy.rs)，直接由 `axiom-diagnostics` 与 `axiom verify` 执行。

---

## 60 秒快速上手

**前置依赖**：Rust（stable）与 `PATH` 中的 Z3（安装命令见 [CONTRIBUTING.md](CONTRIBUTING.md#installing-z3)）。

```bash
# 1. 诊断工具链健康度与封存 Z3 SHA-256 溯源信息
cargo run -p axiom-cli -- doctor
cargo run -p axiom-cli -- doctor --json
cargo run -p axiom-cli -- solver-info --json

# 2. 严格验证自举门禁与示例模块（含变异检验，发现弱契约即非零退出）
cargo run -p axiom-cli -- verify \
  crates/axiom-diagnostics/ax/gate_policy.ax \
  examples/escrow_ledger.ax \
  examples/rbac_policy.ax \
  examples/rate_limiter.ax \
  --strict --check-contract-strength --fail-on-weak

# 3. 提取 ?hole 任务并运行内置单步自愈闭环
cargo run -p axiom-cli -- extract-holes examples/hole_quickstart.ax
cargo run -p axiom-cli -- pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3

# 4. 输出已验证的 Rust、TypeScript FFI 声明与 WebAssembly Component WIT
cargo run -p axiom-cli -- emit-rust examples/escrow_ledger.ax -o escrow_ledger.rs
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang ts
cargo run -p axiom-cli -- export-wit examples/escrow_ledger.ax

# 5. 对新文件/临时文件执行规范化 AST 格式化并校验（会移除注释并将 if/else 脱糖为 match；
#    对带注释的示例文件如 examples/escrow_ledger.ax 运行 --check 会以退出码 1 返回）
cargo run -p axiom-cli -- fmt path/to/my_module.ax
cargo run -p axiom-cli -- fmt path/to/my_module.ax --check
```

> **Windows PowerShell 5.1**：多行续行请使用反引号 `` ` ``（或写成单行），多条命令请用 `;` 配合 `if ($LASTEXITCODE -eq 0) { ... }` 连接，不要使用 `&&`。

---

## 精选示例 (Showcase Examples)

| 示例文件 | 业务域 | 涵盖特性 |
| :--- | :--- | :--- |
| [`examples/escrow_ledger.ax`](examples/escrow_ledger.ax) | 金融托管账本 | `Decimal`、Record `invariant`、`Enum`、`ghost fn`、`if / else` |
| [`examples/rbac_policy.ax`](examples/rbac_policy.ax) | 访问控制 (RBAC) | 非递归 `Enum`、Record `invariant`、`match` / `if / else` |
| [`examples/rate_limiter.ax`](examples/rate_limiter.ax) | 令牌桶限流器 | Record `invariant`、`ghost fn`、`if / else` |
| [`examples/hole_quickstart.ax`](examples/hole_quickstart.ax) | 打洞自愈入门 | `safe_abs(x: Int) -> Int` 含 `?abs_hole`，可通过 `pool solve --engine mock` 求解 |
| [`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax) | 自举门禁策略 | 11 变体 `GateStatus`，Z3 证明 + 变异检验 |
| [`examples/transfer.ax`](examples/transfer.ax) | 账户转账服务 | 显式 `effect`（`Database`、`Clock`、`AuditLog`） |
| [`examples/game_loop.ax`](examples/game_loop.ax) | 单帧游戏主循环 | 不可变状态更新 + `Render` / `Input` 效应 |
| [`examples/game_survivor/ax/survivor_core.ax`](examples/game_survivor/ax/survivor_core.ax) | Axiom Survivors (Unity) | 15 函数游戏内核 + 零 GC 双缓冲 C# 桥接（[说明](examples/game_survivor/README.md)） |
| [`examples/benchmark_200/ax/engine_200.ax`](examples/benchmark_200/ax/engine_200.ax) | 200 函数压力测试 | 大规模模块验证与打洞池基准（[报告](examples/benchmark_200/Benchmark_ax.md)） |

---

## 架构一览

```text
宿主层:    Unity / C#  ·  Web / TypeScript  ·  Native Rust / C  ·  WASM (WIT)
                              ▲  FFI / WIT / 双缓冲桥接
                              │
Axiom 核心: 纯函数 · 显式 Effect · Decimal · Record Invariant · ghost fn
            封存 Z3 SMT-LIB2 验证器 · 契约变异检验 · AST CAS 与三路合并
                              ▲  HoleTask JSON / ObligationReport 反馈
                              │
Agent 闭环: Architect (?hole 骨架) -> Worker (表达式填洞) -> Verify -> Healer
```

延伸阅读：
- [语言语法与语义规范草案](docs/SPECIFICATION.md)
- [多 Agent 工作流与 AST 存储规范](docs/MULTI_AGENT_WORKFLOW.md)
- [架构设计白皮书](docs/ARCHITECTURE.md)
- [单一变量 A/B 实证评测报告](examples/benchmark_eval/EVALUATION_REPORT.md)
- [验证语言横向对比](docs/RESEARCH_LANGUAGE_COMPARISON.md)

---

## IDE 扩展与 Agent 技能

- **VS Code 扩展**（[`editors/vscode-axiom/`](editors/vscode-axiom/README.md)）：已可本地安装，提供 `.ax` TextMate 语法高亮、括号/注释配置以及 **8 个代码片段**（`fn-contract`、`type-inv`、`ghost-fn`、`enum-match`、`effect-fn`、`hole`、`effect-def`、`enum-def`）。完整的 LSP 诊断（行内类型/效应/SMT 反例提示）仍在路线图上；当前可通过终端或 VS Code 任务调用 `axiom check` / `axiom verify`。
- **Agent 技能包**（[`skills/README.md`](skills/README.md)）：面向编码 Agent 的开箱即用工作流：
  - [`skills/axiom-pipeline/SKILL.md`](skills/axiom-pipeline/SKILL.md) — 端到端 Architect → Worker → Verify → Healer 流水线
  - [`skills/axiom-interactive/SKILL.md`](skills/axiom-interactive/SKILL.md) — 两阶段人机协同契约评审与填洞
  - [`skills/axiom-architect/SKILL.md`](skills/axiom-architect/SKILL.md) — ADT、Record `invariant`、`ghost fn`、Effect、契约与 `?hole` 设计
  - [`skills/axiom-worker/SKILL.md`](skills/axiom-worker/SKILL.md) — 极简上下文单表达式 `?hole` 实现
  - [`skills/axiom-healer/SKILL.md`](skills/axiom-healer/SKILL.md) — 反例与逐条义务（`ObligationReport`）修复指南

---

## 坦诚边界与可信计算基 (TCB)

Axiom 是 **pre-1.0 研究与工程工具**。在采用前请清楚其边界（完整说明见 [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md)）：

- **Fail-Closed 跳过 `Float`**：IEEE-754 浮点不能由 Z3 的 `Real` 理论健全建模。凡带契约且传递受 `Float` 污染的函数返回 `Skipped`（在 `axiom verify` 中失败）。请对精确计算使用定点 `Decimal`（`0.0d`，`i64` 微元）；混用 `Decimal` 与 `Float` 会报 `TypeError`。
- **仅支持非递归 `Enum` 载荷**：包含递归环、`Float`、`String` 或其他暂不支持载荷类型的 `Enum` 会以 Fail-Closed 方式跳过，绝不发出不健全的 SMT 编码。
- **`axiom fmt` 不保留注释**：格式化会从解析后的 AST 规范化重新生成源码；原地格式化前请先使用 `--check`。
- **暂未内置完整 LSP**：VS Code 扩展目前仅包含语法高亮、编辑器配置与代码片段，不包含实时诊断、悬停提示或跳转定义。
- **规约与意图差距**：Z3 只证明代码符合已写明的契约，不证明契约本身正确表达了业务意图；请配合 `--check-contract-strength --fail-on-weak` 与人工评审。
- **宿主 / FFI 边界**：已声明 `effect` 的宿主实现以及 FFI/WIT/Unity 边界之外的外部代码不在 SMT 证明范围内。`ghost fn` 及引用 `ghost fn` 的契约子句会在所有代码生成目标中被完全擦除。
- **求解器封存**：`SealedSolverBinary` 可防范 TOCTOU 替换并记录 SHA-256 溯源摘要，但不会校验通过 `AXIOM_Z3_PATH` 传入的任意二进制的上游厂商签名。

---

## 参与贡献与许可

- **贡献指南**：本地环境搭建、CI 门禁与契约锁定规则见 [CONTRIBUTING.md](CONTRIBUTING.md)。
- **Agent 操作规范**：仓库命令、工程硬规则与 Crate 地图见 [AGENTS.md](AGENTS.md)。
- **变更日志**：里程碑记录（`v0.1.0`，验证 Profile `v11`）见 [CHANGELOG.md](CHANGELOG.md)。
- **开源许可**：采用 [MIT License](LICENSE)。
