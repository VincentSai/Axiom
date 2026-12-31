"""Read-only discovery shared by the local Axiom MCP clients."""
from mcp import types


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
