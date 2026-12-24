# tessera Documentation

tessera is a Wayland compositor for Linux, written in Rust on
[gfx](https://github.com/ming2k/optics/tree/main/libs/gfx) and
[optics-ui](https://github.com/ming2k/optics/tree/main/libs/ui). Start with the
[README](../README.md) for the project pitch and the shortest run path.

## Sections

| Section | Purpose |
|---------|---------|
| [Tutorials](tutorials/01-getting-started.md) | Learning-oriented step-by-step walkthroughs |
| [How-to guides](how-to/index.md) | Task-oriented instructions for daily use |
| [Explanation](explanation/index.md) | Architecture and conceptual background |
| [Reference](reference/index.md) | Configuration, schemas, runtime contracts, and option tables |
| [Architecture Decision Records](adr/index.md) | Durable technical decisions |
| [Contributor docs](dev/index.md) | Setup, layout, maintenance, and engineering standards |

## Orientation

- First-time walkthrough: read [Getting Started Tutorial](tutorials/01-getting-started.md).
- Building a source checkout and starting a session as a user: read
  [How to Build and Run Tessera](how-to/build-and-run.md).
- New to the project: read [Architecture](explanation/architecture.md), then
  [Vision and Scope](explanation/vision.md).
- Looking for where tessera is headed: read [Roadmap](explanation/roadmap.md).
- Looking for how tessera compares to GNOME, KDE, sway, river, niri, macOS, and
  Xfce: read [Comparative Survey](explanation/comparative-survey.md).
- Looking for a config key or option: read the
  [Configuration Reference](reference/config.md).
- Looking for global keyboard, pointer, quit, or VT controls: read
  [System Shortcuts](reference/keyboard-shortcuts.md).
- Looking up compositor versus direct scanout behavior, KMS plane roles, or
  rejection diagnostics: read the
  [Rendering and KMS Plane Reference](reference/rendering.md).
- Looking for Settings pages and backend availability: read the
  [Settings Reference](reference/settings.md).
- Starting applications or using app-level window actions: read
  [How to Use the Dock and Pivot](how-to/dock-and-launcher.md).
- Managing a borderless window: read
  [How to Manage Borderless Windows](how-to/window-management.md).
- Installing the lock client and validating PAM safely: read
  [How to Install and Verify the Lock Screen](how-to/lock-screen.md).
- Isolating agent input and applications: read
  [How to Use Agent Workspaces](how-to/ai-workspaces.md).
- Connecting an MCP agent to scoped desktop and Interaction Domain tools:
  read [How to Connect an MCP Agent to Tessera](how-to/agent.md).
- Booting from a TTY and smoke-testing real hardware: read
  [How to Run tessera on Bare Metal (DRM/KMS)](how-to/bare-metal-drm.md).
- Enabling portal-aware and Flatpak apps through the independently installed
  backend: read
  [How to Install and Verify the Portal Backend](how-to/portals.md).
- Setting up a build: read [Setup](dev/guides/setup.md).
- Running and checking changes from a source checkout: read
  [Local Verification](dev/guides/local-verification.md).
- Iterating on compositor code inside an existing Wayland session: read
  [Nested Backend Development](dev/guides/nested-backend.md).
- Looking for why a choice was made: scan the [ADR index](adr/index.md).
- Working on optional Miracast/WFD ([ADR-0338](adr/0338-optional-miracast-module.md)): read the
  [Miracast source architecture](explanation/miracast-source.md), then the
  [operational runbook and diagnostic playbook](dev/guides/runbooks/miracast.md).
