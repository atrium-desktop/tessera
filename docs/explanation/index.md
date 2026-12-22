# Explanation

Conceptual background and design discussion for tessera. These pages explain
how the system works and why; they link to
[Architecture Decision Records](../adr/index.md) for specific decision
history.

## Pages

| Page | Purpose |
|------|---------|
| [Architecture](architecture.md) | Component boundaries and data flow |
| [Screen Capture and Streaming](screen-capture.md) | How recording and casting reach compositor frames, and why the standard capture protocols are not exposed |
| [Miracast Source](miracast-source.md) | Optional/frozen WFD protocol stack, P2P/RTSP, MPEG-TS/RTP/RTCP, video/audio paths, validation, and limits (ADR-0338) |
| [Vision and Scope](vision.md) | Product direction, principles, and non-goals |
| [Roadmap](roadmap.md) | The milestone sequence from nested bring-up to the agent phase |
| [The Agent Phase](agent-phase.md) | The M10 blueprint: where the compositor stops and how the AI ecosystem attaches |
| [Computer-use Roadmap](computer-use-roadmap.md) | Implementation stages and acceptance gates for simultaneous human and Agent use |
| [Comparative Survey](comparative-survey.md) | What tessera borrows from GNOME, KDE, sway, river, niri, macOS, and Xfce, and what it rejects |
