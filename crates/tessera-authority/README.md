# tessera-authority

`tessera-authority` contains the transport-neutral authority mechanisms used by
the Tessera compositor and IPC broker.

The `authority` module owns Actor capability vocabulary, authenticated live
bindings, identity profiles, bounded sessions, exact resource grants,
observation leases, resource scopes, and optimistic action validation.

The Wayland server projects observed windows from the desktop scene.
Applications own their widget trees. Bounded in-memory audit recording lives in
`tessera-audit` (ADR-0260).
This crate owns authorization, identity, leases, and resource grants. It does not
parse IPC, access Wayland objects, render chrome, run agents, or dispatch input.
