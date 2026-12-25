"use strict";

const vscode = require("vscode");
const { AxiomLspClient } = require("./lsp_client");

/** @type {AxiomLspClient | null} */
let client = null;
/** @type {boolean} */
let serverReady = false;
/** @type {boolean} */
let missingBinaryNotified = false;
/** @type {vscode.DiagnosticCollection | null} */
let diagnosticsCollection = null;
/** @type {vscode.OutputChannel | null} */
let outputChannel = null;

function mapSeverity(lspSeverity) {
  switch (lspSeverity) {
    case 1:
      return vscode.DiagnosticSeverity.Error;
    case 2:
      return vscode.DiagnosticSeverity.Warning;
    case 3:
      return vscode.DiagnosticSeverity.Information;
    case 4:
      return vscode.DiagnosticSeverity.Hint;
    default:
      return vscode.DiagnosticSeverity.Error;
  }
}

function toVsCodeRange(range) {
  if (!range || !range.start || !range.end) {
    return new vscode.Range(0, 0, 0, 1);
  }
  return new vscode.Range(
    range.start.line || 0,
    range.start.character || 0,
    range.end.line || 0,
    range.end.character || 0
  );
}

function handlePublishDiagnostics(params) {
  if (!diagnosticsCollection || !params || !params.uri) {
    return;
  }
  const uri = vscode.Uri.parse(params.uri);
  const items = Array.isArray(params.diagnostics) ? params.diagnostics : [];
  const converted = items.map((d) => {
    const diag = new vscode.Diagnostic(
      toVsCodeRange(d.range),
      d.message || "Axiom diagnostic",
      mapSeverity(d.severity)
    );
    diag.source = d.source || "axiom";
    if (d.code !== undefined) {
      diag.code = String(d.code);
    }
    return diag;
  });
  diagnosticsCollection.set(uri, converted);
}

function log(message) {
  if (outputChannel) {
    outputChannel.appendLine(`[axiom-lsp] ${message}`);
  }
}

function sendDidOpen(doc) {
  if (!client || !serverReady || doc.languageId !== "axiom") {
    return;
  }
  client.notify("textDocument/didOpen", {
    textDocument: {
      uri: doc.uri.toString(),
      languageId: "axiom",
      version: doc.version,
      text: doc.getText(),
    },
  });
}

async function stopClient() {
  serverReady = false;
  if (client) {
    const active = client;
    client = null;
    await active.stop();
  }
}

async function startClient(context) {
  await stopClient();
  const config = vscode.workspace.getConfiguration("axiom.lsp");
  const enabled = config.get("enabled", true);
  if (!enabled) {
    log("Disabled via axiom.lsp.enabled = false.");
    if (diagnosticsCollection) {
      diagnosticsCollection.clear();
    }
    return;
  }

  const binaryPath = (config.get("path", "axiom") || "axiom").trim();
  const instance = new AxiomLspClient(binaryPath, ["lsp"], {
    onNotification: (method, params) => {
      if (method === "textDocument/publishDiagnostics") {
        handlePublishDiagnostics(params);
      }
    },
    onError: (err) => {
      serverReady = false;
      if (err && err.code === "ENOENT") {
        log(`Executable '${binaryPath}' not found. Install axiom or set axiom.lsp.path.`);
        if (!missingBinaryNotified) {
          missingBinaryNotified = true;
          vscode.window.showWarningMessage(
            `Axiom LSP could not find '${binaryPath}'. Syntax highlighting and snippets remain active. Set "axiom.lsp.path" to your axiom binary and run "Axiom: Restart Language Server".`
          );
        }
      } else {
        log(`Error: ${err ? err.message : String(err)}`);
      }
    },
    onExit: (code, signal) => {
      if (client === instance) {
        serverReady = false;
        client = null;
      }
      log(`Server exited (code=${code}, signal=${signal}).`);
    },
  });

  client = instance;
  try {
    instance.start();
    const rootFolder =
      vscode.workspace.workspaceFolders && vscode.workspace.workspaceFolders[0];
    const initResult = await instance.request("initialize", {
      processId: process.pid,
      rootUri: rootFolder ? rootFolder.uri.toString() : null,
      capabilities: {},
    });
    if (client !== instance) {
      return;
    }
    instance.notify("initialized", {});
    serverReady = true;
    missingBinaryNotified = false;
    const version =
      initResult && initResult.serverInfo && initResult.serverInfo.version
        ? initResult.serverInfo.version
        : "unknown";
    log(`Connected to axiom-lsp v${version} (${binaryPath}).`);

    for (const doc of vscode.workspace.textDocuments) {
      sendDidOpen(doc);
    }
  } catch (err) {
    if (client === instance) {
      client = null;
      serverReady = false;
    }
    if (err && err.code !== "ENOENT") {
      log(`Failed to initialize: ${err.message}`);
    }
  }
}

function activate(context) {
  outputChannel = vscode.window.createOutputChannel("Axiom");
  diagnosticsCollection = vscode.languages.createDiagnosticCollection("axiom");
  context.subscriptions.push(outputChannel, diagnosticsCollection);

  context.subscriptions.push(
    vscode.commands.registerCommand("axiom.restartLsp", async () => {
      missingBinaryNotified = false;
      await startClient(context);
    })
  );

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument((doc) => sendDidOpen(doc)),
    vscode.workspace.onDidChangeTextDocument((event) => {
      if (!client || !serverReady || event.document.languageId !== "axiom") {
        return;
      }
      client.notify("textDocument/didChange", {
        textDocument: {
          uri: event.document.uri.toString(),
          version: event.document.version,
        },
        contentChanges: [{ text: event.document.getText() }],
      });
    }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (!client || !serverReady || doc.languageId !== "axiom") {
        return;
      }
      client.notify("textDocument/didSave", {
        textDocument: { uri: doc.uri.toString() },
        text: doc.getText(),
      });
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId !== "axiom") {
        return;
      }
      diagnosticsCollection.delete(doc.uri);
      if (client && serverReady) {
        client.notify("textDocument/didClose", {
          textDocument: { uri: doc.uri.toString() },
        });
      }
    }),
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (event.affectsConfiguration("axiom.lsp")) {
        missingBinaryNotified = false;
        void startClient(context);
      }
    })
  );

  context.subscriptions.push(
    vscode.languages.registerHoverProvider("axiom", {
      async provideHover(document, position) {
        if (!client || !serverReady) {
          return null;
        }
        try {
          const result = await client.request("textDocument/hover", {
            textDocument: { uri: document.uri.toString() },
            position: { line: position.line, character: position.character },
          });
          if (!result || !result.contents) {
            return null;
          }
          const value =
            typeof result.contents === "string"
              ? result.contents
              : result.contents.value || "";
          if (!value) {
            return null;
          }
          return new vscode.Hover(new vscode.MarkdownString(value));
        } catch (err) {
          log(`Hover failed: ${err.message}`);
          return null;
        }
      },
    }),
    vscode.languages.registerDocumentFormattingEditProvider("axiom", {
      async provideDocumentFormattingEdits(document) {
        if (!client || !serverReady) {
          return [];
        }
        try {
          const edits = await client.request("textDocument/formatting", {
            textDocument: { uri: document.uri.toString() },
            options: { tabSize: 4, insertSpaces: true },
          });
          if (!Array.isArray(edits)) {
            return [];
          }
          return edits.map((edit) =>
            vscode.TextEdit.replace(toVsCodeRange(edit.range), edit.newText)
          );
        } catch (err) {
          log(`Formatting failed: ${err.message}`);
          return [];
        }
      },
    })
  );

  void startClient(context);
}

function deactivate() {
  return stopClient();
}

module.exports = { activate, deactivate };
