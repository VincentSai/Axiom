"use strict";

const assert = require("assert");
const path = require("path");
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
  assert.strictEqual(init.serverInfo.version, "1.1.0");
  assert.strictEqual(init.capabilities.hoverProvider, true);
  assert.strictEqual(init.capabilities.documentFormattingProvider, true);

  client.notify("initialized", {});

  const uri = "file:///tmp/smoke.ax";
  const source = [
    "// Leading comment for clamp_pos",
    "fn clamp_pos(x: Int) -> Int",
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
    position: { line: 1, character: 4 },
  });
  assert(hover && hover.contents && hover.contents.value, "expected hover contents");
  assert(
    hover.contents.value.includes("clamp_pos"),
    `unexpected hover value: ${hover.contents.value}`
  );

  const edits = await client.request("textDocument/formatting", {
    textDocument: { uri },
    options: { tabSize: 4, insertSpaces: true },
  });
  assert(Array.isArray(edits) && edits.length === 1, "expected 1 full-doc TextEdit");
  assert(
    edits[0].newText.includes("// Leading comment for clamp_pos"),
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

  await client.stop();
  console.log(
    `LSP_CLIENT_SMOKE_OK version=${init.serverInfo.version} diagnostics=${published[0].diagnostics.length} hover=ok fmt_has_if=true fmt_preserves_comments=true`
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
