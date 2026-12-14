# V-Notch - Terms of Use

**Effective date:** October 31, 2026
**Maintainer:** w0otdev & viper1aa  
**Project:** https://github.com/w0otdev/V-Notch  
**Applies to:** Official Windows releases and related project materials, subject to the open-source licenses below. This draft, revised December 12, 2026, describes the v2.6.1 source under development. Available features depend on the installed build.

> **Important:** V-Notch is an independent, free and open-source project, not a paid hosted service. This document does not amend Apache-2.0 or third-party licenses, deprive users of mandatory statutory rights, grant rights to third-party content, or establish an authorization from any media service. No clause guarantees protection against a legal claim.

## 1. Scope and assent

These Terms describe the maintainer's official distribution channels, ancillary communications, optional network features, project branding, and general risk allocation to the extent permitted by applicable law. They are presented for your review before installation or use where reasonably practicable. Installing or using the application after being given adequate notice may demonstrate assent where applicable law permits, but browsing or accessing freely licensed source code alone does not create extra restrictions on the open-source license. If you do not agree to any separable terms concerning the maintainer's official distribution, you may stop using official distributions without affecting any independent rights under the open-source license. This is desktop software and does not require a V-Notch account.

## 2. Open-source rights, attribution and branding

The project identifies its own original code as licensed under Apache License 2.0; see [LICENSE](../LICENSE). You may use, modify, fork, redistribute and sell copies of material to which that license validly applies, in source or object form, subject to its conditions. Under Apache-2.0 §4, distributors must provide the license, mark modified files prominently, retain applicable source-form legal notices and reproduce applicable NOTICE attributions where a NOTICE file exists. They are **not** required by Apache-2.0 to retain every original user-interface credit or use a particular product name. This Terms document does not prohibit otherwise licensed redistribution or automatically revoke granted copyright rights. Third-party code, models and assets are subject to their own licenses; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Apache-2.0 §6 does not grant a general trademark license, except reasonable and customary use to describe origin and reproduce required notices. The maintainer claims no trademark registration not actually held. Do not falsely claim to be w0otdev, the original author, an authorized official build or endorsed by the maintainer; distinguish modified builds from the maintainer's official releases. Descriptive references and legally permitted uses are not prohibited. Branding disputes depend on applicable law and actual rights, not a declaration in this document.

The project does not claim copyright ownership in independently owned software, platform trademarks, album art, lyrics, videos, fonts, icons or model weights. Copyright notices identify only material for which the named person actually holds rights.

## 3. Functionality, access and settings

V-Notch may read local Windows media sessions, window titles or browser media URLs, screen pixels needed for a glass effect, clipboard-change events and optional previews, camera frames when activated, file shelf paths, system audio, Bluetooth, hardware utilization and local search metadata. Details, network destinations, log/cache persistence, controls and retention are in [Privacy Policy](PRIVACY_POLICY.md). This document is not itself consent to any optional feature or any processing that requires separate consent under law. Use the app only on devices and accounts you are authorized to access. Be especially careful with shared machines, credentials, camera, clipboard, browser tabs, and sensitive content. Do not post credentials or sensitive information in public issues.

The File Shelf stages references to files and may expose file paths in local settings. Users should keep backups and verify file operations before relying on the tool. Local deletion, uninstall, caches and operating-system backups are not equivalent. Hardware privacy dots provide a convenience indication, not a reliable safety or intrusion-detection guarantee.

**Control Center.** Opening the Network menu can trigger latency checks against the gateway and `1.1.1.1`. Copying the public IP address sends a request to ipify. See [Privacy Policy §4.10](PRIVACY_POLICY.md#410-control-center) for details of these connections and local-only mode.

Change settings only on devices and networks you are authorized to manage. Changing DNS, switching adapters, enabling airplane mode or renewing a DHCP lease can interrupt active connections. Windows may keep the selected settings after you close V-Notch. Internet status, latency and battery readings reflect the information available at the time of the check. Brightness controls depend on monitor and driver support.

**Local translation and summaries.** Models can mistranslate text or omit details from a summary. Check the original before replacing or sharing text. Each model’s license governs use and redistribution of that model.

## 4. External platforms and content

Optional media artwork, lyrics, subtitles, weather and updates may connect directly to providers including GitHub, YouTube/Google, community Piped/Invidious services, SoundCloud, LRCLIB, BetterLyrics, Genius, Spotify, Musixmatch, ipwho.is and Open-Meteo; see the precise inventory in the Privacy Policy. Their services and content are independently operated; their availability, rights and privacy rules may change. The project is not affiliated with or endorsed by Apple, Microsoft, Spotify, Google/YouTube, SoundCloud or other named providers. Brand names are used only as necessary to identify interoperability and third-party services. When online lyrics are enabled, several providers may receive metadata for the same track even after lyrics appear. See [§4.3](PRIVACY_POLICY.md#43-synced-lyrics).

**Spotify Canvas:** The optional implementation described in the Privacy Policy opens a Spotify login and locally protects a Spotify `sp_dc` session cookie with Windows DPAPI; it uses certain unofficial web/player endpoints and may retrieve a third-party-hosted rotating web-player secret. This description is **not** an assertion that Spotify authorized these methods. Spotify's published terms restrict certain scraping, credential access, unauthorized access and copying. User consent, local encryption and a disclaimer do not replace platform permission. The maintainer must independently establish compliance or disable/remove an unauthorized path before distributing it. Never request that users share their session cookie in an issue. Users may disconnect within the app and can separately revoke sessions using Spotify's account-security options. A service provider may restrict access under its own rules, subject to applicable law.

Canvas is **experimental and disabled by default**. Enabling it requires an explicit acknowledgement of the in-app notice before sign-in or Canvas requests are allowed. Upgrading from settings that predate this notice or importing settings requires a new acknowledgement. Turning Canvas off revokes that acknowledgement and cancels app-managed Canvas requests; it does not revoke the Spotify account session. Disconnect separately to remove the locally stored cookie. Read [Spotify's User Guidelines](https://www.spotify.com/us/legal/user-guidelines/); acknowledgement does not authorize scraping or guarantee continued account access.

**YouTube captions and Fair Use:** Caption retrieval uses direct public YouTube caption requests without an authorization from YouTube. The software license does not grant access rights to YouTube or rights to caption content. YouTube's [Terms of Service](https://www.youtube.com/static?template=terms) restrict automated access except for their stated exceptions, including prior written permission. Use captions only when the method of access and the use of content are permitted. Under U.S. law, fair use is evaluated case by case using the applicable factors; other jurisdictions may provide different exceptions. Personal, educational or noncommercial use is not automatically fair use. This notice grants no license, platform permission or immunity from claims. See the [U.S. Copyright Office Fair Use Index](https://www.copyright.gov/fair-use/).

**Media and retrieved assets:** Playback metadata, lyrics, subtitles, thumbnails and Canvas remain subject to their respective owners' rights. A display integration does not grant permission to download, copy, redistribute, modify, commercially exploit or publicly perform third-party material beyond applicable permissions or law. Content owners can submit a detailed claim about material actually hosted or bundled by the project under §10.

**No circumvention:** Neither these Terms nor the open-source grant authorizes unlawful account access, security circumvention or copyright infringement. This statement does not narrow lawful interoperability rights or the separate rights granted by applicable software licenses.

### 4.1 Spotlight AI and your API account

Spotlight AI is optional and connects directly to OpenAI, Google Gemini, Anthropic Claude, or DeepSeek using your own API key and selected model. You must be authorized to use that account and comply with the provider's applicable terms, eligibility requirements, and usage policies. V-Notch does not sell API credits or include a provider subscription. Provider charges, account limits, and model availability are determined by that provider; stopping a response does not guarantee that processing or billing stops immediately.

When you send a message, the app sends your prompt and recent conversation context to the selected provider as described in the Privacy Policy. Submit only content you are entitled to share. The maintainer claims no ownership of your prompts or responses through these Terms; third-party rights and provider terms still apply. AI output may be inaccurate or incomplete. Review it before acting, especially for professional advice, commands, or decisions with significant consequences.

Usage indicators are informational snapshots, not billing statements or spending caps. Token counts refer to the latest request when supplied; available quota headers describe rate limits. Balance retrieval currently supports DeepSeek only. Missing information is hidden, and interrupted responses may have incomplete usage. Your provider's dashboard is the authoritative source for billing and account usage.

Keys and chat history are protected locally with Windows DPAPI, subject to device and account security. Deleting a local key does not revoke it; deleting a local conversation does not delete provider records. Use the provider's account controls for revocation and provider-held data requests. Provider rules are available through [OpenAI](https://openai.com/policies/), [Gemini](https://ai.google.dev/gemini-api/terms), [Anthropic](https://www.anthropic.com/legal/commercial-terms), and [DeepSeek](https://platform.deepseek.com/).

**API Key Disclaimer and Limitation of Liability (Pre-release and Official Releases):**
API keys entered into V-Notch settings (including YouTube Data API, OpenAI, Google Gemini, Anthropic Claude, and DeepSeek) are encrypted and stored locally via Windows DPAPI. V-Notch maintains no intermediary servers, analytics, or telemetry regarding these credentials.
- **Pre-release & Experimental Builds (Pre-release, Alpha, Beta, Nightly, Canary):** These versions are distributed exclusively for testing and debugging. They may contain verbose debug logging, diagnostic dumps, or unvetted experimental code. You test and use pre-release builds entirely at your own risk.
- **Disclaimer of Key Leakage & Financial Liability:** To the maximum extent permitted by applicable law, the maintainer and contributors are fully disclaimed from any liability, claims, or damages arising from: (a) unexpected provider billing charges, credit depletion, or quota exhaustion; (b) credentials exposed via user-side malware, spyware, screen-sharing, or public sharing of log files, settings dumps, or screenshots; (c) memory scraping or local system compromise; or (d) unauthorized third-party distributions or modified forks.
- **User Obligation:** You bear sole responsibility for securing your API accounts by configuring spending limits and rate ceilings within your provider's developer console, and revoking any exposed or compromised keys immediately.

### 4.2 AI disclaimers

**Unofficial packages and account exposure:** To the extent permitted by applicable law and subject to the exceptions in Sections 8–9, w0otdev and contributors are not responsible for exposure, theft or unauthorized use of your account, passwords, session cookies, tokens or API keys, or resulting losses, caused by code or modifications introduced by third parties into packages/distributions that w0otdev has not officially released or confirmed. Use of the V-Notch name, logo or source code does not make a package official. Verify release sources against [w0otdev's official repository](https://github.com/w0otdev/V-Notch) and [Releases page](https://github.com/w0otdev/V-Notch/releases). This provision does not automatically attribute every account incident to the user or packager, excuse independently actionable conduct by w0otdev/contributors, or restrict lawful modification and redistribution under the open-source license.

These notices apply to both pre-release and official releases, subject to the mandatory protections in Sections 8–9.

- **Costs and availability.** V-Notch uses your provider API key and does not supply a subscription, guarantee free or unlimited usage, control provider charges, promise refunds, or guarantee continued account/model access. Review your provider's billing and limits. Cancellation, timeout, a failed response or closing the app may occur after billable processing has started. Repeated sends may incur additional usage.
- **Output and decisions.** AI responses may contain invented facts, unsafe code, misleading instructions or third-party protected material. No accuracy, security, originality or fitness for a particular use is warranted to the extent permitted by law. Responses are not a substitute for qualified professional advice. Independently verify consequential decisions, licenses and code before use; do not treat generated commands as trusted instructions.
- **Security limits.** Limiting requests reduces exposure but does not establish an operating-system sandbox, an independent security certification or immunity to prompt injection, exploits, dependency defects, credential theft or data loss. Tests and dependency scans are limited checks, not guarantees of security or policy compliance.
- **Data and credentials.** Only submit data you are authorized to disclose. Local deletion or cancellation does not guarantee deletion of provider records. Consult the Privacy Policy and provider account controls; V-Notch does not promise provider retention or training behavior beyond the applicable provider terms.
- **Extent of disclaimer.** Subject to Sections 8–9 and applicable law, the maintainer and contributors provide this integration as is and do not assume responsibility for independent provider outages, policy changes, access restrictions or third-party acts merely by offering it. These notices do not excuse the project's own legally actionable conduct, waive mandatory remedies or impose liability on users for events they did not cause. They are not a promise of protection from legal claims or evidence of legal review.

## 5. Updates and distribution integrity

The app may check GitHub Releases for updates if enabled. Downloads/installation require user action as described in the Privacy Policy. The supplied documentation reports signed-manifest verification starting with v1.9.2, but this statement does not prove that every historic binary, manual download, mirror, build pipeline or third-party fork is authenticated. Verify the official repository and installer; Windows SmartScreen and antivirus may provide separate warnings. Do not misrepresent modified builds as official. The maintainer may change, suspend or discontinue future maintenance; no continuing support service or security-update schedule is promised unless separately agreed. This does not waive any duty imposed by applicable law.

## 6. Conduct and legal compliance

You are responsible for ensuring your own use of software and third-party services is lawful and authorized. Do not use the maintainer's identity to distribute malware, impersonate an official release, infringe another person's rights, or obtain unauthorized access. These conduct expectations govern interactions with official project services and branding; they do not override lawful modification or redistribution under Apache-2.0 or other applicable licenses. No user is deemed responsible for another party's independent conduct merely by using the software.

## 7. No paid service, donations and support

The official application is described as free. Voluntary donations, if offered, do not purchase a subscription, warranty, preferential support, or ownership of the software unless clearly stated separately at the donation point. Any separate payment or sponsorship arrangement is governed by its disclosed terms and mandatory consumer law. The maintainer does not promise support, future versions, continuous third-party compatibility or uninterrupted availability.

## 8. Warranties and mandatory protections

To the fullest extent legally permitted, material provided by the maintainer is offered **"AS IS" and "AS AVAILABLE"**, without voluntary warranties of uninterrupted performance, merchantability, fitness for a particular purpose or noninfringement. Technical effects can interfere with GPU drivers, window managers, system volume, camera access or file workflows. Back up important data and assess suitability before use. Third-party content and services are not maintained by the project. **Nothing here excludes, limits or disclaims a warranty, remedy, product-safety obligation, duty of care or other right that cannot legally be excluded**, including applicable rights of consumers.

## 9. Liability and indemnification

To the maximum extent allowed by applicable law, the maintainer and contributors are not liable for indirect, incidental, special, exemplary or consequential losses arising from use of official distributions, where exclusion of these categories is legally permitted (including, without limitation, third-party API billing charges, quota depletion, credentials exposed in user environments, or liabilities stemming from testing pre-release software). The maintainer does not assume responsibility for independent provider outages or another party's acts solely by describing integration. **This does not exclude liability for fraud, deliberate misconduct, gross negligence where exclusion is forbidden, death/personal injury where exclusion is forbidden, violation of mandatory data-protection or consumer rights, or any liability that applicable law makes non-excludable.** There is no claim that liability is automatically zero merely because the software is free. Any enforceable liability limits must be determined by the governing law and circumstances; these Terms set no blanket zero-currency cap.

For a third-party claim caused by your intentional unlawful impersonation of the official project or your material infringement through a redistribution under your control, you may be responsible for losses legally attributable to your conduct as determined by applicable law. This provision is **not** a blanket duty to defend or indemnify the maintainer for ordinary use, the maintainer's negligence, a platform's actions or allegations not caused by your conduct. Nothing alters third-party license indemnity provisions, if any.

## 10. Copyright, asset and security complaints

The developer does not host File Shelf user files. For allegedly infringing code or assets **actually included** in the official repository or releases, provide the work claimed, ownership/authority, exact repository path or release, the allegedly infringing content, an explanation and a safe private reply channel. Use [GitHub Issues](https://github.com/w0otdev/V-Notch/issues) for non-sensitive notices and GitHub's copyright reporting process when appropriate. Do not publish passwords, tokens, private documents or exploit details in a public issue. We will review substantiated reports and consider removal, replacement, attribution, clarification or other appropriate measures; no automatic promise of a particular outcome or statutory safe harbor is made. For vulnerabilities, use a verified private channel if one is published on the repository or maintainer profile; absent one, do not post exploit details publicly.

## 11. Privacy

[Privacy Policy](PRIVACY_POLICY.md) explains feature-specific data processing, including independent recipients, local logging and user controls. It is a notice, not a waiver of statutory rights. If it conflicts with this document on factual data practices, correct the inconsistency rather than assuming one text validates undisclosed processing. Users must not disclose private credentials to public GitHub Issues.

## 12. Changes and discontinuation

Changes will have an updated effective date and be published on the repository; material changes should also be announced through release notes or an appropriate in-app notice where practical. A modification cannot retroactively remove existing Apache-2.0 grants or mandatory statutory rights. Continued use alone does not constitute consent where affirmative consent is required. If the developer discontinues official builds, existing lawful open-source rights survive according to their own licenses.

## 13. Applicable law, disputes and jurisdiction

**No specific country, city, exclusive forum or arbitration scheme has been selected or represented as binding by this document.** Governing law and competent courts are determined by applicable conflict-of-laws, procedural, consumer and other mandatory rules, taking into account the parties and dispute. The parties may attempt good-faith informal resolution through appropriate project contact, but this is voluntary, not a mandatory waiting period or barrier to filing a lawful complaint or claim. In particular, users retain any mandatory protections of their place of habitual residence or another applicable jurisdiction. The maintainer may publish a future legally reviewed forum clause prospectively with proper notice; this version does not invent their domicile.

## 14. Interpretation and severability

If a provision is unenforceable, only the affected part is disregarded to the extent law permits; the remainder continues where independently meaningful. Failure to assert a right once is not necessarily a waiver. No purported assignment of individual contributors' or third parties' intellectual-property rights occurs here. Apache-2.0 and other applicable component licenses govern licensed material; mandatory law prevails over conflicting contract terms. This text does not make unsupported claims that one translated version is legally controlling in every jurisdiction. English and Vietnamese versions are intended to communicate materially equivalent terms; a discrepancy must be corrected and applicable law determines interpretation. These Terms do not replace an expressly agreed separate agreement concerning services or donations.

## 15. Contact and document history

Official repository: https://github.com/w0otdev/V-Notch  
General contact: https://github.com/w0otdev/V-Notch/issues (public; do not share secrets).  
Effective October 31, 2026. Review earlier versions using repository history. This document is a project publication draft, not a representation of legal counsel's approval or audited binary behavior.
