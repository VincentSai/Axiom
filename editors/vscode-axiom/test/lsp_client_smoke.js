"use strict";

const assert = require("assert");
const fs = require("fs");
const path = require("path");
const { pathToFileURL } = require("url");
const { AxiomLspClient } = require("../lsp_client");

async function main() {
  const axiomBin =
    process.argv[2] ||
    path.resolve(__dirname, "../../../target/release/axiom.exe");

  const published = [];
  const client = new AxiomLspClient(axiomBin, ["lsp"], {
    onNotification: (method, params) => {
      if (method === "textDocument/publishDiagnostics") {
        published.push(params);
      }
    },
    onError: (err) => {
      throw err;
    },
  });

  client.start();

  const init = await client.request("initialize", {
    processId: process.pid,
    rootUri: null,
    capabilities: {},
  });
  assert.strictEqual(init.serverInfo.name, "axiom-lsp");
  assert.strictEqual(init.serverInfo.version, require("../package.json").version);
  assert.strictEqual(init.capabilities.hoverProvider, true);
  assert.strictEqual(init.capabilities.documentFormattingProvider, true);
  assert.strictEqual(init.capabilities.definitionProvider, true);
  assert.strictEqual(init.capabilities.documentSymbolProvider, true);
  assert(
    init.capabilities.completionProvider &&
      Array.isArray(init.capabilities.completionProvider.triggerCharacters) &&
      init.capabilities.completionProvider.triggerCharacters.includes("."),
    `unexpected completionProvider: ${JSON.stringify(init.capabilities.completionProvider)}`
  );

  client.notify("initialized", {});

  const uri = "file:///tmp/smoke.ax";
  const source = [
    "// Leading comment for Account and clamp_pos",
    "type Account = { balance: Decimal }",
    "fn clamp_pos(acc: Account, x: Int) -> Int",
    "    ensures { result >= 0 }",
    "{",
    "    if x < 0 { 0 } else { x } // inline branch comment",
    "}",
  ].join("\n");

  client.notify("textDocument/didOpen", {
    textDocument: {
      uri,
      languageId: "axiom",
      version: 1,
      text: source,
    },
  });

  // Wait for publishDiagnostics notification
  await waitFor(() => published.length >= 1, 5000, "publishDiagnostics");
  assert.strictEqual(published[0].uri, uri);
  assert.strictEqual(published[0].diagnostics.length, 0);

  const hover = await client.request("textDocument/hover", {
    textDocument: { uri },
    position: { line: 2, character: 4 },
  });
  assert(hover && hover.contents && hover.contents.value, "expected hover contents");
  assert(
    hover.contents.value.includes("clamp_pos"),
    `unexpected hover value: ${hover.contents.value}`
  );

  const def = await client.request("textDocument/definition", {
    textDocument: { uri },
    position: { line: 2, character: 20 }, // `Account`
  });
  assert(def && def.uri === uri, `expected definition location, got: ${JSON.stringify(def)}`);
  assert.strictEqual(def.range.start.line, 1);

  const symbols = await client.request("textDocument/documentSymbol", {
    textDocument: { uri },
  });
  assert(Array.isArray(symbols) && symbols.length === 2, `expected 2 symbols, got: ${JSON.stringify(symbols)}`);
  const symNames = symbols.map((s) => s.name);
  assert(symNames.includes("Account") && symNames.includes("clamp_pos"));

  // Dot-completion for record field on `acc.`
  const dotUri = "file:///tmp/smoke_dot.ax";
  const dotSource = [
    "type Account = { balance: Decimal }",
    "fn read_bal(acc: Account) -> Decimal {",
    "    acc.",
    "}",
  ].join("\n");
  client.notify("textDocument/didOpen", {
    textDocument: {
      uri: dotUri,
      languageId: "axiom",
      version: 1,
      text: dotSource,
    },
  });
  await waitFor(() => published.some((p) => p.uri === dotUri), 5000, "dot publishDiagnostics");
  const completions = await client.request("textDocument/completion", {
    textDocument: { uri: dotUri },
    position: { line: 2, character: 8 },
  });
  assert(
    Array.isArray(completions) && completions.some((c) => c.label === "balance"),
    `expected field completion for balance, got: ${JSON.stringify(completions)}`
  );

  // Live AX003 effect violation on didOpen (no Z3 wait)
  const effUri = "file:///tmp/smoke_effect.ax";
  const effSource = [
    "fn bad_io() -> () {",
    "    if true {",
    "        std::fs::remove_file(\"x\")",
    "    } else {",
    "        ()",
    "    }",
    "}",
  ].join("\n");
  client.notify("textDocument/didOpen", {
    textDocument: {
      uri: effUri,
      languageId: "axiom",
      version: 1,
      text: effSource,
    },
  });
  await waitFor(() => published.some((p) => p.uri === effUri), 5000, "effect publishDiagnostics");
  const effDiag = published.find((p) => p.uri === effUri);
  assert(
    effDiag.diagnostics.some((d) => d.code === "AX003"),
    `expected live AX003 diagnostic, got: ${JSON.stringify(effDiag)}`
  );

  // Async didSave Z3 verification must not block subsequent formatting/hover requests
  const saveUri = "file:///tmp/smoke_save.ax";
  const saveSource = [
    "fn broken_contract(x: Int) -> Int",
    "    requires { x > 0, x < 100 }",
    "    ensures { result > 1000 }",
    "{",
    "    x + 1",
    "}",
  ].join("\n");
  const countBeforeSave = published.filter((p) => p.uri === saveUri).length;
  client.notify("textDocument/didSave", {
    textDocument: { uri: saveUri },
    text: saveSource,
  });

  // Immediately issue formatting on `uri` while Z3 runs asynchronously for `saveUri`
  const edits = await client.request("textDocument/formatting", {
    textDocument: { uri },
    options: { tabSize: 4, insertSpaces: true },
  });
  assert(Array.isArray(edits) && edits.length === 1, "expected 1 full-doc TextEdit");
  assert(
    edits[0].newText.includes("// Leading comment for Account and clamp_pos"),
    `expected leading comment to be preserved, got: ${edits[0].newText}`
  );
  assert(
    edits[0].newText.includes("// inline branch comment"),
    `expected inline comment to be preserved, got: ${edits[0].newText}`
  );
  assert(
    edits[0].newText.includes("if x < 0"),
    `expected idiomatic if formatting, got: ${edits[0].newText}`
  );

  // Async didSave Z3 result arrives eventually
  await waitFor(
    () => published.filter((p) => p.uri === saveUri).length > countBeforeSave,
    10000,
    "async didSave publishDiagnostics"
  );
  const saveDiags = published.filter((p) => p.uri === saveUri);
  const lastSaveDiag = saveDiags[saveDiags.length - 1];
  assert(
    lastSaveDiag.diagnostics.some((d) => d.code === "AX005" || d.code === "AX008"),
    `expected AX005/AX008 from async didSave, got: ${JSON.stringify(lastSaveDiag)}`
  );

  // Multi-file import support: zero false diagnostics and cross-file Go-to-Definition
  const ledgerPath = path.resolve(
    __dirname,
    "../../../examples/multi_file_ledger/ledger.ax"
  );
  const ledgerUri = pathToFileURL(ledgerPath).href;
  const ledgerSource = fs.readFileSync(ledgerPath, "utf8");
  const ledgerLines = ledgerSource.split(/\r?\n/);
  const sameAccountLine = ledgerLines.findIndex((l) =>
    l.startsWith("fn same_account(")
  );
  assert(sameAccountLine >= 0, "expected fn same_account in ledger.ax");
  const accountChar = ledgerLines[sameAccountLine].indexOf("Account");
  assert(accountChar >= 0, "expected Account type reference in same_account");

  client.notify("textDocument/didOpen", {
    textDocument: {
      uri: ledgerUri,
      languageId: "axiom",
      version: 1,
      text: ledgerSource,
    },
  });
  await waitFor(
    () => published.some((p) => p.uri === ledgerUri),
    5000,
    "multi-file ledger publishDiagnostics"
  );
  const ledgerDiag = published.find((p) => p.uri === ledgerUri);
  assert.strictEqual(
    ledgerDiag.diagnostics.length,
    0,
    `expected zero diagnostics for multi-file ledger, got: ${JSON.stringify(ledgerDiag)}`
  );

  const ledgerDef = await client.request("textDocument/definition", {
    textDocument: { uri: ledgerUri },
    position: { line: sameAccountLine, character: accountChar },
  });
  assert(
    ledgerDef &&
      typeof ledgerDef.uri === "string" &&
      ledgerDef.uri.endsWith("types.ax"),
    `expected Account definition URI ending with types.ax, got: ${JSON.stringify(ledgerDef)}`
  );
  assert.strictEqual(ledgerDef.range.start.line, 2);

  await client.stop();
  console.log(
    `LSP_CLIENT_SMOKE_OK version=${init.serverInfo.version} diagnostics=${published[0].diagnostics.length} ax003=ok async_save=ok def=ok completion=ok symbols=ok hover=ok multifile=ok fmt_has_if=true fmt_preserves_comments=true`
  );
}

function waitFor(predicate, timeoutMs, label) {
  return new Promise((resolve, reject) => {
    const start = Date.now();
    const tick = () => {
      if (predicate()) return resolve();
      if (Date.now() - start > timeoutMs) {
        return reject(new Error(`Timed out waiting for ${label}`));
      }
      setTimeout(tick, 20);
    };
    tick();
  });
}

main().catch((err) => {
  console.error("LSP_CLIENT_SMOKE_FAILED:", err);
  process.exit(1);
});
