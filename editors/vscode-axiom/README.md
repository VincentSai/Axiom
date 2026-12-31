# Axiom VS Code Extension (`v1.4.2`)

Built-in LSP client (diagnostics including live `AX003`, hover contracts, Go-to-Definition, Completion, Document Symbols, multi-file `import` support, and comment-preserving formatting), syntax highlighting, editing configuration, and code snippets for **Axiom** (`.ax`) source files, plus editor setup guides for Neovim, Helix, and Zed.

> **Built-in zero-dependency LSP client**: Since `v1.0.0`, this extension automatically launches `axiom lsp` over stdio (`extension.js` + `lsp_client.js`, zero `node_modules` required) to provide real-time diagnostics, hover contracts, and lossless **comment-preserving** document formatting. As of `v1.3.0`, it also supports **live `AX003` effect-violation diagnostics**, **Go-to-Definition** and **Completion** (including alias-aware `import ... as ...` resolution, `List<T>`, `.len`, and quantifier keywords), **Document Symbols**, and **multi-file `import` resolution**, while gracefully keeping highlighting/snippets active if `axiom` is not on `PATH`.

## Features

- **Zero-dependency built-in LSP client** ([extension.js](./extension.js), [lsp_client.js](./lsp_client.js)):
  - Automatically starts `axiom lsp` when an `.ax` file opens (`axiom.lsp.enabled`, `axiom.lsp.path`, `Axiom: Restart Language Server`)
  - Fast static diagnostics on open/change (parse, holes, duplicate declarations, type errors, and **live `AX003` effect violations**) and full effect + Z3 verification on save
  - **Go-to-Definition** (`textDocument/definition`), **Completion** (`textDocument/completion`, including alias-aware `import ... as ...`, `List<T>`, `.len`, and quantifier completions), and **Document Symbols** (`textDocument/documentSymbol`)
  - Hover contracts/invariants/effects and comment-preserving document formatting (`Format Document`)
  - **Multi-file `import` resolution** across diagnostics, hover, and navigation
  - Gracefully falls back to syntax highlighting and snippets if `axiom` is not on `PATH`
- **Language registration**: Associates `.ax` files with the `axiom` language ID ([package.json](./package.json)).
- **TextMate syntax highlighting** ([syntaxes/axiom.tmLanguage.json](./syntaxes/axiom.tmLanguage.json)):
  - Line (`//`) and block (`/* ... */`) comments (with `TODO`/`FIXME`/`NOTE`/`SAFETY` highlights)
  - Double-quoted strings with Axiom escape validation (`\n`, `\r`, `\t`, `\"`, `\\`) and single-quoted character literals
  - Numeric literals including `_` separators, floats, and `Decimal` literals (`0.0d`, `10.5m`)
  - Keywords (`fn`, `ghost`, `type`, `enum`, `effect`, `with`, `requires`, `ensures`, `invariant`, `let`, `match`, `if`, `else`, `true`, `false`, `return`, `import`, `export`, `mod`, `pub`, `as`, `is`, `impl`, `handler`, `handle`)
  - Built-in types (`Int`, `Float`, `Decimal`, `Bool`, `String`, `Unit`, `Option`, `Result`, `List`, `Map`, `Set`)
  - Distinct highlighting for synthesis holes (`?hole_name`)
  - Operators (`->`, `=>`, `...`, `..`, `==`, `!=`, `<=`, `>=`, `&&`, `||`, arithmetic, logical)
  - Function declarations/calls, PascalCase types/variants, `ALL_CAPS` constants, field/member access, and `self`
- **Editor configuration** ([language-configuration.json](./language-configuration.json)):
  - `//` and `/* ... */` comment toggling
  - Bracket matching, colorized bracket pairs, auto-closing pairs, and surrounding pairs
  - Folding markers (`// #region` / `// #endregion`) and indentation rules
- **Snippets** ([snippets/axiom.json](./snippets/axiom.json)):
  - `fn-contract` — pure function with `requires` and `ensures` contracts
  - `type-inv` — record type with `invariant { ... }`
  - `ghost-fn` — specification-only `ghost fn`
  - `enum-match` — pattern match over an enum
  - `effect-fn` — function declaring `with [EffectName]`
  - `hole` — synthesis hole (`?hole_name`)
  - `effect-def` — algebraic `effect` declaration
  - `enum-def` — algebraic data type (`enum`) declaration

## Local Installation

### Option 1: Copy into VS Code extensions directory

**macOS / Linux:**

```bash
cp -r editors/vscode-axiom ~/.vscode/extensions/axiom-lang-1.4.2
```

**Windows (PowerShell):**

```powershell
Copy-Item -Recurse editors\vscode-axiom "$env:USERPROFILE\.vscode\extensions\axiom-lang-1.4.2"
```

Reload VS Code (`Developer: Reload Window`) and open any `.ax` file.

### Option 2: Symlink for local development

**macOS / Linux:**

```bash
ln -s "$(pwd)/editors/vscode-axiom" ~/.vscode/extensions/axiom-lang-1.4.2
```

**Windows (PowerShell, Administrator or Developer Mode):**

```powershell
New-Item -ItemType SymbolicLink -Path "$env:USERPROFILE\.vscode\extensions\axiom-lang-1.4.2" -Target "$PWD\editors\vscode-axiom"
```

### Option 3: Package as a `.vsix` with `vsce`

```bash
cd editors/vscode-axiom
npx @vscode/vsce package --no-dependencies
code --install-extension axiom-lang-1.4.2.vsix
```

## Built-in Language Server (`axiom lsp`)

Axiom `v1.4.2` ships a zero-dependency JSON-RPC 2.0 language server over stdio:

- **Fast static diagnostics** on `didOpen` / `didChange` (parse, unresolved holes, duplicate declarations, type errors, and live `AX003` effect violations)
- **Full Z3 verification** on `didSave` (effect checks, contract violations, vacuity, arithmetic safety, and type invariants)
- **Hover info** displaying function signatures, `requires`/`ensures` contracts, record `invariant` clauses, and declared `effect`s
- **Go-to-Definition** (`textDocument/definition`), **Completion** (`textDocument/completion`, incl. alias-aware `import ... as ...`, `List<T>`, `.len`, and quantifier keywords), and **Document Symbols** (`textDocument/documentSymbol`)
- **Multi-file `import` resolution** across workspace modules
- **Comment-preserving formatting** (`textDocument/formatting`, backed by `axiom_vfs::format_source`, preserving 100% of `//` and `/* ... */` comments, declaration order, intentional blank lines, and idiomatic `if / else if / else`; pass `--canonical-ast` to `axiom fmt` on the CLI if comment-free canonical AST projection is explicitly desired)

Ensure `axiom` (and `z3` `5.x`) are on your `PATH`, then add the config for your editor:

### Neovim (`init.lua`, Neovim 0.11+)

```lua
vim.filetype.add({ extension = { ax = "axiom" } })

vim.lsp.config("axiom_lsp", {
  cmd = { "axiom", "lsp" },
  filetypes = { "axiom" },
  root_markers = { ".axiom", "Cargo.toml", ".git" },
})
vim.lsp.enable("axiom_lsp")
```

### Helix (`~/.config/helix/languages.toml`)

```toml
[[language]]
name = "axiom"
scope = "source.axiom"
injection-regex = "axiom"
file-types = ["ax"]
comment-token = "//"
language-servers = ["axiom-lsp"]

[language-server.axiom-lsp]
command = "axiom"
args = ["lsp"]
```

### Zed (`~/.config/zed/settings.json`)

```json
{
  "lsp": {
    "axiom-lsp": {
      "binary": {
        "path": "axiom",
        "arguments": ["lsp"]
      }
    }
  },
  "languages": {
    "Axiom": {
      "language_servers": ["axiom-lsp"]
    }
  }
}
```

### VS Code

Install the bundled extension above — its zero-dependency built-in LSP client (`extension.js` + `lsp_client.js`) automatically launches `axiom lsp` for live diagnostics, hover contracts, and comment-preserving `Format Document`. Configure `axiom.lsp.path` if `axiom` is not on your `PATH`, or optionally wire `axiom verify` into `.vscode/tasks.json` as shown below.

## CLI Verification Workflow

Run Axiom's toolchain directly from VS Code's integrated terminal:

```powershell
# Type-check and list unresolved synthesis holes
axiom check path/to/file.ax

# Full formal verification with strict SMT proof check and contract strength analysis
axiom verify path/to/file.ax --strict --check-contract-strength --fail-on-weak

# Emit SARIF 2.1.0 (rules AX001–AX009) or an offline-auditable proof certificate
axiom verify path/to/file.ax --strict --format sarif
axiom verify path/to/file.ax --strict --check-contract-strength --emit-cert release.cert.json
axiom audit-cert release.cert.json --require-strong
```

> **Tip**: `--fail-on-weak` causes `axiom verify` to exit non-zero when mutation-based falsification flags a `WeakContract`. Pass `--pin-solver-sha256 <hex>` to pin an expected Z3 digest.

You can also wire `axiom verify` into `.vscode/tasks.json` as a build task so `Ctrl+Shift+B` verifies the active file:

```json
{
  "version": "2.0.0",
  "tasks": [
    {
      "label": "Axiom: Verify current file",
      "type": "shell",
      "command": "axiom verify \"${file}\" --strict --check-contract-strength --fail-on-weak",
      "group": { "kind": "build", "isDefault": true },
      "problemMatcher": []
    }
  ]
}
```

## Roadmap

- Code actions for extracting or filling `?hole` expressions
- Publish the extension to the VS Code Marketplace

## Related Documentation

- [Axiom Overview (English)](../../README.en.md)
- [Language Specification Draft](../../docs/SPECIFICATION.md)
