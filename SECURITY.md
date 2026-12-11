# Security policy

## Supported versions

Only the latest release and `main` receive fixes.

## Reporting a vulnerability

Please **don't open a public issue**. Use GitHub's private reporting instead: go to **Security → Report a vulnerability** on this repository. Include the affected version, the steps to reproduce, and the impact you expect.

You'll get an acknowledgement within a week. Once a fix is released, the advisory will be published with credit, unless you'd rather stay anonymous.

## Scope

In scope:

- The Tsukiyo app (`src/`, `resources/`).
- The AppImage packaging (`packaging/`).
- How Tsukiyo configures and talks to the bundled backend. For example, it listens on loopback only unless you turn on remote access, and logs are redacted before export.

Out of scope, so please report these upstream:

- Bugs in [Suwayomi Server](https://github.com/Suwayomi/Suwayomi-Server).
- Bugs in third-party extensions or in source sites.
- Bugs in GTK, libadwaita or WebKitGTK.

Extensions run third-party code inside the backend. Only install extensions from repositories you trust.
