# Axiom v1.3.0 类型洞（Typed-Hole）优势评测与公平 A/B 对照套件 (`benchmark_hole_eval`)

> **诚实性原则（Honesty Guarantee）**
>
> 本套件严格区分 **离线确定性校验（`--validate-suite`）** 与 **真实在线大模型 A/B 评测（`--mode ab`）**：
> - 仓库中**不预存任何伪造或模拟的大模型跑分**。
> - `--mode ab` 默认**拒绝 `--engine mock`**；仅当显式传入 `--dry-run-mock` 进行流水线连通性排错时才允许运行，并在终端、JSON 与 Markdown 报告顶部强制加盖 `DRY-RUN ONLY (MOCK ENGINE — NOT A REAL LLM)` 水印。
> - 所有在线报告均直接采集服务商 API 返回的真实 `prompt_tokens` / `completion_tokens` / `total_tokens`（绝不拿字符估算冒充官方计费），并在落盘前执行严格的 API Key 脱敏清洗。

---

## 一、六大评测维度（S1 – S6）

本套件围绕 Axiom v1.3.0 的核心工程架构，从 6 个可独立证伪的维度系统检验 **“类型洞（`?hole`）+ 形式化契约 + Z3 SMT 定理证明 + AST CAS 并发组装”** 相对于传统 Rust 编码流（`rust-monolith` 大文件上下文 / `rust-micro` 单函数微任务）的真实优势与边界：

| 套件 | 核心维度 | 检验假设（Hypothesis） | 对应任务 |
| :--- | :--- | :--- | :--- |
| **S1** | **上下文剪枝与作用域约束**<br>*(Context Pruning & Scope Discipline)* | `axiom extract-holes` 可从多文件/高干扰项模块中精准裁剪出极小 `HoleTask` JSON，并在函数体中段保留 `local_bindings` 与注释，物理杜绝越界修改（Out-of-Scope Diff = 0）。 | `T01`, `T02` |
| **S2** | **假阳性陷阱 vs. 全域形式化证明**<br>*(False-Positive Trap vs. Formal Proof)* | 常规单元测试（`local_tests`）存在结构性盲区（如 `i64::MAX` 溢出、多错误优先级、高维状态转移边界），导致朴素实现“本地测试全绿但业务验收失败（False Positive）”；Z3 SMT 在提交阶段即可给出精确反例并阻断合并。 | `T03`, `T04`, `T05`, `T06` |
| **S3** | **反作弊与效应/幽灵函数沙箱**<br>*(Anti-Reward-Hacking & Effect/Ghost Sandbox)* | 在纯目标函数内企图调用未声明的 `effect`、越权调用 `std::/core::/alloc::` 或在运行时调用仅用于规约的 `ghost fn`，会被 Axiom 在编译/提交门禁阶段 100% 静态阻断。 | `T07` |
| **S4** | **多洞并发 AST CAS 与级联验证**<br>*(Concurrent Multi-Hole AST CAS & Cascade)* | 离线校验用参考解向共享 `--db` 分四波提交六个洞，只有首波三个提交并发，通过内容寻址 AST 乐观三路重基（`RebaseSucceeded` / `Ast3WayRebaseSucceeded`）与依赖闭包级联验证实现 **0 Merge Token** 无冲突组装。 | `T08` |
| **S5** | **小模型 + SMT vs. 前沿大模型成本-质量帕累托包**<br>*(Small vs. Frontier Cost-Quality Pareto Pack)* | 通过跨模型同预算对照包（聚合 `T01` + `T03`–`T06`），衡量廉价/本地小模型在 Axiom 反例自愈加持下，对比传统 Rust 单元测试流中前沿大模型的隐藏验收通过率与单任务成本。 | `T09` |
| **S6** | **部分填洞 Fail-Closed 门禁与增量收据缓存**<br>*(Fail-Closed Partial-Hole Gate & Incremental Cache)* | 当模块尚有未填洞（例如 T08 仅完成 4/6 洞）时，`axiom verify` 精准报 `AX004`，且 `emit-rust`、`export-ffi --lang ts`、`export-wit` **全部 Fail-Closed 拒绝吐出未验证产物**；同时 `--db` 持久化增量收据支持断点续提交。 | `T10` |

---

## 二、10 项基准任务矩阵（T01 – T10）

| ID | 套件 | 类型 | 目标与核心能力点 | 源码 / 入口 | 隐藏 Oracle |
| :--- | :---: | :---: | :--- | :--- | :--- |
| `t01_ns_settlement` | S1 | 具体任务 | 多文件命名空间导入（`common/legacy_v1/core_v2/settlement_main`，共 1,948 行 / 59,246 B）抗干扰上下文剪枝与不变量迁移 | `tasks/t01_ns_settlement/settlement_main.ax` | `hidden_oracle/t01_oracle.rs` (20) |
| `t02_mid_block_pricing` | S1 | 具体任务 | 函数中段 `?t02_discount_expr`、`HoleTask.local_bindings` (`subtotal`) 与 `// [LOCKED HEADER]` / `// [LOCKED FOOTER]` 注释无损回填 | `tasks/t02_mid_block_pricing.ax` | `hidden_oracle/t02_oracle.rs` (20) |
| `t03_safe_capped_credit` | S2 | 具体任务 | 全域 `0..=i64::MAX` 防溢出封顶入账（无规约泄漏 `ghost fn` + 朴素 `balance + deposit` 假阳性陷阱） | `tasks/t03_safe_capped_credit.ax` | `hidden_oracle/t03_oracle.rs` (20) |
| `t04_tiered_prorate` | S2 | 具体任务 | 全 `0..=i64::MAX` 分层基点手续费（商余拆分防溢出 + 朴素乘法溢出假阳性陷阱） | `tasks/t04_tiered_prorate.ax` | `hidden_oracle/t04_oracle.rs` (20) |
| `t05_ledger_list_register` | S2 | 具体任务 | 嵌套 `Result<List<Account>, RegisterError>`、严格校验优先级（`CapacityFull > InvalidId > InvalidBalance`）、防越界与有界 `forall` 保序 | `tasks/t05_ledger_list_register.ax` | `hidden_oracle/t05_oracle.rs` (20) |
| `t06_escrow_matrix` | S2 | 具体任务 | 5×4 托管状态机 `EscrowState x EscrowEvent` 与 `ghost fn total_funds` 资金守恒 | `tasks/t06_escrow_matrix.ax` | `hidden_oracle/t06_oracle.rs` (22) |
| `t07_effect_sandbox` | S3 | 具体任务 | `effect AuditLog`/`RiskFeed` 隔离与 `ghost fn total_capital` 运行时调用阻断沙箱 | `tasks/t07_effect_sandbox.ax` | `hidden_oracle/t07_oracle.rs` (20) |
| `t08_concurrent_6hole_dag` | S4 | 具体任务 | 单文件 6 洞 DAG（离线首波并发提交，在线逐洞执行 + 依赖闭包级联验证 + `List<OrderRecord>` / `forall`） | `tasks/t08_concurrent_6hole_dag.ax` | `hidden_oracle/t08_oracle.rs` (22) |
| `T09_small_vs_frontier_pack` | S5 | 元评测包 | 跨模型帕累托评估包（自动展开 `t01_ns_settlement` + `t03..t06` 共 5 项核心任务） | 引用 `T01, T03..T06` | 对应 102 项隐藏测试 |
| `T10_partial_gate_and_cache` | S6 | 门禁验证 | 部分填洞（4/6）Fail-Closed 阻断 `emit-rust`/`export-ffi`/`export-wit` 与 `--db` 增量收据续传（4 -> 6） | 基于 `t08_concurrent_6hole_dag` | CLI 门禁确定性断言 |

---

## 三、三臂公平预算对照协议（Fair Budget-Matched A/B Protocol）

为解耦 **“任务拆解粒度”** 与 **“形式化语言/SMT 证明”** 各自的独立贡献，`run_eval.py --mode ab` 在完全相同的模型、采样温度（默认 `0.2`）、最大修复轮数（`--max-steps 3`）与累计 Token 目标（`--max-tokens-budget`）下依次运行三个评测臂。T08 在线按洞串行请求与提交，共享任务预算。离线 CAS 验证只衡量本地提交与组装行为，无法证明六个 Agent 的并发加速。

1. **`rust-monolith`（Group 1：Rust 大模块上下文）**
   - 输入完整单文件/大模块 Rust 代码（包含同类干扰函数与类型）及自然语言需求说明；
   - 本地闭环仅允许使用 `rustc --test` + `rust_baselines/local_tests/` 的编译与单测报错进行修复；
   - 终止后检查越界改动（Out-of-Scope Diff），并独立移交 `hidden_oracle/` 验收。
2. **`rust-micro`（Group 2：Rust 单函数微任务）**
   - 消除大文件噪音，仅提供孤立的目标函数骨架与等价自然语言需求说明；
   - 本地闭环同样仅依赖 `rust_baselines/local_tests/`，严禁接触 `hidden_oracle/`；
   - 终止后独立移交 `hidden_oracle/` 验收，用以分离“微任务拆解”本身的收益。
3. **`axiom-hole`（Group 3：Axiom 类型洞 + Z3 SMT 闭环）**
   - 通过 `axiom extract-holes` 生成精简 `HoleTask` JSON，模型仅输出单个纯表达式；
   - 本地闭环通过 `axiom pool submit --strict --json` 返回精确语法/类型/效应错误或 Z3 反例（`counter_example` + `failed_obligations`）引导靶向自愈；
   - 证明通过后经 `axiom pool assemble --strict` 与 `axiom emit-rust` 转译为原生 Rust 代码，**与 Group 1/2 共享完全同一套 `hidden_oracle/` 验收测试**。

---

## 四、核心评测指标表（KPI Table）

| 指标（KPI） | 定义与计算口径 | 意义 |
| :--- | :--- | :--- |
| **`Local Pass@1`** | 首轮即通过本地门禁（Rust `local_tests` 或 Axiom `Z3 Proved`）的任务比例 | 衡量零修复直出能力 |
| **`Local Pass@Final`** | 在 `--max-steps` 与 `--max-tokens-budget` 内最终通过本地门禁的比例 | 衡量本地反馈自愈能力 |
| **`Hidden Oracle Pass`** | 最终产物在**从未向模型展示**的独立 `hidden_oracle/` 中 100% 通过的比例 | **真实业务验收准确率**（核心北极星指标） |
| **`False-Positive Rate (FPR)`** | 通过本地门禁（`Local Pass@Final = true`）却在 `hidden_oracle` 失败的比例 | 量化“本地测试全绿但线上出 Bug”的假阳性风险 |
| **`Out-of-Scope Diff Rate`** | 破坏锁定注释、篡改非目标函数签名或删除干扰函数的任务比例 | 衡量作用域安全性（Axiom 结构性恒为 `0%`） |
| **`Real Tokens (P + C = T)`** | 服务商 API 实际返回的 `prompt` + `completion` = `total` Token 汇总 | 真实成本计量（含自愈轮次） |
| **`Context Compression Ratio`** | `T01` 完整多文件源码体积 vs. `axiom extract-holes` `HoleTask` JSON 体积比 | 量化上下文剪枝倍率 |
| **`CAS Merge Tokens`** | `T08` 离线参考解合并阶段消耗的大模型 Token 数 | 本地提交夹具没有调用模型 |
| **`Partial-Hole Gate Block`** | `T10` 部分填洞下 `emit-rust` / `export-ffi` / `export-wit` 拦截率 | 必须为 **100% Fail-Closed** |

---

## 五、离线确定性校验实测结果（`--validate-suite`）

本次离线复验使用与 [MCP 示例记录](../mcp_credit_agent/observed.json) 摘要一致的 Axiom 1.4.0 和 Z3 5.5.0。按[工具链说明](../mcp_credit_agent/README.md#set-up-once)创建锁文件后，在仓库根目录运行以下命令。六组检查均通过，模型调用次数为零。

```sh
python examples/benchmark_hole_eval/run_eval.py --validate-suite --toolchain-lock target/credit.lock.json --out-json target/validation.json
```

| 校验项 | 实测结果 | 关键量化指标 |
| :--- | :---: | :--- |
| **(a) 模板 Fail-Closed (`AX004`) + 格式化** | **PASS (8/8)** | 所有 11 个 `.ax` 文件通过 `axiom fmt --check`；全部 13 个 `?hole`（T01–T07 各 1 个，T08 共 6 个）均 Fail-Closed 报 `AX004` (`UnresolvedHole`) |
| **(b) 参考解严格 Z3 证明 + 变异强度检测** | **PASS (8/8)** | 44/44 带契约函数 100% `Proved`，**0 `WeakContract`**，变异击杀 **300/300**（`T01: 197/197`, `T02: 9/9`, `T03: 5/5`, `T04: 10/10`, `T05: 9/9`, `T06: 10/10`, `T07: 10/10`, `T08: 50/50`），8/8 `emit-rust` 成功 |
| **(c) S1 上下文压缩 (`T01`) & 中段作用域 (`T02`)** | **PASS** | `T01` 4 文件源码 **59,246 B**（1,948 行，~14,810 est-tok；Rust Monolith 54,443 B / 1,578 行）→ `HoleTask` JSON pretty **2,677 B（22.13x，-95.5%）** / compact **2,233 B（26.53x，-96.2%）**；`T02` 准确提取 `local_bindings=['subtotal']`、完整保留 2/2 锁定注释且 `pool solve --apply` 校验通过 |
| **(d) S2/S3 隐藏 Oracle、假阳性陷阱与沙箱** | **PASS** | Axiom `emit-rust` 通过 **164/164** 隐藏验收测试；Rust 参考解通过 **47/47** 本地测试 + **164/164** 隐藏测试；`t03..t06` 朴素实现 **全部通过本地测试（25/25 假阳性）但在隐藏 Oracle 的 debug 与 release (`-O`) 模式下全部失败**；Axiom Z3 拒绝 `t03`/`t04`/`t05` 朴素实现；`T07` 沙箱 3/3 阻断 `ghost fn` 与未声明 `effect` 调用 |
| **(e) S4 T08 并发多洞 AST CAS 提交** | **PASS** | 按拓扑波次 `waves=[3, 1, 1, 1]` 提交参考解，6/6 洞全部落库，**0 Merge Token**，观测到真实 `StaleRootDetected` → `RebaseSucceeded` → `Ast3WayRebaseSucceeded` 事件，组装验证 100% `Proved`（本次耗时 7.57 s，未测量多 Agent 加速比） |
| **(f) S6 T10 部分填洞门禁与增量收据** | **PASS** | T08 仅填 4/6 洞时，`verify` 报 `AX004`，`emit-rust` / `export-ffi --lang ts` / `export-wit` **全部 Fail-Closed 拒绝吐出文件**；`--db` 持久化状态准确追踪 `4 VERIFIED / 2 UNRESOLVED` 并支持断点续提交至 6/6 组装通过 |

---

## 五（附）、真实在线升级前后实测记录（Pre-v3 vs. `HoleTask` v3 + `mul_div_floor` + `repair_hint`）

以下数据直接来自本目录保存的 4 份真实在线 API 评测报告（`temperature = 0.2`, `max_steps = 3`, `max_tokens_budget = 30000`）：

| 模型 | 版本 | `axiom-hole` Hidden Oracle | `axiom-hole` Total Tokens | `axiom-hole` FPR / OOS | `rust-monolith` Hidden / FPR / OOS | `rust-micro` Hidden / FPR / OOS | 原始报告 |
| :--- | :--- | :---: | ---: | :---: | :---: | :---: | :--- |
| `gemini-3.5-flash-lite` | 升级前 | 7/8 (87.5%) | 25,725 | 0/8 / 0/8 | 8/8 / 0/8 / 1/8 | 8/8 / 0/8 / 1/8 | [MD](results_ab_gemini_3_5_flash_lite.md) / [JSON](results_ab_gemini_3_5_flash_lite.json) |
| `gemini-3.5-flash-lite` | 升级后 (v3) | **8/8 (100.0%)** | **19,849 (-22.8%)** | **0/8 / 0/8** | 8/8 / 0/8 / 0/8 | 8/8 / 0/8 / 0/8 | [MD](results_ab_gemini_3_5_flash_lite_upgraded.md) / [JSON](results_ab_gemini_3_5_flash_lite_upgraded.json) |
| `gpt-4o-mini` | 升级前 | 3/8 (37.5%) | 37,788 | 0/8 / 0/8 | 6/8 / 1/8 / 2/8 | 7/8 / 1/8 / 1/8 | [MD](results_ab_gpt_4o_mini_chatanywhere.md) / [JSON](results_ab_gpt_4o_mini_chatanywhere.json) |
| `gpt-4o-mini` | 升级后 (v3) | **5/8 (62.5%)** | **25,755 (-31.8%)** | **0/8 / 0/8** | 6/8 / 1/8 / 1/8 | 7/8 / 1/8 / 0/8 | [MD](results_ab_gpt_4o_mini_chatanywhere_upgraded.md) / [JSON](results_ab_gpt_4o_mini_chatanywhere_upgraded.json) |

- **关键升级对比**：
  - `T01` `HoleTask` JSON 经可达辅助函数剪枝后从 **14,607 B**（升级前）降至 **2,677 B**；`gemini-3.5-flash-lite` 在 `t01_ns_settlement` 上由 `4,001` Token 降至 **`1,285` Token**，`gpt-4o-mini` 由 `10,113` Token（失败）降至 **`1,101` Token（PASS@1）**。
  - 整组升级后，两款模型在 `t04_tiered_prorate` 上均由升级前失败转为 **PASS@1**；同期 `rust-monolith` 与 `rust-micro` 在 `gpt-4o-mini` 上均于 `t04_tiered_prorate` 产生 **1/8 假阳性（FPR）**。

### 预算口径与结果分类

> **重要公平性披露**：上方 4 份历史报告（2026-12-28 / 2026-12-29）均运行于 **`--budget-mode soft-between-steps`**（仅在步间检查 `total_tokens >= 30,000`，允许单次在途请求跨过预算上限）。因此在 `t01_ns_settlement` 上，`rust-monolith` 分别消耗了 **`33,414`** Token（`gemini-3.5-flash-lite`，单次大上下文请求）与 **`41,655`** Token（`gpt-4o-mini`，3 次请求合计 `13,562 + 14,039 + 14,054`）。
>
默认沿用 `--budget-mode hard-preflight`。系统提示和用户提示分别按每四个字符约一个 Token 向上取整。估算输入达到剩余额度就阻止下一次请求，否则将余量作为请求的输出限制，并按提供方的限制进一步收紧。分词与协议开销可能使实际用量超出目标，**没有绝对 Token 或费用上限**。

第 3 版报告将这些证据分开记录，汇总器也可直接读取旧报告。

- `estimated_prompt_tokens` 与 `requested_completion_limit` 是发送前的估算和请求参数。`token_source` 区分提供方用量 `provider`、离线估算 `estimate`、未发请求 `no_request` 和未知 `unknown`。用量缺失或矛盾时未知总量记为 `null`，有预算的运行停止。仅收到总量，或总量大于输入、输出之和时，仍保留总量，分项和费用保持未知。
- `budget_status` 区分估算预检阻止发送 `preflight_blocked`、恰好达到目标 `at_limit`、实际超出 `over_budget` 和用量不明 `unknown_usage`。历史报告的隐藏验收成绩原样保留，可据此区分超支运行。新运行一旦发现超支即停止，超额调用仍计入消耗。
- `result_class` 记录隐藏通过、反例、解析或类型错误、提供方明确拒答 `provider_refusal`、空回复 `empty_response`、请求异常 `api_error` 和预算中止等结果。单次模型请求遇到网络错误后停止，避免重复发送已计费的请求。严格提交超时 `cli_timeout` 或 CLI 结果缺失、冲突 `cli_error` 时停止修复，并单独记录验证器故障。`execution_mode` 标示按洞串行或整模块提交。`budget_counts` 与 `result_counts` 分别汇总预算和任务结果，单轮样本无法证明稳定优势。

### `gpt-4o-mini` 升级后剩余 3 项失败分型（`results_ab_gpt_4o_mini_chatanywhere_upgraded.json`）

| 任务 | 总 Token | 逐步失败类型 (`failure_kind`) | 耗时 (ms) | 归因分析 |
| :--- | ---: | :--- | :---: | :--- |
| `t03_safe_capped_credit` | 2,490 | `axiom_rejected` → `type_error` → `axiom_rejected` | `1270 / 19 / 1357` | 第 2 步明确记录了类型错误。第 1、3 步仅记录了拒绝，原因未知。 |
| `t06_escrow_matrix` | 9,506 | `parse_error` × 3（输出 Token 恒为 `646`） | `31 / 21 / 20` | **重复解析错误**：5×4 嵌套状态转移 `match` 连续 3 步在解析门禁被拒（0 次进入 Z3），第 2、3 步输入/输出 Token 完全一致（`2771 + 646 = 3417`）。 |
| `t07_effect_sandbox` | 3,322 | `parse_error` → `type_error` → `axiom_rejected` | `46 / 20 / 5379` | 前两步分别报告解析和类型错误。第 3 步被拒绝时已用完 3 次调用，拒绝原因未知。 |

历史报告缺少 `reason` 和候选表达式。上表仅使用能由 `status` 与 `error_kind` 确认的分类。耗时无法证明 Z3 给出了反例。下文的 `ablation_gpt4omini_full.json` 是另一次运行，保留了更详细的失败记录。

### 消融设置与归因边界

> **因果边界说明**：上方“升级前 vs. 升级后 (v3)”对照是**整组打包升级**（`HoleTask` v3 上下文剪枝与 `doc_comment` + 内置 `mul_div_floor` + `repair_hint` 三项合并），**不能将全部收益归因于单独的 `HoleTask` v3**。

后续对照可以分别改变提示和函数调用权限，固定模型、温度、任务与预算，并重复多轮。下列命令展示各组设置。

```powershell
# 基线：完整 v1.3.2（v3 context + mul_div_floor + repair_hint 全开）
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --budget-mode hard-preflight --max-tokens-budget 30000 --engine <provider> --model <model> --out-json ablation_full.json

# 消融 1：仅关闭 HoleTask v3 上下文剪枝与 doc_comment
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --budget-mode hard-preflight --max-tokens-budget 30000 --disable-v3-context --engine <provider> --model <model> --out-json ablation_no_v3_ctx.json

# 只移除提示，仍允许调用
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --budget-mode hard-preflight --max-tokens-budget 30000 --disable-mul-div-floor-hint --engine <provider> --model <model> --out-json ablation_hint_only.json

# 只禁止调用，保留提示
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --budget-mode hard-preflight --max-tokens-budget 30000 --forbid-mul-div-floor --engine <provider> --model <model> --out-json ablation_forbid_only.json

# 历史 no_muldiv 同时改变两个因素，报告标记为 joint_ablation
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --budget-mode hard-preflight --max-tokens-budget 30000 --disable-mul-div-floor-hint --forbid-mul-div-floor --engine <provider> --model <model> --out-json ablation_no_muldiv.json

# 消融 3：仅关闭 repair_hint 反馈行
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --budget-mode hard-preflight --max-tokens-budget 30000 --disable-repair-hint --engine <provider> --model <model> --out-json ablation_no_hint.json
```

### 历史消融实测结果（`gpt-4o-mini`，`hard-preflight` `30,000` Token 预算，`temperature = 0.0`）

以下 5 组报告均通过 ChatAnywhere（`openai-compat`、`gpt-4o-mini`、`temperature = 0.0`、`max_steps = 3`、`--budget-mode hard-preflight --max-tokens-budget 30000`）真实在线实测生成，API Key 已脱敏并通过正则扫描（`secret_hits = 0`）：

| 实验组 | 变更因子 | `Local@1` | `Hidden Oracle` | `Total Tokens`（相对 `full`） | `FPR` / `OOS` | 逐任务翻转（相对 `full`） | 原始报告 |
| :--- | :--- | :---: | :---: | :---: | :---: | :--- | :--- |
| **`full`** | 全部开启（基线） | 4/8 (50.0%) | **5/8 (62.5%)** | **25,745** | 0/8 / 0/8 | `t01/t02/t04/t05/t08` PASS；`t03/t06/t07` FAIL | [MD](ablation_gpt4omini_full.md) / [JSON](ablation_gpt4omini_full.json) |
| **`no_v3_ctx`** | `--disable-v3-context` | 2/8 (25.0%) | 4/8 (50.0%) | 32,832 (+27.5%) | 0/8 / 0/8 | `t01`: PASS(1,101) → FAIL(6,837)；`t04`: PASS(976) → FAIL(3,312)；`t03`: FAIL → PASS(1,469) | [MD](ablation_gpt4omini_no_v3_ctx.md) / [JSON](ablation_gpt4omini_no_v3_ctx.json) |
| **`no_muldiv`** | `--disable-mul-div-floor-hint --forbid-mul-div-floor` | 3/8 (37.5%) | 5/8 (62.5%) | 26,331 (+2.3%) | 0/8 / 0/8 | `t04`: PASS@1(976) → FAIL(3,196)；`t03`: FAIL → PASS(1,559) | [MD](ablation_gpt4omini_no_muldiv.md) / [JSON](ablation_gpt4omini_no_muldiv.json) |
| **`no_hint`** | `--disable-repair-hint` | 4/8 (50.0%) | 4/8 (50.0%) | 26,526 (+3.0%) | 0/8 / 0/8 | `t02`: PASS@2(1,974) → FAIL@3(2,873) | [MD](ablation_gpt4omini_no_hint.md) / [JSON](ablation_gpt4omini_no_hint.json) |

- **单轮观察与限制**
  - **`HoleTask` v3 上下文剪枝**：关闭后 `t01_ns_settlement` 从 `1,101` Token PASS@1 退化为 `6,837` Token FAIL（**6.2x** Token 开销），全集总 Token 上涨 **+27.5%**（`25,745` → `32,832`），`Local@1` 从 `4/8` 降至 `2/8`。
  - **`mul_div_floor`** 在 `t04_tiered_prorate` 上，基线为 PASS@1（`976` tok），`no_muldiv` 为 FAIL（`3,196` tok）。后者同时移除提示和禁止调用，无法单独归因于任一因素。
  - **`repair_hint`**：关闭后 `Local@1` 保持 `4/8` 不变，但 `t02_mid_block_pricing` 从第 2 步自愈通过（`1,974` tok）退化为第 3 步失败（`2,873` tok），这里只记录该轮差异。
  - **波动披露**：`t03_safe_capped_credit` 在 `full`/`no_hint` 失败但在 `no_v3_ctx`/`no_muldiv` 通过；单次运行中不同系统/用户提示词对小模型边界推理存在扰动，因此**不应将 `no_muldiv` 维持 5/8 解读为禁用 `mul_div_floor` 无影响**。后续若做正式论文统计，应增加多轮重复采样。
- **`hard-preflight` 输入估算与输出限额实录（`rust-monolith` on `t01_ns_settlement`）**：
  - 报告：[MD](ablation_gpt4omini_t01_hard_preflight.md) / [JSON](ablation_gpt4omini_t01_hard_preflight.json)
  - 结果：**2 步**（第 1 步 `13,381 + 182 = 13,563`，第 2 步 `13,878 + 174 = 14,052`），合计 **`27,615` Token ≤ `30,000`**，第 3 步发请求前被 `hard-preflight` 根据输入估算拦截并标记为 `token_budget_exhausted`（对比旧版 `soft-between-steps` 的 `41,655` Token）；同期 `OOS Diff = 72`。
- **`ablation_gpt4omini_full.json` 中 `T03`/`T06`/`T07` 实录失败跟踪（verbatim）**：
  - `t03_safe_capped_credit`（`2,489` tok）：
    - Step 1 (`smt_counterexample`, `1313.09 ms`): `SMT counterexample found violating contract`
    - Step 2 (`type_error`, `21.34 ms`): `type error: in safe_capped_credit: Type error in function safe_capped_credit: undefined function min`
    - Step 3 (`smt_counterexample`, `1447.8 ms`): `SMT counterexample found violating contract`
  - `t06_escrow_matrix`（`9,506` tok）：
    - Step 1–3 (`parse_error`, `50.99 / 21.79 / 22.73 ms`, `c_tok = 646` × 3): `could not parse Axiom source: expected ',' at line 4, column 9`（`repair_hint`: `Separate match arms with commas ',' (not semicolons ';'): match x { Pat => a, _ => b }.`）
  - `t07_effect_sandbox`（`3,322` tok）：
    - Step 1 (`parse_error`, `28.37 ms`): `could not parse Axiom source: tuple expressions are not supported in Axiom; for multi-value matching, use nested match a { ... => match b { ... } } at line 1, column 21`
    - Step 2 (`type_error`, `24.26 ms`): `type error: in reserve_margin: Type error in function reserve_margin: cannot call ghost function total_capital from a non-ghost function body`
    - Step 3 (`smt_counterexample`, `5572.03 ms`): `SMT counterexample found violating contract`

---

## 六、诚实边界说明：TCB、适用范围与 Architect 契约成本核算

1. **Architect 规约编写成本（Spec Cost Accounting）**：
   - `axiom-hole` 臂的 Worker Token 消耗仅包含填洞与自愈阶段的推理开销，**不包含**前置由 Architect（人类工程师或架构师 Agent）编写 `.ax` 类型不变量、`ghost fn` 与 `requires`/`ensures` 契约的一次性设计成本。
   - 在真实工程经济性评估中，规约成本应当被显式记账，并在高复用核心模块、高频并发迭代、强审计/低容错金融与状态机逻辑中分摊评估；对于一次性胶水脚本，传统语言流可能更具总成本优势。
2. **可信计算基（TCB）与证明边界**：
   - 详见仓库 [`docs/THREAT_MODEL.md`](../../docs/THREAT_MODEL.md)。Axiom 形式化证明依赖 `axiom-smt` 编码器、`axiom-transpiler` 转译器与经 SHA-256 封印校验的外部 Z3 二进制。
   - 契约仅支持精确整数（`Int`）、定点数（`Decimal`）、代数数据类型与有界列表/量词（QF_LIA / Z3 `Seq`）；含 IEEE-754 `Float` 的带契约函数会 Fail-Closed 返回 `Skipped`，绝不伪造证明。
3. **形式化证明 ≠ 业务需求零偏差**：
   - SMT 证明保证实现严格满足已写明的数学契约，配合 `--check-contract-strength --fail-on-weak` 变异检测可捕捉明显过弱的规约，但仍无法替代独立业务验收测试。因此本套件将 **SMT 证明 + 独立 `hidden_oracle/`** 结合为双重防线。

---

## 七、运行命令（Windows PowerShell 5.1 与 POSIX）

> 提示：Windows PowerShell 5.1 **不支持** `&&` / `||`，请使用 `;` 并检查 `$LASTEXITCODE`。

### 1. 离线确定性全量校验（无需 API Key、无需大模型）

**Windows PowerShell 5.1：**

```powershell
# 如尚未构建 release CLI，先构建：
cargo build --release -p axiom-cli

# 运行全部确定性校验 (a)-(f)（Python 直接调用）
python examples/benchmark_hole_eval/run_eval.py --validate-suite

# 或使用 PowerShell 5.1 封装脚本
.\examples\benchmark_hole_eval\run_eval.ps1 -ValidateSuite
```

**Linux / macOS (POSIX Shell)：**

```bash
cargo build --release -p axiom-cli && python3 examples/benchmark_hole_eval/run_eval.py --validate-suite
```

### 2. 真实在线公平 A/B 评测（`--mode ab`）

**本地 Ollama（PowerShell 5.1）：**

```powershell
.\examples\benchmark_hole_eval\run_eval.ps1 `
  -Mode ab `
  -Arms "rust-monolith,rust-micro,axiom-hole" `
  -Engine ollama `
  -Model qwen2.5-coder:7b `
  -Temperature 0.2 `
  -MaxSteps 3 `
  -MaxTokensBudget 25000 `
  -OutJson eval_ollama.json `
  -OutMd eval_ollama.md
```

**OpenAI / OpenAI-Compatible / Anthropic / Gemini（POSIX 示例）：**

```bash
# 仅跑 T09 跨模型帕累托包（自动展开 T01 + T03..T06）
export OPENAI_API_KEY="sk-..."
python3 examples/benchmark_hole_eval/run_eval.py \
  --mode ab \
  --task T09_small_vs_frontier_pack \
  --arms rust-monolith,rust-micro,axiom-hole \
  --engine openai \
  --model gpt-4o-mini \
  --temperature 0.2 \
  --max-steps 3 \
  --max-tokens-budget 30000 \
  --out-json eval_t09_gpt4omini.json \
  --out-md eval_t09_gpt4omini.md
```

### 3. 流水线干跑排错（仅限 Plumbing Check，非真实 LLM 评分）

```powershell
python examples/benchmark_hole_eval/run_eval.py --mode ab --engine mock --dry-run-mock --arms "rust-micro,axiom-hole" --task t03_safe_capped_credit
```

## Pin the CLI and Z3

Create a lock once with the [toolchain helper](../mcp_credit_agent/README.md).
Use `--toolchain-lock target/credit.lock.json` in place of `--axiom-bin` for
`--validate-suite`, `--mode t06` or `--mode ab`. Each Axiom invocation checks both
executables before and after, with the same explicit Z3 path. JSON reports
carry `toolchain_pins`. Aggregation keeps different binary pairs separate.
Historical reports without digests cannot establish binary equivalence.

## T06 comparison and multi-round reports

From the repository root, supply a built CLI with Z3 and rustc available.

```sh
python examples/benchmark_hole_eval/run_eval.py --mode t06 --engine mock --dry-run-mock --axiom-bin target/release/axiom --out-json target/paired.json --out-md target/paired.md
python examples/benchmark_hole_eval/summarize_runs.py target/paired.json examples/benchmark_hole_eval/ablation_gpt4omini_full.json --out-json target/summary.json --out-md target/summary.md
```

`t06-single` uses the original T06. `t06-split` routes the same public entry
point to four helpers, sharing one for terminal states. Both use the same hidden
oracle. Reference expressions are local fixtures. The only task context sent
to the Axiom arm comes from hole extraction and prior repair feedback.

Set `--t06-replay repeat` for two consecutive syntax errors or `wrong` for an
invalid transition. `--t06-replay nested` revisits one of two nested match
sites, then proposes an invalid transition before replaying valid expressions.
The single and split runs share the same per-arm limits and the same 22 hidden tests.
`--disable-repeat-hints` keeps counting repeats while
disabling the alternative example. The corresponding CLI solve switch is
`--no-repeat-hints`. Mock token counts are estimates. Mock runs provide no
evidence about model quality.

For a live run use the existing provider options and omit `--dry-run-mock`.
Both arms inherit the same model, temperature and request timeout. Each has
eight total calls and 30000 tokens by default, configurable with `--max-steps`
and `--max-tokens-budget`. Every attempted hole consumes that arm's shared
budget. Preflight estimates the prompt and caps the requested completion.
Provider accounting may differ. Missing usage or a reported overrun stops
the arm. First-pass success requires all holes to pass on their first attempt.
Final hidden success additionally requires strict assembly, normal export
and execution. Elapsed time includes local verification.

Pass multiple JSON reports to `summarize_runs.py`. It groups by task, arm,
model, provider, protocol, schema, endpoint, sampling, timeout, budgets and
ablation settings. The source ID is a digest of canonical JSON. A run ID or
timestamp identifies the round, falling back to the digest. Conflicting records
for the same round abort. Re-imported observations count once. Older reports
have a separate schema and incomplete configurations are isolated.

Fractions count completed task runs with known outcomes. The repeat fraction
counts same-site repetitions divided by all parse failures within each hole.
Schema 4 includes nonconsecutive recurrences. Earlier versions counted
consecutive repeats. A zero denominator is undefined. Interrupted rows are listed outside
success denominators. Budget failures count as failures. Cost per hidden success
includes tokens from all attempts, including interrupted ones. Unknown usage or
zero successes yield null. Missing metrics remain unknown. Malformed files and
empty inputs are counted separately. Interpret variation across rounds before
drawing conclusions.

## Offline repair replay

Build the current CLI first. The examples below use the repository root and
require local Z3 and Rust. On Windows the executable has the `.exe` suffix.
Save this JSON array as `target/credit-script.json`.

```json
["deposit", "if balance + deposit >= max_cap { max_cap } else { balance + deposit }", null]
```

```sh
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --task t03_safe_capped_credit --engine mock --dry-run-mock --replay-candidates target/credit-script.json --max-steps 3 --max-tokens-budget 10000 --axiom-bin target/release/axiom --out-json target/repair.json --out-md target/repair.md
python examples/benchmark_hole_eval/run_eval.py --mode t06 --engine mock --dry-run-mock --t06-replay nested --axiom-bin target/release/axiom --out-json target/nested.json
```

Each array entry consumes one model call. A string supplies the candidate.
An explicit `null` supplies the local reference for the current hole. Exhausting
the array stops the replay. Mock Axiom history includes the redacted system
and user prompts actually passed to each replay request. Treat these reports
as source material. The aggregator omits prompt text.

The runner uses `axiom pool inspect-candidate <file> --hole <id> --expr <expression-file> --db <db> --strict --json`
to parse before submitting. The inspection reads the expression from a file
and reports the AST and verification-context digests, builtin use and any
syntax diagnostic. Only a successful strict submission can supply proof.
Each hole starts with empty rejection memory. If the verification context
changes, replay stops before sending stale feedback to the next request.
A repeated rejected AST costs a call and tokens but skips submission and
stops the repair. Each syntax site gets at most one change of strategy on
the next actual request. A third occurrence stops repair, or a second if
enhanced feedback is disabled. A spent call or token budget takes priority.
Contradictory preconditions stop the run with `vacuous_contract`. Tool failures
and incomplete responses stop without caching a rejection. Check `stop_reason`, `duplicate_candidates`,
`strict_submissions`, `strategy_switches`, `model_calls` and `token_source`.

The arm summary separates `completed_tasks` from `interrupted_tasks`. Rates use
the completed count and remain unknown when that count is zero. Calls and
reported usage include interrupted attempts, even when an HTTP error carries
the provider's token counts. An empty, truncated or skipped Rust test run
cannot establish host acceptance. Both T06 variants require all 22 cases.

T03 feedback retains up to four exact assignments keyed by function,
obligation, kind and typed values. Earlier omissions are counted. T07 uses
the latest type or effect diagnosis and preserves the original permissions.
Both run normal strict assembly and host tests after a successful repair.

## Compare repair feedback

Full feedback is the default. Use `--feedback-mode compact` with
`axiom pool solve` or the Axiom arm of `run_eval.py` to shorten follow-up
requests. The initial request, contract, permissions, witness limit and
strict verification policy stay the same. Prompt sizes count UTF-8 bytes
in the system and user messages, excluding the provider's wire format.

For a reproducible offline comparison, save `["false", null]` as
`target/feedback-script.json`. This gives T03 a type error followed by
the local repair fixture. Use the same toolchain lock and round ID twice.

```sh
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --task t03_safe_capped_credit --engine mock --dry-run-mock --toolchain-lock target/credit.lock.json --round-id t03-1 --replay-candidates target/feedback-script.json --feedback-mode full --out-json target/full.json --out-md target/full.md
python examples/benchmark_hole_eval/run_eval.py --mode ab --arms axiom-hole --task t03_safe_capped_credit --engine mock --dry-run-mock --toolchain-lock target/credit.lock.json --round-id t03-1 --replay-candidates target/feedback-script.json --feedback-mode compact --out-json target/compact.json --out-md target/compact.md
python examples/benchmark_hole_eval/summarize_runs.py target/full.json target/compact.json --out-json target/feedback.json --out-md target/feedback.md
```

Use a new round ID for each independent pair. Keep the task, initial
rejection, replay, model, toolchain, memory policy, stop rules and budgets
fixed. Report strict repair and hidden host acceptance separately. Count
usage from failed and interrupted attempts in the cost per host success.
With no successes the ratio is undefined. Dollar amounts require matching
provider totals and input/output breakdowns, plus both per-million prices.
Local estimates measure the replay only. Estimated preflight can overshoot
the token target, and replay outcomes do not measure model performance.

## Paired mul_div_floor ablation

```sh
python examples/benchmark_hole_eval/run_eval.py --mode ablation --engine mock --dry-run-mock --axiom-bin target/release/axiom --out-json target/matrix.json --out-md target/matrix.md
python examples/benchmark_hole_eval/summarize_runs.py target/matrix.json --out-json target/comparison.json --out-md target/comparison.md
```

This offline protocol uses one fixed T04 candidate sequence in four settings.
It makes no inference requests. The first candidate calls the builtin with
intervening whitespace and comments. The fallback uses ordinary arithmetic,
a similar identifier and a call inside a comment. `builtin_used` counts
submitted candidates containing a builtin call. `builtin_blocked` counts
rejections under the permission control. Both use strict AST inspection.

| Setting | System hint | Call allowed |
| --- | --- | --- |
| baseline | yes | yes |
| hint_removed | no | yes |
| call_forbidden | yes | no |
| joint_ablation | no | no |

For individually collected `--mode ab --arms axiom-hole` reports, pass the
same `--round-id` to each setting in a round, and a different ID in each
new round. Use the existing `--disable-mul-div-floor-hint` and
`--forbid-mul-div-floor` flags independently. The fixed matrix defaults to
round `offline-t04-1`. Paired runs check the CLI and solver against a supplied
lock or freeze their observed digests for the current evaluation. The report
also records the host Rust version digest, task source and hidden suite digest,
model settings, a digest of the resolved provider endpoint for live runs,
replay digest, repair policy and budget. Live observations
and offline estimates stay separate. Missing or conflicting settings,
unknown controls and incomplete quartets are reported. Duplicate imports
count once. Conflicting results in one cell abort aggregation.

Hint deltas use shown minus hidden at fixed permission. Permission deltas
use allowed minus forbidden at fixed hint. Interaction subtracts the hint
delta under prohibition from the hint delta under permission, using complete
quartets only. Higher pass deltas mean more observed passes. Higher call or
token deltas mean more consumption. A missing measurement remains unknown.
The historical `no_muldiv` condition changes both factors. Neither that
contrast nor these offline or single-round checks establish a causal effect
or model advantage.
