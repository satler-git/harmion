//! Production node adapters backed by [`ClientFactory`].
//!
//! Each App API call builds a fresh [`Client`] from the shared factory. A
//! long-running `interpreter-watch` or `interpreter-call` therefore never
//! blocks another tool call or `interpreter-cancel`; every client still loads
//! credentials through the process-wide [`RefreshGate`](harmion_client::RefreshGate).

use harmion_client::protocol::SaveRequest;
use harmion_client::protocol::domain::ContentId;
use harmion_client::protocol::interpreter::{
    CallRequest, CallResponse, CancelResponse, InvocationId, ListResponse, ProviderDescription,
    ProviderId, WatchRequest, WatchResponse,
};
use harmion_client::protocol::query::{Condition, QueryCursor};
use harmion_client::protocol::search::{SearchCursor, SearchField, SearchPage};
use harmion_client::{Client, Error as ClientError, QueryPage};

use crate::auth::ClientFactory;
use crate::catalog::{ApiFuture, InterpreterApi};
use crate::tools::{DataFuture, HarmionDataApi};

/// [`HarmionDataApi`] that creates an independent [`Client`] per call.
#[derive(Clone)]
pub struct FactoryDataApi {
    factory: ClientFactory,
}

impl FactoryDataApi {
    pub fn new(factory: ClientFactory) -> Self {
        Self { factory }
    }

    fn client(&self) -> Result<Client, ClientError> {
        self.factory.client()
    }
}

impl HarmionDataApi for FactoryDataApi {
    fn search(
        &self,
        text: String,
        fields: Option<Vec<SearchField>>,
        condition: Condition,
        limit: u32,
    ) -> DataFuture<'_, SearchPage> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move {
            Client::search(&client, &text, fields.as_deref(), condition, limit).await
        })
    }

    fn search_next(&self, cursor: SearchCursor, limit: u32) -> DataFuture<'_, SearchPage> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move { Client::search_next(&client, cursor, limit).await })
    }

    fn get(&self, content_id: ContentId, read_only: bool) -> DataFuture<'_, serde_json::Value> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move {
            if read_only {
                Client::get_read_only(&client, content_id).await
            } else {
                Client::get(&client, content_id).await
            }
        })
    }

    fn query(
        &self,
        condition: Condition,
        limit: u32,
        read_only: bool,
    ) -> DataFuture<'_, QueryPage> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move {
            if read_only {
                Client::query_read_only(&client, condition, limit).await
            } else {
                Client::query(&client, condition, limit).await
            }
        })
    }

    fn query_next(
        &self,
        cursor: QueryCursor,
        limit: u32,
        read_only: bool,
    ) -> DataFuture<'_, QueryPage> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move {
            if read_only {
                Client::query_next_read_only(&client, cursor, limit).await
            } else {
                Client::query_next(&client, cursor, limit).await
            }
        })
    }

    fn save(&self, request: SaveRequest) -> DataFuture<'_, serde_json::Value> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move { Client::save(&client, &request).await })
    }
}

/// [`InterpreterApi`] that creates an independent [`Client`] per call.
#[derive(Clone)]
pub struct FactoryInterpreterApi {
    factory: ClientFactory,
}

impl FactoryInterpreterApi {
    pub fn new(factory: ClientFactory) -> Self {
        Self { factory }
    }

    fn client(&self) -> Result<Client, ClientError> {
        self.factory.client()
    }
}

impl InterpreterApi for FactoryInterpreterApi {
    fn list(&self) -> ApiFuture<'_, ListResponse> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move { client.interpreter_list().await })
    }

    fn describe(&self, provider_id: ProviderId) -> ApiFuture<'_, ProviderDescription> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move { client.interpreter_describe_provider(provider_id).await })
    }

    fn watch(&self, request: WatchRequest) -> ApiFuture<'_, WatchResponse> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move { client.interpreter_watch(&request).await })
    }

    fn call(&self, request: CallRequest) -> ApiFuture<'_, CallResponse> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move { client.interpreter_call(&request).await })
    }

    fn cancel(&self, invocation_id: InvocationId) -> ApiFuture<'_, CancelResponse> {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        Box::pin(async move { client.interpreter_cancel(invocation_id).await })
    }
}
