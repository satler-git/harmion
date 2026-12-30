//! Authenticated QUIC streams carrying the same Peer messages as HTTPS.
use crate::{ConnectionLimits, Error, SharedStore, sync::PeerTransport, transport};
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

/// Legacy single-stream protocol: one exchange per QUIC connection.
pub const ALPN_V1: &[u8] = b"harmion/peer/1";
/// Multi-stream protocol: a round reuses one connection across exchanges.
pub const ALPN_V2: &[u8] = b"harmion/peer/2";
/// Preferred ALPN for current endpoints.
pub const ALPN: &[u8] = ALPN_V2;
/// ALPNs a current server accepts, preferred first.
pub const ALPNS: [&[u8]; 2] = [ALPN_V2, ALPN_V1];
const DEADLINE: Duration = Duration::from_secs(30);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECTION_LIFETIME: Duration = Duration::from_secs(600);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Default bounds for iroh peer connections: a 30-second per-exchange
/// deadline, a 30-second idle gap between streams, and a 10-minute lifetime
/// cap well above the 60-second round budget.
pub const LIMITS: ConnectionLimits = ConnectionLimits {
    exchange: DEADLINE,
    idle: IDLE_TIMEOUT,
    lifetime: CONNECTION_LIFETIME,
};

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
        .alpns(ALPNS.iter().map(|alpn| alpn.to_vec()).collect())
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
    reusable: bool,
    limits: ConnectionLimits,
    #[cfg(test)]
    connects: u32,
}

impl IrohSession {
    pub fn new(carrier: &IrohTransport, local: Identity, peer: &Peer) -> Result<Self, Error> {
        Self::with_limits(carrier, local, peer, LIMITS)
    }

    /// Session with explicit bounds. The connection is reused only when the
    /// negotiated ALPN is `harmion/peer/2`; a legacy `harmion/peer/1` server
    /// keeps one exchange per connection.
    pub fn with_limits(
        carrier: &IrohTransport,
        local: Identity,
        peer: &Peer,
        limits: ConnectionLimits,
    ) -> Result<Self, Error> {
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
            reusable: false,
            limits,
            #[cfg(test)]
            connects: 0,
        })
    }

    async fn connect(&self) -> Result<(Connection, bool), Error> {
        // Offer the multi-stream protocol first and the legacy single-stream
        // one as fallback. The server decides which ALPN is negotiated.
        let connecting = self
            .endpoint
            .connect_with_opts(
                self.address.clone(),
                ALPN_V2,
                iroh::endpoint::ConnectOptions::new().with_additional_alpns(vec![ALPN_V1.to_vec()]),
            )
            .await
            .map_err(transport)?;
        let connection = Connection(connecting.await.map_err(transport)?);
        if connection.0.remote_id() != self.id {
            return Err(Error::InvalidResponse);
        }
        let reusable = if connection.0.alpn() == ALPN_V2 {
            true
        } else if connection.0.alpn() == ALPN_V1 {
            false
        } else {
            return Err(Error::InvalidResponse);
        };
        Ok((connection, reusable))
    }

    async fn exchange_command(&mut self, command: PeerCommand) -> Result<PeerReply, Error> {
        let bytes = encode_peer_request(&PeerRequest {
            cluster: self.local.cluster,
            node: self.local.node,
            command,
        })?;
        let mut retried_stale = false;
        loop {
            if self
                .connection
                .as_ref()
                .is_none_or(|connection| connection.0.close_reason().is_some())
            {
                self.connection = None;
                let (connection, reusable) = self.connect().await?;
                self.connection = Some(connection);
                self.reusable = reusable;
                #[cfg(test)]
                {
                    self.connects += 1;
                }
            }
            let opened = {
                let connection = self.connection.as_ref().expect("connection established");
                connection.0.open_bi().await
            };
            let (mut send, mut recv) = match opened {
                Ok(pair) => pair,
                Err(error) => {
                    // `open_bi` failing proves no request byte was sent, so a
                    // connection that went away while idle can be replaced and
                    // the same exchange retried exactly once.
                    self.connection = None;
                    if !retried_stale {
                        retried_stale = true;
                        continue;
                    }
                    return Err(transport(error));
                }
            };
            let result = async {
                send.write_all(&bytes).await.map_err(transport)?;
                send.finish().map_err(transport)?;
                let response = decode_peer_response(
                    &recv.read_to_end(MAX_PEER_BYTES).await.map_err(transport)?,
                )?;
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
            } else if !self.reusable {
                // Legacy single-stream servers handle one exchange per
                // connection; close it so the next exchange starts fresh.
                self.connection = None;
            }
            return result;
        }
    }

    async fn run(&mut self, command: PeerCommand) -> Result<PeerReply, Error> {
        match timeout(self.limits.exchange, self.exchange_command(command)).await {
            Ok(result) => result,
            Err(_) => {
                // A timed-out exchange leaves the connection in an unknown
                // state; discard it instead of reusing it for the next one.
                self.connection = None;
                Err(Error::Timeout)
            }
        }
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
    stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    serve_with_limits(endpoint, store, stop, LIMITS).await
}

/// Peer iroh server with explicit connection bounds. Production uses
/// [`LIMITS`]; tests use shorter bounds to exercise reuse, idle closure and
/// lifetime caps.
pub async fn serve_with_limits<S: Store + Send + 'static>(
    endpoint: Endpoint,
    store: SharedStore<S>,
    mut stop: watch::Receiver<bool>,
    limits: ConnectionLimits,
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
            // The lifetime bounds the whole connection; each stream exchange
            // and the idle gap between streams have their own limits.
            let result = timeout(limits.lifetime, async {
                let connection = Connection(
                    timeout(HANDSHAKE_TIMEOUT, async { incoming.await })
                        .await
                        .map_err(|_| Error::Timeout)?
                        .map_err(transport)?,
                );
                let reusable = if connection.0.alpn() == ALPN_V2 {
                    true
                } else if connection.0.alpn() == ALPN_V1 {
                    false
                } else {
                    return Err(Error::InvalidResponse);
                };
                let key = PeerKey::Iroh(*connection.0.remote_id().as_bytes());
                // A round reuses one connection for several sequential
                // exchanges, each on its own bidirectional stream. A legacy
                // v1 client expects one exchange per connection, so close it
                // after the first stream.
                loop {
                    let accepted = timeout(limits.idle, connection.0.accept_bi()).await;
                    let (mut send, mut recv) = match accepted {
                        Ok(Ok(pair)) => pair,
                        Ok(Err(error)) => {
                            tracing::debug!(%error, "peer iroh connection ended");
                            break;
                        }
                        Err(_) => {
                            tracing::debug!("peer iroh connection idle");
                            break;
                        }
                    };
                    let exchange = async {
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
                        Ok::<(), Error>(())
                    };
                    let exchange = timeout(limits.exchange, exchange).await;
                    match exchange {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => return Err(error),
                        Err(_) => {
                            tracing::debug!("peer iroh exchange timed out");
                            break;
                        }
                    }
                    if !reusable {
                        break;
                    }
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
        assert_eq!(
            session.connection.as_ref().unwrap().0.alpn(),
            ALPN_V2,
            "a new server negotiates the multi-stream protocol"
        );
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

    #[tokio::test]
    async fn reused_connection_outlives_one_exchange_deadline_and_closes_when_idle() {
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
        // The exchange limit stands in for the old fixed connection lifetime.
        let task = tokio::spawn(serve_with_limits(
            b.clone(),
            sb,
            rx,
            ConnectionLimits {
                exchange: Duration::from_millis(1500),
                idle: Duration::from_millis(3000),
                lifetime: Duration::from_secs(20),
            },
        ));
        let transport = IrohTransport {
            endpoint: a.clone(),
        };
        let mut session = IrohSession::with_limits(
            &transport,
            ia,
            &pb,
            ConnectionLimits {
                exchange: Duration::from_secs(4),
                idle: Duration::from_secs(30),
                lifetime: Duration::from_secs(60),
            },
        )
        .unwrap();
        let started = tokio::time::Instant::now();
        for _ in 0..3 {
            assert!(matches!(
                PeerSession::exchange(&mut session, PeerCommand::Status)
                    .await
                    .unwrap(),
                PeerReply::Status { .. }
            ));
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        assert!(
            started.elapsed() > Duration::from_millis(1500),
            "the test must span more than one exchange deadline"
        );
        assert_eq!(
            session.connects, 1,
            "active exchanges keep the same connection despite the per-exchange deadline"
        );

        // Idle beyond the server's idle limit closes the connection; the next
        // exchange reconnects instead of failing.
        let watched = session.connection.as_ref().unwrap().0.clone();
        tokio::time::timeout(Duration::from_secs(4), watched.closed())
            .await
            .expect("idle timeout closes the reused connection");
        assert!(matches!(
            PeerSession::exchange(&mut session, PeerCommand::Status)
                .await
                .unwrap(),
            PeerReply::Status { .. }
        ));
        assert_eq!(session.connects, 2);
        drop(session);

        let _ = stop.send(true);
        task.await.unwrap().unwrap();
        a.close().await;
        b.close().await;
    }
}
