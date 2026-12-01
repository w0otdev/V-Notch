//! M01 Foundation pure-safe algorithms: math, springs, motion, particles,
//! visualizer layout, Thinking/Agent orb geometry, `NumberFlow`, Markdown IR,
//! UI control formatting, keyword trie, and catalog matching.

pub mod catalog;
pub mod catalog_match;
pub mod controls;
pub mod markdown;
pub mod math;
pub mod numberflow;
pub mod orb;
pub mod particles;
pub mod text_policy;
pub mod trie;
pub mod visualizer;

#[cfg(test)]
pub(super) fn miri_safe_proptest_config() -> proptest::test_runner::Config {
    #[cfg(miri)]
    {
        proptest::test_runner::Config {
            cases: 8,
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        }
    }
    #[cfg(not(miri))]
    {
        proptest::test_runner::Config::default()
    }
}
