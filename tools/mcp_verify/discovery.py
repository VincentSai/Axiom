"""Read-only discovery shared by the local Axiom MCP clients."""
from mcp import types


_INPUTS = {
    "verify": {"path"},
    "solver_info": set(),
    "extract_holes": {"path"},
    "check_candidate": {"path", "hole", "expr"},
    "explain_failure": {"path", "hole", "expr"},
}


def check_inputs(tool):
    fields = _INPUTS.get(tool.name)
    if fields is None:
        return
    schema = tool.inputSchema
    properties = schema.get("properties")
    required = schema.get("required")
    if (schema.get("type") != "object" or schema.get("additionalProperties") is not False
            or not isinstance(properties, dict) or properties.keys() != fields
            or not isinstance(required, list) or not all(isinstance(name, str) for name in required)
            or len(required) != len(fields) or set(required) != fields
            or any(not isinstance(p, dict) or p.get("type") != "string" for p in properties.values())):
        raise ValueError("unexpected MCP tool input schema")


async def require_tools(client, *names):
    """Resolve each required name exactly once across all pages."""
    required = set(names)
    matched = {}
    cursors = set()
    page = await client.list_tools()
    while True:
        for tool in page.tools:
            if tool.name not in required:
                continue
            hints = tool.annotations
            if (tool.name in matched or not hints or hints.readOnlyHint is not True
                    or hints.destructiveHint is True):
                raise ValueError("ambiguous or writable MCP tool")
            check_inputs(tool)
            matched[tool.name] = tool
        cursor = page.nextCursor
        if cursor is None:
            break
        if not cursor or cursor in cursors:
            raise ValueError("invalid MCP discovery cursor")
        cursors.add(cursor)
        page = await client.list_tools(params=types.PaginatedRequestParams(cursor=cursor))
    if matched.keys() != required:
        raise ValueError("missing MCP tool")
    return matched
