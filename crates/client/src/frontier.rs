//! Typed access to the sync frontier App API.
pub use crate::protocol::frontier::FrontierWait;
use crate::{
    Client, Error,
    protocol::frontier::{Frontier, FrontierWaitRequest, decode_frontier, decode_frontier_wait},
};

impl Client {
    /// Read the local node's committed acceptance-log frontier.
    pub async fn frontier(&self) -> Result<Frontier, Error> {
        let value = self.call("frontier", &[]).await?;
        decode_frontier(&value).map_err(|_| Error::InvalidResponse)
    }

    /// Wait until this node has accepted `frontier`. `timeout_ms` is 0..=30000;
    /// `None` uses the node default (10 seconds).
    pub async fn frontier_wait(
        &self,
        frontier: &Frontier,
        timeout_ms: Option<u64>,
    ) -> Result<FrontierWait, Error> {
        let body = FrontierWaitRequest {
            frontier: *frontier,
            timeout_ms,
        }
        .encode_json()
        .map_err(|_| Error::InvalidRequest)?;
        let value = self.call("frontier-wait", &body).await?;
        decode_frontier_wait(&value).map_err(|_| Error::InvalidResponse)
    }
}
