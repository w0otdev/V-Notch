# Code Signing Policy - V-Notch

**Effective date:** December 14, 2026

**Maintainers:** w0otdev & viper1aa  
**Repository:** [github.com/w0otdev/V-Notch](https://github.com/w0otdev/V-Notch)  
**Contact:** [github.com/w0otdev/V-Notch/issues](https://github.com/w0otdev/V-Notch/issues)  

> Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

---

## 1. Purpose and Certificate Governance

Official Windows release binaries and installers for V-Notch are Authenticode-signed using an X.509 code signing certificate issued to **SignPath Foundation** (`CN=SignPath Foundation, O=SignPath Foundation, C=US, S=DE, L=Lewes`).

Private keys are generated and stored exclusively inside SignPath's Hardware Security Module (HSM). Project maintainers have no direct access to the private signing key, and no PFX files or code signing credentials are stored on developer machines or in this repository.

---

## 2. Team Roles and Access Controls

| Role | Assignee | Responsibility |
| --- | --- | --- |
| **Committers & Reviewers** | `w0otdev` (Phuoc Le Huynh Tan), `viper1aa` | Maintain source code, review external pull requests, and merge changes into release branches. |
| **Approvers** | `w0otdev` (Phuoc Le Huynh Tan) | Review and manually authorize release signing requests in SignPath under the `release-signing` policy (`1` required approval). |
| **Submitters (Automated Build System)** | GitHub Actions ([`Release Installer`](../.github/workflows/release.yml)) | Build official artifacts on GitHub-hosted Windows runners and submit signing requests via SignPath's `GitHub.com` trusted build system integration. |

- **Code Review:** External contributions require review and approval by a maintainer before merging into `main` or `master`.
- **Account Security:** Maintainers and approvers protect their GitHub and SignPath accounts with multi-factor authentication (MFA).

---

## 3. Build Provenance and Signing Scope

Official releases are built strictly from public commits in `https://github.com/w0otdev/V-Notch.git` on GitHub-hosted Windows runners. Automated release packaging runs only after `CI` validation succeeds on `main`, `master`, or a stable `v<Version>` tag matching `V-Notch.csproj`.

Before signing, SignPath enforces both trusted build system verification (`GitHub.com`) and origin policy verification against this repository.

### Signed Artifacts

The payload and NSIS installer must use product name `V-Notch` and the same full product version from the original application build. The signing job verifies the prepared payload before adding version resources to unsigned copies of the native files. NSIS compresses the signed files directly.

| Artifact | Configuration Slug | Purpose |
| --- | --- | --- |
| `V-Notch.exe` | [`initial`](../scripts/SignPath-Payload.xml) | Main V-Notch Windows desktop application |
| `vnotch_rust.dll` | [`initial`](../scripts/SignPath-Payload.xml) | Native Rust runtime library |
| `uninstall.exe` | [`initial`](../scripts/SignPath-Payload.xml) | Application uninstaller |
| `V-Notch-Setup.exe`, `V-Notch-Setup-SelfContained.exe` | [`installer`](../scripts/SignPath-Installer.xml) | NSIS release installers (framework-dependent and self-contained) |

- **Post-Signing Verification & Update Integrity:** Before publication, the release workflow runs [`scripts/Assert-SignPathArtifacts.ps1`](../scripts/Assert-SignPathArtifacts.ps1) to confirm valid, timestamped Authenticode signatures with a consistent signer certificate thumbprint across all packaged binaries and installers, writes SHA-256 checksums, and signs separate ECDSA P-256 update manifests in the protected `update-signing` environment.
- **Test Signing Separation:** The `test-signing` policy uses an untrusted self-signed test certificate solely to validate CI/CD pipelines on GitHub-hosted runners. Test-signed artifacts never enter update-manifest signing or public GitHub Release publication.

---

## 4. Privacy and Data Handling

V-Notch is local-first: it contains no telemetry, analytics, advertising, or tracking identifiers, requires no V-Notch account, and operates no backend server of its own.

Outbound network connections occur only for explicit functional or opt-in features (such as GitHub release update and integrity checks, media artwork and lyrics lookup, optional weather forecasts, optional local translation model downloads from Hugging Face, Spotlight currency conversion, or user-configured AI providers). Local storage, encryption, and network destinations are documented in full in the [Privacy Policy](PRIVACY_POLICY.md) ([Tiếng Việt](PRIVACY_POLICY_VI.md)) and [Terms of Service](TERMS_OF_SERVICE.md) ([Tiếng Việt](TERMS_OF_SERVICE_VI.md)).

---

## 5. Verifying Official Releases and Reporting Issues

- Official signed releases are published exclusively on [GitHub Releases](https://github.com/w0otdev/V-Notch/releases).
- You can verify the Authenticode signature in Windows (**Properties → Digital Signatures**, signer: `SignPath Foundation`) and compare installer SHA-256 hashes against the published `checksums.txt` asset.
- Report suspected tampering, security vulnerabilities, or policy issues via [GitHub Issues](https://github.com/w0otdev/V-Notch/issues), or report certificate or policy concerns directly to SignPath at `support@signpath.io`.
