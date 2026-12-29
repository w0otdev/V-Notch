# Changelog

## [2.7.1] - Unreleased

Changes since V-Notch 2.7.0 (`37ae397f`), through commit `f8f59624`.

### Music and lyrics

- Added lyrics and Canvas support for YouTube Music and TIDAL. TIDAL previews use the full song for lookup while keeping the playback timer aligned with the clip.
- Improved lyric timing on YouTube Music when song details arrive late or a music video includes an intro.
- Animated seeking and kept elapsed time visible during track changes. Fixed widgets appearing at the wrong time while Canvas was playing.
- Kept Spotify cover art visible during refreshes and filtered out placeholder icons.

### Notch and Control Center

- Fixed mouse wheel navigation between tabs and dismissal when clicking outside the notch.
- Fixed Control Center menus closing when the pointer moved quickly between items. Network submenus now open after a short hover delay.
- Fixed repeated privacy alerts and duplicate Copied animations. Device popups now follow the system notification setting.

### Clipboard, Spotlight and settings

- Added a clipboard history retention setting with a 30-day default. V-Notch now encrypts existing clipboard files during migration.
- Fixed screenshot cards showing `svchost` as the source in File Tray.
- Limited memory use in private Spotlight chats and restored missing icons in Spotlight AI.
- Marked settings added since the last stable release. Translation model cards now show when verification is in progress.
- Fixed the setup wizard hanging after installation.

### Liquid Glass and performance

- Fixed Desktop Window Manager memory growth during notch animations. Reduced startup memory use by loading interface resources in stages.
- Reduced redundant Liquid Glass redraws and reused capture buffers. Fixed the glass effect disappearing while capture starts and transparency glitches in the mixer.

## [2.7.0] - Unreleased

Changes since tag `v2.6`, through commit `bdfd8ee0`. V-Notch 2.7.0 expands Control Center, improves lyrics and Spotlight search, reduces memory use, and fixes playback, display, clipboard, and chat reliability issues.

### Control Center and connected devices

- Added a Network menu with Wi-Fi and Ethernet status, adapter details, IP address copying, DNS configuration, latency checks, and shortcuts for proxy, VPN, and Windows network settings. Connection controls include Wi-Fi, Ethernet, and Airplane Mode, with DNS flush and DHCP renewal tools.
- Added a Display menu with brightness controls for supported monitors, Night Light strength and scheduling, a Dark Mode toggle, and a shortcut to Windows display settings.
- Added a Bluetooth device menu and battery readings for supported Bluetooth and USB wireless receivers. Device support depends on the battery information exposed by the hardware.
- Refined Control Center layout and menu transitions. Battery percentage is now off by default and can be enabled in Settings.
- Fixed brightness controls becoming disabled after an unsuccessful write. The slider remains available for retry, and native brightness handling is more reliable.

### Music, lyrics, and artwork

- Expanded lyrics providers and their configurable priority order. Syllable-synced lyrics take precedence over line-synced results when available.
- Fixed whole-second lyric timestamps and matching between different editions of a track.
- Updated Spotify fetching after an upstream URL change.
- Fixed ordinary videos incorrectly showing a LIVE progress indicator and a crash in native playback-progress handling.
- Improved media controls, lyric transitions, and artwork presentation. Smart Crop avoids excessive zoom when subjects are near an image edge, and letterbox detection keeps valid inset covers.

### Spotlight and translation

- Removed the extra debounce delay for indexed searches and avoided repeated hashing while searching cached directory listings.
- Fixed file-result ranking and a silent Spotlight crash. Improved result icons and presentation.
- Fixed stale notch edges remaining visible when Spotlight reopens.
- Refined Spotlight and Live Translation layouts, transitions, and rendering performance.
- Chat-history deletion now reports disk errors instead of appearing to succeed when deletion fails.

### Motion, glass, and settings

- Improved notch, menu, dialog, widget, and Clipboard Tray animations, including layout behavior with right-to-left languages and different display scaling levels.
- Refined Liquid Glass rendering and File Tray rendering. Resized blur snapshots remain visible beyond the previous layout bounds.
- Fixed the opening animation running repeatedly when the notch is configured to stay behind other windows. Desktop reveal also handles content before its window template is attached.
- Fixed visual glitches when selecting performance presets. The AI usage widget now follows the selected accent color.
- Fixed Codex and Claude Code detection. Settings preparation is faster, and unused tooltips have been removed.

### Memory and data reliability

- Reduced memory retained by clipboard thumbnails, artwork streams, service warmup, and glass-rendering resources.
- Clipboard history detects changed file contents even when the file size stays the same. Identical snapshots continue to reuse their existing entries.
- Clipboard deletion, including Empty Tray, can be retried after a file lock is released. Atomic file replacement also handles paths beyond the traditional Windows path-length limit.
- Chat saves report the result of their own disk write, shutdown waits for the final draft, and Gemini message parts survive reopening history.
- Startup version updates preserve the selected monitor. Failed restart attempts keep the tray and modules active.
- Settings saves use a bounded queue so rapid changes cannot accumulate unlimited pending snapshots.

### Maintenance and verification

- Moved additional service logic into Rust and split catalog parsing, provider selection, Spotify field classification, and Pathfinder traversal into focused modules while preserving the public API.
- Updated Rust dependencies, expanded security and update-compatibility checks, and made installer builds stage and verify the Lite translation runtime. Release preflight now checks that changelog notes exist.
- Added regression coverage for storage, display controls, desktop reveal, catalog selection, and native downloads. The download test server now reads the HTTP request before sending its response, fixing an intermittent cancellation-test failure without relaxing assertions.
- Corrected duplicate locale keys while preserving their effective translations, and improved isolation of desktop-input, registry, and performance tests.

[Full changelog since v2.6](https://github.com/w0otdev/V-Notch/compare/v2.6...bdfd8ee02d2fb5e20ac64e914343935fb578ed01)

## V-Notch 2.6.0

This release expands Control Center with network, display, and Bluetooth controls, plus battery levels for supported wireless devices. It adds more lyrics providers and prioritizes syllable-synced lyrics for karaoke. It also reduces memory use, refines animations and Liquid Glass rendering, and fixes Codex and Claude Code detection, Spotify fetching, incorrect LIVE indicators, and artwork cropping.

### Reliability and release fixes

- Clipboard history preserves changed file contents when a file is copied again, including edits that keep the same size. Identical file and folder snapshots still reuse their history entry.
- Clipboard deletion can be retried after a file lock is released, including Empty Tray.
- Chat saves return the result of their own disk write, and shutdown waits for the final draft. Gemini message parts survive reopening history.
- Startup version updates preserve the selected monitor. Failed restart attempts keep the tray and modules active.
- Settings saves apply backpressure at 32 queued snapshots. Both windows share shader geometry calculations.
- Updated Rust dependencies pass the security audit. CI runs Cargo audit and native download integration tests. Installer builds stage and verify the Lite translation runtime, and release preflight validates changelog notes.

## [2.4.2] - Unreleased

### Release history and update checks

- Open **Settings → Updates → View Changelog** to read release notes inside Settings. The list marks your installed version and the latest stable release. Scroll down or choose **Older versions** to load more. Reopening the changelog reuses recently loaded pages.
- Use the arrow keys to move between versions, or Home and End to jump to either end of the loaded list. Page transitions respect reduced motion. Notes loaded from the GitHub feed retain their headings, lists, links, and checkboxes.
- Update checks can recover through the GitHub releases API when the release feed is unavailable. Settings now tells you when it could not verify a release or when local-only mode blocks the check. Changing the interface language preserves the last check result.

### Liquid Glass on hybrid GPUs

- **Ultimate GPU mode** now prefers the discrete GPU for blur and refraction, even on laptops where the integrated GPU drives the display. Liquid Glass diagnostics show which GPU rendered the effect in the `renderGpu` field.

### Memory and reliability

- The compact notch starts with a smaller rendering surface. V-Notch creates the AI usage view when you open it and waits until you point to or focus **Settings** in the tray menu before preparing that window. These changes reduce startup and idle memory use.
- Fixed a race when toggling AI subscription monitoring in quick succession. A refresh started before the change can no longer overwrite the current account status.
- Installer builds can now use 7-Zip compression when the build machine has 7-Zip installed. The installer includes its own extractor.

[Full changelog since v2.4.1](https://github.com/w0otdev/V-Notch/compare/v2.4.1...27bdff69)

## V-Notch 2.4.1 release notes

V-Notch 2.4.1 adds a lightweight offline translator for 100 languages and a **Summarize** button for selected text. Liquid Glass keeps the desktop aligned as the notch and Spotlight change size. Clipboard history now keeps your place when you scroll into older items.

### What to try first

- **Translate a selection offline.** Open **Settings → Translation**, choose **SMaLL-100 INT8**, and download the model. With Live Translation enabled, select a sentence and press Shift twice to open the translation popup.
- **Get the main points of a passage.** Choose a general-purpose local model such as **Qwen Instruct**, open a selection in the popup, and click **Summarize**. You can also summarize a translation you already have on screen.
- **Try Liquid Glass over a window with a clear edge.** Expand the notch or open Spotlight over a line of text. As the panel grows, the line stays aligned with the desktop and bends where it meets the glass rim.

### New features

#### Lightweight offline translation

- SMaLL-100 INT8 runs on the CPU. Once its model files are installed, you can translate offline without an account or API key.
- Turn **Humanizer** on to let the model compare several possible translations. Turn it off for a quicker result with the same model. For longer selections, V-Notch splits text at sentence boundaries where possible and preserves line breaks and indentation.

#### Summaries in Live Translation

- The popup can summarize the selected passage in its original language or summarize a completed translation in the result language. For longer passages, the model reads each section and combines the results into one summary.
- If a translation covered only the beginning of a passage, **Summarize** uses the full captured selection. If the selection itself was cut off, the popup asks you to select the complete passage.

### Experience improvements

#### Liquid Glass

- Reflections follow the rounded lip of the notch. The rim stays narrow on expanded panels, and dark gaps at the edges are covered while a new frame arrives.
- During resizing, the renderer reuses wallpaper and window pixels it has already captured. A static backdrop also skips a repeated pixel comparison on each frame.

#### Clipboard and Spotlight

- Clipboard Tray thumbnails crop around the center of each image at the card’s display size. Open the full preview to see the original proportions. Clipboard reads now run on a background thread so a slow source app can finish supplying data while you use the notch.
- In Spotlight chat, the activity orb keeps moving as the first words of a reply arrive. As more Markdown streams in, Spotlight reuses the parts of the reply whose text and formatting still match.
- File search reuses directory listings as you type. If a scan runs out of time, its notice appears below the results and leaves the list readable.

#### Translation popup and diagnostics

- Result text stays in place as the popup changes height. You can copy a completed translation while the text is still appearing. Click outside to dismiss the popup, including while the model is loading.
- The Performance Inspector now shows controls, health alerts, and descriptions of frame-rate measurements in your selected interface language.

### Fixes

- Fixed Chromium selection capture picking up text from a previous tab or stopping at the first message in a selection that spanned several messages.
- Fixed clicks on a language dropdown dismissing the translation popup. An earlier click also can’t dismiss a newly opened popup.
- Live Translation flags changed or ambiguous quantities for review and leaves those results out of the cache. It also checks English output for changes to an explicit subject or a statement turned into a question.
- Fixed overlays such as MyDockFinder’s top bar flickering behind the glass when a capture was briefly unavailable.
- Fixed percentages losing the percent sign as digits rolled to a shorter value, and digits landing out of alignment when a countdown changed mid-animation.

### Getting started and upgrading

- New installations select SMaLL-100 INT8 by default. If you already use Live Translation, your saved model stays selected. To try the lightweight model, download about 344 MB once or import its files from disk. [Offline translation setup](https://github.com/w0otdev/V-Notch/blob/39bfa509/docs/TRANSLATION_LITE.md)
- Summaries require a general-purpose model. If your selected model only translates, the popup offers a shortcut to model settings.
- If a GPU-backed translation model encounters a GPU error, V-Notch can continue translating on the CPU and retry the GPU after five minutes.

### Under the hood

- Spotify Canvas now creates its video players on first use. Settings releases an unused preloaded window after 30 seconds, and Smart Crop releases its native inference runtime after its final session closes.
- Fixed translation runtime builds picking up incompatible PowerShell modules. CI now uses Microsoft’s Code Coverage collector to include the WPF application in coverage reports.
- Regression tests cover offline translation, whole-passage summaries, clipboard paging, and glass rendering during motion. Input and GPU tests wait for the click or displayed frame they check.

[Full changelog since v2.4](https://github.com/w0otdev/V-Notch/compare/v2.4...39bfa509)

## [2.4.0] - 2026-11-16

### Your AI limits, right in the notch. More polish everywhere else.

Keep an eye on your Codex and Claude Code allowance while you work, switch AI providers without leaving Spotlight, and choose a performance profile that fits your PC. V-Notch 2.4 also brings rolling numbers, more reliable Liquid Glass, and less background work while you listen, search, and chat.

### What's worth trying first

- **See your AI allowance before it runs low.** Check subscription limits and reset times from the notch, with alerts when your remaining allowance crosses below 50% or 20%.
- **Make V-Notch fit your PC.** Choose from four hardware presets, from Battery Saver to High-End & Gaming, and restore your previous setup whenever you like.
- **Stay in the conversation.** Switch providers inside Spotlight, browse older messages, and return to the same place when you reopen a chat.
- **Enjoy the small details.** Clocks and percentages roll into place, transitions feel more consistent, and Liquid Glass gets fixes for blank backgrounds and visual glitches.
- **Keep more resources for your work.** Hidden widgets pause unnecessary activity, artwork and clipboard caches are trimmed, and browser playback avoids repeated background lookups.

### New features

#### AI subscriptions: your allowance at a glance

**Get started:** Open **Settings → AI Subscriptions**, enable tracking, and connect Codex or Claude Code. Monitoring is off by default. The [connection guide](docs/AI_ACCOUNT_USAGE.md) walks through setup.

- See remaining or used percentages, weekly allowances, and reset times in the new AI Subscriptions widget and expanded limits view. Account and plan details appear when available, with links to each provider's usage page.
- Added a dedicated Settings section with Overview, Appearance, and account connection tabs. Customize provider visibility and order, density, percentage mode, logos, detail visibility, colors, bar thickness, and animation strength, with sample previews and appearance reset.
- Added Codex CLI discovery for native installations, npm shims, and the Windows Codex desktop app, plus manual executable selection and automatic-detection reset. Read account limits through the official app-server account methods without copying credentials or sending prompts.
- Added a Claude Code status-line bridge with setup, backup, disconnect, custom-status-line preservation, and `CLAUDE_CONFIG_DIR` support. Detect API-key/proxy configurations that do not supply subscription limits and show connection guidance.
- Added automatic Codex polling every two minutes, a ten-second manual-refresh cooldown, and local Claude sample reads every 30 seconds. Local-only mode and disabled online AI access cancel Codex polling.
- Added low-quota banners when fresh remaining allowance crosses below 50% or 20%. Deduplicate alerts per account and usage window, suppress startup replays and stale samples, and wait until the notch is available before displaying queued alerts.
- Added explicit loading, signed-out, unsupported, unavailable, stale, and expired-reset states. A passed reset time waits for a fresh provider report instead of assuming that quota has replenished.
- Added keyboard access, animated allowance bars, provider branding, and English/Vietnamese settings text, along with an [AI subscription connection guide](docs/AI_ACCOUNT_USAGE.md).

#### Performance presets: a fit for every PC

Choose how V-Notch balances visual effects and resource use. A hardware recommendation helps you find a starting point, and your previous setup is saved before you switch.

- Choose from **Low-End & Battery Saver**, **Everyday Laptop**, **Mid-Range & Balanced**, and **High-End & Gaming**, with a hardware-based recommendation.
- Presets coordinate animation frame rate, graphics preference, visual effects, smart cropping, and process priority. Save the previous configuration before applying a profile and expose it as a restore option in the same list.
- Apply supported performance settings immediately and indicate when a restart is needed for startup-only graphics changes.

### A better everyday experience

#### Spotlight: faster answers, easier conversations

- Search results appear as soon as each provider is ready. Your selected row stays put as more results arrive, and typing a new query cancels the old one without waiting for unfinished native work; slower providers are debounced to avoid redundant searches.
- Report incomplete file searches when fallback scanning reaches its time budget. Keep disk fallback available when an index is unavailable, while treating a successful indexed search with zero matches as complete.
- **Switch AI providers without leaving the chat window.** The new picker shows provider logos, configured models, and setup hints, supports keyboard navigation, and keeps your saved default provider unchanged.
- Show provider/model identity alongside assistant replies and saved conversations. Format familiar model names for readability while preserving custom aliases and the exact model ID sent to the API.
- Refreshed the chat composer, suggestion buttons, transcript, toolbar, and history presentation. User bubbles follow the live accent color, and Markdown, code blocks, tables, quotes, and controls remain readable over bright glass backgrounds.
- Added a particle-orb activity indicator for thinking and composing, stopping its animation when hidden or idle. Suggestion text becomes editable immediately while its visual reveal runs.
- Added paged chat history and older/latest message navigation, virtualized history cards, and bounded transcript loading so large histories do not require constructing every message view at once.
- Moved chat persistence to an encrypted repository with per-conversation loading, legacy-store migration, serialized writes, recovery from a previous committed generation, and retryable failed saves. Older messages leave memory only after successful persistence.
- Preserve transcript page and scroll position across hiding and reopening. Release hidden transcript visuals after the idle grace period without detaching an active stream.
- Improved keyboard and accessibility navigation for the transcript, copy actions, suggestions, provider selection, and history. Opening history no longer submits the current draft.
- Removed the first-open Spotlight introduction banner and its dismissal-state plumbing.

#### Smoother motion, steadier text

- **Watch numbers roll into place.** Clocks, countdowns, percentages, quota displays, and other numeric labels now animate between values, reusing glyph caches and drawing data to reduce per-frame allocations.
- Keep clock separators such as `:` anchored during digit rolls and preserve inline formatting, alignment, and the current rendered state when values change mid-animation.
- Respect Reduce Motion, Windows animation preferences, and high-contrast mode; release numeric animation caches when controls are hidden or unloaded.
- Retuned notch page transitions, AI usage entrance effects, tray/menu motion, Settings tabs, disclosure panels, dropdowns, and control press feedback. Reversed navigation continues from the rendered position and scale.
- Standardized grayscale text rendering, hinting, and fractional layout behavior to prevent glyphs from shifting when animations settle. Updated font handling and AI usage typography.
- Cached Settings search rows, deferred background preparation until the startup entrance is ready, and prevented warmup from interrupting active transitions. Improved tab ordering, search navigation, and slider live previews.
- Replaced the notch's blurred shadow effect with a painted soft-shadow control and aligned readability overlays and optical borders with the glass contour.

#### Liquid Glass: clearer edges, more reliable backgrounds

- **More reliable glass over your desktop.** Normal mode now uses native per-window GPU backdrop composition, with Magnifier/composite fallback where needed. Missing backdrops are rebuilt from wallpaper and underlying windows to address the empty grey rectangle issue.
- Refined capture scheduling around the configured FPS cap, idle wakeups, pending UI frames, and GPU completion. Drain stale capture frames and avoid repeatedly uploading or blurring unchanged pixels.
- Reuse GPU textures, hash backdrop pixels, shrink render targets after collapse, and reduce busy waiting and redundant geometry updates.
- Improved normal-mode capture behavior so V-Notch remains visible in screenshots and recordings; Ghost mode controls capture exclusion.
- Added clearer GPU result handling and route diagnostics. Pending per-window capture can request fallback; other failed or pending desktop results are not treated as valid frames, and an unchanged frame retains its matching geometry.
- Improved squircle edge coverage, refraction, optical rims, backdrop alignment, and Spotlight glass entrance, including CPU rendering and overlay composition.
- Added direct GPU-surface webcam presentation where supported, retained software fallback, and released stopped capture buffers and presentation resources more promptly.
- Bound dust-particle drawing to the visible viewport to avoid unnecessary off-screen work.

#### Less background work while you listen and work

- Run YouTube smart cropping on single-threaded AVX2 CPU and unload idle inference sessions, avoiding persistent DirectML/D3D12 allocations for that path.
- Release a failed smart-crop inference session before allocating its CPU replacement. Failed replacement leaves a retryable empty session instead of retaining both allocations or using a null session.
- Stop steady-state browser playback from reopening unchanged SMTC thumbnails, rescanning the same browser URL, or repeatedly requesting missing YouTube subtitles. Filter title events with PID caching and title-hash deduplication.
- Use weak references and a byte budget for historical/cropped artwork while retaining the active cover. Prefer current player artwork over speculative title-search matches and reject stale artwork from the previous track.
- Move Spotify artist enrichment off the publication path and local metadata reads onto a dedicated worker. Keep playback controls current while credits are pending, publish completed credits together, and discard timed-out or superseded results.
- **Hidden widgets take a break.** System-monitor sampling pauses when its views are hidden, resumes with fresh intervals, and releases presenter subscriptions and timers when no longer needed.
- Bound file-icon and thumbnail decode sizes, reduce bundled image asset sizes, and trim hidden Clipboard Tray image/text caches while keeping a warm tail for quick reopening.
- Add forecast caching, location-cache expiry, request backoff with `Retry-After` support, and jittered weather scheduling. Keep response-body reads within their timeout budget.

#### Your clipboard: easier to browse, better protected

- **Encryption now covers ordinary clipboard images and file attachments.** Existing plaintext entries remain readable through a legacy path, while Personal vault contents keep their separate protection.
- Added paged clipboard search with stable ordering, cancellable batches, bounded full-text caching, and checks against entries removed or reclassified during a query. Searches no longer wait behind a blocked import.
- Serialize image encoding to reduce simultaneous allocations, decode full-resolution originals off the UI thread, and preserve original pixels, DPI, alpha, and fingerprints. Cancel or clear temporary content when Personal locks.
- Detect sensitive filenames and extensions, and classify images/files copied from password managers as sensitive even when no text is present. Respect clipboard privacy markers that suppress history/cloud propagation.
- Reject raw, unprotected vault pepper configurations and archive paths with unsafe trailing-dot/space segments. Remove the old raw-pepper portable-configuration path.
- Use noninteractive DPAPI operations and clear owned plaintext key buffers when their lifetime ends. Strip credential fields from settings exports and prevent imported settings from enabling AI monitoring or supplying an arbitrary Codex executable path.

#### Smoother updates and shared improvements

- Unified outbound HTTP on `SocketsHttpHandler`, including pooled connections and automatic decompression, and removed the custom native WinHTTP transport. Validate HTTP headers against control characters while retaining feature-specific privacy cancellation.
- Standardized Markdown rendering across Spotlight AI, Changelog, and Terms of Service on Markdig and a shared WPF renderer. Batch adjacent literal text before creating WPF runs.
- Switched locale lookups to `FrozenDictionary` and streaming JSON locale discovery, removing the native locale lookup table.
- Removed the separate GitHub checksum request at application/setup startup. Automatic updates retain signed-manifest, installer SHA-256, and signature-policy verification before launch; process environment variables can no longer alter updater trust policy.
- Launch verified installers with `--update` so a valid existing installation goes directly to installation progress. Validate temporary update paths and handle empty or oversized update metadata explicitly.
- Record installed-file hashes and remove obsolete files only when they still match the previous installation manifest. Batch rollback-map writes and retain rollback data for upgrades.
- Allow safe cleanup of ordinary cloud-file placeholders while still rejecting directory links, junction traversal, unsafe roots, and network paths. Improve Spotify login timer/WebView teardown and temporary-profile cleanup.
- Download the optional Vulkan translation backend on demand instead of bundling it. Pin it to the LLamaSharp version, verify asset SHA-256 hashes before loading, bound download/extraction sizes, serialize installation, and fall back to the bundled runtime when validation fails.
- Consolidated global keyboard hooks onto one shared thread with early Shift filtering. Replaced Restart Manager recording-file checks with direct sharing probes and removed obsolete recording probes and unused interop wrappers.

### Fixes you'll notice

#### Glass and animation

- Fixed Liquid Glass blank/grey frames, stale Chromium backdrops, broken CPU presentation, and GPU handoff/fence issues that could expose incomplete frames.
- Fixed Ghost-mode capture on hybrid graphics systems where borderless capture is denied, and MyDockFinder/shell-overlay composition when overlay transparency changes without a new window handle.
- Fixed bright corner crescents caused by mismatched readability-mask and glass contours, plus edge and overlay artifacts during resizing and entrance transitions.
- Fixed Clipboard Tray cards flashing opaque after their removal animation, menu motion stepping backward, and cancelled removals snapping back instead of reversing smoothly.
- Fixed media-to-AI-usage transitions so existing layout transforms remain intact and rapid reversals do not leave displaced or scaled content.
- Fixed shifting clock colons, numeric glyph alignment, and text-rendering changes after animations stop; reduced unnecessary layout flushing during number updates.

#### Search, chat, and playback

- Fixed Everything IPC search hangs, stale search/chat-page completions replacing newer views, and partial file-search results being presented as complete.
- Fixed Markdown bold/italic rendering and inconsistencies between streamed and completed chat text.
- Fixed stale Spotify metadata or artwork reaching a new track, pending artist lookups holding back current playback state, and artwork/width handoff races.

#### Settings and reliability

- Fixed unsafe process-priority normalization not being persisted when loading settings from a newer version. Migrate AI usage navigation while retaining explicit user tab opt-outs.
- Fixed native clipboard masking underflow and hardened parsing, size conversions, buffer boundaries, and native error handling across migrated services.
- Fixed native DLL compatibility failures by validating an explicit ABI descriptor before host imports and refreshing the bundled `VNotch.Native.dll` to match the host. Reject missing or incompatible descriptors before feature calls.
- Aligned managed media timeline limits with the native 30-day finite-duration boundary and prevented failed native policy calls from masquerading as successful decisions.

### Getting started & upgrading

- AI subscription monitoring is off by default. Enable it in Settings and connect Codex or Claude Code; the display reports provider subscription limits, not API-key token usage or a universal ChatGPT allowance.
- Existing Claude status lines are preserved. Custom status lines need the documented bridge integration; removing the V-Notch connection does not remove a replacement custom script.
- Hardware presets save the prior setup for restoration. Some graphics changes require restarting V-Notch.
- Keep the executable and native DLL from the same build together. Older DLLs without the ABI descriptor are intentionally rejected.
- Legacy chat history is migrated when the new repository is used, and existing ordinary clipboard attachments retain a legacy read path. Raw-pepper Personal vault configurations are no longer accepted.
- Ghost mode is the option for hiding V-Notch from capture utilities; normal GPU Liquid Glass remains visible in screenshots and recordings.

### Under the hood

The engineering work behind this update includes storage and runtime changes, a shared native build for testing and packaging, and broader regression coverage.

#### Architecture and native runtime

- Introduced Core, Application, and Windows Infrastructure projects for shared models, module lifecycle, cancellable queries, bounded write queues, and encrypted chat persistence, keeping Core/Application independent of WPF.
- Split large media-detection, Liquid Glass, clipboard-history, and UI implementation files by responsibility; isolated media-policy imports behind dedicated interop adapters.
- Moved additional parsing and policy work into C++ across clipboard classification/storage, AI usage/quota handling, AI response parsing, media matching, artwork/icon cropping, Bluetooth/resource sampling, translation validation, and UI motion/math.
- Added ABI 1.0 metadata and documented native status, handle ownership, capture fallback, inference lifetime, and memory-verification boundaries in the [native runtime contract](docs/native-boundary-and-runtime-contract.md).
- Precompile GPU glass shaders at build time, remove the unused managed refraction-effect wrapper and runtime shader-compiler dependency, and remove unused graphics/package references.
- Enabled CET Shadow Stack compatibility for the native DLL, separated hot/cold native optimization, kept AVX2 kernels behind runtime CPU guards, and added incremental native compilation with dependency/flag tracking.

#### Build and release pipeline

- Build one native artifact with source provenance, verify its identity, and reuse it across CI tests, validation, desktop integration, and release packaging.
- Added a pre-push validation hook and test-shard tooling. Split Windows unit tests into four shards, collect portable coverage symbols, aggregate coverage across production assemblies, and run performance-budget checks outside coverage instrumentation.
- Isolated pre-push build outputs so packaging and coverage builds can run without overwriting validation symbols or native artifacts.
- Prepared hosted Windows desktop/audio integration runners and strengthened desktop test gating. Corrected the pinned artifact-download action and retained crash dumps, test sequences, logs, and architecture-scale evidence.

#### Testing and documentation

- Expanded regression coverage for quota parsing/alerts, subscription customization, presets, chat accessibility/persistence/paging, clipboard encryption/search/memory, number rendering, media lifecycle, glass capture, and native ABI/export compatibility.
- Stabilized asynchronous/STA regression tests by waiting for startup readiness, layout/artwork handoffs, GPU consumer fences, drag-leave cleanup, marquee animation, and Bluetooth dismissal. Isolated pointer effects, hook environments, and performance timing from unrelated test activity.
- Added runtime-memory measurement and backdrop cadence/motion/overlay probes, plus provider-logo and Thinking Orbs license notices and updated privacy/terms documentation.
- Stabilized browser-volume and Liquid Glass desktop integration checks by waiting for an active audio session and accounting for refraction during transitions.

Compared 44 non-merge commits between tags `v2.3.1` (`49b5b309`) and `v2.4` (`1f296d55`).

## [2.3.1] - 2026-11-11

This update lowers CPU and RAM usage during browser playback, cuts artwork and GPU backdrop memory, and speeds up Spotlight, Settings, and Clipboard Tray interactions.

### Changed

- Smart cropping for YouTube thumbnails now runs on single-threaded AVX2 CPU and unloads the ONNX session after 5 seconds idle, avoiding DirectML and D3D12 heap retention.
- Outside Ghost mode, GPU Liquid Glass samples the Magnifier backdrop into a pooled D3D11 texture so the notch stays visible in normal screenshots and screen recordings. Ghost mode is now the only setting that hides V-Notch from capture tools.
- Precompiled Liquid Glass HLSL shaders at build time so startup no longer loads `d3dcompiler.dll`.
- Spotlight streams fast results immediately and preserves manual row selection when slower providers finish.
- Moved Spotify multi-artist lookups to the background and deferred standby Settings preparation until after the startup notch entrance finishes.
- Cached Settings search rows so typing only rescans changed controls, and moved menu spring physics into `VNotch.Native.dll` with tighter compositor frame pacing.
- Removed unused legacy recording probes, color extraction shims, duplicate native header blocks, and redundant Markdown regexes.

### Fixed

- Added backdrop pixel hashing and post-collapse render-target shrinking to GPU Liquid Glass so unchanged frames skip GPU uploads and blur passes.
- Stopped steady-state browser playback from reopening SMTC thumbnail streams, rescanning browser URLs, or re-fetching subtitles on uncaptioned YouTube videos.
- Filtered Win32 window-title hooks with a 10-second PID cache and title-hash deduplication while ignoring hidden browser helper windows.
- Stored historical media artwork in `WeakReference` entries while pinning only the active cover so old bitmaps can be reclaimed early.
- Moved Clipboard Tray context menus onto `FluidMenuSurface` to stop backward animation steps, and decoded full-resolution clipboard images off the UI thread while clearing temporary PNG buffers if Personal locks.
- Fixed Settings slider live-preview starvation during continuous drags, enforced `VNotch.Native` entry-point checks, and locked the on-demand Vulkan runtime version to `LLamaSharp`.

### Upgrade notes

- In normal mode, the notch now remains visible in screenshots and recordings with GPU Liquid Glass enabled. Turn on Ghost mode to hide V-Notch windows from capture utilities.

## [2.3.0] - 2026-11-09

### Changed

- Added desktop app notification banners in the notch with automatic transparent-tile icon cropping, blur cover transitions, and click or swipe dismissal.
- Added Bluetooth battery source selection in Settings, customizable accent color themes across the notch, Clipboard Tray, and Settings, a window drop shadow toggle, word-synced lyrics, and a Spotlight introduction card.
- Updated the English and Vietnamese privacy policies and terms of use for v2.3.0.

### Fixed

- Switched notch title, subtitle, and lyrics text styles to grayscale rendering with `Animated` hinting and unrounded layout bounds so glyphs do not jump when entrance or scroll animations stop on fractional DPI displays.
- Fixed the standalone update compatibility probe build during beta-to-stable promotion checks.
