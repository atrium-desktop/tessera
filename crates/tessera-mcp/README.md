# tessera-mcp

`tessera-mcp` is the Tessera platform's MCP bridge: the standard access point
for any agent operating the desktop. It exposes scoped desktop and Agent
Interaction Domain tools over stateless stdio MCP `2026-07-28` for tessera-agent and any
other current MCP client, owns one subject-bound Agent Interaction Domain per connector
instance, and depends only on the public Tessera model, catalog, IPC, and
rich client library (`tessera-ipc`) crates.
The compositor never links it and remains model-free.

```bash
cargo build --locked --release -p tessera-mcp
target/release/tessera-mcp print-config   # save this MCP client entry
export TESSERA_MCP_INSTANCE_ID='<ID from the saved entry>'
target/release/tessera-mcp check          # probe the compositor-granted scope
TESSERA_MCP_MODE=desktop target/release/tessera-mcp smoke          # live, reversible Interaction Domain smoke test
```

Choose the scope in the MCP client environment before pairing.

- `TESSERA_MCP_MODE=workspace` is the default and requires native IPC 41 or later. Use `apps_list`
  and `interaction_domain_launch_app` to run several sandboxed apps in a
  shared private workspace. Observe before launch and wait for
  `window_opened` using the saved view cursor.
- `TESSERA_MCP_MODE=window:42` limits handoff to the reviewed group of
  window 42. This profile omits app launch and desktop management.
- `TESSERA_MCP_MODE=desktop` adds desktop management. On native IPC 42,
  `desktop_control` requests a temporary handoff. Use `desktop_observe`,
  `desktop_capture` and `desktop_act` while active. Hardware input pauses
  control. Start and resume always require a fresh local confirmation.

The bridge is a protocol edge over the compositor's native capability
broker. It borrows capabilities through first-run pairing, persists an
instance-partitioned credential, and asks before sensitive operations. Computer use requires native IPC 40 or later. Ensure the
domain, preview a transfer and submit its reviewed revision and member set.
Observe or capture, save the lifetime string and action ID, and send the
single-use token to `interaction_domain_act`. Recover a lost reply with
`interaction_domain_lookup` and verify application outcomes separately. See the
[tessera-mcp Bridge Reference](../../docs/reference/tessera-mcp.md) for the full
command, environment, pairing, and tool contract.
