> **Languages / 语言 / 語言**: [English](../en/MULTI_AGENT_WORKFLOW.md) | [简体中文](../zh-CN/MULTI_AGENT_WORKFLOW.md) | [繁體中文](../zh-TW/MULTI_AGENT_WORKFLOW.md)

---

# Axiom 多 Agent 並行開發協定與內容定址模型

---

## 1. 為什麼傳統 Git 不適合多 Agent 並行？

傳統團隊協作依賴於：
- 實體檔案（Files）
- 文字行（Lines of text）
- 基於行差異的 Git Diff 與分支合併（Merge / Rebase）

當 10 個 AI Agent 同時在同一個模組添加方法或修復 Bug 時：
1. **命名碰撞**：Agent A 與 Agent B 為輔助函數命名相同但實作不同；
2. **行級衝突**：兩個 Agent 修改了相鄰代碼行，導致 Git 無法自動合併並產生 Conflict Marker；
3. **依賴地獄**：Agent A 更改了函數簽名，未能同步通知 Agent B，導致編譯失敗。

---

## 2. Axiom 的內容定址 AST 解決方案

Axiom 借鑒了現代分散式版本控制與 Unison 語言的思想，將代碼**以不可變的抽象語法樹（AST）雜湊**進行儲存。

```mermaid
graph TD
    A["Root Program (#root_89a)"] --> B["Module: Payment (#mod_41c)"]
    A --> C["Module: User (#mod_78e)"]
    B --> D["fn transfer (#fn_992a)"]
    B --> E["fn validate_balance (#fn_312f)"]
    D --> E
```

### 核心特性：
1. **區分版本**。兩個名為 `calculate_fee` 的函式可以因 AST 不同而有不同的雜湊值。單一模組內仍禁止函式重名。
2. **三方合併**。Axiom 可以合併互不影響的變更。對同一定義所做的互斥修改可能觸發衝突報告。
3. **重用證明**。僅憑 AST 雜湊值無法確認證明仍然有效。任務池還會依目前的驗證設定檢查收據。

---

## 3. 多 Agent 並發協作標準作業程序 (SOP)

下圖展示一種可行的排程方式。T08 離線測試分批平行提交預先準備的候選，線上評測則逐一為各個洞產生候選。兩者都沒有測量六個 Agent 並行帶來的加速效果。

```mermaid
sequenceDiagram
    autonumber
    actor Arch as 架構師 Agent (Architect)
    participant ASTDB as Axiom AST Codebase
    participant Engine as Axiom SMT / Type Engine
    actor W1 as Worker Agent 1 (業務邏輯)
    actor W2 as Worker Agent 2 (資料持久化)

    Arch->>ASTDB: 1. 提交頂層 Spec 骨架與 ?hole 佔位符
    ASTDB->>Engine: 2. 靜態分析並生成可分發的打洞任務列表
    
    par 並行領單與實作
        Engine->>W1: 分發 Task: ?transfer_impl (帶契約與輸入反例)
        W1->>W1: 單函數閉環推導與實作
        W1->>ASTDB: 提交實作節點 (Hash: #fn_w1_89)
    and
        Engine->>W2: 分发 Task: ?db_adapter_impl
        W2->>W2: 實作 SQLite Effect Handler
        W2->>ASTDB: 提交實作節點 (Hash: #fn_w2_34)
    end

    ASTDB->>Engine: 3. 自動組裝完整 AST 圖譜
    Engine->>Engine: 4. 執行 SMT 契約求解與型別檢查
    alt 驗證發現反例 (Bug)
        Engine-->>W1: 回傳反例輸入 balance=100, amount=101
        W1->>W1: 依據反例自修正
        W1->>ASTDB: 重新提交修復節點 (Hash: #fn_w1_90)
    else 驗證完全通過
        Engine->>ASTDB: 記錄模組驗證結果
    end
```

---

## 4. 有限次數的自動修復

### 4.1 在本機執行 `pool solve`

從儲存庫根目錄執行以下命令。內建的 `mock` 引擎提供固定的候選式，由本機 Z3 驗證，無需連接模型服務。

```sh
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3 --feedback-mode compact --strict --json
```

在[絕對值範例](../../examples/hole_quickstart.ax)中，第一次提出的 `x` 在負數輸入下違反後置條件。第二次提出的 `match x < 0 { true => -x, false => x }` 在指定輸入範圍內通過證明。其他任務可能用盡呼叫次數或提前停止。

- `--max-steps` 包含首次呼叫。預設回饋為 `full`，`compact` 只縮短後續提示。每次最多傳回四個反例。請按證明義務分別讀取 `history[].failed_obligations[].outcome.Failed.counter_example_exact`，保留整數與定點微元的十進位字串。
- 在同一次求解、同一驗證環境下，重複的已拒絕 AST 不會再次提交。用 `model_calls`、`strict_submissions` 和 `duplicate_candidates` 區分呼叫、提交與重複候選式。`stop_reason` 為 `success`、`call_budget_exhausted`、`stalled`、`vacuous_contract` 或 `infrastructure_error`。
- 加上 `--apply` 即可在驗證成功後將表達式寫回原始檔。上述命令省略了這個選項，範例檔案會維持原樣。

### 4.2 外部 Agent 與驗收

[唯讀 MCP 服務](../../tools/mcp_verify/README.md)透過 `solver_info` 回報工具身分，透過 `extract_holes` 擷取任務。`check_candidate` 與 `explain_failure` 各自重新驗證單一候選式，後者另按證明義務提供診斷。候選式通過後，由[獨立主機程式](../../examples/mcp_credit_agent/README.md)依原始契約重新組裝，嚴格驗證入口模組與匯入的模組，再測試產生的 Rust。

[配對評測](../../examples/benchmark_hole_eval/README.md#compare-repair-feedback)比較 `full` 與 `compact` 時，依相同任務、首次拒絕、工具鏈、預算與輪次配對。嚴格驗證通過的修復與主機驗收分別計數。`prompt_bytes` 統計 UTF-8 位元組，服務提供者未回報用量時，對應的 Token 欄位為 `null`。[四組離線重播](../../examples/benchmark_hole_eval/README.md#paired-mul_div_floor-ablation)分別控制是否提示及允許呼叫 `mul_div_floor`。重播只能檢驗流程，無法推論模型表現或實際費用。
