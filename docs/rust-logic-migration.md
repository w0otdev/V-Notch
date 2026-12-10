# Rust migration and Bluetooth menu

Branch: codex/rust-logic-migration. The original development checkout is separate.

## Native responsibilities changed

- Bluetooth radio enumeration and state changes; connected devices, battery levels, USB receiver and controller readings. Connected Bluetooth devices without a battery reading remain visible.
- Bounded artwork download, cancellation and hashing; WPF retains bitmap decoding and display.
- Exact decimal currency conversion, rate validation, cache persistence and retry/stale policy.
- Settings file import/export and encoding handling; Spotlight preferences, usage, chat quarantine, catalog, hidden directories and launcher capabilities.
- Setup transactions with injected callbacks, uninstall step policy, registry operations, retrying copies, startup/shortcuts, update launch plans and staging paths.
- Detached cleanup calls the same native manifest/hash/reparse-aware deletion code. Its PowerShell bootstrap only loads, calls and unloads the native module.
- Custom translation-model manifest validation, registry persistence, rollback and display-name bounds; translation failure classification.
- Desktop cache deletion, GPU registry preference and seen-notice persistence.
- Battery-source selection, clipboard label normalization/order, archive-inclusive snapshots and atomic protected-entry filtering for tray deletion.
- Track identity matching over borrowed UTF-16 buffers, without JSON or managed comparison algorithms.

## WPF responsibilities

The Bluetooth toolbar icon opens the new dark device menu. The menu includes a radio switch, Settings action, device names, connection/sleep/charging state and available battery data. Refresh runs while the menu is open. WPF retains views, formatting, input/focus, animation, bitmap presentation, dispatcher/job completion and typed ABI marshalling.

The native ABI minimum is 2.3. Rebuild both vnotch_rust.dll and WPF; an older DLL does not provide the new exports.

## Dependency note

The vendored hidapi 2.6.7 uses its unchanged Windows-native Rust source. Its build-only patch removes unconditional cc/pkg-config build dependencies and rejects non-Windows/non-native backends. Upstream license and provenance are under rust/vendor/hidapi.

## Verification status

The latest changes have not been built or tested, following the request to leave testing to the user. Earlier successful builds and partial tests predate these changes and do not verify this revision. Source review and rustfmt were performed; the Windows dependency graph has no cc dependency. No runtime or performance result is claimed. Bluetooth hardware behavior, setup/uninstall, model import/cancellation and clipboard changes still require validation on this revision.
