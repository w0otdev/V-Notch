//! Atom/GitHub release feed parsing, `SemVer` comparison, changelog merging, and signed manifest security.

pub mod announcements;
pub mod changelog;
pub mod feed;
pub mod security;
pub mod version;

pub use announcements::{
    ANNOUNCEMENTS_CACHE_SCHEMA_VERSION, ANNOUNCEMENTS_CACHE_TTL_SECS, AnnouncementsCache,
    MAX_ANNOUNCEMENTS_HTML_BYTES, MAX_PINNED_ANNOUNCEMENTS, MAX_SEEN_ANNOUNCEMENT_IDS,
    OFFICIAL_DISCUSSIONS_URL, PinnedAnnouncement, is_official_discussion_url,
    is_official_discussions_page_url, merge_seen_announcement_ids, parse_pinned_discussions_html,
    select_unseen_announcements,
};
pub use changelog::{
    ChangelogEntry, ChangelogMergeRequest, ChangelogMergeState, ChangelogSnapshot,
};
pub use feed::{
    AtomFeedEntry, MAX_RELEASE_RESPONSE_BYTES, ReleaseAsset, ReleaseInfo,
    SELF_CONTAINED_SETUP_NAME, SETUP_NAME, html_to_markdown, normalize_tag_to_version,
    parse_atom_feed, parse_atom_feed_to_json, parse_atom_releases, parse_github_releases_json,
    select_release_assets,
};
pub use security::{
    MANIFEST_SIGNATURE_BYTES, MANIFEST_SUFFIX, MAXIMUM_INSTALLER_BYTES, MAXIMUM_MANIFEST_BYTES,
    ManifestVerifyContext, ManifestVerifyInput, SIGNATURE_SUFFIX, SignedUpdateManifest,
    UPDATE_CACHE_SCHEMA_VERSION, UpdateCheckCache, UpdateSecurityPolicy, clamp_retry_after_seconds,
    compute_sha256_hex, encode_upper_hex, evaluate_allowlist, hashes_match_constant_time,
    is_approved_update, is_official_release_url, is_trusted_release_redirect, is_valid_sha256_hex,
    normalize_thumbprint, validate_manifest_metadata, validate_manifest_sizes,
    verify_signed_manifest,
};
pub use version::{
    ParsedReleaseVersion, ReleaseVersion, compare_versions, try_parse_release_version,
};
