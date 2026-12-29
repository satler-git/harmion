use super::UNSUPPORTED;
use super::transaction::WorkerTransaction;
use harmion_domain::{ContentId, ContentSnapshot, NodeId, UpdateId};
use harmion_node::{
    Error,
    access::{App, Filter},
    application::{RequestResult, TokenState},
    identity::KnownIdentity,
    membership::Peer,
    query::{QueryPosition, QueryRevision},
    storage::{
        ChangeWindow, ContentChange, Identity, OriginalScan, OriginalStream, ReplicaStats,
        Transaction,
    },
    sync_status::{Failure, Observation},
};
use harmion_protocol::membership::Certificate;
use harmion_protocol::{
    AppId, EditToken, LogEntry, LogEpoch, Record, RequestId,
    query::{Condition, QueryCursor},
};

impl Transaction for WorkerTransaction<'_> {
    fn original_scan(&mut self, peer: NodeId) -> Result<OriginalScan, Error> {
        WorkerTransaction::original_scan(self, peer)
    }
    fn set_original_scan(&mut self, peer: NodeId, scan: OriginalScan) -> Result<(), Error> {
        WorkerTransaction::set_original_scan(self, peer, scan)
    }
    fn original_next_part(
        &mut self,
        stream: OriginalStream,
        hash: &[u8; 32],
    ) -> Result<u32, Error> {
        WorkerTransaction::original_next_part(self, stream, hash)
    }
    fn stage_original_chunk(
        &mut self,
        stream: OriginalStream,
        hash: &[u8; 32],
        part: u32,
        bytes: &[u8],
        last: bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        WorkerTransaction::stage_original_chunk(self, stream, hash, part, bytes, last)
    }
    fn has_original(&mut self, hash: &[u8; 32]) -> Result<bool, Error> {
        WorkerTransaction::has_original(self, hash)
    }
    fn original_list(&mut self, after: Option<[u8; 32]>) -> Result<Vec<([u8; 32], u32)>, Error> {
        WorkerTransaction::original_list(self, after)
    }
    fn original_chunk(&mut self, hash: &[u8; 32], part: u32) -> Result<Option<Vec<u8>>, Error> {
        WorkerTransaction::original_chunk(self, hash, part)
    }
    fn insert_original(&mut self, hash: &[u8; 32], bytes: &[u8]) -> Result<(), Error> {
        WorkerTransaction::insert_original(self, hash, bytes)
    }
    fn original(&mut self, hash: &[u8; 32]) -> Result<Option<Vec<u8>>, Error> {
        WorkerTransaction::original(self, hash)
    }
    fn identity(&self) -> Identity {
        WorkerTransaction::identity(self)
    }
    fn membership_identity(&mut self) -> Result<Option<Certificate>, Error> {
        WorkerTransaction::membership_identity(self)
    }
    fn set_membership_identity(&mut self, identity: &Certificate) -> Result<(), Error> {
        WorkerTransaction::set_membership_identity(self, identity)
    }
    fn recovery_roots(&mut self) -> Result<Vec<Certificate>, Error> {
        WorkerTransaction::recovery_roots(self)
    }
    fn insert_recovery_root(&mut self, root: &Certificate) -> Result<(), Error> {
        WorkerTransaction::insert_recovery_root(self, root)
    }
    fn membership_root(&mut self) -> Result<Option<Certificate>, Error> {
        WorkerTransaction::membership_root(self)
    }
    fn set_membership_root(&mut self, root: &Certificate) -> Result<(), Error> {
        WorkerTransaction::set_membership_root(self, root)
    }
    fn membership_entries(&mut self) -> Result<Vec<LogEntry<Certificate>>, Error> {
        WorkerTransaction::membership_entries(self)
    }
    fn append_membership(&mut self, certificate: &Certificate) -> Result<u64, Error> {
        WorkerTransaction::append_membership(self, certificate)
    }
    fn membership_cursor(&mut self, sender: NodeId, epoch: LogEpoch) -> Result<u64, Error> {
        WorkerTransaction::membership_cursor(self, sender, epoch)
    }
    fn set_membership_cursor(
        &mut self,
        sender: NodeId,
        epoch: LogEpoch,
        through: u64,
    ) -> Result<(), Error> {
        WorkerTransaction::set_membership_cursor(self, sender, epoch, through)
    }
    fn latest_membership_cursor(
        &mut self,
        sender: NodeId,
    ) -> Result<Option<(LogEpoch, u64)>, Error> {
        WorkerTransaction::latest_membership_cursor(self, sender)
    }
    fn peer(&mut self, node: NodeId) -> Result<Option<Peer>, Error> {
        WorkerTransaction::peer(self, node)
    }
    fn peers(&mut self) -> Result<Vec<Peer>, Error> {
        WorkerTransaction::peers(self)
    }
    fn put_peer(&mut self, peer: &Peer) -> Result<(), Error> {
        WorkerTransaction::put_peer(self, peer)
    }
    fn known_peer_identity(&mut self, node: NodeId) -> Result<Option<KnownIdentity>, Error> {
        WorkerTransaction::known_peer_identity(self, node)
    }
    fn known_peer_identities(&mut self) -> Result<Vec<KnownIdentity>, Error> {
        WorkerTransaction::known_peer_identities(self)
    }
    fn put_known_identity(&mut self, identity: &KnownIdentity) -> Result<(), Error> {
        WorkerTransaction::put_known_identity(self, identity)
    }
    fn entries(&mut self) -> Result<Vec<LogEntry>, Error> {
        WorkerTransaction::entries(self)
    }
    fn content_entries(
        &mut self,
        content: ContentId,
        through: Option<u64>,
    ) -> Result<Vec<LogEntry>, Error> {
        WorkerTransaction::content_entries(self, content, through)
    }
    fn accepted_high(&mut self) -> Result<u64, Error> {
        WorkerTransaction::accepted_high(self)
    }
    fn accepted_page(&mut self, after: u64, high: u64) -> Result<Vec<LogEntry>, Error> {
        WorkerTransaction::accepted_page(self, after, high)
    }
    fn accepted_record(&mut self, id: UpdateId) -> Result<Option<Record>, Error> {
        WorkerTransaction::accepted_record(self, id)
    }
    fn accepted_records(&mut self, ids: &[UpdateId]) -> Result<Vec<Option<Record>>, Error> {
        WorkerTransaction::accepted_records(self, ids)
    }
    fn accepted_sequence(&mut self, id: UpdateId) -> Result<Option<u64>, Error> {
        WorkerTransaction::accepted_sequence(self, id)
    }
    fn accepted_count_after(&mut self, after: u64) -> Result<u64, Error> {
        WorkerTransaction::accepted_count_after(self, after)
    }
    fn append(&mut self, record: &Record) -> Result<u64, Error> {
        WorkerTransaction::append(self, record)
    }
    fn put_search_projection(&mut self, snapshot: &ContentSnapshot) -> Result<(), Error> {
        WorkerTransaction::put_search_projection(self, snapshot)
    }
    fn cursor(&mut self, sender: NodeId, epoch: LogEpoch) -> Result<u64, Error> {
        WorkerTransaction::cursor(self, sender, epoch)
    }
    fn latest_cursor(&mut self, sender: NodeId) -> Result<Option<(LogEpoch, u64)>, Error> {
        WorkerTransaction::latest_cursor(self, sender)
    }
    fn set_cursor(&mut self, sender: NodeId, epoch: LogEpoch, through: u64) -> Result<(), Error> {
        WorkerTransaction::set_cursor(self, sender, epoch, through)
    }
    fn replica_stats(&mut self) -> Result<Option<ReplicaStats>, Error> {
        WorkerTransaction::replica_stats(self)
    }

    // ---- App/Query/OAuth/Subscription surface: fail closed ------------------
    fn node_metrics(&mut self, _now: i64) -> Result<harmion_protocol::metrics::NodeMetrics, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn export_content_ids(
        &mut self,
        _through: u64,
        _after: Option<ContentId>,
        _limit: u32,
    ) -> Result<Vec<ContentId>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn change_window(&mut self) -> Result<ChangeWindow, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn changes_after(&mut self, _after: u64, _limit: u32) -> Result<Vec<ContentChange>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn search_content_ids(
        &mut self,
        _condition: &Condition,
        _read: &Filter,
        _after: Option<ContentId>,
        _limit: u32,
    ) -> Result<Vec<ContentId>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn freeze_query(
        &mut self,
        _start: QueryCursor,
        _app: AppId,
        _condition: &Condition,
        _read: &Filter,
        _now: i64,
        _expires_at: i64,
    ) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn query_position(&mut self, _cursor: QueryCursor) -> Result<Option<QueryPosition>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn discard_query(&mut self, _session: QueryCursor) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn query_revisions(
        &mut self,
        _position: &QueryPosition,
        _limit: u32,
    ) -> Result<Vec<QueryRevision>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn put_query_cursor(
        &mut self,
        _session: QueryCursor,
        _after: ContentId,
        _cursor: QueryCursor,
    ) -> Result<QueryCursor, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn sync_observation(&mut self, node: NodeId) -> Result<Option<Observation>, Error> {
        WorkerTransaction::sync_observation(self, node)
    }
    fn put_sync_observation(
        &mut self,
        _node: NodeId,
        _observation: &Observation,
    ) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn sync_failure(&mut self, node: NodeId) -> Result<Option<Failure>, Error> {
        WorkerTransaction::sync_failure(self, node)
    }
    fn put_sync_failure(&mut self, _node: NodeId, _failure: Option<&Failure>) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn has_apps(&mut self) -> Result<bool, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn app_by_verifier(&mut self, _verifier: [u8; 32]) -> Result<Option<App>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn app_by_id(&mut self, _id: AppId) -> Result<Option<App>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn insert_app(&mut self, _app: &App) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn apps(&mut self) -> Result<Vec<App>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn update_app(&mut self, _app: &App) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn grant_generation(&mut self, _app: AppId) -> Result<u64, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn token(&mut self, _token: &EditToken) -> Result<Option<TokenState>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn edit_token_key(&mut self) -> Result<[u8; 32], Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn insert_token(&mut self, _token: EditToken, _state: &TokenState) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn request(
        &mut self,
        _app: AppId,
        _request: RequestId,
    ) -> Result<Option<RequestResult>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn insert_request(
        &mut self,
        _app: AppId,
        _request: RequestId,
        _result: &RequestResult,
    ) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn gc_tokens(&mut self, _cutoff: i64) -> Result<u64, Error> {
        Ok(0)
    }
}
