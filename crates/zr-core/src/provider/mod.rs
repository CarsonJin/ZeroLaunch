//! Result providers: pure data structures and logic only. Anything that
//! touches the OS (Start Menu enumeration, real cmd launch, Everything IPC)
//! lives in `zr-win` behind the traits in [`crate::platform`].

pub mod apps;
pub mod cmd;
pub mod expr;
pub mod files;

use crate::model::ResultItem;

/// What a provider receives for one query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRequest {
    pub query: String,
    /// Maximum rows this provider may return.
    pub max_results: usize,
    /// Monotonic request id used by the app layer to drop stale async responses.
    pub generation: u64,
}

/// Rows produced by a provider, tagged with the request id they answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResponse {
    pub generation: u64,
    pub items: Vec<ResultItem>,
}

/// Common provider contract (implementations may wrap pure logic or platform
/// services; `query` must not panic).
pub trait Provider {
    /// Stable provider name for logs/tests (`"apps"`, `"files"`, ...).
    fn name(&self) -> &'static str;

    /// Produces result rows for `request`.
    fn query(&mut self, request: &SearchRequest) -> SearchResponse;
}
