# tessera-telemetry

Native, zero-overhead-when-off flight recorder and diagnostic analyzers for
Tessera ([ADR-0329](../../docs/adr/0329-native-flight-recorder-and-intent-first-diagnostics.md)).

Hot-path probes gate behind `is_enabled`, which compiles to a single relaxed
atomic bitmask test. When no capture lease is active, the recorder holds no
ring-buffer allocation and performs no clock reads, locks, or I/O.

## Modules

- `event` — typed `FlightEvent`, `EventKind`, and `FramePathCode` records
- `fence` — Linux sync_file signal-time queries for opt-in acquire and scanout traces
- `facets` — `Facet` bitmasks and `DiagnosticProfile` presets
- `recorder` — lease lifecycle (`start_lease`, `stop_lease`, `snapshot_lease`) and ring buffer
- `analyze` — `diagnose_snapshot` analyzer returning `DiagnosisReport` findings

## Related Documentation

- [Observability](../../docs/dev/internals/observability.md)
- [ADR-0329: Native Flight Recorder](../../docs/adr/0329-native-flight-recorder-and-intent-first-diagnostics.md)
