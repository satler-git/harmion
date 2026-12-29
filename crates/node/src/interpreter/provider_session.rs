//! Runtime Provider connections. One WebSocket connection can multiplex many
//! `provider_id`s, and one `provider_id` may have a draining old generation
//! alongside a newly active generation. The host owns the actual WebSocket and
//! maps sessions to senders; this table decides lifecycle and routing.
use harmion_protocol::AppId;
use harmion_protocol::interpreter::{DetachReason, ProviderId};
use std::collections::{BTreeMap, BTreeSet};

/// Node-local connection identity allocated when a Provider WebSocket is
/// authenticated. The host keeps the connection id alongside its sender.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectionId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub id: ConnectionId,
    pub app: AppId,
    pub connected_at: i64,
}

/// One `(provider_id, manifest_digest)` generation on one connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub connection: ConnectionId,
    pub provider: ProviderId,
    pub app: AppId,
    pub manifest_digest: String,
    pub generation: u64,
    pub connected_at: i64,
    /// True while the generation still accepts in-flight responses but no new
    /// calls are routed to it.
    pub draining: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetachedSession {
    pub connection: ConnectionId,
    pub session: Session,
    pub reason: DetachReason,
    pub draining: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachError {
    UnknownConnection,
    /// The same connection already attached this `(provider_id, manifest_digest)`.
    AlreadyAttached,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachOutcome {
    pub session: Session,
    /// Older active generations demoted to drain by this attach.
    pub detached: Vec<DetachedSession>,
}

#[derive(Debug, Default)]
pub struct SessionTable {
    next_generation: u64,
    next_connection: u64,
    connections: BTreeMap<ConnectionId, Connection>,
    sessions: BTreeMap<u64, Session>,
    by_provider: BTreeMap<ProviderId, BTreeSet<u64>>,
    by_connection: BTreeMap<ConnectionId, BTreeSet<u64>>,
}

impl SessionTable {
    pub fn new() -> Self {
        Self {
            next_generation: 1,
            next_connection: 1,
            connections: BTreeMap::new(),
            sessions: BTreeMap::new(),
            by_provider: BTreeMap::new(),
            by_connection: BTreeMap::new(),
        }
    }

    pub fn open_connection(&mut self, app: AppId, now: i64) -> Connection {
        let id = ConnectionId(self.next_connection);
        self.next_connection = self.next_connection.wrapping_add(1).max(1);
        let connection = Connection {
            id,
            app,
            connected_at: now,
        };
        self.connections.insert(id, connection.clone());
        connection
    }

    pub fn connection(&self, id: ConnectionId) -> Option<&Connection> {
        self.connections.get(&id)
    }

    /// Close one WebSocket connection and return every attached generation
    /// (active and draining) so the host can fail their in-flight calls.
    pub fn close_connection(&mut self, connection: ConnectionId) -> Vec<Session> {
        let generations: Vec<u64> = self
            .by_connection
            .get(&connection)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default();
        let removed: Vec<Session> = generations
            .into_iter()
            .filter_map(|generation| self.remove_generation(generation))
            .collect();
        self.connections.remove(&connection);
        self.by_connection.remove(&connection);
        removed
    }

    /// Attach one `(provider_id, manifest_digest)` on a connection.
    ///
    /// * A duplicate `(provider_id, manifest_digest)` on the same connection is
    ///   `AlreadyAttached` (`-32012`), even while that generation is draining.
    /// * A different digest on the same connection is accepted; an active old
    ///   generation is demoted to drain (`manifest_updated`).
    /// * A valid attach from another connection replaces the active generation;
    ///   the old session enters drain with `replaced_by_new_session`.
    /// * Attaching another `provider_id` on the same connection is multiplexing
    ///   and never disturbs existing sessions.
    pub fn attach(
        &mut self,
        connection: ConnectionId,
        provider: ProviderId,
        manifest_digest: &str,
        now: i64,
    ) -> Result<AttachOutcome, AttachError> {
        let conn = self
            .connections
            .get(&connection)
            .cloned()
            .ok_or(AttachError::UnknownConnection)?;
        let provider_generations: Vec<u64> = self
            .by_provider
            .get(&provider)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default();
        if provider_generations.iter().any(|generation| {
            self.sessions.get(generation).is_some_and(|session| {
                session.connection == connection && session.manifest_digest == manifest_digest
            })
        }) {
            return Err(AttachError::AlreadyAttached);
        }
        let active: Vec<u64> = provider_generations
            .iter()
            .copied()
            .filter(|generation| {
                self.sessions
                    .get(generation)
                    .is_some_and(|session| !session.draining)
            })
            .collect();
        let mut detached = Vec::new();
        for generation in active {
            let reason = if self
                .sessions
                .get(&generation)
                .is_some_and(|session| session.connection == connection)
            {
                DetachReason::ManifestUpdated
            } else {
                DetachReason::ReplacedByNewSession
            };
            if let Some(session) = self.sessions.get_mut(&generation) {
                session.draining = true;
                detached.push(DetachedSession {
                    connection: session.connection,
                    session: session.clone(),
                    reason,
                    draining: true,
                });
            }
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let session = Session {
            connection,
            provider,
            app: conn.app,
            manifest_digest: manifest_digest.to_owned(),
            generation,
            connected_at: now,
            draining: false,
        };
        self.sessions.insert(generation, session.clone());
        self.by_provider
            .entry(provider)
            .or_default()
            .insert(generation);
        self.by_connection
            .entry(connection)
            .or_default()
            .insert(generation);
        Ok(AttachOutcome { session, detached })
    }

    /// Provider-initiated detach of one `provider_id` on one connection. Stops
    /// routing for that connection's generations; other providers on the same
    /// connection stay untouched.
    pub fn detach(&mut self, connection: ConnectionId, provider: ProviderId) -> Vec<Session> {
        let generations: Vec<u64> = self
            .by_provider
            .get(&provider)
            .map(|set| {
                set.iter()
                    .copied()
                    .filter(|generation| {
                        self.sessions
                            .get(generation)
                            .is_some_and(|session| session.connection == connection)
                    })
                    .collect()
            })
            .unwrap_or_default();
        generations
            .into_iter()
            .filter_map(|generation| self.remove_generation(generation))
            .collect()
    }

    /// Apply a node-initiated session transition for a Provider registration.
    ///
    /// * `draining: true` keeps the matching generation in the table and stops
    ///   new routing to it; in-flight responses remain acceptable until the
    ///   call deadline. With `manifest_digest: Some(digest)` only the old
    ///   digest generation is affected.
    /// * `draining: false` removes every generation for the `provider_id` and
    ///   returns them; their in-flight calls must be failed immediately with
    ///   503 and future responses are discarded because `accepts_response`
    ///   becomes false.
    pub fn apply_detach(
        &mut self,
        provider: ProviderId,
        manifest_digest: Option<&str>,
        reason: DetachReason,
        draining: bool,
    ) -> Vec<DetachedSession> {
        let provider_generations: Vec<u64> = self
            .by_provider
            .get(&provider)
            .map(|set| set.iter().copied().collect())
            .unwrap_or_default();
        let matching: Vec<u64> = provider_generations
            .into_iter()
            .filter(|generation| {
                self.sessions.get(generation).is_some_and(|session| {
                    if draining {
                        manifest_digest.is_none_or(|digest| session.manifest_digest == digest)
                    } else {
                        // Termination ends the whole provider registration,
                        // including older draining generations.
                        true
                    }
                })
            })
            .collect();
        if !draining {
            return matching
                .into_iter()
                .filter_map(|generation| {
                    let session = self.remove_generation(generation)?;
                    Some(DetachedSession {
                        connection: session.connection,
                        session,
                        reason,
                        draining: false,
                    })
                })
                .collect();
        }
        let mut events = Vec::new();
        for generation in matching {
            let Some(session) = self.sessions.get_mut(&generation) else {
                continue;
            };
            if session.draining {
                continue;
            }
            session.draining = true;
            events.push(DetachedSession {
                connection: session.connection,
                session: session.clone(),
                reason,
                draining: true,
            });
        }
        events
    }

    /// Remove a single generation after its drain completes or times out.
    pub fn finish_generation(&mut self, generation: u64) -> Option<Session> {
        self.remove_generation(generation)
    }

    /// The active (non-draining) session that receives new calls, if any.
    pub fn active_session(&self, provider: ProviderId) -> Option<&Session> {
        self.by_provider.get(&provider).and_then(|set| {
            set.iter()
                .rev()
                .filter_map(|generation| self.sessions.get(generation))
                .find(|session| !session.draining)
        })
    }

    pub fn active_generation(&self, provider: ProviderId) -> Option<u64> {
        self.active_session(provider)
            .map(|session| session.generation)
    }

    /// Is `provider_id` currently attached with this exact digest?
    pub fn is_active_with_digest(&self, provider: ProviderId, manifest_digest: &str) -> bool {
        self.active_session(provider)
            .is_some_and(|session| session.manifest_digest == manifest_digest)
    }

    pub fn session(&self, generation: u64) -> Option<&Session> {
        self.sessions.get(&generation)
    }

    /// A draining generation (or an active one) still accepts in-flight
    /// responses; a generation removed by a `draining: false` detach does not.
    pub fn accepts_response(&self, generation: u64) -> bool {
        self.sessions.contains_key(&generation)
    }

    pub fn sessions_for_connection(&self, connection: ConnectionId) -> Vec<Session> {
        self.by_connection
            .get(&connection)
            .map(|set| {
                set.iter()
                    .filter_map(|generation| self.sessions.get(generation).cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn get(&self, provider: ProviderId) -> Option<&Session> {
        self.active_session(provider)
    }

    pub fn generation(&self, provider: ProviderId) -> Option<u64> {
        self.active_generation(provider)
    }

    pub fn is_connected(&self, provider: ProviderId) -> bool {
        self.active_session(provider).is_some()
    }

    /// Remove the active session (if any) for a Provider. Kept for callers
    /// that only need to drop routing state.
    pub fn remove(&mut self, provider: ProviderId) -> Option<Session> {
        let generation = self.active_generation(provider)?;
        self.remove_generation(generation)
    }

    pub fn remove_app(&mut self, app: AppId) -> Vec<Session> {
        let generations: Vec<u64> = self
            .sessions
            .values()
            .filter(|session| session.app == app)
            .map(|session| session.generation)
            .collect();
        generations
            .into_iter()
            .filter_map(|generation| self.remove_generation(generation))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    fn remove_generation(&mut self, generation: u64) -> Option<Session> {
        let session = self.sessions.remove(&generation)?;
        if let Some(set) = self.by_provider.get_mut(&session.provider) {
            set.remove(&generation);
            if set.is_empty() {
                self.by_provider.remove(&session.provider);
            }
        }
        if let Some(set) = self.by_connection.get_mut(&session.connection) {
            set.remove(&generation);
            if set.is_empty() {
                self.by_connection.remove(&session.connection);
            }
        }
        Some(session)
    }
}
