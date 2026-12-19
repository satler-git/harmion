//! Typed reads of App API view and receipt JSON.
use crate::{
    Client, Error, QueryPage,
    protocol::{
        self, ConflictView, ReadView, SaveRequest, SaveResult,
        domain::ContentId,
        query::{Condition, QueryCursor},
    },
};

/// One Query page decoded into protocol read views.
pub struct ViewPage {
    pub items: Vec<ReadView>,
    pub next: Option<QueryCursor>,
}

fn decode_page(page: QueryPage) -> Result<ViewPage, Error> {
    let items = page
        .items
        .iter()
        .map(protocol::decode_read_view)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::InvalidResponse)?;
    Ok(ViewPage {
        items,
        next: page.next,
    })
}

impl Client {
    /// `get` in the protocol `ReadView` shape. The view carries its edit token.
    pub async fn get_view(&self, content: ContentId) -> Result<ReadView, Error> {
        let value = self.get(content).await?;
        protocol::decode_read_view(&value).map_err(|_| Error::InvalidResponse)
    }

    /// Display-only `get`; the returned view has no edit token.
    pub async fn get_view_read_only(&self, content: ContentId) -> Result<ReadView, Error> {
        let value = self.get_read_only(content).await?;
        protocol::decode_read_view(&value).map_err(|_| Error::InvalidResponse)
    }

    /// Save and decode the receipt into the protocol `SaveResult` shape.
    pub async fn save_result(&self, request: &SaveRequest) -> Result<SaveResult, Error> {
        let value = self.save(request).await?;
        protocol::decode_save_result(&value).map_err(|_| Error::InvalidResponse)
    }

    pub async fn query_views(&self, condition: Condition, limit: u32) -> Result<ViewPage, Error> {
        decode_page(self.query(condition, limit).await?)
    }

    pub async fn query_views_read_only(
        &self,
        condition: Condition,
        limit: u32,
    ) -> Result<ViewPage, Error> {
        decode_page(self.query_read_only(condition, limit).await?)
    }

    pub async fn query_views_next(
        &self,
        cursor: QueryCursor,
        limit: u32,
    ) -> Result<ViewPage, Error> {
        decode_page(self.query_next(cursor, limit).await?)
    }

    pub async fn query_views_next_read_only(
        &self,
        cursor: QueryCursor,
        limit: u32,
    ) -> Result<ViewPage, Error> {
        decode_page(self.query_next_read_only(cursor, limit).await?)
    }

    /// Decode the conflict view returned by `get_conflicts`.
    pub async fn conflicts(&self, content: ContentId) -> Result<ConflictView, Error> {
        let value = self.call("conflicts", &content.0).await?;
        protocol::decode_conflict_view(&value).map_err(|_| Error::InvalidResponse)
    }

    /// Decode the management view returned by `inspect` (used for merge input).
    pub async fn inspect(&self, content: ContentId) -> Result<ConflictView, Error> {
        let value = self.call("inspect", &content.0).await?;
        protocol::decode_conflict_view(&value).map_err(|_| Error::InvalidResponse)
    }
}
