> **Languages / 语言 / 語言**: [English](en/MULTI_AGENT_WORKFLOW.md) | [简体中文](zh-CN/MULTI_AGENT_WORKFLOW.md) | [繁體中文](zh-TW/MULTI_AGENT_WORKFLOW.md)

---

# Axiom 多 Agent 并发开发协议与内容寻址模型

---

## 1. 为什么传统 Git 不适合多 Agent 并行？

传统团队协作依赖于：
- 物理文件（Files）
- 文本行（Lines of text）
- 基于行差异的 Git Diff 与分支合并（Merge / Rebase）

当 10 个 AI Agent 同时在同一个模块添加方法或修复 Bug 时：
1. **命名碰撞**：Agent A 与 Agent B 给辅助函数起了相同名字但实现不同；
2. **行级冲突**：两个 Agent 修改了相邻代码行，导致 Git 无法自动合并并产生 Conflict Marker；
3. **依赖地狱**：Agent A 更改了函数签名，未能同步通知 Agent B，导致编译失败。

---

## 2. Axiom 的内容寻址 AST 解决方案

Axiom 借鉴了现代分布式版本控制与 Unison 语言的思想，将代码**以不可变的抽象语法树（AST）哈希**进行存储。

```mermaid
graph TD
    A["Root Program (#root_89a)"] --> B["Module: Payment (#mod_41c)"]
    A --> C["Module: User (#mod_78e)"]
    B --> D["fn transfer (#fn_992a)"]
    B --> E["fn validate_balance (#fn_312f)"]
    D --> E
```

### 核心特性：
1. **区分版本**。两个名为 `calculate_fee` 的函数可以因 AST 不同而有不同的哈希值。一个模块内仍然禁止函数重名。
2. **三路合并**。Axiom 可以合并互不影响的修改。对同一定义的互斥修改可能触发冲突报告。
3. **复用证明**。仅凭 AST 哈希值无法确认已有证明有效。任务池还要按当前验证配置检查收据。

---

## 3. 多 Agent 并发协作标准作业流程 (SOP)

下图展示一种可行的调度方式。T08 离线测试分批并行提交预先准备的候选，在线评测则逐个洞生成候选。两者都没有测量六个 Agent 并发带来的加速。

```mermaid
sequenceDiagram
    autonumber
    actor Arch as 架构师 Agent (Architect)
    participant ASTDB as Axiom AST Codebase
    participant Engine as Axiom SMT / Type Engine
    actor W1 as Worker Agent 1 (业务逻辑)
    actor W2 as Worker Agent 2 (数据持久化)

    Arch->>ASTDB: 1. 提交顶层 Spec 骨架与 ?hole 占位符
    ASTDB->>Engine: 2. 静态分析并生成可分发的打洞任务列表
    
    par 并行领单与实现
        Engine->>W1: 分发 Task: ?transfer_impl (带契约与输入反例)
        W1->>W1: 单函数闭环推导与实现
        W1->>ASTDB: 提交实现节点 (Hash: #fn_w1_89)
    and
        Engine->>W2: 分发 Task: ?db_adapter_impl
        W2->>W2: 实现 SQLite Effect Handler
        W2->>ASTDB: 提交实现节点 (Hash: #fn_w2_34)
    end

    ASTDB->>Engine: 3. 自动组装完整 AST 图谱
    Engine->>Engine: 4. 执行 SMT 契约求解与类型检查
    alt 验证发现反例 (Bug)
        Engine-->>W1: 发送反例输入 balance=100, amount=101
        W1->>W1: 根据反例自修正
        W1->>ASTDB: 重新提交修复节点 (Hash: #fn_w1_90)
    else 验证完全通过
        Engine->>ASTDB: 记录模块验证结果
    end
```

---

## 4. 有限次数的自动修复

### 4.1 在本地运行 `pool solve`

从仓库根目录运行以下命令。内置 `mock` 引擎给出固定候选，Z3 在本地验证，无需模型服务。

```sh
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3 --feedback-mode compact --strict --json
```

在[绝对值示例](../examples/hole_quickstart.ax)中，首次候选 `x` 在负数输入下违反后置条件。第二次候选 `match x < 0 { true => -x, false => x }` 在给定输入范围内通过证明。其他任务可能用尽调用次数或提前停止。

- `--max-steps` 包含首次调用。默认反馈为 `full`，`compact` 只压缩后续提示。每次最多回传四个反例。请按证明义务分别读取 `history[].failed_obligations[].outcome.Failed.counter_example_exact`，保留整数与定点微元的十进制字符串。
- 在同一次求解、同一验证上下文中，重复的已拒绝 AST 不会再次提交。用 `model_calls`、`strict_submissions` 和 `duplicate_candidates` 区分调用、提交与重复候选。`stop_reason` 为 `success`、`call_budget_exhausted`、`stalled`、`vacuous_contract` 或 `infrastructure_error`。
- 成功后可通过 `--apply` 将已验证的表达式写回原文件。上面命令省略了该选项，示例文件保持不变。

### 4.2 外部 Agent 与验收

[只读 MCP 服务](../tools/mcp_verify/README.md)通过 `solver_info` 报告工具身份，通过 `extract_holes` 提取任务。`check_candidate` 和 `explain_failure` 各自重新验证单个候选。后者还按证明义务给出诊断。候选通过后，由[独立宿主](../examples/mcp_credit_agent/README.md)按原契约重新组装，严格验证入口模块及其导入，再测试生成的 Rust。

[配对评测](../examples/benchmark_hole_eval/README.md#compare-repair-feedback)比较 `full` 和 `compact` 时，按相同任务、首次拒绝、工具链、预算与轮次配对。严格修复成功与宿主验收分别计数。`prompt_bytes` 统计 UTF-8 字节，提供方用量缺失时对应的 Token 字段为 `null`。[四组离线回放](../examples/benchmark_hole_eval/README.md#paired-mul_div_floor-ablation)分别控制是否提示和允许调用 `mul_div_floor`。回放只能检验流程，不能推断模型表现或实际费用。

---

## 5. 生产级 AST 3-Way 合并与级联 SMT 定理重验 (Phase 2 & 3 落地)

### 5.1 AST 级 3-Way 真实合并算法 (`merge_modules_3way`)
Axiom 彻底废弃了行级文本合并机制，实现了基于语法树的三路合并：
- **符号级正交融合**: 对函数、类型（Record/Enum）、代数效应（Effects）实施键值正交分析；并发新增与非冲突修改自动合并；
- **节点级冲突报告 (`AstConflictReport`)**: 当且仅当多个 Agent 互斥修改同一 AST 节点时，输出精确结构化诊断，绝不产生破坏语法的 Git Conflict Markers。

### 5.2 跨符号级联 SMT 重验 (`verify_dependent_closure`)
为防止下游子函数的改动隐式破坏上游契约，Axiom 构建了静态调用图：
- 提取受影响符号的传递闭包 $\mathcal{C}(F)$；
- 级联触发闭包内全部函数的 SMT 定理重验；
- 若任何上游契约违约，合并立即拒绝，杜绝隐式语义破坏。
