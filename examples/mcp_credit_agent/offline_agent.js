// A small deterministic synthesizer over the public HoleTask. No model calls.
function propose(task) {
    const clauses = task.contracts.ensures;
    if (task.local_bindings?.length && task.return_type === "Quote") {
        const local = task.local_bindings[0].name;
        const rate = task.ghost_helpers.find(h => clauses.some(c => c.includes(h.name + "(")));
        const denominator = clauses.find(c => c.includes(rate.name)).match(/\/ (\d+)$/)[1];
        return local + " * (" + rate.body + ") / " + denominator;
    }
    if (task.return_type === "Int" && task.doc_comment?.includes(" bps")) {
        const [amount, tier] = task.parameters;
        const arms = Array.from(task.doc_comment.matchAll(/- (\w+): (\d+) bps/g),
            ([, label, rate]) => tier.type + "." + label + " => mul_div_floor(" +
                amount.name + ", " + rate + ", 10000)");
        return "match " + tier.name + " { " + arms.join(", ") + " }";
    }
    if (task.return_type.startsWith("Result<")) return transitions(task, clauses);
    if (task.return_type.startsWith("Option<")) return reservation(task, clauses);
    const delta = clauses.map(c => c.match(/^(.+) => result - (\w+) == (\w+)$/)).find(Boolean);
    const limit = clauses.map(c => c.match(/^.+ => result == (\w+)$/)).find(Boolean);
    if (!delta || !limit) throw new Error("unsupported contract");
    return "if " + delta[1] + " { " + delta[2] + " + " + delta[3] + " } else { " + limit[1] + " }";
}

// Turn each implication into a guard and construct the record from its field equations.
function transitions(task, clauses) {
    const record = task.parameters[0].type;
    const branches = [];
    for (const clause of clauses) {
        const [guard, result] = clause.split(" => ", 2);
        if (guard.startsWith("result ")) continue;
        if (result.startsWith("result == Err(")) {
            branches.push([guard, result.slice("result == ".length)]);
        } else {
            const assignments = clause.match(/Ok\(next\) => (.*?), Err/)[1].split(" && ");
            const fields = assignments.map(eq => eq.replace(/^next\.(\w+) == /, "$1: "));
            branches.push([guard, "Ok(" + record + " { " + fields.join(", ") + " })"]);
        }
    }
    let body = branches.pop()[1];
    for (const [guard, value] of branches.reverse()) {
        body = "if " + guard + " { " + value + " } else { " + body + " }";
    }
    return body;
}

function reservation(task, clauses) {
    const [account, amount] = task.parameters;
    const total = task.ghost_helpers[0];
    const [available, locked] = total.body.split(" + ");
    const guard = clauses.find(c => c.endsWith("result is None")).split(" => ")[0]
        .replace(total.name + "(" + account.name + ")", "(" + total.body + ")");
    // Conserve the total by moving the requested amount between the two fields.
    return "if " + guard + " { None } else { Some(" + account.type + " { ..." + account.name +
        ", " + available.split(".")[1] + ": " + available + " - " + amount.name +
        ", " + locked.split(".")[1] + ": " + locked + " + " + amount.name + " }) }";
}

function step({task, rounds}) {
    if (!task) return {tool: "extract_holes"};
    return {tool: "check_candidate", expr: propose(task, rounds)};
}
