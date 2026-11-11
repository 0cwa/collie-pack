# Collie Pack PR draft

ChatGPT prepared this draft for review. It has not been posted.

## Proposed title

ChatGPT: establish Collie Pack's Tauri app and hosting direction

## Proposed body

ChatGPT prepared this change to give the desktop/Android application its own
repository and keep CollieSocket focused on its sender and server library.

This moves the existing Tauri and host architecture into Collie Pack, preserves
the earlier product decisions with their source hashes, and records explicit
CollieSocket dependency pins. Collie Pack owns the GUI, provider/distributor
integration, native notifications, local/LAN/tunnel modes, app packaging,
deployment and combined tests.

The current material is design and review preparation. There is no Tauri app,
native service, new push provider or distributor implementation in this branch.
The current server library entry point is CLI-only; its safe embedding API
remains a prerequisite in CollieSocket.

The transfer checks preserve source provenance and distinguish server evidence
from app acceptance. Native builds, physical devices, provider interoperability,
KDE, tunnels and combined testing remain NOT RUN. No existing contract or
consumer pin is changed, and no runtime/database migration is introduced.

Please review the repository boundaries, Tauri/API 24 baseline, dependency
references and pending integration gates. CodeRabbit review can be requested
after this in-repository PR is opened.

