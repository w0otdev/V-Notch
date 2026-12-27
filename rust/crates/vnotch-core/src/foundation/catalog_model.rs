//! Shared query, result, and selection state for catalog schemas.

use serde::{Deserialize, Serialize};

use crate::VnCoreError;

/// Catalog response schema kind matching `vn_catalog_select_utf8`.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CatalogKind {
    /// Generic Spotify/Musixmatch recursive response.
    SpotifyGeneric = 0,
    /// Spotify Pathfinder track ID + cover art.
    SpotifyPathfinderId = 1,
    /// iTunes search result list.
    ItunesArtists = 2,
    /// `NetEase` song search response.
    NetEaseId = 3,
    /// Kugou lyrics candidate list.
    KugouKey = 4,
    /// QQ Music song list.
    QqSongMid = 5,
    /// Deezer track detail / search response.
    DeezerArtists = 6,
    /// Spotify Pathfinder formatted display artists + cover art.
    SpotifyPathfinderDisplay = 7,
}

impl TryFrom<i32> for CatalogKind {
    type Error = VnCoreError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::SpotifyGeneric),
            1 => Ok(Self::SpotifyPathfinderId),
            2 => Ok(Self::ItunesArtists),
            3 => Ok(Self::NetEaseId),
            4 => Ok(Self::KugouKey),
            5 => Ok(Self::QqSongMid),
            6 => Ok(Self::DeezerArtists),
            7 => Ok(Self::SpotifyPathfinderDisplay),
            _ => Err(VnCoreError::InvalidArg("unknown CatalogKind")),
        }
    }
}

/// Query parameters for [`catalog_select`](crate::foundation::catalog::catalog_select).
#[derive(Debug, Clone, Copy, Default)]
pub struct CatalogQuery<'a> {
    /// Expected track title.
    pub title: &'a str,
    /// Expected artist name.
    pub artist: &'a str,
    /// Expected album name (optional).
    pub album: &'a str,
    /// Target track duration in milliseconds.
    pub target_ms: i64,
    /// Optional auxiliary JSON context payload (used by Deezer `kind = 6`).
    pub context_bytes: &'a [u8],
    /// Context entry ID to match inside `context_bytes`.
    pub context_id: i64,
}

/// Selected catalog match result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSelection {
    /// Primary selected text (track ID, songmid, or formatted artists).
    pub text: String,
    /// Secondary key (cover art URL or Kugou access key).
    pub key: String,
    /// Numeric track ID (`NetEase` `kind = 3`).
    pub id: i64,
    /// Root API `"code"` field (`0` if absent).
    pub api_code: i32,
    /// Winning candidate score (`i32::MIN` or `0` if none matched).
    pub score: i32,
}

pub(super) struct RelaxedAccumulator<'a> {
    pub(super) best_text: String,
    pub(super) best_key: String,
    pub(super) best_score: i32,
    pub(super) expected_title: &'a str,
    pub(super) expected_artist: &'a str,
    pub(super) title_finder: memchr::memmem::Finder<'a>,
    pub(super) artist_finder: memchr::memmem::Finder<'a>,
    pub(super) target_ms: i64,
}
