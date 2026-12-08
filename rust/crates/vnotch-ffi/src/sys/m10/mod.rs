//! OS integration seams for M10 (`MediaEngine`, `WinRT` SMTC, STA UIA/WinEvent, HTTP lyrics/Canvas).

pub(crate) mod artwork_fallback;
pub mod http_pipelines;
pub(crate) mod http_shared;
pub(crate) mod lyrics_providers;
pub(crate) mod lyrics_upstreams;
pub mod session_volume;
pub mod smtc;
pub(crate) mod spotify_canvas;
#[cfg(all(windows, not(miri)))]
pub(crate) mod uia_com;
pub mod uia_winevent;
pub mod volume_pids;
pub(crate) mod window_scan;

pub use http_pipelines::{
    LyricsFetchRequestJson, LyricsSessionHost, MediaEngineConfig, MediaEngineHost, MediaEvent,
    MediaSnapshot, SpotifyCanvasFetchRequestJson, SpotifyCanvasHost, SubtitleConfigJson,
    acquire_media_event_session, create_media_event_session, destroy_media_event_session,
};
pub use session_volume::MediaSessionVolumeHost;
pub use smtc::{SmtcDirtyFlags, SmtcRawSession, TransportAction};
pub use uia_winevent::{BrowserTabAction, StaUiaWorker, VisibleWindowInfo, WinEventCaptionFilter};
pub use volume_pids::resolve_source_process_ids;
