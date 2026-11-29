//! Minimal frozen ABI 2.1 compatibility shims directly called by `M10_MediaLyricsBaselineTests.cs`.

pub mod lyrics;
pub mod media;
pub mod media_policy;
mod pip_wtscanner;
mod providers;

pub use lyrics::*;
pub use media::*;
pub use media_policy::*;
pub use pip_wtscanner::*;
pub use providers::*;
