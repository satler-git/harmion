//! Authenticated QUIC streams carrying the same Peer messages as HTTPS.
use crate::{Error, SharedStore, sync::PeerTransport, transport};
use harmion_node::{
    membership::{self, Peer, PeerKey},
    storage::{Identity, Store},
};
use harmion_protocol::*;
use iroh::{Endpoint, EndpointAddr, EndpointId};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{
    sync::{Semaphore, watch},
    time::timeout,
};

pub const ALPN: &[u8] = b"harmion/peer/1";
const DEADLINE: Duration = Duration::from_secs(30);

/// Explicit relay and discovery policy. Public lookup uses n0 DNS/Pkarr;
/// disabling it requires an out-of-band route hint in the approved Peer.
pub async fn bind(
    secret: [u8; 32],
    relay_urls: Option<Vec<String>>,
    public_lookup: bool,
) -> Result<Endpoint, Error> {
    let mode = match relay_urls {
        None => iroh::RelayMode::Default,
        Some(urls) if urls.is_empty() => iroh::RelayMode::Disabled,
        Some(urls) => iroh::RelayMode::custom(
            urls.into_iter()
                .map(|u| u.parse::<iroh::RelayUrl>().map_err(transport))
                .collect::<Result<Vec<_>, _>>()?,
        ),
    };
    let builder = if public_lookup {
        Endpoint::builder(iroh::endpoint::presets::N0)
    } else {
        iroh::endpoint::Builder::empty().crypto_provider(Arc::new(crate::crypto_provider()))
    };
    builder
        .secret_key(iroh::SecretKey::from_bytes(&secret))
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(mode)
        .bind()
        .await
        .map_err(transport)
}

#[derive(Clone)]
pub struct IrohTransport {
    pub endpoint: Endpoint,
}

// Closing on cancellation also bounds connections whose response was never read.
struct Connection(iroh::endpoint::Connection);
impl Drop for Connection {
    fn drop(&mut self) {
        self.0.close(0u32.into(), b"request complete");
    }
}

impl PeerTransport for IrohTransport {
    async fn exchange(
        &self,
        local: Identity,
        peer: &Peer,
        command: PeerCommand,
    ) -> Result<PeerReply, Error> {
        let mut session = IrohSession::new(self, local, peer)?;
        session.run(command).await
    }
    fn session(&self, local: Identity, peer: Peer) -> Result<impl crate::sync::PeerSession, Error> {
        IrohSession::new(self, local, &peer)
    }
}

/// Connection-reuse scope for one synchronization round against one approved
/// iroh peer. The QUIC connection is opened lazily, reused for each exchange,
/// discarded on error, and closed when the scope is dropped.
pub struct IrohSession {
    endpoint: Endpoint,
    id: EndpointId,
    address: EndpointAddr,
    local: Identity,
    peer: Peer,
    connection: Option<Connection>,
    #[cfg(test)]
    connects: u32,
}

impl IrohSession {
    pub fn new(carrier: &IrohTransport, local: Identity, peer: &Peer) -> Result<Self, Error> {
        let PeerKey::Iroh(key) = peer.key else {
            return Err(harmion_node::Error::IdentityMismatch.into());
        };
        let id = EndpointId::from_bytes(&key).map_err(transport)?;
        let mut address = EndpointAddr::new(id);
        // Empty hint uses configured address lookup. A relay hint is routing only,
        // never authority to change the approved remote public key.
        if !peer.endpoint.is_empty() {
            address = address.with_relay_url(peer.endpoint.parse().map_err(transport)?);
        }
        Ok(Self {
            endpoint: carrier.endpoint.clone(),
            id,
            address,
            local,
            peer: peer.clone(),
            connection: None,
            #[cfg(test)]
            connects: 0,
        })
    }

    async fn connect(&self) -> Result<Connection, Error> {
        let connection = Connection(
            self.endpoint
                .connect(self.address.clone(), ALPN)
                .await
                .map_err(transport)?,
        );
        if connection.0.remote_id() != self.id {
            return Err(Error::InvalidResponse);
        }
        Ok(connection)
    }

    async fn exchange_command(&mut self, command: PeerCommand) -> Result<PeerReply, Error> {
        if self
            .connection
            .as_ref()
            .is_none_or(|connection| connection.0.close_reason().is_some())
        {
            self.connection = None;
            self.connection = Some(self.connect().await?);
            #[cfg(test)]
            {
                self.connects += 1;
            }
        }
        let connection = self.connection.as_ref().expect("connection established");
        let opened = connection.0.open_bi().await;
        let (mut send, mut recv) = match opened {
            Ok(pair) => pair,
            Err(error) => {
                self.connection = None;
                return Err(transport(error));
            }
        };
        let bytes = encode_peer_request(&PeerRequest {
            cluster: self.local.cluster,
            node: self.local.node,
            command,
        })?;
        let result = async {
            send.write_all(&bytes).await.map_err(transport)?;
            send.finish().map_err(transport)?;
            let response =
                decode_peer_response(&recv.read_to_end(MAX_PEER_BYTES).await.map_err(transport)?)?;
            if response.cluster != self.local.cluster || response.node != self.peer.node {
                return Err(Error::InvalidResponse);
            }
            if let PeerReply::Rejected { update_id, reason } = response.reply {
                return Err(Error::RemoteRejected { update_id, reason });
            }
            Ok(response.reply)
        }
        .await;
        if result.is_err() {
            self.connection = None;
        }
        result
    }

    async fn run(&mut self, command: PeerCommand) -> Result<PeerReply, Error> {
        timeout(DEADLINE, self.exchange_command(command))
            .await
            .map_err(|_| Error::Timeout)?
    }
}

impl crate::sync::PeerSession for IrohSession {
    fn exchange(
        &mut self,
        command: PeerCommand,
    ) -> impl Future<Output = Result<PeerReply, Error>> + Send {
        self.run(command)
    }
}

/// Endpoint must advertise ALPN and be configured by the host for discovery and
/// relay policy. No address or key is learned from unauthenticated request fields.
pub async fn serve<S: Store + Send + 'static>(
    endpoint: Endpoint,
    store: SharedStore<S>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    let slots = Arc::new(Semaphore::new(16));
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        let incoming = tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() { break; }
                continue;
            },
            Some(_) = tasks.join_next(), if !tasks.is_empty() => continue,
            incoming = endpoint.accept() => match incoming { Some(incoming) => incoming, None => break },
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let store = store.clone();
        tasks.spawn(async move {
            let _permit = permit;
            let result = timeout(DEADLINE, async {
                let connection = Connection(incoming.await.map_err(transport)?);
                let key = PeerKey::Iroh(*connection.0.remote_id().as_bytes());
                // A round reuses one connection for several sequential
                // exchanges, each on its own bidirectional stream.
                loop {
                    let (mut send, mut recv) = match connection.0.accept_bi().await {
                        Ok(pair) => pair,
                        Err(error) => {
                            tracing::debug!(%error, "peer iroh connection ended");
                            break;
                        }
                    };
                    let request = decode_peer_request(
                        &recv.read_to_end(MAX_PEER_BYTES).await.map_err(transport)?,
                    )?;
                    if let PeerCommand::MembershipAccept(page) = &request.command {
                        crate::peer::validate_membership_page(page)?;
                    }
                    let node = request.node;
                    let synced = crate::peer::is_sync_command(&request.command);
                    let key = key.clone();
                    let handled = store
                        .run_notifying(
                            matches!(
                                &request.command,
                                PeerCommand::Accept(_) | PeerCommand::MembershipAccept(_)
                            ),
                            move |s| membership::handle(s, &key, &request),
                        )
                        .await;
                    if handled.is_ok() && synced {
                        store.note_peer_seen(node);
                    }
                    let reply = handled?;
                    send.write_all(&encode_peer_response(&reply)?)
                        .await
                        .map_err(transport)?;
                    send.finish().map_err(transport)?;
                }
                Ok::<(), Error>(())
            })
            .await;
            crate::trace_connection("peer iroh", result);
        });
    }
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SharedStore, SystemHost, sync::PeerSession};
    use harmion_domain::{ClusterId, NodeId};
    use harmion_node::{
        access::Actor,
        application,
        membership::{self, Peer},
        storage::Identity,
    };
    use harmion_protocol::{LogEpoch, PeerCommand, PeerReply};
    use harmion_store_sqlite::SqliteStore;
    use iroh::{Endpoint, SecretKey, address_lookup::MemoryLookup};
    use tokio::sync::watch;

    async fn endpoint(key: u8, lookup: MemoryLookup) -> Endpoint {
        iroh::endpoint::Builder::empty()
            .crypto_provider(Arc::new(crate::crypto_provider()))
            .secret_key(SecretKey::from_bytes(&[key; 32]))
            .alpns(vec![ALPN.to_vec()])
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .address_lookup(lookup)
            .bind()
            .await
            .unwrap()
    }

    fn store(n: u8) -> (SharedStore<SqliteStore>, Identity) {
        let identity = Identity {
            cluster: ClusterId([1; 32]),
            node: NodeId([n; 32]),
            epoch: LogEpoch([n; 32]),
        };
        let mut db = SqliteStore::open(":memory:", identity).unwrap();
        let _ = application::seed_test_app(&mut db, &mut SystemHost, i64::MAX).unwrap();
        (SharedStore::new(db), identity)
    }

    #[tokio::test]
    async fn one_session_reuses_one_connection_and_closes_it_on_drop() {
        let lookup = MemoryLookup::default();
        let a = endpoint(12, lookup.clone()).await;
        let b = endpoint(13, lookup.clone()).await;
        lookup.set_endpoint_info(a.addr());
        lookup.set_endpoint_info(b.addr());
        let (sa, ia) = store(12);
        let (sb, ib) = store(13);
        let pa = Peer {
            node: ia.node,
            key: PeerKey::Iroh(*a.id().as_bytes()),
            endpoint: String::new(),
            retired: false,
        };
        let pb = Peer {
            node: ib.node,
            key: PeerKey::Iroh(*b.id().as_bytes()),
            endpoint: String::new(),
            retired: false,
        };
        let approve_b = pb.clone();
        sa.run(move |s| membership::approve(s, 0, Actor::Owner, ia.cluster, approve_b))
            .await
            .unwrap();
        let approve_a = pa.clone();
        sb.run(move |s| membership::approve(s, 0, Actor::Owner, ib.cluster, approve_a))
            .await
            .unwrap();
        let (stop, rx) = watch::channel(false);
        let task = tokio::spawn(serve(b.clone(), sb, rx));
        let transport = IrohTransport {
            endpoint: a.clone(),
        };
        let mut session = IrohSession::new(&transport, ia, &pb).unwrap();
        for _ in 0..3 {
            assert!(matches!(
                PeerSession::exchange(&mut session, PeerCommand::Status)
                    .await
                    .unwrap(),
                PeerReply::Status { .. }
            ));
        }
        assert_eq!(session.connects, 1, "one round reuses one connection");
        let watched = session.connection.as_ref().unwrap().0.clone();
        drop(session);
        tokio::time::timeout(std::time::Duration::from_secs(2), watched.closed())
            .await
            .expect("dropping the session closes the QUIC connection");

        // A closed connection is replaced and the next exchange succeeds.
        let mut session = IrohSession::new(&transport, ia, &pb).unwrap();
        assert!(matches!(
            PeerSession::exchange(&mut session, PeerCommand::Status)
                .await
                .unwrap(),
            PeerReply::Status { .. }
        ));
        assert_eq!(session.connects, 1);
        session
            .connection
            .as_ref()
            .unwrap()
            .0
            .close(0u32.into(), b"test close");
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            session.connection.as_ref().unwrap().0.closed(),
        )
        .await
        .expect("closed connection is observed");
        assert!(matches!(
            PeerSession::exchange(&mut session, PeerCommand::Status)
                .await
                .unwrap(),
            PeerReply::Status { .. }
        ));
        assert_eq!(session.connects, 2, "a closed connection is reopened");
        drop(session);

        let _ = stop.send(true);
        task.await.unwrap().unwrap();
        a.close().await;
        b.close().await;
    }
}
