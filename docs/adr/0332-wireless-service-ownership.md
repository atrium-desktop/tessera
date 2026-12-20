---
id: ADR-0332
title: "Kestrel and NetworkManager own wireless operations"
status: accepted
date: 2026-12-19
scope: [runtime/network, media/cast, config]
superseded_by: null
negative_knowledge: true
---

# 0332. Kestrel and NetworkManager own wireless operations

- Status: Accepted
- Date: 2026-12-19
- Amends: [ADR-0162](0162-wireless-network-subsystem-and-iwd-bridge.md), [ADR-0190](0190-wireless-backends-are-selected-and-capability-declared.md), [ADR-0191](0191-casting-p2p-belongs-to-the-system-wifi-authority.md), [ADR-0192](0192-first-party-miracast-caster.md), [ADR-0242](0242-networkmanager-owns-station-networking-behind-a-neutral-service.md)

## Context

The station service needs a single owner for credentials, profiles and
connections. A casting session needs a ready P2P device. These operations
have different readiness conditions. An additional direct radio client
duplicates negotiation and recovery policy and can contend for an adapter.
The caster also needs error types that work with either service.

## Decision

Retire the direct iwd clients from both services. Remove their configuration
and wire values, D-Bus calls, diagnostics and CLI options.

- Station auto selection tries Kestrel first. Only an unavailable service
  permits a NetworkManager attempt. An owned service that fails a query
  reports the error. Explicit selections never fall back.
- Casting opens the first ready P2P device in Kestrel, NetworkManager order.
  Successful Kestrel selection skips opening a second provider. A session
  stays with the provider it opened through teardown.
- The read-only probe reports each provider separately. One ready device
  suffices. Only two confirmed absences establish absence. A failed query
  without another ready device leaves capability unverified.
- Both paths check bus ownership before querying a service. The compositor
  consumes snapshots. Network profiles and P2P group ownership remain
  separate. Only preview and test code can request the mock service.
- Network protocol version 2 narrows the backend names in HelloAck and
  Status. The peers reject a different version before accepting a subscription.
  Cast errors belong to the radio port and preserve authorization failures.

## Consequences

Deploy the compositor and station service together. Configurations can use
`auto`, `kestrel` or `networkmanager`. Unsupported names fail validation.
An alias to auto would silently change the operator's choice. Keeping an
unused adapter behind a feature flag would retain an untested radio path.

Provider selection tests cover both orders of availability and refused
queries. Private-bus tests cover NetworkManager group activation and
release. The hardware acceptance checklist covers both production services.
