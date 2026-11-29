//! Minimal frozen ABI 2.1 compatibility shims directly called by `M10_MediaLyricsBaselineTests.cs`.

pub mod lyrics;
pub mod media;
pub mod media_policy;
pub mod providers;

pub use lyrics::*;
pub use media::*;
pub use media_policy::*;
pub use providers::*;
