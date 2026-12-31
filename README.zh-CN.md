# Axiom

**面向 AI 协作的受限纯函数 DSL：内置 Z3 形式化证明、契约变异检验与多 Agent `?hole` 综合自愈。**

> **Languages / 语言 / 語言**: [English](README.en.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md)
>
> **状态**: `v1.4.0` · **MSRV**: Rust `1.82` · **Z3**: `5.x` · **验证 Profile**: `axiom-smt-v17-ordered-match-and-wrapped-invariants` · **许可**: [MIT](LICENSE)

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

### 实机演示（真实 `axiom` + `z3 5.5.0` 运行录制）

![Axiom v1.0.0 实机演示](docs/demo/axiom_demo.gif)

*由 [VHS 脚本](docs/demo/axiom_demo.tape) 驱动真实 `axiom 1.0.0` Release 二进制与 Z3 `5.5.0` 自动录制（零模拟输出）：`doctor` → `?abs_hole` 反例自愈 → `gate_policy.ax` + `escrow_ledger.ax`（`7/7 [PROVED]`、`58/58` 变异体全杀）→ `audit-cert PASS` → 篡改证书 Fail-Closed 拒签。*

---

## 为什么选择 Axiom

| 能力维度 | Axiom | Rust + Kani | Dafny / F* | 单元测试 |
| :--- | :--- | :--- | :--- | :--- |
| **Z3 / SMT 证明** | 内置 SMT-LIB2 + 封存 Z3（`unsat`、空洞前提与溢出检查） | 基于 CBMC 的有界模型检测 | 完整 SMT/依赖类型定理证明 | 无（仅离散抽样） |
| **契约强度检验** | 内置 `--check-contract-strength` 与 `--fail-on-weak` 变异检验 | 需外部工具 | 需外部工具/人工 | 需手动变异测试 |
| **Agent `?hole` 与自愈** | 一等 `?hole`、隔离 `HoleTask` JSON、通用 `axiom pool solve`（`openai`、`anthropic`、`gemini`、`ollama`、`openai-compat`、`codex`、`mock`）、逐条义务反馈 | 非内置 | 非内置 | 手动重试循环 |
| **显式副作用** | 模块级 `effect` + `with [...]`，禁止 `std::`/`core::`/`alloc::` | 完整 Rust（默认允许 IO/unsafe） | 视方言而定 | 无约束 |
| **代码生成目标** | Rust、TypeScript `.d.ts`、C `.h`、Rust C-ABI、WIT、Unity C# 双缓冲桥接 | 原生 Rust | C#/Go/JS/Python/Rust/C | 仅宿主语言 |
| **成熟度与边界** | `v1.4.0` 正式发布；纯无递归子集，Fail-Closed 跳过 `Float` / `List<Float>` / `List<String>` | 活跃且偏生产级 | 成熟、经过广泛检验 | 通用基线 |

> **坦诚定位**：Axiom 与 Dafny、F*、Kani 等成熟验证框架并立，探索轻量化、面向 LLM 的验证闭环。形式化证明只能保证代码满足**已写明的契约**，无法自动保证契约等同于人类真实业务意图。

---

## 稳定性与范围 (Stability & Scope 1.4.0)

Axiom `v1.4.0` 提供多文件 `import "path.ax";` 与带别名模块命名空间（`import "path.ax" as Alias;`，两阶段规范化降级）、递归/嵌套/调用点/局部 Record 不变式、带类型前缀的 `Type { ...base, field: val }` 记录更新、`Enum(Record)` 载荷、结构相等 `Record == Record`、原生单态化 `Option<T>` / `Result<T, E>`（含 `Option<List<T>>` / `Result<List<T>, E>`）、基于 Z3 `Seq` 的有界 `List<T>` 与有界 `forall`/`exists` 量词及 `IndexOutOfBounds` 安全检查、双向 `let` 类型传播（`let xs = []; xs`、`let x = Option.None; x`）、独立 SMT-vs-Rust 差分可靠性测试（17 个测试）、持久并行 Z3 批处理验证（~14x 加速，批后执行 SHA-256 完整性校验）、`HoleTask` v3（含 `doc_comment` 提取、可达辅助函数剪枝、`mul_div_floor`）与 `parse_strict_expr` / 保留注释的 `pool solve --apply`、15 题 5 模型真实 LLM 自愈基准套件（[结果](examples/benchmark_llm/README.md)）、等预算 8 题 A/B 对照评测（`Rust + tests` vs. `Axiom + SMT`，[报告](examples/benchmark_ab_v13/REPORT.md)）、`if`-条件边界翻转变异检验（`--max-mutants`）、零 shim 独立 C-ABI 适配器（`--lang rust-adapter`，0 导出模块 Fail-Closed 拒绝）与 `--ts-bigint` TypeScript 绑定、无损注释保留格式化（`axiom fmt` 与 `axiom lsp`，`--check` 归一化 CRLF）、别名感知异步 LSP（`definition`、`completion`、`documentSymbol`、实时 `AX003`）、官方跨平台 GitHub Action（[`action.yml`](action.yml)，默认锁定 `v1.4.0`）、可离线审计的 `ProofCertificate` 规范（`1.0.0`）、SARIF 2.1.0 CI 输出（规则 `AX001`–`AX009`）、求解器 SHA-256 摘要锁定（`--pin-solver-sha256`），以及明确的 Rust MSRV `1.82` 与 Z3 `5.x` 依赖。验证收据严格绑定至 `CURRENT_VERIFICATION_PROFILE`（`axiom-smt-v17-ordered-match-and-wrapped-invariants`）——未来若修改 SMT 编码语义，将按设计递增 Profile 并使旧收据失效。

`1.4.0` 有意聚焦于**纯函数、无递归、无 `Float` 的确定性核心**：IEEE-754 `Float`、`List<Float>`、`List<String>` 与递归/暂不支持载荷的 `Enum` 一律 Fail-Closed 返回 `Skipped`，未附契约的 `effect` 外壳与宿主 `effect` 实现位于 SMT 证明边界之外。

---

## 自举验证证明 (Self-Hosted Gate Policy)

Axiom 使用自身编写并验证了 Fail-Closed 验证门禁、转译门禁与证明证书审计门禁策略（[`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax)）：

- 定义 11 变体代数枚举 `GateStatus`（`Proved`、`Tested`、`Sampled`、`ContractViolation`、`VacuousContract`、`Skipped`、`Unknown`、`TypeError`、`EffectViolation`、`ParseError`、`UnresolvedHole`）。
- `verify_status_passes` — **Z3 形式化证明通过**，变异检验击杀率 **13/13**。
- `emit_gate_allows` — **Z3 形式化证明通过**，变异检验击杀率 **5/5**。
- `cert_audit_allows` — **Z3 形式化证明通过**，变异检验击杀率 **15/15**，并通过 128 种输入组合穷举真值表校验。
- 原样转译为 [`crates/axiom-diagnostics/src/generated_gate_policy.rs`](crates/axiom-diagnostics/src/generated_gate_policy.rs)，直接由 `axiom-diagnostics`、`axiom verify` 与 `axiom audit-cert` 执行。

---

## 60 秒快速上手

**前置依赖**：Rust（stable，MSRV `1.82`）与 `PATH` 中的 Z3 `5.x`（安装命令见 [CONTRIBUTING.md](CONTRIBUTING.md#installing-z3)）。

```bash
# 1. 诊断工具链健康度与封存 Z3 SHA-256 溯源信息（可附加 --pin-solver-sha256 <hex> 锁定摘要）
cargo run -p axiom-cli -- doctor
cargo run -p axiom-cli -- doctor --json
cargo run -p axiom-cli -- solver-info --json

# 2. 严格验证自举门禁与示例模块（含变异检验），生成可离线审计的 ProofCertificate 并校验
cargo run -p axiom-cli -- verify \
  crates/axiom-diagnostics/ax/gate_policy.ax \
  examples/escrow_ledger.ax \
  examples/multi_file_ledger/ledger.ax \
  examples/rbac_policy.ax \
  examples/rate_limiter.ax \
  --strict --check-contract-strength --fail-on-weak \
  --emit-cert release_gate.cert.json
cargo run -p axiom-cli -- audit-cert release_gate.cert.json --require-strong

# （可选）输出 SARIF 2.1.0（规则 AX001–AX009）供 GitHub Code Scanning / CI 使用
cargo run -p axiom-cli -- verify examples/escrow_ledger.ax --strict --format sarif

# 3. 提取 ?hole 任务（HoleTask v3）并运行内置单步自愈闭环（加 --apply 原地保留注释回填）
cargo run -p axiom-cli -- extract-holes examples/hole_quickstart.ax
cargo run -p axiom-cli -- pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3 --apply

# 4. 输出已验证的 Rust、TypeScript FFI（--ts-bigint）、独立 C-ABI 适配器与 WebAssembly Component WIT
cargo run -p axiom-cli -- emit-rust examples/escrow_ledger.ax -o escrow_ledger.rs
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang ts --ts-bigint
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang rust-adapter
cargo run -p axiom-cli -- export-wit examples/escrow_ledger.ax

# 5. 无损格式化 .ax 文件：100% 保留 // 与 /* ... */ 注释、空行、声明顺序与惯用 if/else
#    （如明确需要无注释的规范化 AST 投影，可附加 --canonical-ast）
cargo run -p axiom-cli -- fmt examples/escrow_ledger.ax --check
cargo run -p axiom-cli -- fmt path/to/my_module.ax
```

### GitHub Action（CI 门禁）

将官方复合 Action（[`action.yml`](action.yml)，[文档](docs/GITHUB_ACTION.md)）接入任意工作流，即可获得 Fail-Closed Z3 验证、变异检验、`ProofCertificate` 审计与 SARIF 2.1.0 Code Scanning 上传：

```yaml
- uses: VincentSai/Axiom@v1.4.0
  with:
    paths: |
      src/core/ledger.ax
    version: 'v1.4.0'
    strict: 'true'
    check-contract-strength: 'true'
    fail-on-weak: 'true'
    upload-sarif: 'true'
```

### 接入任意 LLM (`axiom pool solve`)

Axiom `v1.4.0` 以**零新增 Rust 依赖**直接接入云端或本地大模型（`openai`、`anthropic`、`gemini`、`ollama`、`openai-compat`、`codex`、`mock`）。所有 LLM 生成的表达式均被视为**完全不可信输入**，必须通过相同的 Z3 形式化证明与 Fail-Closed CAS 门禁（`--strict`）：

```bash
# OpenAI（默认 gpt-4o-mini，读取 OPENAI_API_KEY 或 AXIOM_LLM_API_KEY）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine openai --strict

# Anthropic（默认 claude-sonnet-4-20250514，读取 ANTHROPIC_API_KEY）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine anthropic --strict

# Google Gemini（默认 gemini-3.5-flash-lite，读取 GEMINI_API_KEY / GOOGLE_API_KEY，严格通过 x-goog-api-key 请求头传递）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine gemini --strict

# 本地 Ollama（默认 qwen2.5-coder:7b，地址 http://127.0.0.1:11434/v1/chat/completions，免 API Key）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine ollama --strict

# 任意 OpenAI 兼容服务（vLLM、LM Studio、DeepSeek、Groq 等）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine openai-compat --base-url https://api.example.com/v1/chat/completions --model my-model --strict
```

> **Windows PowerShell 5.1**：多行续行请使用反引号 `` ` ``（或写成单行），多条命令请用 `;` 配合 `if ($LASTEXITCODE -eq 0) { ... }` 连接，不要使用 `&&`。

---

## 精选示例 (Showcase Examples)

| 示例文件 | 业务域 | 涵盖特性 |
| :--- | :--- | :--- |
| [`examples/mcp_credit_agent/`](examples/mcp_credit_agent/README.md) | 外部 Agent 修复 | 只读 MCP、精确反例、固定验证工具与 Rust 宿主验收 |
| [`examples/option_result_demo.ax`](examples/option_result_demo.ax) | 安全除法与钱包操作 | 原生单态化 `Option<T>` / `Result<T, E>`、`Unit ()` 载荷、`Option<Wallet>` 不变式、`is Some`/`is Ok` |
| [`examples/list_quantifier_demo.ax`](examples/list_quantifier_demo.ax) | 有界列表与量词 | Z3 `Seq` `List<T>`、`len`/`push`/`concat`、`forall`/`exists`、`IndexOutOfBounds`、`List<Account>` 不变式 |
| [`examples/namespaced_demo/main.ax`](examples/namespaced_demo/main.ax) | 别名多文件模块 | `import "v1.ax" as V1;`、`import "v2.ax" as V2;`、两阶段词法降级、限定类型/枚举/效应 |
| [`examples/benchmark_llm/README.md`](examples/benchmark_llm/README.md) | 15 题真实 LLM 基准 | 5 模型实测 `pass@1` 与修复分类（`gemini-3.5-flash-lite` 15/15、`gpt-5.4-mini` 15/15、`deepseek-chat` 15/15、`gpt-4o-mini` 14/15 [+1 语法修复]、`gpt-4.1-mini` 13/15 [+1 语法修复]） |
| [`examples/benchmark_ab_v13/REPORT.md`](examples/benchmark_ab_v13/REPORT.md) | 公平 A/B 评测（`Rust + tests` vs. `Axiom + SMT`） | 等预算 8 题 `v1.3` 套件与独立隐藏验收测试（`gemini-3.5-flash-lite` 8/8 vs. 8/8；`gpt-4o-mini` 3/8 含 4 FP vs. 7/8 零 FP） |
| [`examples/benchmark_hole_eval/README.md`](examples/benchmark_hole_eval/README.md) | 三臂 `HoleTask` v3 评测（`T01`–`T10`） | 整组升级前后对照（`v3 context + mul_div_floor + repair_hint`，`30k` soft 步间预算；`gemini-3.5-flash-lite` 7/8→8/8、-22.8% tok；`gpt-4o-mini` 3/8→5/8、-31.8% tok；0 FP / 0 OOS） |
| [`examples/escrow_ledger.ax`](examples/escrow_ledger.ax) | 金融托管账本 | `Decimal`、Record `invariant`、`Enum`、`ghost fn`、`if / else` |
| [`examples/multi_file_ledger/ledger.ax`](examples/multi_file_ledger/ledger.ax) | 多文件账本 | `import "types.ax";`、嵌套 Record 不变式、`Enum(Decimal)`、`Record == Record`、条件翻转变异 |
| [`examples/rbac_policy.ax`](examples/rbac_policy.ax) | 访问控制 (RBAC) | 非递归 `Enum`、Record `invariant`、`match` / `if / else` |
| [`examples/rate_limiter.ax`](examples/rate_limiter.ax) | 令牌桶限流器 | Record `invariant`、`ghost fn`、`if / else` |
| [`examples/hole_quickstart.ax`](examples/hole_quickstart.ax) | 打洞自愈入门 | `safe_abs(x: Int) -> Int` 含 `?abs_hole`，可通过 `pool solve --engine mock` 求解 |
| [`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax) | 自举门禁策略 | 11 变体 `GateStatus`，Z3 证明 + 变异检验 |
| [`examples/transfer.ax`](examples/transfer.ax) | 账户转账服务 | Z3 证明核心 `compute_transfer` + 效应外壳 `execute_transfer`（`Database`、`Clock`、`AuditLog`，零 `Expr::Raw`） |
| [`examples/game_loop.ax`](examples/game_loop.ax) | 单帧游戏主循环 | 不可变状态更新 + `Render` / `Input` 效应 |
| [`examples/wasm_ts_demo/`](examples/wasm_ts_demo/README.md) | 纯函数 Wasm Component → TypeScript | 可运行 `escrow_ledger.ax`（`axiom export-wit --guest-rust` + `wasm32-wasip2` + `jco` + `node --test`） |
| [`examples/game_survivor/ax/survivor_core.ax`](examples/game_survivor/ax/survivor_core.ax) | Axiom Survivors (Unity) | 15 函数游戏内核 + 零 GC 双缓冲 C# 桥接（[说明](examples/game_survivor/README.md)） |
| [`examples/benchmark_200/ax/engine_200.ax`](examples/benchmark_200/ax/engine_200.ax) | 历史压力测试夹具 | v11/v12 前采样阶段的 171 样板 + 29 独立公式夹具（[准确性说明](examples/benchmark_200/Benchmark_ax.md)） |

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

- **内置语言服务器 (`axiom lsp`)**：基于 stdio 的零依赖 JSON-RPC 2.0 服务，支持打开/编辑时快速静态诊断、保存时完整 Z3 验证与实时 `AX003` 效应诊断、含契约/不变式/效应的悬停提示、无损保留注释的文档格式化、跳转定义（go-to-definition）、代码补全（completion）、文档符号（document symbols）以及多文件 `import` 支持。Neovim、Helix、Zed 与 VS Code 的即用配置见 [`editors/vscode-axiom/README.md`](editors/vscode-axiom/README.md)。
- **VS Code 扩展**（[`editors/vscode-axiom/`](editors/vscode-axiom/README.md)）：已可本地安装或打包为 `.vsix`（`v1.4.0`，`vsce package --no-dependencies`），内置**零依赖 LSP 客户端**（`extension.js` + `lsp_client.js`，自动拉起 `axiom lsp` 提供诊断、悬停契约、保留注释的格式化、跳转定义、代码补全、文档符号及多文件 `import` 支持），并提供 `.ax` TextMate 语法高亮、括号/注释配置以及 **8 个代码片段**（`fn-contract`、`type-inv`、`ghost-fn`、`enum-match`、`effect-fn`、`hole`、`effect-def`、`enum-def`）。
- **Agent 技能包**（[`skills/README.md`](skills/README.md)）：面向编码 Agent 的开箱即用工作流：
  - [`skills/axiom-pipeline/SKILL.md`](skills/axiom-pipeline/SKILL.md) — 端到端 Architect → Worker → Verify → Healer 流水线
  - [`skills/axiom-interactive/SKILL.md`](skills/axiom-interactive/SKILL.md) — 两阶段人机协同契约评审与填洞
  - [`skills/axiom-architect/SKILL.md`](skills/axiom-architect/SKILL.md) — ADT、Record `invariant`、`ghost fn`、Effect、契约与 `?hole` 设计
  - [`skills/axiom-worker/SKILL.md`](skills/axiom-worker/SKILL.md) — 极简上下文单表达式 `?hole` 实现
  - [`skills/axiom-healer/SKILL.md`](skills/axiom-healer/SKILL.md) — 反例与逐条义务（`ObligationReport`）修复指南

---

## 坦诚边界与可信计算基 (TCB)

Axiom `v1.4.0` 明确披露其可信边界。在依赖证明结果前请清楚以下范围（完整说明见 [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md)）：

- **Fail-Closed 跳过 `Float`**：IEEE-754 浮点不能由 Z3 的 `Real` 理论健全建模。凡带契约且传递受 `Float` 污染的函数返回 `Skipped`（在 `axiom verify` 中失败）。请对精确计算使用定点 `Decimal`（`0.0d`，`i64` 微元）；混用 `Decimal` 与 `Float` 会报 `TypeError`。
- **仅支持非递归 `Enum` 与受支持 `List<T>` 载荷**：包含递归环、`Float`、`String` 或其他暂不支持载荷类型的 `Enum`，以及 `List<Float>` 与 `List<String>`，均会以 Fail-Closed 方式跳过，绝不发出不健全的 SMT 编码。
- **不可信 LLM 综合边界**：所有 LLM 引擎（`openai`、`anthropic`、`gemini`、`ollama`、`openai-compat`、`codex`）均严格位于 TCB 之外，生成的候选表达式必须通过完整的 Z3 形式化证明与 Fail-Closed CAS 门禁（`--strict`）。API 密钥仅通过 `stdin`（`curl --config -`）与请求头（Gemini 使用 `x-goog-api-key`）传递，绝不出现在 `argv` 或 URL 查询参数中，并在所有错误输出中自动脱敏。
- **VS Code 扩展尚未上架 Marketplace**：随仓分发的扩展（`editors/vscode-axiom/`）已内置零依赖 LSP 客户端并可通过 `vsce package --no-dependencies` 本地打包 `.vsix`，但尚未发布到 VS Code Marketplace。
- **规约与意图差距**：Z3 只证明代码符合已写明的契约，不证明契约本身正确表达了业务意图；请配合 `--check-contract-strength --fail-on-weak`（现已优先注入 `"swap if/else branches"` 与 `"drop logical negation (!)"` 变异）与人工评审。
- **宿主 / FFI 边界**：已声明 `effect` 的宿主实现以及 FFI/WIT/Unity 边界之外的外部代码不在 SMT 证明范围内（未附契约的 `effect` 外壳调用已证明纯辅助函数时会被 SMT 跳过，除非直接附着契约）。`ghost fn` 及引用 `ghost fn` 的契约子句会在所有代码生成目标中被完全擦除。
- **求解器封存与摘要锁定**：`SealedSolverBinary` 可防范 TOCTOU 替换并记录 SHA-256 溯源摘要，但不会校验通过 `AXIOM_Z3_PATH` 传入的任意二进制的上游厂商签名；在 CI/发布流水线中可通过 `--pin-solver-sha256 <hex>` 在 `axiom doctor`、`axiom verify` 与 `axiom audit-cert` 中锁定预期 Z3 摘要。

---

## 参与贡献与许可

- **贡献指南**：本地环境搭建、CI 门禁与契约锁定规则见 [CONTRIBUTING.md](CONTRIBUTING.md)。
- **Agent 操作规范**：仓库命令、工程硬规则与 Crate 地图见 [AGENTS.md](AGENTS.md)。
- **变更日志**：版本发布记录（`v1.4.0`，验证 Profile `v17`）见 [CHANGELOG.md](CHANGELOG.md)。
- **开源许可**：采用 [MIT License](LICENSE)。
