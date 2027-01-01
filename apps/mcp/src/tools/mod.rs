//! Tool definitions and execution for the MCP server.
//!
//! * [`standard`] provides the seven built-in `harmion_*` tools over the App API.
//! * [`interpreter`] converts cataloged Interpreter manifests into dynamic
//!   `interp_*` tools and maps `interpreter-call` responses to MCP results.
//!
//! Node access is abstracted through [`HarmionDataApi`] so the handlers can be
//! tested with mocks; [`Client`] implements it with the real App API methods.

use std::future::Future;
use std::pin::Pin;

use harmion_client::protocol::SaveRequest;
use harmion_client::protocol::domain::ContentId;
use harmion_client::protocol::query::{Condition, QueryCursor};
use harmion_client::protocol::search::{SearchCursor, SearchField, SearchPage};
use harmion_client::{Client, Error as ClientError, QueryPage};

pub mod interpreter;
pub mod standard;

/// Boxed future used by [`HarmionDataApi`] so the trait stays object-safe.
pub type DataFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ClientError>> + Send + 'a>>;

/// App API calls used by the standard `harmion_*` tools.
pub trait HarmionDataApi: Send + Sync {
    fn search(
        &self,
        text: String,
        fields: Option<Vec<SearchField>>,
        condition: Condition,
        limit: u32,
    ) -> DataFuture<'_, SearchPage>;
    fn search_next(&self, cursor: SearchCursor, limit: u32) -> DataFuture<'_, SearchPage>;
    fn get(&self, content_id: ContentId, read_only: bool) -> DataFuture<'_, serde_json::Value>;
    fn query(&self, condition: Condition, limit: u32, read_only: bool)
    -> DataFuture<'_, QueryPage>;
    fn query_next(
        &self,
        cursor: QueryCursor,
        limit: u32,
        read_only: bool,
    ) -> DataFuture<'_, QueryPage>;
    fn save(&self, request: SaveRequest) -> DataFuture<'_, serde_json::Value>;
}

impl HarmionDataApi for Client {
    fn search(
        &self,
        text: String,
        fields: Option<Vec<SearchField>>,
        condition: Condition,
        limit: u32,
    ) -> DataFuture<'_, SearchPage> {
        Box::pin(
            async move { Client::search(self, &text, fields.as_deref(), condition, limit).await },
        )
    }

    fn search_next(&self, cursor: SearchCursor, limit: u32) -> DataFuture<'_, SearchPage> {
        Box::pin(async move { Client::search_next(self, cursor, limit).await })
    }

    fn get(&self, content_id: ContentId, read_only: bool) -> DataFuture<'_, serde_json::Value> {
        Box::pin(async move {
            if read_only {
                Client::get_read_only(self, content_id).await
            } else {
                Client::get(self, content_id).await
            }
        })
    }

    fn query(
        &self,
        condition: Condition,
        limit: u32,
        read_only: bool,
    ) -> DataFuture<'_, QueryPage> {
        Box::pin(async move {
            if read_only {
                Client::query_read_only(self, condition, limit).await
            } else {
                Client::query(self, condition, limit).await
            }
        })
    }

    fn query_next(
        &self,
        cursor: QueryCursor,
        limit: u32,
        read_only: bool,
    ) -> DataFuture<'_, QueryPage> {
        Box::pin(async move {
            if read_only {
                Client::query_next_read_only(self, cursor, limit).await
            } else {
                Client::query_next(self, cursor, limit).await
            }
        })
    }

    fn save(&self, request: SaveRequest) -> DataFuture<'_, serde_json::Value> {
        Box::pin(async move { Client::save(self, &request).await })
    }
}
