//! Frozen ABI 2.1 UTF-16 compatibility shims exercised by `M09_SpotlightBaselineTests.cs` until Gate C cutover.

pub mod ai;
mod providers;
pub mod search_ranker;

pub use ai::*;
pub use providers::*;
pub use search_ranker::*;
