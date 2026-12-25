# Axiom VS Code Extension

Syntax highlighting, editing configuration, and code snippets for **Axiom** (`.ax`) source files.

> **Scope note**: This extension currently provides declarative language support only (TextMate grammar, editor configuration, and snippets). It does **not** bundle a Language Server Protocol (LSP) server yet — use the `axiom` CLI for type checking, SMT verification, and formatting.

## Features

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
cp -r editors/vscode-axiom ~/.vscode/extensions/axiom-lang-0.1.0
```

**Windows (PowerShell):**

```powershell
Copy-Item -Recurse editors\vscode-axiom "$env:USERPROFILE\.vscode\extensions\axiom-lang-0.1.0"
```

Reload VS Code (`Developer: Reload Window`) and open any `.ax` file.

### Option 2: Symlink for local development

**macOS / Linux:**

```bash
ln -s "$(pwd)/editors/vscode-axiom" ~/.vscode/extensions/axiom-lang-0.1.0
```

**Windows (PowerShell, Administrator or Developer Mode):**

```powershell
New-Item -ItemType SymbolicLink -Path "$env:USERPROFILE\.vscode\extensions\axiom-lang-0.1.0" -Target "$PWD\editors\vscode-axiom"
```

### Option 3: Package as a `.vsix` with `vsce`

```bash
cd editors/vscode-axiom
npx @vscode/vsce package
code --install-extension axiom-lang-0.1.0.vsix
```

## CLI Verification Workflow

Run Axiom's toolchain directly from VS Code's integrated terminal:

```powershell
# Type-check and list unresolved synthesis holes
axiom check path/to/file.ax

# Full formal verification with strict SMT proof check and contract strength analysis
axiom verify path/to/file.ax --strict --check-contract-strength --fail-on-weak

# Machine-readable JSON output for agents or CI scripts
axiom verify path/to/file.ax --json --strict
```

> **Tip**: `--fail-on-weak` causes `axiom verify` to exit non-zero when mutation-based falsification flags a `WeakContract`. If you are on an older CLI build that does not include `--fail-on-weak`, omit that flag and run `axiom verify path/to/file.ax --strict --check-contract-strength`.

You can also wire `axiom verify` into `.vscode/tasks.json` as a build task so `Ctrl+Shift+B` verifies the active file:

```json
{
  "version": "2.0.0",
  "tasks": [
    {
      "label": "Axiom: Verify current file",
      "type": "shell",
      "command": "axiom verify \"${file}\" --strict --check-contract-strength",
      "group": { "kind": "build", "isDefault": true },
      "problemMatcher": []
    }
  ]
}
```

## Roadmap

- Language Server Protocol (LSP) server powered by `axiom-diagnostics` (inline parse, type, effect, and SMT counterexample diagnostics)
- Go-to-definition and hover info for types, contracts, and ghost functions
- Code actions for extracting or filling `?hole` expressions

## Related Documentation

- [Axiom Overview (English)](../../README.en.md)
- [Language Specification Draft](../../docs/SPECIFICATION.md)
