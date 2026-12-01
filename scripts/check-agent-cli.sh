#!/usr/bin/env bash
# Checks that an arrumo-workspaces build answers agents: the CLI on a new database, then an MCP
# session that lists its workspaces. Usage: scripts/check-agent-cli.sh <arrumo-workspaces>
set -euo pipefail
cli=$1
database="$(mktemp -d)/workspaces.sqlite"
"$cli" "$database" create "Agent check" > /dev/null
"$cli" "$database" list | grep -q '"Agent check"'
answer=$(printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"check","version":"1"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_workspaces","arguments":{}}}' \
  | "$cli" "$database" mcp | tail -n 1)
grep -q 'Agent check' <<< "$answer" || { echo "MCP list_workspaces did not answer: $answer" >&2; exit 1; }
echo "$cli answers the CLI and MCP"
