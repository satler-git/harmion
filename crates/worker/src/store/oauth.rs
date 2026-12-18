use super::UNSUPPORTED;
use super::transaction::WorkerTransaction;
use harmion_node::Error;
use harmion_protocol::AppId;

// Peer-only replica: no OAuth surface is exposed.
impl harmion_node::oauth::Storage for WorkerTransaction<'_> {
    fn oauth_client(&mut self, _id: AppId) -> Result<Option<harmion_node::oauth::Client>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn put_oauth_client(&mut self, _client: &harmion_node::oauth::Client) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn oauth_pending(
        &mut self,
        _request: [u8; 32],
    ) -> Result<Option<harmion_node::oauth::Authorization>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn oauth_pending_count(&mut self, _now: i64) -> Result<usize, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn put_oauth_pending(
        &mut self,
        _authorization: &harmion_node::oauth::Authorization,
    ) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn delete_oauth_pending(&mut self, _request: [u8; 32]) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn oauth_code(
        &mut self,
        _digest: [u8; 32],
    ) -> Result<Option<harmion_node::oauth::Code>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn put_oauth_code(
        &mut self,
        _digest: [u8; 32],
        _code: &harmion_node::oauth::Code,
    ) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn consume_oauth_code(&mut self, _digest: [u8; 32], _family: [u8; 32]) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn oauth_access(
        &mut self,
        _verifier: [u8; 32],
    ) -> Result<Option<harmion_node::oauth::Access>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn put_oauth_access(
        &mut self,
        _verifier: [u8; 32],
        _family: [u8; 32],
        _expires_at: i64,
    ) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn oauth_refresh(
        &mut self,
        _digest: [u8; 32],
    ) -> Result<Option<harmion_node::oauth::Refresh>, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn put_oauth_refresh(&mut self, _digest: [u8; 32], _family: [u8; 32]) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn consume_oauth_refresh(&mut self, _digest: [u8; 32], _now: i64) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn put_oauth_family(
        &mut self,
        _family: [u8; 32],
        _app: AppId,
        _expires_at: i64,
    ) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn oauth_app_has_family(&mut self, _app: AppId, _now: i64) -> Result<bool, Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn revoke_oauth_family(&mut self, _family: [u8; 32]) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn revoke_oauth_app(&mut self, _app: AppId) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
    fn prune_oauth(&mut self, _now: i64) -> Result<(), Error> {
        Err(Error::Storage(UNSUPPORTED.into()))
    }
}
