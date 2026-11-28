//! OS integration seams for M10 (`MediaEngine`, `WinRT` SMTC, STA UIA/WinEvent, HTTP lyrics/Canvas).

pub mod http_pipelines;
pub mod smtc;
pub mod uia_winevent;

pub use http_pipelines::{
    LyricsFetchRequestJson, LyricsSessionHost, MediaEngineConfig, MediaEngineHost, MediaEvent,
    MediaSnapshot, SpotifyCanvasFetchRequestJson, SpotifyCanvasHost, SubtitleConfigJson,
    acquire_media_event_session, create_media_event_session, destroy_media_event_session,
};
pub use smtc::{SmtcDirtyFlags, SmtcRawSession, TransportAction};
pub use uia_winevent::{BrowserTabAction, StaUiaWorker, VisibleWindowInfo, WinEventCaptionFilter};
