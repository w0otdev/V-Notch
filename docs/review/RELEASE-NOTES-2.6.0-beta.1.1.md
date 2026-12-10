# V-Notch 2.6.0-beta.1.1

This release expands Control Center with network, display, and Bluetooth controls, plus battery levels for supported wireless devices. It adds more lyrics providers and prioritizes syllable-synced lyrics for karaoke. It also reduces memory use, refines animations and Liquid Glass rendering, and fixes Codex and Claude Code detection, Spotify fetching, incorrect LIVE indicators, and artwork cropping.

### Reliability and release fixes

- Clipboard history preserves changed file contents when a file is copied again, including edits that keep the same size. Identical file and folder snapshots still reuse their history entry.
- Clipboard deletion can be retried after a file lock is released, including Empty Tray.
- Chat saves return the result of their own disk write, and shutdown waits for the final draft. Gemini message parts survive reopening history.
- Startup version updates preserve the selected monitor. Failed restart attempts keep the tray and modules active.
- Settings saves apply backpressure at 32 queued snapshots. Both windows share shader geometry calculations.
- Updated Rust dependencies pass the security audit. CI runs Cargo audit and native download integration tests. Installer builds stage and verify the Lite translation runtime, and release preflight validates changelog notes.
