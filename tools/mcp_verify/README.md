# Read-only local Axiom verification over MCP

Use a trusted Python 3.12 environment, a built Axiom CLI and Z3. Install the
pinned SDK in that environment. The server and smoke client work offline
once the dependencies are available.

```sh
python -m pip install -r tools/mcp_verify/requirements.txt
python -I tools/mcp_verify/server.py --workspace examples/stdlib --axiom target/release/axiom --timeout 60
```

Configure the MCP host to run the second command over stdio, using absolute
paths. The operator may set `--solver` to a trusted local Z3 executable.
The client cannot change these settings. The only tool is `verify`.
For the workspace above, send `{"path":"demo.ax"}`. Additional keys, absolute
paths, parent traversal, non-files and links resolving outside the root are
rejected. Axiom's import loader additionally confines imports to the entry
file's directory tree. Use a local workspace with stable files and trusted
tool paths. This service does not isolate concurrent filesystem changes.

Inspect `structuredContent.ok` and `status`. A strict pass with uncontracted
functions uses `strict_pass_with_skips`. An empty module is incomplete.
`reports` contains the CLI diagnostics and `failed_obligations` lists
non-proved obligations. `solver` carries the available binary identity.
The server checks the digest using the CLI pin option. Verification failures
use CLI status names. Operational failures include `path_denied`, `timeout`,
`solver_unavailable` and `incomplete`. Treat cancellation, protocol errors
and missing responses as failure. The server makes no model requests, runs
no submitted commands and requests no writes to source, pool or receipts.

```sh
python tools/mcp_verify/smoke.py --axiom target/release/axiom
```

The official SDK client starts temporary servers and compares results with
strict CLI calls. It sends a cancellation notification and uses rustc to build
a temporary fixture that returns malformed proof reports. The link test needs
permission to create a symlink or
a Windows directory junction in a temporary directory.
