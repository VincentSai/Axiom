"use strict";

const assert = require("assert");
const fs = require("fs");
const Module = require("module");
const path = require("path");
const { pathToFileURL } = require("url");

function resolveAxiomBinary() {
  if (process.argv[2]) {
    const explicit = path.resolve(process.argv[2]);
    if (!fs.existsSync(explicit)) {
      throw new Error(`Specified axiom binary does not exist: ${explicit}`);
    }
    return explicit;
  }

  const exeName = process.platform === "win32" ? "axiom.exe" : "axiom";
  const candidates = [
    path.resolve(__dirname, `../../target/debug/${exeName}`),
    path.resolve(__dirname, `../../target/release/${exeName}`),
  ];

  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }

  throw new Error(
    `Could not locate axiom binary. Checked:\n${candidates.map((c) => `  - ${c}`).join("\n")}\n` +
      `Build with 'cargo build -p axiom-cli' or pass the binary path as argv[2].`
  );
}

function createMockVsCode(axiomBin) {
  const registered = {
    hover: null,
    formatting: null,
    definition: null,
    completion: null,
    completionTriggers: [],
    documentSymbol: null,
  };
  const listeners = {
    didOpen: null,
    didChange: null,
    didSave: null,
    didClose: null,
    didChangeConfig: null,
  };
  const commands = new Map();
  const diagnostics = new Map();
  const logs = [];
  const warnings = [];
  const textDocuments = [];

  class Uri {
    constructor(raw) {
      this._raw = raw;
    }
    toString() {
      return this._raw;
    }
    static parse(value) {
      return new Uri(String(value));
    }
    static file(filePath) {
      return new Uri(pathToFileURL(path.resolve(filePath)).href);
    }
  }

  class Position {
    constructor(line, character) {
      this.line = line;
      this.character = character;
    }
  }

  class Range {
    constructor(startLine, startChar, endLine, endChar) {
      this.start = new Position(startLine, startChar);
      this.end = new Position(endLine, endChar);
    }
  }

  class Location {
    constructor(uri, range) {
      this.uri = uri;
      this.range = range;
    }
  }

  class MarkdownString {
    constructor(value) {
      this.value = value;
    }
  }

  class Hover {
    constructor(contents, range) {
      this.contents = contents;
      this.range = range;
    }
  }

  class TextEdit {
    constructor(range, newText) {
      this.range = range;
      this.newText = newText;
    }
    static replace(range, newText) {
      return new TextEdit(range, newText);
    }
  }

  class CompletionItem {
    constructor(label, kind) {
      this.label = label;
      this.kind = kind;
    }
  }

  const CompletionItemKind = {
    Text: 0,
    Method: 1,
    Function: 2,
    Constructor: 3,
    Field: 4,
    Variable: 5,
    Class: 6,
    Interface: 7,
    Module: 8,
    Property: 9,
    Unit: 10,
    Value: 11,
    Enum: 12,
    Keyword: 13,
    Snippet: 14,
    Color: 15,
    File: 16,
    Reference: 17,
    Folder: 18,
    EnumMember: 19,
    Constant: 20,
    Struct: 21,
    Event: 22,
    Operator: 23,
    TypeParameter: 24,
  };

  class DocumentSymbol {
    constructor(name, detail, kind, range, selectionRange) {
      this.name = name;
      this.detail = detail;
      this.kind = kind;
      this.range = range;
      this.selectionRange = selectionRange;
      this.children = [];
    }
  }

  const SymbolKind = {
    File: 0,
    Module: 1,
    Namespace: 2,
    Package: 3,
    Class: 4,
    Method: 5,
    Property: 6,
    Field: 7,
    Constructor: 8,
    Enum: 9,
    Interface: 10,
    Function: 11,
    Variable: 12,
    Constant: 13,
    String: 14,
    Number: 15,
    Boolean: 16,
    Array: 17,
    Object: 18,
    Key: 19,
    Null: 20,
    EnumMember: 21,
    Struct: 22,
    Event: 23,
    Operator: 24,
    TypeParameter: 25,
  };

  class Diagnostic {
    constructor(range, message, severity) {
      this.range = range;
      this.message = message;
      this.severity = severity;
    }
  }

  const DiagnosticSeverity = {
    Error: 0,
    Warning: 1,
    Information: 2,
    Hint: 3,
  };

  const disposable = { dispose() {} };

  const vscode = {
    Uri,
    Position,
    Range,
    Location,
    MarkdownString,
    Hover,
    TextEdit,
    CompletionItem,
    CompletionItemKind,
    DocumentSymbol,
    SymbolKind,
    Diagnostic,
    DiagnosticSeverity,
    workspace: {
      workspaceFolders: [],
      textDocuments,
      getConfiguration(section) {
        return {
          get(key, defaultValue) {
            if (section === "axiom.lsp" && key === "enabled") {
              return true;
            }
            if (section === "axiom.lsp" && key === "path") {
              return axiomBin;
            }
            return defaultValue;
          },
        };
      },
      onDidOpenTextDocument(fn) {
        listeners.didOpen = fn;
        return disposable;
      },
      onDidChangeTextDocument(fn) {
        listeners.didChange = fn;
        return disposable;
      },
      onDidSaveTextDocument(fn) {
        listeners.didSave = fn;
        return disposable;
      },
      onDidCloseTextDocument(fn) {
        listeners.didClose = fn;
        return disposable;
      },
      onDidChangeConfiguration(fn) {
        listeners.didChangeConfig = fn;
        return disposable;
      },
    },
    window: {
      createOutputChannel() {
        return {
          appendLine(msg) {
            logs.push(msg);
          },
          dispose() {},
        };
      },
      showWarningMessage(msg) {
        warnings.push(msg);
      },
    },
    commands: {
      registerCommand(name, fn) {
        commands.set(name, fn);
        return disposable;
      },
    },
    languages: {
      createDiagnosticCollection() {
        return {
          set(uri, diags) {
            diagnostics.set(uri.toString(), diags);
          },
          delete(uri) {
            diagnostics.delete(uri.toString());
          },
          clear() {
            diagnostics.clear();
          },
          dispose() {},
        };
      },
      registerHoverProvider(selector, provider) {
        assert.strictEqual(selector, "axiom");
        registered.hover = provider;
        return disposable;
      },
      registerDocumentFormattingEditProvider(selector, provider) {
        assert.strictEqual(selector, "axiom");
        registered.formatting = provider;
        return disposable;
      },
      registerDefinitionProvider(selector, provider) {
        assert.strictEqual(selector, "axiom");
        registered.definition = provider;
        return disposable;
      },
      registerCompletionItemProvider(selector, provider, ...triggerChars) {
        assert.strictEqual(selector, "axiom");
        registered.completion = provider;
        registered.completionTriggers = triggerChars;
        return disposable;
      },
      registerDocumentSymbolProvider(selector, provider) {
        assert.strictEqual(selector, "axiom");
        registered.documentSymbol = provider;
        return disposable;
      },
    },
  };

  return { vscode, registered, listeners, diagnostics, logs, warnings, textDocuments };
}

function findPosition(source, needle, offset = 0) {
  const lines = source.split(/\r?\n/);
  for (let line = 0; line < lines.length; line += 1) {
    const col = lines[line].indexOf(needle);
    if (col !== -1) {
      return { line, character: col + offset };
    }
  }
  throw new Error(`Could not find '${needle}' in source document`);
}

function waitFor(predicate, timeoutMs, label) {
  return new Promise((resolve, reject) => {
    const start = Date.now();
    const tick = () => {
      if (predicate()) {
        resolve();
        return;
      }
      if (Date.now() - start > timeoutMs) {
        reject(new Error(`Timed out waiting for ${label}`));
        return;
      }
      setTimeout(tick, 20);
    };
    tick();
  });
}

async function main() {
  const axiomBin = resolveAxiomBinary();
  const mock = createMockVsCode(axiomBin);
  const { vscode, registered, listeners, diagnostics, logs, warnings, textDocuments } = mock;

  const originalLoad = Module._load;
  Module._load = function patchedLoad(request, parent, isMain) {
    if (request === "vscode") {
      return vscode;
    }
    return originalLoad.apply(this, arguments);
  };

  let extension = null;
  try {
    extension = require("./extension");

    const escrowPath = path.resolve(__dirname, "../../examples/escrow_ledger.ax");
    const escrowSource = fs.readFileSync(escrowPath, "utf8");
    const escrowDoc = {
      uri: vscode.Uri.file(escrowPath),
      languageId: "axiom",
      version: 1,
      getText: () => escrowSource,
    };
    textDocuments.push(escrowDoc);

    const context = { subscriptions: [] };
    extension.activate(context);

    // 1. Assert all 5 providers are registered.
    assert(registered.hover, "Hover provider must be registered");
    assert(registered.formatting, "Formatting provider must be registered");
    assert(registered.definition, "Definition provider must be registered");
    assert(registered.completion, "Completion provider must be registered");
    assert(
      registered.completionTriggers.includes("."),
      `Completion provider must register '.' trigger, got: ${JSON.stringify(registered.completionTriggers)}`
    );
    assert(registered.documentSymbol, "DocumentSymbol provider must be registered");

    // 2. Wait for LSP initialize + initial didOpen diagnostics.
    await waitFor(
      () => diagnostics.has(escrowDoc.uri.toString()),
      10000,
      `publishDiagnostics for ${escrowPath}`
    );
    assert.strictEqual(
      warnings.length,
      0,
      `Unexpected warnings during activation: ${warnings.join("; ")}`
    );

    // 3. Hover provider on `deposit`.
    const depositPos = findPosition(escrowSource, "fn deposit(", 3);
    const hover = await registered.hover.provideHover(
      escrowDoc,
      new vscode.Position(depositPos.line, depositPos.character)
    );
    assert(hover instanceof vscode.Hover, "Expected vscode.Hover instance");
    assert(
      hover.contents instanceof vscode.MarkdownString && hover.contents.value.includes("deposit"),
      `Unexpected hover contents: ${JSON.stringify(hover.contents)}`
    );

    // 4. Formatting provider.
    const edits = await registered.formatting.provideDocumentFormattingEdits(escrowDoc);
    assert(Array.isArray(edits) && edits.length > 0, "Expected non-empty TextEdit[]");
    assert(edits[0] instanceof vscode.TextEdit, "Expected vscode.TextEdit instance");
    assert(
      edits[0].newText.includes("type Escrow") && edits[0].newText.includes("fn deposit"),
      "Formatted text missing expected declarations"
    );

    // 5. Definition provider on `Escrow` parameter type in `fn deposit(e: Escrow,`.
    const escrowTypeDecl = findPosition(escrowSource, "type Escrow = {");
    const escrowRef = findPosition(escrowSource, "fn deposit(e: Escrow,", 14);
    const definition = await registered.definition.provideDefinition(
      escrowDoc,
      new vscode.Position(escrowRef.line, escrowRef.character)
    );
    assert(definition instanceof vscode.Location, `Expected vscode.Location, got: ${definition}`);
    assert.strictEqual(definition.uri.toString(), escrowDoc.uri.toString());
    assert.strictEqual(definition.range.start.line, escrowTypeDecl.line);

    // 6. DocumentSymbol provider (hierarchical with children).
    const symbols = await registered.documentSymbol.provideDocumentSymbols(escrowDoc);
    assert(Array.isArray(symbols) && symbols.length > 0, "Expected non-empty DocumentSymbol[]");
    assert(
      symbols.every((s) => s instanceof vscode.DocumentSymbol),
      "Expected all entries to be vscode.DocumentSymbol instances"
    );
    const escrowSym = symbols.find((s) => s.name === "Escrow");
    assert(escrowSym, "Expected Escrow document symbol");
    assert.strictEqual(escrowSym.kind, vscode.SymbolKind.Struct);
    assert(
      escrowSym.children.some(
        (c) => c.name === "buyer_balance" && c.kind === vscode.SymbolKind.Field
      ),
      `Expected Escrow child field buyer_balance, got: ${JSON.stringify(escrowSym.children)}`
    );
    const statusSym = symbols.find((s) => s.name === "EscrowStatus");
    assert(statusSym, "Expected EscrowStatus document symbol");
    assert.strictEqual(statusSym.kind, vscode.SymbolKind.Enum);
    assert(
      statusSym.children.some(
        (c) => c.name === "Pending" && c.kind === vscode.SymbolKind.EnumMember
      ),
      `Expected EscrowStatus child Pending, got: ${JSON.stringify(statusSym.children)}`
    );
    const depositSym = symbols.find((s) => s.name === "deposit");
    assert(depositSym && depositSym.kind === vscode.SymbolKind.Function, "Expected deposit Function symbol");

    // 7. Completion provider (module-level items + dot-completion on Record param).
    const generalCompletions = await registered.completion.provideCompletionItems(
      escrowDoc,
      new vscode.Position(depositPos.line, depositPos.character)
    );
    assert(
      Array.isArray(generalCompletions) && generalCompletions.length > 0,
      "Expected non-empty CompletionItem[]"
    );
    assert(
      generalCompletions.every((c) => c instanceof vscode.CompletionItem),
      "Expected all completion items to be vscode.CompletionItem instances"
    );
    const depositComp = generalCompletions.find((c) => c.label === "deposit");
    assert(depositComp, "Expected completion item for deposit");
    assert.strictEqual(depositComp.kind, vscode.CompletionItemKind.Function);
    assert(depositComp.detail, "Expected detail on deposit completion item");

    const dotSource = [
      "type Account = { balance: Decimal }",
      "fn read_bal(acc: Account) -> Decimal {",
      "    acc.",
      "}",
    ].join("\n");
    const dotDoc = {
      uri: vscode.Uri.parse("file:///tmp/axiom_providers_dot.ax"),
      languageId: "axiom",
      version: 1,
      getText: () => dotSource,
    };
    assert(listeners.didOpen, "Expected onDidOpenTextDocument listener");
    listeners.didOpen(dotDoc);
    await waitFor(
      () => diagnostics.has(dotDoc.uri.toString()),
      5000,
      "publishDiagnostics for dot-completion doc"
    );
    const dotCompletions = await registered.completion.provideCompletionItems(
      dotDoc,
      new vscode.Position(2, 8)
    );
    const balanceComp = dotCompletions.find((c) => c.label === "balance");
    assert(
      balanceComp && balanceComp.kind === vscode.CompletionItemKind.Field,
      `Expected Field completion for balance, got: ${JSON.stringify(dotCompletions)}`
    );

    console.log(
      `EXTENSION_PROVIDERS_TEST_OK providers=5 hover=ok fmt_edits=${edits.length} def_line=${definition.range.start.line} symbols=${symbols.length} completions=${generalCompletions.length} dot_completion=ok`
    );
  } catch (err) {
    if (logs.length > 0) {
      console.error("Extension logs:\n" + logs.join("\n"));
    }
    throw err;
  } finally {
    if (extension) {
      await extension.deactivate();
    }
    Module._load = originalLoad;
  }
}

main().catch((err) => {
  console.error("EXTENSION_PROVIDERS_TEST_FAILED:", err);
  process.exit(1);
});
