# Axiom

**面向 AI 協作的受限純函數 DSL：內建 Z3 形式化證明、契約變異檢驗與多 Agent `?hole` 綜合自癒。**

> **Languages / 语言 / 語言**: [English](README.en.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md)
>
> **狀態**: `v1.4.2`（原始碼，尚未發布） · **Rust stable** · **Z3**: `5.x` · **驗證 Profile**: `axiom-smt-v17-ordered-match-and-wrapped-invariants` · **授權**: [MIT](LICENSE)

---

Axiom **不替代** Rust、C# 或 TypeScript。它將系統中最關鍵、最適合 AI 生成的確定性核心層（帳本結算、狀態轉移、權限策略、遊戲核心規則）隔離出來：由 Agent 在 SMT 契約約束下填充強型別 `?hole` 表達式，經 Microsoft Z3 形式化證明與變異檢驗後，轉譯輸出至 Rust、TypeScript/C FFI、WebAssembly (WIT) 或 Unity C#。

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

僅用 17 行，Axiom 就表達了不可變 Record、精確微元定點 `Decimal`（`0.0d`，`i64` 微元）、自動注入的輸入/輸出 `invariant` 義務、純表達式 `if / else`（語法糖脫糖為 `Bool` 上的 `match`），以及覆蓋雙分支的 Z3 證明後置條件。

### 實機演示（真實 `axiom` + `z3 5.5.0` 執行錄製）

![Axiom v1.0.0 實機演示](docs/demo/axiom_demo.gif)

*由 [VHS 腳本](docs/demo/axiom_demo.tape) 驅動真實 `axiom 1.0.0` Release 二進位與 Z3 `5.5.0` 自動錄製（零模擬輸出）：`doctor` → `?abs_hole` 反例自癒 → `gate_policy.ax` + `escrow_ledger.ax`（`7/7 [PROVED]`、`58/58` 變異體全殺）→ `audit-cert PASS` → 竄改證書 Fail-Closed 拒簽。*

---

## 為什麼選擇 Axiom

| 能力維度 | Axiom | Rust + Kani | Dafny / F* | 單元測試 |
| :--- | :--- | :--- | :--- | :--- |
| **Z3 / SMT 證明** | 內建 SMT-LIB2 + 封存 Z3（`unsat`、空洞前提與溢位檢查） | 基於 CBMC 的有界模型檢測 | 完整 SMT/依賴型別定理證明 | 無（僅離散取樣） |
| **契約強度檢驗** | 內建 `--check-contract-strength` 與 `--fail-on-weak` 變異檢驗 | 需外部工具 | 需外部工具/人工 | 需手動變異測試 |
| **Agent `?hole` 與自癒** | 一等 `?hole`、隔離 `HoleTask` JSON、通用 `axiom pool solve`（`openai`、`anthropic`、`gemini`、`ollama`、`openai-compat`、`codex`、`mock`）、逐條義務回饋 | 非內建 | 非內建 | 手動重試迴圈 |
| **顯式副作用** | 模組級 `effect` + `with [...]`，禁止 `std::`/`core::`/`alloc::` | 完整 Rust（預設允許 IO/unsafe） | 視方言而定 | 無約束 |
| **程式碼生成目標** | Rust、TypeScript `.d.ts`、C `.h`、Rust C-ABI、WIT、Unity C# 雙緩衝橋接 | 原生 Rust | C#/Go/JS/Python/Rust/C | 僅宿主語言 |
| **成熟度與邊界** | 無遞迴的純函式子集，涉及 `Float`、`List<Float>` 或 `List<String>` 的契約驗證無法通過 | 活躍且偏生產級 | 成熟、經過廣泛檢驗 | 通用基線 |

> **坦誠定位**：Axiom 與 Dafny、F*、Kani 等成熟驗證框架並列，探索輕量化、面向 LLM 的驗證閉環。形式化證明只能保證程式碼符合**已寫明的契約**，無法自動保證契約等同於人類真實業務意圖。

---

## 穩定性與範圍（1.4.2）

- **模組與記錄**支援跨檔案的 `import "path.ax";` 和帶別名的 `import "path.ax" as Alias;`，名稱解析分兩階段進行。記錄不變式適用於巢狀記錄、區域繫結、呼叫時傳入的引數和回傳值。可用 `Type { ...base, field: val }` 更新記錄，用 `Enum(Record)` 攜帶記錄，並透過 `Record == Record` 比較結構。
- **型別與證明**支援單態化的 `Option<T>`、`Result<T, E>` 及其包裝的有界串列。Axiom 用 Z3 `Seq` 表示 `List<T>`，支援有界量詞 `forall`/`exists` 和 `IndexOutOfBounds` 檢查。雙向型別推斷支援 `let xs = []; xs` 和 `let x = Option.None; x`。[變更日誌](CHANGELOG.md)記載了 17 項 SMT 與 Rust 差分測試，以及持續執行的並行 Z3 批次驗證在早期測試中約 14 倍的加速。每批結束後都會檢查 SHA-256。
- **填洞與修復**使用包含 `doc_comment` 和可達輔助函式的 `HoleTask` v3。Axiom 提供 `mul_div_floor`，並用 `parse_strict_expr` 檢查候選運算式的語法。`pool solve --apply` 和 `pool assemble --solutions` 在回填原始碼時會保留運算優先順序。例如，將 `x + 1` 填入 `2 * ?term` 會得到 `2 * (x + 1)`。
- **開發工具**包括保留註解的 `axiom fmt` 和 `axiom lsp`。格式化檢查 `--check` 會統一處理 CRLF。非同步 LSP 支援匯入別名、跳至定義、自動完成、文件符號和即時 `AX003` 診斷。可用 `--ts-bigint` 產生 TypeScript 綁定，用 `--lang rust-adapter` 產生獨立的 C-ABI 配接器。後者會拒絕沒有匯出項目的模組。
- **[GitHub Action](action.yml)** 支援包含 `if` 條件翻轉的變異檢驗（`--max-mutants`）、離線稽核 `ProofCertificate`（格式版本 `1.0.0`）、SARIF 2.1.0（`AX001`–`AX009`）和 Z3 摘要鎖定（`--pin-solver-sha256`）。驗證設定仍為 `v17`。修改 SMT 編碼語義時必須更新 `CURRENT_VERIFICATION_PROFILE`，舊收據隨之失效。

驗證器適用於**無遞迴的純函式核心**。IEEE-754 `Float`、`List<Float>`、`List<String>` 以及遞迴或暫不支援的 `Enum` 承載型別會回傳 `Skipped`，有契約的函式因此無法通過驗證。未附契約的 effect 外層函式與宿主實作均在證明範圍之外。

---

## 自舉驗證證明 (Self-Hosted Gate Policy)

Axiom 使用自身編寫並驗證了 Fail-Closed 驗證門禁、轉譯門禁與證明憑證稽核門禁策略（[`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax)）：

- 定義 11 變體代數列舉 `GateStatus`（`Proved`、`Tested`、`Sampled`、`ContractViolation`、`VacuousContract`、`Skipped`、`Unknown`、`TypeError`、`EffectViolation`、`ParseError`、`UnresolvedHole`）。
- `verify_status_passes` — **Z3 形式化證明通過**，變異檢驗擊殺率 **13/13**。
- `emit_gate_allows` — **Z3 形式化證明通過**，變異檢驗擊殺率 **5/5**。
- `cert_audit_allows` — **Z3 形式化證明通過**，變異檢驗擊殺率 **15/15**，並通過 128 種輸入組合窮舉真值表校驗。
- 原樣轉譯為 [`crates/axiom-diagnostics/src/generated_gate_policy.rs`](crates/axiom-diagnostics/src/generated_gate_policy.rs)，直接由 `axiom-diagnostics`、`axiom verify` 與 `axiom audit-cert` 執行。

---

## 60 秒快速上手

請在**原始碼儲存庫根目錄**執行以下指令。二進位發行套件未包含 `examples/` 和 `tools/mcp_verify/`。建議使用目前的 Rust 穩定版建置，並將 [Z3 `5.x`](CONTRIBUTING.md#installing-z3) 加入 `PATH`。工作區宣告的最低 Rust 版本為 `1.82`，但 CLI 相依套件解析到的 `clap 4.6.10` 需要 Rust `1.85` 或更新版本。

```bash
# 1. 診斷工具鏈健康度與封存 Z3 SHA-256 溯源資訊（可附加 --pin-solver-sha256 <hex> 鎖定摘要）
cargo run -p axiom-cli -- doctor
cargo run -p axiom-cli -- doctor --json
cargo run -p axiom-cli -- solver-info --json

# 2. 嚴格驗證自舉門禁與範例模組（含變異檢驗），產生可離線稽核的 ProofCertificate 並校驗
cargo run -p axiom-cli -- verify \
  crates/axiom-diagnostics/ax/gate_policy.ax \
  examples/escrow_ledger.ax \
  examples/multi_file_ledger/ledger.ax \
  examples/rbac_policy.ax \
  examples/rate_limiter.ax \
  --strict --check-contract-strength --fail-on-weak \
  --emit-cert release_gate.cert.json
cargo run -p axiom-cli -- audit-cert release_gate.cert.json --require-strong

# （可選）輸出 SARIF 2.1.0（規則 AX001–AX009）供 GitHub Code Scanning / CI 使用
cargo run -p axiom-cli -- verify examples/escrow_ledger.ax --strict --format sarif

# 3. 擷取 HoleTask v3，在本機離線執行嚴格修復。加 --apply 可將通過驗證的運算式寫回原始碼。
cargo run -p axiom-cli -- extract-holes examples/hole_quickstart.ax
cargo run -p axiom-cli -- pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3 --strict --feedback-mode compact --json

# 4. 輸出已驗證的 Rust、TypeScript FFI（--ts-bigint）、獨立 C-ABI 適配器與 WebAssembly Component WIT
cargo run -p axiom-cli -- emit-rust examples/escrow_ledger.ax -o escrow_ledger.rs
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang ts --ts-bigint
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang rust-adapter
cargo run -p axiom-cli -- export-wit examples/escrow_ledger.ax

# 5. 無損格式化 .ax 檔案：100% 保留 // 與 /* ... */ 註解、空行、宣告順序與慣用 if/else
#    （如明確需要無註解的規範化 AST 投影，可附加 --canonical-ast）
cargo run -p axiom-cli -- fmt examples/escrow_ledger.ax --check
# cargo run -p axiom-cli -- fmt path/to/my_module.ax
```

### 離線修復一個洞

第 3 步中，模擬 Agent 先嘗試 `x`。Z3 提供負數反例後，Agent 再提交修正後的運算式。預設的 `--feedback-mode full` 和選用的 `compact` 僅在後續修復提示上有差異，首輪提示和證明規則保持一致。`--max-steps` 限制模型呼叫次數。在相同的上下文中重複回傳已遭拒絕的運算式，即使略過再次提交，仍會計入呼叫次數。可在 JSON 報告中查看 `stop_reason`、`model_calls`、`strict_submissions` 和 `prompt_bytes`。

要試用外部 Agent，請先依[工具鏈設定指南](examples/mcp_credit_agent/README.md#set-up-once)鎖定 Axiom 和 Z3。準備好 Python 3.12、MCP SDK 和 Node.js 24 後，在儲存庫根目錄執行以下指令。每次執行請使用新的輸出檔名。

```sh
python examples/mcp_credit_agent/blind.py --lock target/credit.lock.json --case credit --out target/credit-blind.json
```

[唯讀 MCP 服務](tools/mcp_verify/README.md)提供 `solver_info`、`extract_holes`、`check_candidate`、`explain_failure` 和 `verify`。候選運算式的證明只涵蓋一個洞。宿主會重新組裝模組，連同匯入項目一起驗證，再執行獨立的 Rust 驗收測試。使用 `--case all` 可執行[全部五項盲測](examples/mcp_credit_agent/README.md#blind-generation)。內建 Agent 採用本機規則，無需模型金鑰。

[修復回饋比較](examples/benchmark_hole_eval/README.md#compare-repair-feedback)分別列出離線重播估算值、服務商回報的用量、嚴格證明和宿主驗收結果。評測工具預設採用 `hard-preflight`，送出請求前估算輸入 Token 數並限制要求的輸出長度。實際用量和費用仍可能超出預算。離線重播用於驗證流程，無法衡量模型準確率。

### GitHub Action（CI 門禁）

下例將 Action 和 CLI 同時鎖定在最近已有標籤的版本 `v1.4.0`。要測試本機原始碼，可將此版本的 Axiom 簽出到工作流程根目錄，使用 `uses: ./` 並設定 `version: source`。驗證、變異檢驗、憑證稽核和 SARIF 上傳的設定見 [Action 指南](docs/GITHUB_ACTION.md)。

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

### 選用的模型服務（`axiom pool solve`）

以下範例使用 `PATH` 中的 `axiom`。呼叫雲端服務可能產生費用。Axiom 無需新增 Rust 相依套件即可串接這些服務。使用 `--strict` 可要求候選運算式通過 Z3 證明後才能獲得接受。

```bash
# OpenAI（預設 gpt-4o-mini，讀取 OPENAI_API_KEY 或 AXIOM_LLM_API_KEY）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine openai --strict

# Anthropic（預設 claude-sonnet-4-20250514，讀取 ANTHROPIC_API_KEY）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine anthropic --strict

# Google Gemini（預設 gemini-3.5-flash-lite，讀取 GEMINI_API_KEY / GOOGLE_API_KEY，嚴格透過 x-goog-api-key 標頭傳遞）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine gemini --strict

# 本地 Ollama（預設 qwen2.5-coder:7b，位址 http://127.0.0.1:11434/v1/chat/completions，免 API Key）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine ollama --strict

# 任意 OpenAI 相容服務（vLLM、LM Studio、DeepSeek、Groq 等）
axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine openai-compat --base-url https://api.example.com/v1/chat/completions --model my-model --strict
```

> **Windows PowerShell 5.1**：多行續行請使用反引號 `` ` ``（或寫成單行），多條指令請用 `;` 配合 `if ($LASTEXITCODE -eq 0) { ... }` 連接，不要使用 `&&`。

---

## 精選範例 (Showcase Examples)

下表中的基準測試數據來自歷史執行紀錄。各報告列出當時使用的模型、任務和預算。

| 範例檔案 | 業務域 | 涵蓋特性 |
| :--- | :--- | :--- |
| [`examples/mcp_credit_agent/`](examples/mcp_credit_agent/README.md) | 外部 Agent 修復 | 唯讀 MCP、精確反例、固定驗證工具與 Rust 宿主驗收 |
| [`examples/option_result_demo.ax`](examples/option_result_demo.ax) | 安全除法與錢包操作 | 原生單態化 `Option<T>` / `Result<T, E>`、`Unit ()` 載荷、`Option<Wallet>` 不變式、`is Some`/`is Ok` |
| [`examples/list_quantifier_demo.ax`](examples/list_quantifier_demo.ax) | 有界列表與量詞 | Z3 `Seq` `List<T>`、`len`/`push`/`concat`、`forall`/`exists`、`IndexOutOfBounds`、`List<Account>` 不變式 |
| [`examples/namespaced_demo/main.ax`](examples/namespaced_demo/main.ax) | 別名多檔案模組 | `import "v1.ax" as V1;`、`import "v2.ax" as V2;`、兩階段詞法降級、限定型別/列舉/效應 |
| [`examples/benchmark_llm/README.md`](examples/benchmark_llm/README.md) | 15 題真實 LLM 基準 | 5 模型實測 `pass@1` 與修復分類（`gemini-3.5-flash-lite` 15/15、`gpt-5.4-mini` 15/15、`deepseek-chat` 15/15、`gpt-4o-mini` 14/15 [+1 語法修復]、`gpt-4.1-mini` 13/15 [+1 語法修復]） |
| [`examples/benchmark_ab_v13/REPORT.md`](examples/benchmark_ab_v13/REPORT.md) | 公平 A/B 評測（`Rust + tests` vs. `Axiom + SMT`） | 等預算 8 題 `v1.3` 套件與獨立隱藏驗收測試（`gemini-3.5-flash-lite` 8/8 vs. 8/8；`gpt-4o-mini` 3/8 含 4 FP vs. 7/8 零 FP） |
| [`examples/benchmark_hole_eval/README.md`](examples/benchmark_hole_eval/README.md) | 三臂 `HoleTask` v3 評測（`T01`–`T10`） | 整組升級前後對照（`v3 context + mul_div_floor + repair_hint`，`30k` soft 步間預算；`gemini-3.5-flash-lite` 7/8→8/8、-22.8% tok；`gpt-4o-mini` 3/8→5/8、-31.8% tok；0 FP / 0 OOS） |
| [`examples/escrow_ledger.ax`](examples/escrow_ledger.ax) | 金融託管帳本 | `Decimal`、Record `invariant`、`Enum`、`ghost fn`、`if / else` |
| [`examples/multi_file_ledger/ledger.ax`](examples/multi_file_ledger/ledger.ax) | 多檔案帳本 | `import "types.ax";`、巢狀 Record 不變式、`Enum(Decimal)`、`Record == Record`、條件翻轉變異 |
| [`examples/rbac_policy.ax`](examples/rbac_policy.ax) | 存取控制 (RBAC) | 非遞迴 `Enum`、Record `invariant`、`match` / `if / else` |
| [`examples/rate_limiter.ax`](examples/rate_limiter.ax) | 權杖桶限流器 | Record `invariant`、`ghost fn`、`if / else` |
| [`examples/hole_quickstart.ax`](examples/hole_quickstart.ax) | 打洞自癒入門 | `safe_abs(x: Int) -> Int` 含 `?abs_hole`，可透過 `pool solve --engine mock` 求解 |
| [`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax) | 自舉門禁策略 | 11 變體 `GateStatus`，Z3 證明 + 變異檢驗 |
| [`examples/transfer.ax`](examples/transfer.ax) | 帳戶轉帳服務 | Z3 證明核心 `compute_transfer` + 效應外殼 `execute_transfer`（`Database`、`Clock`、`AuditLog`，零 `Expr::Raw`） |
| [`examples/game_loop.ax`](examples/game_loop.ax) | 單幀遊戲主迴圈 | 不可變狀態更新 + `Render` / `Input` 效應 |
| [`examples/wasm_ts_demo/`](examples/wasm_ts_demo/README.md) | 純函式 Wasm Component → TypeScript | 可執行 `escrow_ledger.ax`（`axiom export-wit --guest-rust` + `wasm32-wasip2` + `jco` + `node --test`） |
| [`examples/game_survivor/ax/survivor_core.ax`](examples/game_survivor/ax/survivor_core.ax) | Axiom Survivors (Unity) | 15 函數遊戲核心 + 零 GC 雙緩衝 C# 橋接（[說明](examples/game_survivor/README.md)） |
| [`examples/benchmark_200/ax/engine_200.ax`](examples/benchmark_200/ax/engine_200.ax) | 歷史壓力測試夾具 | v11/v12 前採樣階段的 171 樣板 + 29 獨立公式夾具（[準確性說明](examples/benchmark_200/Benchmark_ax.md)） |

---

## 架構一覽

```text
宿主層:    Unity / C#  ·  Web / TypeScript  ·  Native Rust / C  ·  WASM (WIT)
                              ▲  FFI / WIT / 雙緩衝橋接
                              │
Axiom 核心: 純函數 · 顯式 Effect · Decimal · Record Invariant · ghost fn
            封存 Z3 SMT-LIB2 驗證器 · 契約變異檢驗 · AST CAS 與三路合併
                              ▲  HoleTask JSON / ObligationReport 回饋
                              │
Agent 閉環: Architect (?hole 骨架) -> Worker (表達式填洞) -> Verify -> Healer
```

延伸閱讀：
- [語言語法與語義規範草案](docs/SPECIFICATION.md)
- [多 Agent 工作流與 AST 儲存規範](docs/MULTI_AGENT_WORKFLOW.md)
- [架構設計白皮書](docs/ARCHITECTURE.md)
- [單一變數 A/B 實證評測報告](examples/benchmark_eval/EVALUATION_REPORT.md)
- [驗證語言橫向對比](docs/RESEARCH_LANGUAGE_COMPARISON.md)

---

## IDE 擴充套件與 Agent 技能

- **內建語言伺服器 (`axiom lsp`)**：基於 stdio 的零依賴 JSON-RPC 2.0 服務，支援開啟/編輯時快速靜態診斷、儲存時完整 Z3 驗證與即時 `AX003` 效應診斷、含契約/不變式/效應的懸停提示、無損保留註解的文件格式化、跳轉定義（go-to-definition）、程式碼補全（completion）、文件符號（document symbols）以及多檔案 `import` 支援。Neovim、Helix、Zed 與 VS Code 的即用設定見 [`editors/vscode-axiom/README.md`](editors/vscode-axiom/README.md)。
- **VS Code 擴充套件**（[`editors/vscode-axiom/`](editors/vscode-axiom/README.md)）：已可本地安裝或打包為 `.vsix`（`v1.4.2`，`vsce package --no-dependencies`），內建**零依賴 LSP 用戶端**（`extension.js` + `lsp_client.js`，自動拉起 `axiom lsp` 提供診斷、懸停契約、保留註解的格式化、跳轉定義、程式碼補全、文件符號及多檔案 `import` 支援），並提供 `.ax` TextMate 語法突顯、括號/註解設定以及 **8 個程式碼片段**（`fn-contract`、`type-inv`、`ghost-fn`、`enum-match`、`effect-fn`、`hole`、`effect-def`、`enum-def`）。
- **Agent 技能包**（[`skills/README.md`](skills/README.md)）：面向編碼 Agent 的開箱即用工作流：
  - [`skills/axiom-pipeline/SKILL.md`](skills/axiom-pipeline/SKILL.md) — 端到端 Architect → Worker → Verify → Healer 流水線
  - [`skills/axiom-interactive/SKILL.md`](skills/axiom-interactive/SKILL.md) — 兩階段人機協同契約評審與填洞
  - [`skills/axiom-architect/SKILL.md`](skills/axiom-architect/SKILL.md) — ADT、Record `invariant`、`ghost fn`、Effect、契約與 `?hole` 設計
  - [`skills/axiom-worker/SKILL.md`](skills/axiom-worker/SKILL.md) — 極簡上下文單表達式 `?hole` 實作
  - [`skills/axiom-healer/SKILL.md`](skills/axiom-healer/SKILL.md) — 反例與逐條義務（`ObligationReport`）修復指南

---

## 坦誠邊界與可信計算基 (TCB)

Axiom 明確揭露其可信邊界。在依賴證明結果前請清楚以下範圍（完整說明見 [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md)）：

- **Fail-Closed 跳過 `Float`**：IEEE-754 浮點不能由 Z3 的 `Real` 理論健全建模。凡帶契約且傳遞受 `Float` 污染的函數返回 `Skipped`（在 `axiom verify` 中失敗）。請對精確計算使用定點 `Decimal`（`0.0d`，`i64` 微元）；混用 `Decimal` 與 `Float` 會報 `TypeError`。
- **僅支援非遞迴 `Enum` 與受支援 `List<T>` 載荷**：包含遞迴環、`Float`、`String` 或其他暫不支援載荷型別的 `Enum`，以及 `List<Float>` 與 `List<String>`，均會以 Fail-Closed 方式跳過，絕不發出不健全的 SMT 編碼。
- **不可信 LLM 綜合邊界**：所有 LLM 引擎（`openai`、`anthropic`、`gemini`、`ollama`、`openai-compat`、`codex`）均嚴格位於 TCB 之外，產生的候選表達式必須通過完整的 Z3 形式化證明與 Fail-Closed CAS 門禁（`--strict`）。API 金鑰僅透過 `stdin`（`curl --config -`）與請求標頭（Gemini 使用 `x-goog-api-key`）傳遞，絕不出現在 `argv` 或 URL 查詢參數中，並在所有錯誤輸出中自動遮罩。
- **VS Code 擴充套件尚未上架 Marketplace**：隨倉分發的擴充套件（`editors/vscode-axiom/`）已內建零依賴 LSP 用戶端並可透過 `vsce package --no-dependencies` 本地打包 `.vsix`，但尚未發布到 VS Code Marketplace。
- **規約與意圖差距**：Z3 只證明程式碼符合已寫明的契約，不證明契約本身正確表達了業務意圖；請配合 `--check-contract-strength --fail-on-weak`（現已優先注入 `"swap if/else branches"` 與 `"drop logical negation (!)"` 變異）與人工評審。
- **宿主 / FFI 邊界**：已宣告 `effect` 的宿主實作以及 FFI/WIT/Unity 邊界之外的外部程式碼不在 SMT 證明範圍內（未附契約的 `effect` 外殼呼叫已證明純輔助函數時會被 SMT 跳過，除非直接附著契約）。`ghost fn` 及引用 `ghost fn` 的契約子句會在所有程式碼生成目標中被完全擦除。
- **求解器封存與摘要鎖定**：`SealedSolverBinary` 可防範 TOCTOU 替換並記錄 SHA-256 溯源摘要，但不會校驗透過 `AXIOM_Z3_PATH` 傳入的任意二進位的上游廠商簽章；在 CI/發布流水線中可透過 `--pin-solver-sha256 <hex>` 在 `axiom doctor`、`axiom verify` 與 `axiom audit-cert` 中鎖定預期 Z3 摘要。

---

## 參與貢獻與授權

- **貢獻指南**：本地環境搭建、CI 門禁與契約鎖定規則見 [CONTRIBUTING.md](CONTRIBUTING.md)。
- **Agent 操作規範**：儲存庫指令、工程硬規則與 Crate 地圖見 [AGENTS.md](AGENTS.md)。
- [變更日誌](CHANGELOG.md)彙整了自 `v1.4.0` 以來的改動，包括原計畫用於 `v1.4.1`、現已併入 `v1.4.2` 的內容。
- **開源授權**：採用 [MIT License](LICENSE)。
