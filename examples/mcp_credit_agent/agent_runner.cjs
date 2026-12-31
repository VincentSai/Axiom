// The host starts this bridge under Node's permission model in an empty directory.
// Pass only serialized data across the VM boundary. No host objects or callbacks.
const vm = require("node:vm");
const lines = require("node:readline").createInterface({input: process.stdin});
let script;
lines.on("line", line => {
    if (!script) {
        script = new vm.Script('"use strict";\n' + JSON.parse(line) +
            '\nJSON.stringify(step(JSON.parse(request)))');
        return;
    }
    const globals = Object.create(null);
    globals.request = line;
    const answer = script.runInNewContext(globals, {
        timeout: 3000,
        contextCodeGeneration: {strings: false, wasm: false},
        microtaskMode: "afterEvaluate"
    });
    if (typeof answer !== "string" || answer.length > 100000) process.exit(2);
    process.stdout.write(answer + "\n");
});
