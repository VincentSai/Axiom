# Axiom

**面向 AI 協作的受限純函數 DSL：內建 Z3 形式化證明、契約變異檢驗與多 Agent `?hole` 綜合自癒。**

> **Languages / 语言 / 語言**: [English](README.en.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md)
>
> **狀態**: `v1.0.0` · **MSRV**: Rust `1.82` · **Z3**: `5.x` · **驗證 Profile**: `axiom-smt-v11-functional-records-and-enum-datatypes` · **授權**: [MIT](LICENSE)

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
| **Agent `?hole` 與自癒** | 一等 `?hole`、隔離 `HoleTask` JSON、`axiom pool solve`、逐條義務回饋 | 非內建 | 非內建 | 手動重試迴圈 |
| **顯式副作用** | 模組級 `effect` + `with [...]`，禁止 `std::`/`core::`/`alloc::` | 完整 Rust（預設允許 IO/unsafe） | 視方言而定 | 無約束 |
| **程式碼生成目標** | Rust、TypeScript `.d.ts`、C `.h`、Rust C-ABI、WIT、Unity C# 雙緩衝橋接 | 原生 Rust | C#/Go/JS/Python/Rust/C | 僅宿主語言 |
| **成熟度與邊界** | `v1.0.0` 正式發布；純無遞迴子集，Fail-Closed 跳過 `Float` | 活躍且偏生產級 | 成熟、經過廣泛檢驗 | 通用基線 |

> **坦誠定位**：Axiom 與 Dafny、F*、Kani 等成熟驗證框架並列，探索輕量化、面向 LLM 的驗證閉環。形式化證明只能保證程式碼符合**已寫明的契約**，無法自動保證契約等同於人類真實業務意圖。

---

## 穩定性與範圍 (Stability & Scope 1.0.0)

Axiom `v1.0.0` 提供穩定的 CLI 工作流、可離線稽核的 `ProofCertificate` 規範（`1.0.0`）、SARIF 2.1.0 CI 輸出（規則 `AX001`–`AX009`）、零依賴 stdio 語言伺服器（`axiom lsp`）、求解器 SHA-256 摘要鎖定（`--pin-solver-sha256`），以及明確的 Rust MSRV `1.82` 與 Z3 `5.x` 依賴。驗證收據嚴格綁定至 `CURRENT_VERIFICATION_PROFILE`（`axiom-smt-v11-functional-records-and-enum-datatypes`）——未來若修改 SMT 編碼語義，將按設計遞增 Profile 並使舊收據失效。

`1.0.0` 有意聚焦於**純函數、無遞迴、無 `Float` 的確定性核心**：IEEE-754 `Float` 與遞迴/暫不支援載荷的 `Enum` 一律 Fail-Closed 返回 `Skipped`，宿主 `effect` 實作位於 SMT 證明邊界之外，`axiom fmt` 仍會移除註解。

---

## 自舉驗證證明 (Self-Hosted Gate Policy)

Axiom 使用自身編寫並驗證了 Fail-Closed 驗證門禁、轉譯門禁與證明憑證稽核門禁策略（[`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax)）：

- 定義 11 變體代數列舉 `GateStatus`（`Proved`、`Tested`、`Sampled`、`ContractViolation`、`VacuousContract`、`Skipped`、`Unknown`、`TypeError`、`EffectViolation`、`ParseError`、`UnresolvedHole`）。
- `verify_status_passes` — **Z3 形式化證明通過**，變異檢驗擊殺率 **10/10**。
- `emit_gate_allows` — **Z3 形式化證明通過**，變異檢驗擊殺率 **3/3**。
- `cert_audit_allows` — **Z3 形式化證明通過**，變異檢驗擊殺率 **6/6**，並通過 128 種輸入組合窮舉真值表校驗。
- 原樣轉譯為 [`crates/axiom-diagnostics/src/generated_gate_policy.rs`](crates/axiom-diagnostics/src/generated_gate_policy.rs)，直接由 `axiom-diagnostics`、`axiom verify` 與 `axiom audit-cert` 執行。

---

## 60 秒快速上手

**前置依賴**：Rust（stable，MSRV `1.82`）與 `PATH` 中的 Z3 `5.x`（安裝指令見 [CONTRIBUTING.md](CONTRIBUTING.md#installing-z3)）。

```bash
# 1. 診斷工具鏈健康度與封存 Z3 SHA-256 溯源資訊（可附加 --pin-solver-sha256 <hex> 鎖定摘要）
cargo run -p axiom-cli -- doctor
cargo run -p axiom-cli -- doctor --json
cargo run -p axiom-cli -- solver-info --json

# 2. 嚴格驗證自舉門禁與範例模組（含變異檢驗），產生可離線稽核的 ProofCertificate 並校驗
cargo run -p axiom-cli -- verify \
  crates/axiom-diagnostics/ax/gate_policy.ax \
  examples/escrow_ledger.ax \
  examples/rbac_policy.ax \
  examples/rate_limiter.ax \
  --strict --check-contract-strength --fail-on-weak \
  --emit-cert release_gate.cert.json
cargo run -p axiom-cli -- audit-cert release_gate.cert.json --require-strong

# （可選）輸出 SARIF 2.1.0（規則 AX001–AX009）供 GitHub Code Scanning / CI 使用
cargo run -p axiom-cli -- verify examples/escrow_ledger.ax --strict --format sarif

# 3. 提取 ?hole 任務並執行內建單步自癒閉環
cargo run -p axiom-cli -- extract-holes examples/hole_quickstart.ax
cargo run -p axiom-cli -- pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3

# 4. 輸出已驗證的 Rust、TypeScript FFI 宣告與 WebAssembly Component WIT
cargo run -p axiom-cli -- emit-rust examples/escrow_ledger.ax -o escrow_ledger.rs
cargo run -p axiom-cli -- export-ffi examples/escrow_ledger.ax --lang ts
cargo run -p axiom-cli -- export-wit examples/escrow_ledger.ax

# 5. 對新檔案/暫存檔執行規範化 AST 格式化並校驗（現已還原慣用 if/else，但仍會移除註解；
#    對含註解的範例檔案如 examples/escrow_ledger.ax 執行 --check 會以退出碼 1 返回）
cargo run -p axiom-cli -- fmt path/to/my_module.ax
cargo run -p axiom-cli -- fmt path/to/my_module.ax --check
```

> **Windows PowerShell 5.1**：多行續行請使用反引號 `` ` ``（或寫成單行），多條指令請用 `;` 配合 `if ($LASTEXITCODE -eq 0) { ... }` 連接，不要使用 `&&`。

---

## 精選範例 (Showcase Examples)

| 範例檔案 | 業務域 | 涵蓋特性 |
| :--- | :--- | :--- |
| [`examples/escrow_ledger.ax`](examples/escrow_ledger.ax) | 金融託管帳本 | `Decimal`、Record `invariant`、`Enum`、`ghost fn`、`if / else` |
| [`examples/rbac_policy.ax`](examples/rbac_policy.ax) | 存取控制 (RBAC) | 非遞迴 `Enum`、Record `invariant`、`match` / `if / else` |
| [`examples/rate_limiter.ax`](examples/rate_limiter.ax) | 權杖桶限流器 | Record `invariant`、`ghost fn`、`if / else` |
| [`examples/hole_quickstart.ax`](examples/hole_quickstart.ax) | 打洞自癒入門 | `safe_abs(x: Int) -> Int` 含 `?abs_hole`，可透過 `pool solve --engine mock` 求解 |
| [`crates/axiom-diagnostics/ax/gate_policy.ax`](crates/axiom-diagnostics/ax/gate_policy.ax) | 自舉門禁策略 | 11 變體 `GateStatus`，Z3 證明 + 變異檢驗 |
| [`examples/transfer.ax`](examples/transfer.ax) | 帳戶轉帳服務 | 顯式 `effect`（`Database`、`Clock`、`AuditLog`） |
| [`examples/game_loop.ax`](examples/game_loop.ax) | 單幀遊戲主迴圈 | 不可變狀態更新 + `Render` / `Input` 效應 |
| [`examples/game_survivor/ax/survivor_core.ax`](examples/game_survivor/ax/survivor_core.ax) | Axiom Survivors (Unity) | 15 函數遊戲核心 + 零 GC 雙緩衝 C# 橋接（[說明](examples/game_survivor/README.md)） |
| [`examples/benchmark_200/ax/engine_200.ax`](examples/benchmark_200/ax/engine_200.ax) | 200 函數壓力測試 | 大規模模組驗證與打洞池基準（[報告](examples/benchmark_200/Benchmark_ax.md)） |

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

- **內建語言伺服器 (`axiom lsp`)**：基於 stdio 的零依賴 JSON-RPC 2.0 服務，支援開啟/編輯時快速靜態診斷、儲存時完整 Z3 驗證、含契約/不變式/效應的懸停提示與規範化格式化。Neovim、Helix、Zed 與 VS Code 的即用設定見 [`editors/vscode-axiom/README.md`](editors/vscode-axiom/README.md)。
- **VS Code 擴充套件**（[`editors/vscode-axiom/`](editors/vscode-axiom/README.md)）：已可本地安裝或打包為 `.vsix`（`v1.0.0`，`vsce package --no-dependencies`），內建**零依賴 LSP 用戶端**（`extension.js` + `lsp_client.js`，自動拉起 `axiom lsp` 提供診斷、懸停契約與格式化），並提供 `.ax` TextMate 語法突顯、括號/註解設定以及 **8 個程式碼片段**（`fn-contract`、`type-inv`、`ghost-fn`、`enum-match`、`effect-fn`、`hole`、`effect-def`、`enum-def`）。
- **Agent 技能包**（[`skills/README.md`](skills/README.md)）：面向編碼 Agent 的開箱即用工作流：
  - [`skills/axiom-pipeline/SKILL.md`](skills/axiom-pipeline/SKILL.md) — 端到端 Architect → Worker → Verify → Healer 流水線
  - [`skills/axiom-interactive/SKILL.md`](skills/axiom-interactive/SKILL.md) — 兩階段人機協同契約評審與填洞
  - [`skills/axiom-architect/SKILL.md`](skills/axiom-architect/SKILL.md) — ADT、Record `invariant`、`ghost fn`、Effect、契約與 `?hole` 設計
  - [`skills/axiom-worker/SKILL.md`](skills/axiom-worker/SKILL.md) — 極簡上下文單表達式 `?hole` 實作
  - [`skills/axiom-healer/SKILL.md`](skills/axiom-healer/SKILL.md) — 反例與逐條義務（`ObligationReport`）修復指南

---

## 坦誠邊界與可信計算基 (TCB)

Axiom `v1.0.0` 明確揭露其可信邊界。在依賴證明結果前請清楚以下範圍（完整說明見 [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md)）：

- **Fail-Closed 跳過 `Float`**：IEEE-754 浮點不能由 Z3 的 `Real` 理論健全建模。凡帶契約且傳遞受 `Float` 污染的函數返回 `Skipped`（在 `axiom verify` 中失敗）。請對精確計算使用定點 `Decimal`（`0.0d`，`i64` 微元）；混用 `Decimal` 與 `Float` 會報 `TypeError`。
- **僅支援非遞迴 `Enum` 載荷**：包含遞迴環、`Float`、`String` 或其他暫不支援載荷型別的 `Enum` 會以 Fail-Closed 方式跳過，絕不發出不健全的 SMT 編碼。
- **`axiom fmt` 不保留註解**：格式化會從解析後的 AST 規範化重新生成原始碼（並將雙分支 `Bool` `match` 還原為慣用的 `if / else if / else`）；原地格式化前請先使用 `--check`。
- **VS Code 擴充套件尚未上架 Marketplace**：隨倉分發的擴充套件（`editors/vscode-axiom/`）已內建零依賴 LSP 用戶端並可透過 `vsce package --no-dependencies` 本地打包 `.vsix`，但尚未發布到 VS Code Marketplace。
- **規約與意圖差距**：Z3 只證明程式碼符合已寫明的契約，不證明契約本身正確表達了業務意圖；請配合 `--check-contract-strength --fail-on-weak`（現已優先注入 `"swap if/else branches"` 與 `"drop logical negation (!)"` 變異）與人工評審。
- **宿主 / FFI 邊界**：已宣告 `effect` 的宿主實作以及 FFI/WIT/Unity 邊界之外的外部程式碼不在 SMT 證明範圍內。`ghost fn` 及引用 `ghost fn` 的契約子句會在所有程式碼生成目標中被完全擦除。
- **求解器封存與摘要鎖定**：`SealedSolverBinary` 可防範 TOCTOU 替換並記錄 SHA-256 溯源摘要，但不會校驗透過 `AXIOM_Z3_PATH` 傳入的任意二進位的上游廠商簽章；在 CI/發布流水線中可透過 `--pin-solver-sha256 <hex>` 在 `axiom doctor`、`axiom verify` 與 `axiom audit-cert` 中鎖定預期 Z3 摘要。

---

## 參與貢獻與授權

- **貢獻指南**：本地環境搭建、CI 門禁與契約鎖定規則見 [CONTRIBUTING.md](CONTRIBUTING.md)。
- **Agent 操作規範**：儲存庫指令、工程硬規則與 Crate 地圖見 [AGENTS.md](AGENTS.md)。
- **變更日誌**：版本發布記錄（`v1.0.0`，驗證 Profile `v11`）見 [CHANGELOG.md](CHANGELOG.md)。
- **開源授權**：採用 [MIT License](LICENSE)。
