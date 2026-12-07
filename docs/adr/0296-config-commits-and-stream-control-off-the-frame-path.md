---
id: ADR-0296
title: "Asynchronous Configuration and Bounded Stream Control"
status: accepted
date: 2026-12-07
scope: runtime/configuration, capture, streaming
superseded_by: null
negative_knowledge: true
---

# 0296. Asynchronous Configuration and Bounded Stream Control

- Status: Accepted
- Date: 2026-12-07
- Amends: [ADR-0294](0294-compositor-authority-and-restartable-desktop-shell.md)

## Configuration ownership

One session worker owns configuration probing, reads, parsing, file
validation, and serialized atomic writes. It sends the compositor a
validated copy of the exact document installed by an edit, with its file
identity recorded for change detection. The main loop polls the completion
and owns revision checks, application to live state, publication, and
receipt delivery. It keeps serving clients while the worker is busy.

A write validates the complete document before replacing the previous file.
The file and its containing directory are synchronized before a durable
success receipt. A directory-sync failure after rename leaves the new
snapshot visible. The runtime publishes that snapshot and reports uncertain
durability. A failed write before rename keeps the previous live and
persistent state. Configured wallpaper files are checked on the worker.

Display preview preparation validates a candidate without writing it.
The compositor installs the candidate in memory and holds the previous
snapshot for rollback. The deadline, lock, or target removal can restore the
previous display policy without waiting for the filesystem. Confirmation
writes the selected display edit against the tracked file identity. An
external edit supersedes the preview. Other persistent settings edits are
refused while a display preview is active so they cannot silently confirm
or replace it.

## Stream and capture ingress

Stream, virtual output, capture, and Actor observation/action requests have
bounded queues and per-iteration work limits. Actor requests recheck that
the queued connection and session are still authorized at execution. Receipt-bearing stream mutations use
the same admission deadline as other compositor mutations. A capture
whose scheduling deadline has elapsed is refused before it takes the
capture worker's reservation.

Stream stop, slot release and disconnect share the mutation FIFO to preserve
the ordering between resource creation and cleanup. IPC reader and writer
threads apply backpressure when that FIFO is full. The compositor polls a
finite batch, including while the VT is inactive, so teardown can progress
without delivering any frames from the inactive session.

## Verification

Configuration tests cover a held worker completion, the authoritative
written snapshot, external replacement, and preview conflict. Mailbox tests
fill the queue and verify that a reliable cleanup event is retained in FIFO
order. Native DRM validation remains necessary for the actual output
transition and frame timing.
