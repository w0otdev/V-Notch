<p align="center">
  <img src="Assets/logo.png" width="100" height="100" alt="V-Notch">
</p>

<h2 align="center">V-Notch</h2>

<p align="center">
  A desktop status and media companion for Windows
</p>

<p align="center">
  <a href="https://github.com/w0otdev/V-Notch/releases/latest">
    <img src="https://img.shields.io/github/v/release/w0otdev/V-Notch?style=for-the-badge&color=ffffff&labelColor=eeeeee&logo=github&logoColor=111111" alt="Latest Release">
  </a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-ffffff?style=for-the-badge&labelColor=eeeeee&logo=windows&logoColor=111111" alt="Windows 10 / 11">
  <img src="https://img.shields.io/badge/Rust-Native-ffffff?style=for-the-badge&labelColor=eeeeee&logo=rust&logoColor=111111" alt="Rust Native">
  <a href="LICENSE">
    <img src="https://img.shields.io/github/license/w0otdev/V-Notch?style=for-the-badge&color=ffffff&labelColor=eeeeee" alt="License">
  </a>
  <a href="https://github.com/w0otdev/V-Notch/stargazers">
    <img src="https://img.shields.io/github/stars/w0otdev/V-Notch?style=for-the-badge&color=ffffff&labelColor=eeeeee&logo=apachespark&logoColor=111111" alt="Stars">
  </a>
</p>

<p align="center">
  <a href="https://github.com/w0otdev/V-Notch/releases/latest">Download</a> ·
  <a href="#usage">Usage</a> ·
  <a href="#installation">Installation</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="#privacy">Privacy</a> ·
  <a href="https://v-notch.vercel.app">Website</a>
</p>

<p align="center">
  <a href="https://github.com/w0otdev/V-Notch/releases/latest">
    <img src="Assets/readme/download-framework.svg" width="240" height="64" alt="Windows · Latest release">
  </a>
</p>

<p align="center">
  <sub><a href="https://github.com/w0otdev/V-Notch/releases">All releases</a></sub>
</p>

<p align="center">
  V-Notch adds media controls, synced lyrics, ambient white noise, clipboard history, live translation, system stats, privacy indicators, and a Spotlight launcher to the top of your screen. Use it as a compact pill or expand it into a floating Dynamic Island. It works with MyDockFinder.
</p>

<p align="center">
  <b>Free and open source forever.</b>
</p>

<p align="center">
  V-Notch is an independent project.<br>
  If you use it regularly, you can <a href="https://www.paypal.me/PhuocLe678"><b>support development via PayPal</b></a>.
</p>

<div align="center">

<table align="center">
  <tr>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/dynamic.gif" alt="Dynamic Island mode"><br>
      <b>Dynamic Island mode</b><br>
      <sub>A floating pill with spring animations and Liquid Glass refraction.</sub>
    </td>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/media-control.gif" alt="Media controls"><br>
      <b>Media controls</b><br>
      <sub>Control playback and volume, view album art, and seek through the current track.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/Spotify.gif" alt="Spotify and synced lyrics"><br>
      <b>Spotify &amp; synced lyrics</b><br>
      <sub>Follow synced lyrics over changing color gradients or Canvas backgrounds.</sub>
    </td>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/volume.gif" alt="Volume and audio mixer"><br>
      <b>Volume &amp; audio mixer</b><br>
      <sub>Adjust each app’s volume or use the master slider, styled to match the album art.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/file-shelf.gif" alt="File shelf"><br>
      <b>File shelf</b><br>
      <sub>Drop files onto the notch, then drag them into another app when you need them.</sub>
    </td>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/gesture.gif" alt="Gestures"><br>
      <b>Gestures</b><br>
      <sub>Swipe left or right to change tracks. Scroll to switch views, or swipe down to open the shelf.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" valign="top" colspan="2">
      <img src="Introduction/copy.gif" alt="Clipboard notification" width="50%"><br>
      <b>Clipboard notification</b><br>
      <sub>See a notification and preview when you copy text or images.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/liquid-glass.gif" alt="Liquid Glass optics"><br>
      <b>Liquid Glass optics</b><br>
      <sub>Glass rendered with DirectX 11, including chromatic aberration and refraction at the edges.</sub>
    </td>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/staybehind.gif" alt="Stay behind windows"><br>
      <b>Stay behind windows</b><br>
      <sub>Keep the notch on the desktop layer, below maximized apps.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/spotlight.gif" alt="Spotlight search"><br>
      <b>Spotlight search</b><br>
      <sub>Press Alt+Space to find apps and files or calculate an expression.</sub>
    </td>
    <td align="center" valign="top" width="50%">
      <img src="Introduction/settings.gif" alt="Settings"><br>
      <b>Settings</b><br>
      <sub>Adjust the notch’s appearance and behavior in Settings.</sub>
    </td>
  </tr>
</table>

</div>

<div id="usage"></div>

## Usage

| Action                     | Result                                              |
| -------------------------- | --------------------------------------------------- |
| Hover                      | Expand the notch                                    |
| Click                      | Toggle pill / expanded view                         |
| Middle click               | Play / pause media                                  |
| Scroll down                | Switch to file shelf                                |
| Scroll up                  | Switch back to media controls                       |
| Swipe left / right         | Previous / next track                               |
| Swipe down                 | Open file shelf                                     |
| `Alt + Space`              | Open or close Spotlight                             |
| `Up` / `Down` in Spotlight | Move through results                                |
| `Tab` in Spotlight         | Switch between Search and AI                        |
| `Enter`                    | Launch selected item or send an AI message          |
| `Esc`                      | Stop an AI response, leave AI mode, or close Search |

<details>
<summary><strong>File shelf actions</strong></summary>

| Action          | Result                       |
| --------------- | ---------------------------- |
| Drag onto notch | Stage files                  |
| Lasso drag      | Select multiple staged files |
| `Ctrl + Click`  | Toggle selection             |
| Drag out        | Move to any target           |
| `Delete`        | Remove selected files        |

</details>

### Spotlight AI

In **Settings → Spotlight**, choose a default opening mode (Search or AI). Press `Alt + Space` to open Spotlight and `Tab` to switch modes.
Opening AI mode does not send a request; sending a message transmits it and recent conversation context directly to the selected provider.
API keys are encrypted in local settings with Windows DPAPI and excluded from settings exports. AI conversations are also encrypted locally; see the [Privacy Policy](docs/PRIVACY_POLICY.md#48-spotlight-ai-opt-in) for storage, recipients, and deletion details.

### AI account limits

In **Settings → Appearance**, enable account-limit tracking and choose **AI account limits** as the expanded widget. View remaining Codex and Claude Code allowances and their reset times directly in the notch. Codex uses your existing CLI sign-in; Claude Code connects through a local status-line bridge. See the [setup guide](docs/AI_ACCOUNT_USAGE.md) for supported sources, privacy controls, and stale-data behavior.

<div id="installation"></div>

## Installation

V-Notch is a standalone native Windows application built in Rust for 64-bit Windows 10 build 19041 or later, or Windows 11—no external runtime installation is required. A dedicated GPU is recommended for Liquid Glass at 60-120 FPS.

1. Download `V-Notch-Setup.exe` from [Releases](https://github.com/w0otdev/V-Notch/releases).
2. Run the installer.
3. Launch V-Notch from the Start Menu or desktop shortcut.
4. Optionally enable "Start with Windows" in Settings.

<details>
<summary><strong>Build and sign locally</strong></summary>

Release installers are built and signed locally; GitHub Actions runs CI validation only and does not store signing certificates or publish releases.

From `scripts`, run `./b` to build `installers\V-Notch-Setup.exe` for the version in `rust/Cargo.toml` (pass `-ReleaseVersion` to override). The builder compiles the pure-Rust native binaries (`V-Notch.exe` and `vnotch-uninstall.exe`), stages the translation and ML runtimes, uses the installed NSIS compiler (or downloads the checksum-verified portable NSIS compiler), writes `.sha256` sidecars and `installers\checksums.txt`, and signs the ECDSA update manifest (`.manifest.json`, `.manifest.sig`) when the private key is present at `..\VNotchReleaseKeys\update-2026-09-private.pem` or `VNOTCH_UPDATE_SIGNING_KEY_PEM_PATH`. If you sign the `.exe` externally after building, re-run `./Sign-UpdateManifest.ps1 -InstallerPath ..\installers\V-Notch-Setup.exe` so the manifest matches the final bytes, and publish GitHub Releases with a lowercase `v<version>` tag (such as `v2.7.0` or `v2.7`) together with `.manifest.json` and `.manifest.sig` so installed `v2.6` clients can auto-update.

Authenticode signing is optional for local builds. To sign the application binaries (`V-Notch.exe`, `uninstall.exe`, `translation\VNotch.Translation.dll`), 7-Zip extractor, and NSIS installer with a personal certificate, set `VNOTCH_CODE_SIGNING_THUMBPRINT` (or pass `-CertificateThumbprint`) for a certificate in `Cert:\CurrentUser\My`, or pass `-CertificatePath` (optionally with `-CertificatePassword` / `VNOTCH_CODE_SIGNING_PFX_PATH`). Add `-RequireAuthenticode` to enforce a Windows-trusted certificate chain.

CI pushes to `development`, `main`, and `master` reuse successful jobs when their tracked inputs, branch, runner image, and UTC day match. Each reuse verifies the original job's successful status through GitHub and checks hashes of its cached artifacts. Native binaries, desktop-integration reports, and other evidence are uploaded into the current run so downstream validation and release downloads keep working. The job summary links to the original run. Missing, invalid, or unverifiable evidence falls back to running the checks.

Native validation tracks Rust workspace sources, locales, assets, shaders, golden fixtures, scripts, and build metadata. Failed jobs do not save reusable results. Secret scanning and pipeline checks always run; pull requests, tags, and standalone desktop runs do not reuse job results. The first run after introducing this mechanism, or changing the workflow/reuse policy, establishes fresh evidence. Successful checks are revalidated at least once per UTC day.

</details>

<details>
<summary><strong>Liquid Glass GPU pipeline and validation</strong></summary>

The notch is included in screenshots and recordings in every theme and view. Ghost (Invisible) mode is the only setting that excludes app windows from supported Windows capture paths. Liquid Glass uses a private window-exclusion list for its own backdrop sampling, so screenshot visibility does not depend on hotkeys or detecting a capture utility. If that backdrop source is unavailable, glass uses a plain material while it recovers. See [screen capture validation](docs/SCREEN_CAPTURE_VALIDATION.md) for coverage and the remaining desktop verification matrix.

Outside Ghost mode, GPU glass uploads the exact Magnifier backdrop crop into a pooled D3D11 texture for blur and refraction. In Ghost mode, GPU glass uses DXGI Desktop Duplication with Windows.Graphics.Capture fallback, D3D11 Dual-Kawase blur, and the refraction/RGB dispersion shader (`Shaders/LiquidGlassRefraction.hlsl`) compiled for D3D11. Blur works in linear light with FP16 intermediate textures, blends between pyramid levels, then resolves to BGRA with stable sub-LSB dither. Working textures grow to a bounded peak capacity and are reused across view transitions; samplers clamp to the active rectangle so smaller views cannot read stale pixels from unused capacity. Only the blur levels in use are allocated. The Ghost-mode capture path keeps desktop pixels in GPU textures throughout processing, presenting directly through the native Direct3D 11 / DXGI / DirectComposition renderer with GPU synchronization queries protecting in-flight frames. The legacy CPU capture/render path remains available as a fallback.

The renderer normally selects the window's monitor adapter. Ultimate GPU mode prefers a discrete adapter for blur and refraction, using DXCore to identify integrated GPUs and DXGI to rank hardware by performance. The Liquid Glass diagnostics identify the shader adapter by name in `renderGpu`. If a hybrid GPU preference selects a discrete GPU that cannot duplicate the display, Windows.Graphics.Capture supplies textures on that device instead. WGC requests borderless-capture access once per process and sets `IsBorderRequired(false)` before starting capture on supported Windows versions. Windows policy or denied consent can still require the border. Target FPS caps capture attempts even during interaction wake-ups and updates WGC's `MinUpdateInterval` live when supported. Actual submissions depend on GPU load and DWM composition; static scenes can reuse a cached frame. Logs distinguish the target, worker loops, captured frames, and compositor submissions. Global capture exclusion is applied only in Ghost mode. Ordinary GPU glass avoids feedback through Magnifier's private exclusion list, including during screenshots and continuous recording. The legacy Liquid Glass capture-hiding value is retained for settings compatibility and does not override Ghost mode. Sampling outside the selected monitor extends its edge pixels. Desktop switches and duplication access loss discard the cached desktop and retry capture; device/adapter failures and a five-second wait without a usable capture use the existing fallback and retry flow. Diagnostic logs identify `DXGI` or `WGC`, the last capture HRESULT, and borderless-access status.

Build the native application with `cargo build --release -p vnotch-app -p vnotch-uninstall` under `rust/` (or run `scripts/b.ps1` for the full installer). The build embeds the HLSL shader sources automatically. Frame cost depends on resolution, blur radius, GPU and driver; no fixed frame-time claim is made.

</details>

<div id="privacy"></div>

## Privacy

V-Notch does not collect telemetry or analytics, or track you. Network requests, local storage paths, third-party media notices, API key handling, and recording detection details are documented in the Privacy Policy and Terms of Service.

[Privacy Policy](docs/PRIVACY_POLICY.md) · [Tiếng Việt](docs/PRIVACY_POLICY_VI.md) · [Terms of Service](docs/TERMS_OF_SERVICE.md) · [Tiếng Việt](docs/TERMS_OF_SERVICE_VI.md) · [Third-Party Notices](docs/THIRD_PARTY_NOTICES.md)

## Star history

Thank you to everyone who has supported V-Notch since the early releases. Your feedback and GitHub stars help keep the project going.

[![Star History Chart](https://api.star-history.com/svg?repos=w0otdev/v-notch&type=Date)](https://star-history.com/#w0otdev/v-notch&Date)

## Other projects by w0otdev

If you like V-Notch, check out other free and open-source Windows utilities by w0otdev:

- **[Vertex](https://github.com/w0otdev/Vertex)**: Minimalist radial wheel file converter for Windows (built with Rust).
- **[Scroll-V](https://github.com/w0otdev/Scroll-V)**: Smooth scrolling utility for Windows applications (built with C#).

## License

V-Notch uses the Apache License 2.0. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](docs/THIRD_PARTY_NOTICES.md).

<p align="center">
  Made by <a href="https://w0otdev.id.vn">w0otdev</a> &amp; <a href="https://github.com/viper1aa">viper1aa</a> ·
  <a href="https://v-notch.vercel.app">Website</a> ·
  <a href="https://github.com/w0otdev/V-Notch">GitHub</a> ·
  <a href="https://www.facebook.com/rain.107/">Facebook</a> ·
  <a href="https://www.paypal.me/PhuocLe678">Donate</a>
</p>
