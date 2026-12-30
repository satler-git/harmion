//! Test helper: an owner management endpoint over a real UDS server.
#![allow(dead_code)]

pub mod raw;

use harmion_client::{Error as ClientError, ManagementClient, OwnerSigner};
use harmion_domain::ContentId;
use harmion_net_native::{
    NativeTransport, SharedStore, management, management_server, tls::TlsIdentity,
};
use harmion_node::membership_state::MembershipSigner;
use harmion_protocol::{PeerRegistration, resolution::MergeInputRequest};
use harmion_store_sqlite::SqliteStore;
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::{sync::watch, task::JoinHandle};

static NEXT: AtomicU64 = AtomicU64::new(0);

pub struct OwnerApi {
    client: ManagementClient,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
    path: PathBuf,
}

impl OwnerApi {
    pub async fn start(
        store: SharedStore<SqliteStore>,
        tls: Arc<TlsIdentity>,
        registration: PeerRegistration,
        membership_signer: Option<Arc<MembershipSigner>>,
    ) -> Self {
        let path = std::env::temp_dir().join(format!(
            "harmion-owner-{}-{}.sock",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let transport = Arc::new(NativeTransport {
            membership_signer,
            tls,
            iroh: None,
            signed_https_roots: Vec::new(),
        });
        let context = Arc::new(management::Context::new(store, transport, registration));
        let (stop, receiver) = watch::channel(false);
        let task = tokio::spawn(async move {
            let _ = management_server::serve(listener, context, receiver).await;
        });
        Self {
            client: ManagementClient::unix(&path),
            stop,
            task,
            path,
        }
    }

    pub fn management(&self) -> &ManagementClient {
        &self.client
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub async fn call(&self, operation: &str, body: &[u8]) -> Result<Value, ClientError> {
        self.client.call(operation, body).await
    }

    pub async fn call_owner(
        &self,
        operation: &str,
        body: &[u8],
        target: Option<[u8; 32]>,
        session: Option<[u8; 32]>,
        signer: &dyn OwnerSigner,
    ) -> Result<Value, ClientError> {
        self.client
            .call_owner(operation, body, target, session, signer)
            .await
    }

    pub async fn inspect(&self, content: ContentId) -> Result<Value, ClientError> {
        self.call("inspect", &content.0).await
    }

    pub async fn merge_plan(
        &self,
        request: MergeInputRequest,
    ) -> Result<harmion_protocol::resolution::MergePlan, ClientError> {
        self.client.merge_plan(request).await
    }
}

impl Drop for OwnerApi {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}
