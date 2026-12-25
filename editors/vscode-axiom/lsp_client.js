"use strict";

const { spawn } = require("child_process");

/**
 * Minimal zero-dependency JSON-RPC 2.0 client over stdio with LSP Content-Length framing.
 */
class AxiomLspClient {
  /**
   * @param {string} command - Path or name of the `axiom` executable.
   * @param {string[]} [args] - CLI arguments (defaults to `["lsp"]`).
   * @param {{ onNotification?: (method: string, params: any) => void, onError?: (err: Error) => void, onExit?: (code: number | null, signal: string | null) => void }} [handlers]
   */
  constructor(command, args = ["lsp"], handlers = {}) {
    this.command = command;
    this.args = args;
    this.onNotification = handlers.onNotification || (() => {});
    this.onError = handlers.onError || (() => {});
    this.onExit = handlers.onExit || (() => {});

    this.process = null;
    this.buffer = Buffer.alloc(0);
    this.nextId = 1;
    this.pending = new Map();
    this.closed = false;
  }

  start() {
    if (this.process) {
      throw new Error("AxiomLspClient is already started.");
    }
    this.closed = false;
    this.buffer = Buffer.alloc(0);

    const child = spawn(this.command, this.args, {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    this.process = child;

    child.stdout.on("data", (chunk) => this._handleData(chunk));
    child.stderr.on("data", () => {
      // Drain stderr to avoid pipe backpressure blocking the server.
    });
    child.on("error", (err) => {
      this._rejectAllPending(err);
      this.onError(err);
    });
    child.on("exit", (code, signal) => {
      this.closed = true;
      this.process = null;
      this._rejectAllPending(
        new Error(`axiom lsp exited (code=${code}, signal=${signal})`)
      );
      this.onExit(code, signal);
    });
  }

  /**
   * Send a JSON-RPC request and wait for its result.
   * @param {string} method
   * @param {any} [params]
   * @param {number} [timeoutMs]
   * @returns {Promise<any>}
   */
  request(method, params, timeoutMs = 15000) {
    if (!this.process || this.closed) {
      return Promise.reject(new Error("axiom lsp is not running."));
    }
    const id = this.nextId++;
    const payload = { jsonrpc: "2.0", id, method };
    if (params !== undefined) {
      payload.params = params;
    }

    return new Promise((resolve, reject) => {
      let timer = null;
      if (timeoutMs > 0) {
        timer = setTimeout(() => {
          this.pending.delete(id);
          reject(new Error(`LSP request '${method}' timed out after ${timeoutMs}ms`));
        }, timeoutMs);
      }

      this.pending.set(id, {
        resolve: (value) => {
          if (timer) clearTimeout(timer);
          resolve(value);
        },
        reject: (err) => {
          if (timer) clearTimeout(timer);
          reject(err);
        },
      });

      this._writeMessage(payload);
    });
  }

  /**
   * Send a JSON-RPC notification (no response expected).
   * @param {string} method
   * @param {any} [params]
   */
  notify(method, params) {
    if (!this.process || this.closed) {
      return;
    }
    const payload = { jsonrpc: "2.0", method };
    if (params !== undefined) {
      payload.params = params;
    }
    this._writeMessage(payload);
  }

  /**
   * Gracefully shut down the LSP server (`shutdown` -> `exit`), forcing termination if needed.
   */
  async stop() {
    const child = this.process;
    if (!child || this.closed) {
      this.process = null;
      return;
    }
    this.closed = true;

    const exitPromise = new Promise((resolve) => {
      child.once("exit", () => resolve());
    });

    try {
      await Promise.race([
        this._sendShutdownRaw(child),
        new Promise((resolve) => setTimeout(resolve, 2000)),
      ]);
      this._writeToChild(child, { jsonrpc: "2.0", method: "exit" });
    } catch (_) {
      // Ignore write errors during shutdown.
    }

    await Promise.race([
      exitPromise,
      new Promise((resolve) => setTimeout(resolve, 2000)),
    ]);

    if (this.process) {
      try {
        this.process.kill();
      } catch (_) {
        // Already exited.
      }
      this.process = null;
    }
  }

  _sendShutdownRaw(child) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this._writeToChild(child, { jsonrpc: "2.0", id, method: "shutdown" });
    });
  }

  _writeMessage(payload) {
    if (this.process && this.process.stdin.writable) {
      this._writeToChild(this.process, payload);
    }
  }

  _writeToChild(child, payload) {
    const body = Buffer.from(JSON.stringify(payload), "utf8");
    const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, "ascii");
    child.stdin.write(Buffer.concat([header, body]));
  }

  _handleData(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);

    while (true) {
      const headerEnd = this.buffer.indexOf("\r\n\r\n");
      if (headerEnd === -1) {
        return;
      }

      const headerText = this.buffer.subarray(0, headerEnd).toString("ascii");
      const match = /Content-Length:\s*(\d+)/i.exec(headerText);
      if (!match) {
        // Malformed header frame; drop through delimiter to avoid infinite loop.
        this.buffer = this.buffer.subarray(headerEnd + 4);
        continue;
      }

      const contentLength = Number.parseInt(match[1], 10);
      const bodyStart = headerEnd + 4;
      if (this.buffer.length < bodyStart + contentLength) {
        return;
      }

      const bodyText = this.buffer
        .subarray(bodyStart, bodyStart + contentLength)
        .toString("utf8");
      this.buffer = this.buffer.subarray(bodyStart + contentLength);

      let message;
      try {
        message = JSON.parse(bodyText);
      } catch (err) {
        this.onError(new Error(`Invalid JSON from axiom lsp: ${err.message}`));
        continue;
      }

      this._dispatch(message);
    }
  }

  _dispatch(message) {
    if (
      Object.prototype.hasOwnProperty.call(message, "id") &&
      message.id !== null &&
      !Object.prototype.hasOwnProperty.call(message, "method")
    ) {
      const entry = this.pending.get(message.id);
      if (!entry) {
        return;
      }
      this.pending.delete(message.id);
      if (message.error) {
        entry.reject(
          new Error(
            `LSP error ${message.error.code}: ${message.error.message || "unknown"}`
          )
        );
      } else {
        entry.resolve(message.result);
      }
      return;
    }

    if (typeof message.method === "string") {
      this.onNotification(message.method, message.params);
    }
  }

  _rejectAllPending(err) {
    for (const [, entry] of this.pending) {
      entry.reject(err);
    }
    this.pending.clear();
  }
}

module.exports = { AxiomLspClient };
