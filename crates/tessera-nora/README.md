# tessera-nora

**Nora** is Tessera's first-party, out-of-process AI desktop steward
([ADR-0341](../../docs/adr/0341-nora-first-party-desktop-steward.md)).

Nora connects to the compositor over `tessera-ipc` using the Unified Desktop
Entry and Context Contract
([ADR-0340](../../docs/adr/0340-unified-desktop-entry-and-context-contract.md)).
The compositor never links `tessera-nora` (`[INV-NORA-01]`), and Nora never
dispatches `Disruptive` or `Sensitive` entries without explicit user
confirmation (`[INV-NORA-02]`).
