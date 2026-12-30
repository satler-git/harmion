use super::*;
use rusqlite::{params_from_iter, types::Value};

/// A resumable attachment transfer that has been idle this long is abandoned and
/// its staged chunks are reclaimed (AU-36). Active transfers refresh the row on
/// every part, so only a stalled peer loses its staging slot.
const ORIGINAL_STAGING_RETENTION_MICROS: i64 = 24 * 60 * 60 * 1_000_000;

impl Transaction for SqlTransaction<'_> {
    fn original_scan(&mut self, peer: NodeId) -> Result<OriginalScan, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT pushing,after_hash FROM original_scans WHERE peer=?",
                [peer.0],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .optional()
            .map_err(db)?;
        let Some((pushing, after)) = row else {
            return Ok(OriginalScan::default());
        };
        Ok(OriginalScan {
            pushing,
            after: if after.is_empty() {
                None
            } else {
                Some(after.try_into().map_err(|_| Error::CorruptLog)?)
            },
        })
    }
    fn set_original_scan(&mut self, peer: NodeId, scan: OriginalScan) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT OR REPLACE INTO original_scans VALUES (?,?,?)",
                params![
                    peer.0,
                    scan.pushing,
                    scan.after.as_ref().map_or(&[][..], |h| h.as_slice())
                ],
            )
            .map_err(db)?;
        Ok(())
    }
    fn original_next_part(
        &mut self,
        stream: OriginalStream,
        hash: &[u8; 32],
    ) -> Result<u32, Error> {
        self.sql
            .query_row(
                "SELECT count(*) FROM original_incoming WHERE sender=? AND hash=?",
                params![stream.storage_key(), hash],
                |row| row.get(0),
            )
            .map_err(db)
    }
    fn stage_original_chunk(
        &mut self,
        stream: OriginalStream,
        hash: &[u8; 32],
        part: u32,
        bytes: &[u8],
        last: bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        let sender = stream.storage_key();
        if part == 0 {
            self.sql
                .execute("DELETE FROM original_incoming WHERE sender=?", [&sender])
                .map_err(db)?;
        }
        self.sql
            .execute(
                "INSERT OR REPLACE INTO original_incoming(sender,hash,part,bytes,updated_at) VALUES (?,?,?,?,?)",
                params![sender, hash, part, bytes, wall_micros()],
            )
            .map_err(db)?;
        if !last {
            return Ok(None);
        }
        let mut stmt = self
            .sql
            .prepare("SELECT bytes FROM original_incoming WHERE sender=? AND hash=? ORDER BY part")
            .map_err(db)?;
        let mut original = Vec::new();
        let rows = stmt
            .query_map(params![sender, hash], |row| row.get::<_, Vec<u8>>(0))
            .map_err(db)?;
        for row in rows {
            original.extend(row.map_err(db)?);
        }
        self.sql
            .execute("DELETE FROM original_incoming WHERE sender=?", [&sender])
            .map_err(db)?;
        Ok(Some(original))
    }
    fn has_original(&mut self, hash: &[u8; 32]) -> Result<bool, Error> {
        self.sql
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM attachment_originals WHERE hash=?)",
                [hash],
                |row| row.get(0),
            )
            .map_err(db)
    }
    fn original_list(&mut self, after: Option<[u8; 32]>) -> Result<Vec<([u8; 32], u32)>, Error> {
        let mut stmt=self.sql.prepare("SELECT hash,length(bytes) FROM attachment_originals WHERE hash>? ORDER BY hash LIMIT ?").map_err(db)?;
        stmt.query_map(
            params![
                after.as_ref().map_or(&[][..], |h| h.as_slice()),
                harmion_protocol::MAX_PAGE_ENTRIES as i64
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(db)?
        .collect::<Result<_, _>>()
        .map_err(db)
    }
    fn original_chunk(&mut self, hash: &[u8; 32], part: u32) -> Result<Option<Vec<u8>>, Error> {
        let len = harmion_protocol::ORIGINAL_CHUNK_BYTES as i64;
        let offset = i64::from(part) * len;
        self.sql.query_row("SELECT coalesce(substr(bytes,?2+1,?3),x'') FROM attachment_originals WHERE hash=?1 AND (?2=0 OR length(bytes)>?2)",params![hash,offset,len],|row|row.get(0)).optional().map_err(db)
    }
    fn insert_original(&mut self, hash: &[u8; 32], bytes: &[u8]) -> Result<(), Error> {
        attachments::insert(self.sql, hash, bytes)
    }
    fn original(&mut self, hash: &[u8; 32]) -> Result<Option<Vec<u8>>, Error> {
        self.sql
            .query_row(
                "SELECT bytes FROM attachment_originals WHERE hash=?1",
                [hash],
                |row| row.get(0),
            )
            .optional()
            .map_err(db)
    }
    fn membership_identity(&mut self) -> Result<Option<Certificate>, Error> {
        let bytes: Option<Vec<u8>> = self
            .sql
            .query_row(
                "SELECT bytes FROM membership_identity WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?;
        bytes
            .map(|b| Certificate::from_bytes(&b).map_err(Into::into))
            .transpose()
    }
    fn set_membership_identity(&mut self, identity: &Certificate) -> Result<(), Error> {
        if let Some(previous) = self.membership_identity()? {
            if previous != *identity {
                return Err(Error::IdentityMismatch);
            }
            return Ok(());
        }
        self.sql
            .execute(
                "INSERT INTO membership_identity VALUES(1,?1)",
                [identity.bytes()],
            )
            .map_err(db)?;
        Ok(())
    }
    fn recovery_roots(&mut self) -> Result<Vec<Certificate>, Error> {
        let mut query = self
            .sql
            .prepare("SELECT id,bytes FROM membership_recovery_roots ORDER BY id")
            .map_err(db)?;
        let mut rows = query.query([]).map_err(db)?;
        let mut result = Vec::new();
        while let Some(row) = rows.next().map_err(db)? {
            let id: Vec<u8> = row.get(0).map_err(db)?;
            let bytes: Vec<u8> = row.get(1).map_err(db)?;
            let certificate = Certificate::from_bytes(&bytes)?;
            if fixed(id)? != certificate.id() {
                return Err(Error::CorruptLog);
            }
            result.push(certificate);
        }
        Ok(result)
    }
    fn insert_recovery_root(&mut self, root: &Certificate) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO membership_recovery_roots VALUES(?1,?2)",
                params![root.id(), root.bytes()],
            )
            .map_err(db)?;
        Ok(())
    }
    fn membership_root(&mut self) -> Result<Option<Certificate>, Error> {
        let bytes: Option<Vec<u8>> = self
            .sql
            .query_row(
                "SELECT bytes FROM membership_root WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?;
        bytes
            .map(|b| Certificate::from_bytes(&b).map_err(Into::into))
            .transpose()
    }
    fn set_membership_root(&mut self, root: &Certificate) -> Result<(), Error> {
        if let Some(existing) = self.membership_root()? {
            if existing != *root {
                return Err(Error::IdentityMismatch);
            }
            return Ok(());
        }
        self.sql
            .execute("INSERT INTO membership_root VALUES(1,?1)", [root.bytes()])
            .map_err(db)?;
        Ok(())
    }
    fn membership_entries(&mut self) -> Result<Vec<LogEntry<Certificate>>, Error> {
        let mut query = self
            .sql
            .prepare("SELECT seq,id,bytes FROM membership_log ORDER BY seq")
            .map_err(db)?;
        let mut rows = query.query([]).map_err(db)?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next().map_err(db)? {
            let number: i64 = row.get(0).map_err(db)?;
            let id: Vec<u8> = row.get(1).map_err(db)?;
            let bytes: Vec<u8> = row.get(2).map_err(db)?;
            let record = Certificate::from_bytes(&bytes)?;
            if number <= 0 || fixed(id)? != record.id() {
                return Err(Error::CorruptLog);
            }
            entries.push(LogEntry {
                seq: number as u64,
                record,
            });
        }
        Ok(entries)
    }
    fn append_membership(&mut self, certificate: &Certificate) -> Result<u64, Error> {
        let existing: Option<(i64, Vec<u8>)> = self
            .sql
            .query_row(
                "SELECT seq,bytes FROM membership_log WHERE id=?1",
                [certificate.id()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db)?;
        if let Some((number, bytes)) = existing {
            if bytes != certificate.bytes() {
                return Err(Error::IdentityMismatch);
            }
            return Ok(number as u64);
        }
        self.sql
            .execute(
                "INSERT INTO membership_log(id,bytes) VALUES(?1,?2)",
                params![certificate.id(), certificate.bytes()],
            )
            .map_err(db)?;
        Ok(self.sql.last_insert_rowid() as u64)
    }
    fn membership_cursor(&mut self, sender: NodeId, epoch: LogEpoch) -> Result<u64, Error> {
        let value: Option<i64> = self
            .sql
            .query_row(
                "SELECT through FROM membership_cursors WHERE sender=?1 AND epoch=?2",
                params![sender.0, epoch.0],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?;
        Ok(value.unwrap_or(0) as u64)
    }
    fn set_membership_cursor(
        &mut self,
        sender: NodeId,
        epoch: LogEpoch,
        through: u64,
    ) -> Result<(), Error> {
        self.sql.execute("INSERT INTO membership_cursors VALUES(?1,?2,?3) ON CONFLICT(sender,epoch) DO UPDATE SET through=excluded.through", params![sender.0,epoch.0,seq(through)?]).map_err(db)?;
        Ok(())
    }
    fn peer(&mut self, node: NodeId) -> Result<Option<Peer>, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT key_kind,key_bytes,endpoint,retired FROM peers WHERE node=?1",
                [node.0],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(db)?;
        row.map(|(kind, bytes, endpoint, retired)| {
            Ok(Peer {
                node,
                key: PeerKey::from_parts(kind.try_into().map_err(|_| Error::CorruptLog)?, bytes)?,
                endpoint,
                retired,
            })
        })
        .transpose()
    }
    fn peers(&mut self) -> Result<Vec<Peer>, Error> {
        let mut statement = self
            .sql
            .prepare("SELECT node FROM peers ORDER BY node")
            .map_err(db)?;
        let nodes = statement
            .query_map([], |r| r.get::<_, Vec<u8>>(0))
            .map_err(db)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db)?;
        nodes
            .into_iter()
            .map(|bytes| self.peer(NodeId(fixed(bytes)?))?.ok_or(Error::CorruptLog))
            .collect()
    }
    fn put_peer(&mut self, peer: &Peer) -> Result<(), Error> {
        self.sql.execute("INSERT INTO peers VALUES(?1,?2,?3,?4,?5) ON CONFLICT(node) DO UPDATE SET
            key_kind=excluded.key_kind,key_bytes=excluded.key_bytes,endpoint=excluded.endpoint,retired=excluded.retired",
            params![peer.node.0, peer.key.kind(), peer.key.bytes(), peer.endpoint, peer.retired]).map_err(db)?;
        Ok(())
    }
    fn known_peer_identity(&mut self, node: NodeId) -> Result<Option<KnownIdentity>, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT signing_key,key_kind,key_bytes,provenance_kind,provenance_id
                 FROM identity_pins WHERE node=?1",
                [node.0],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<Vec<u8>>>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(db)?;
        row.map(|(signing_key, kind, bytes, provenance, evidence)| {
            let evidence = evidence
                .map(|id| <[u8; 32]>::try_from(id.as_slice()).map_err(|_| Error::CorruptLog))
                .transpose()?;
            Ok(KnownIdentity {
                node,
                signing_key: <[u8; 32]>::try_from(signing_key.as_slice())
                    .map_err(|_| Error::CorruptLog)?,
                key: PeerKey::from_parts(kind.try_into().map_err(|_| Error::CorruptLog)?, bytes)?,
                provenance: Provenance::from_parts(
                    provenance.try_into().map_err(|_| Error::CorruptLog)?,
                    evidence,
                )?,
            })
        })
        .transpose()
    }
    fn known_peer_identities(&mut self) -> Result<Vec<KnownIdentity>, Error> {
        let mut statement = self
            .sql
            .prepare("SELECT node FROM identity_pins ORDER BY node")
            .map_err(db)?;
        let nodes = statement
            .query_map([], |row| row.get::<_, Vec<u8>>(0))
            .map_err(db)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db)?;
        nodes
            .into_iter()
            .map(|bytes| {
                self.known_peer_identity(NodeId(fixed(bytes)?))?
                    .ok_or(Error::CorruptLog)
            })
            .collect()
    }
    fn put_known_identity(&mut self, identity: &KnownIdentity) -> Result<(), Error> {
        if let Some(existing) = self.known_peer_identity(identity.node)? {
            if existing == *identity {
                return Ok(());
            }
            return Err(Error::IdentityMismatch);
        }
        for existing in self.known_peer_identities()? {
            if existing.signing_key == identity.signing_key || existing.key == identity.key {
                return Err(Error::IdentityMismatch);
            }
        }
        self.sql
            .execute(
                "INSERT INTO identity_pins VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    identity.node.0,
                    identity.signing_key,
                    identity.key.kind(),
                    identity.key.bytes(),
                    identity.provenance.kind(),
                    identity.provenance.certificate(),
                ],
            )
            .map_err(db)?;
        Ok(())
    }
    fn owner_credentials(&mut self) -> Result<Vec<OwnerCredential>, Error> {
        let mut statement = self
            .sql
            .prepare(
                "SELECT id,mechanism,public_key,fingerprint,label,created_at,last_used_at,revoked
                 FROM owner_credentials ORDER BY created_at,id",
            )
            .map_err(db)?;
        let rows: Vec<OwnerCredentialRow> = statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            })
            .map_err(db)?
            .collect::<Result<_, _>>()
            .map_err(db)?;
        rows.into_iter()
            .map(
                |(
                    id,
                    mechanism,
                    public_key,
                    fingerprint,
                    label,
                    created_at,
                    last_used_at,
                    revoked,
                )| {
                    let mechanism = u8::try_from(mechanism).map_err(|_| Error::CorruptLog)?;
                    if mechanism != 1 {
                        return Err(Error::CorruptLog);
                    }
                    Ok(OwnerCredential {
                        id: fixed(id)?,
                        mechanism,
                        public_key,
                        fingerprint,
                        label,
                        created_at,
                        last_used_at,
                        revoked,
                    })
                },
            )
            .collect()
    }
    fn insert_owner_credential(&mut self, credential: &OwnerCredential) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO owner_credentials
                 (id,mechanism,public_key,fingerprint,label,created_at,last_used_at,revoked)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    credential.id,
                    credential.mechanism,
                    credential.public_key,
                    credential.fingerprint,
                    credential.label,
                    credential.created_at,
                    credential.last_used_at,
                    credential.revoked,
                ],
            )
            .map_err(db)?;
        Ok(())
    }
    fn update_owner_credential(&mut self, credential: &OwnerCredential) -> Result<(), Error> {
        let changed = self
            .sql
            .execute(
                "UPDATE owner_credentials SET public_key=?2,fingerprint=?3,label=?4,
                    last_used_at=?5,revoked=?6 WHERE id=?1",
                params![
                    credential.id,
                    credential.public_key,
                    credential.fingerprint,
                    credential.label,
                    credential.last_used_at,
                    credential.revoked,
                ],
            )
            .map_err(db)?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
    fn owner_policy(&mut self) -> Result<OwnerPolicy, Error> {
        let row: Option<(bool, Option<Vec<u8>>, i64)> = self
            .sql
            .query_row(
                "SELECT enforce,recovery_hash,updated_at FROM owner_policy WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(db)?;
        match row {
            Some((enforce, recovery, updated_at)) => Ok(OwnerPolicy {
                enforce,
                recovery_hash: recovery.map(fixed).transpose()?,
                updated_at,
            }),
            None => Ok(OwnerPolicy::default()),
        }
    }
    fn put_owner_policy(&mut self, policy: &OwnerPolicy) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO owner_policy(singleton,enforce,recovery_hash,updated_at)
                 VALUES(1,?1,?2,?3)
                 ON CONFLICT(singleton) DO UPDATE SET
                    enforce=excluded.enforce,
                    recovery_hash=excluded.recovery_hash,
                    updated_at=excluded.updated_at",
                params![
                    policy.enforce,
                    policy.recovery_hash.as_ref().map(|hash| hash.as_slice()),
                    policy.updated_at
                ],
            )
            .map_err(db)?;
        Ok(())
    }
    fn insert_owner_challenge(&mut self, challenge: &OwnerChallenge) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO owner_challenges
                 (id,app,statement_hash,session,operation,target,args_hash,issued_at,expires_at,used_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    challenge.id,
                    challenge.app.0,
                    challenge.statement_hash,
                    challenge.session.as_ref().map(|id| id.as_slice()),
                    challenge.operation,
                    challenge.target.as_ref().map(|id| id.as_slice()),
                    challenge.args_hash,
                    challenge.issued_at,
                    challenge.expires_at,
                    challenge.used_at,
                ],
            )
            .map_err(db)?;
        Ok(())
    }
    fn owner_challenge(&mut self, id: [u8; 32]) -> Result<Option<OwnerChallenge>, Error> {
        let row: Option<OwnerChallengeRow> = self
            .sql
            .query_row(
                "SELECT app,statement_hash,session,operation,target,args_hash,issued_at,expires_at,used_at
                 FROM owner_challenges WHERE id=?1",
                [id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )
            .optional()
            .map_err(db)?;
        row.map(
            |(
                app,
                statement_hash,
                session,
                operation,
                target,
                args_hash,
                issued_at,
                expires_at,
                used_at,
            )| {
                Ok(OwnerChallenge {
                    id,
                    app: AppId(fixed(app)?),
                    statement_hash: fixed(statement_hash)?,
                    session: session.map(fixed).transpose()?,
                    operation,
                    target: target.map(fixed).transpose()?,
                    args_hash: fixed(args_hash)?,
                    issued_at,
                    expires_at,
                    used_at,
                })
            },
        )
        .transpose()
    }
    fn consume_owner_challenge(&mut self, id: [u8; 32], now: i64) -> Result<bool, Error> {
        let changed = self
            .sql
            .execute(
                "UPDATE owner_challenges SET used_at=?1
                 WHERE id=?2 AND used_at IS NULL AND expires_at>?1",
                params![now, id],
            )
            .map_err(db)?;
        Ok(changed == 1)
    }
    fn purge_owner_challenges(&mut self, now: i64) -> Result<(), Error> {
        self.sql
            .execute(
                "DELETE FROM owner_challenges
                 WHERE expires_at<=?1 OR (used_at IS NOT NULL AND used_at<?2)",
                params![now, now.saturating_sub(86_400_000_000)],
            )
            .map_err(db)?;
        // Keep the pending window bounded without letting a burst of issued
        // challenges permanently deny new ones: evict the oldest unused
        // challenge per app once the reservation is full.
        let keep = i64::from(harmion_node::owner::MAX_PENDING_CHALLENGES.saturating_sub(1));
        self.sql
            .execute(
                "DELETE FROM owner_challenges
                 WHERE used_at IS NULL AND expires_at>?1
                   AND id NOT IN (
                       SELECT id FROM owner_challenges AS newer
                       WHERE newer.app=owner_challenges.app
                         AND newer.used_at IS NULL AND newer.expires_at>?1
                       ORDER BY newer.issued_at DESC, newer.id DESC
                       LIMIT ?2
                   )",
                params![now, keep],
            )
            .map_err(db)?;
        Ok(())
    }
    fn owner_pending_challenges(&mut self, app: AppId, now: i64) -> Result<u32, Error> {
        let count: i64 = self
            .sql
            .query_row(
                "SELECT COUNT(*) FROM owner_challenges
                 WHERE app=?1 AND used_at IS NULL AND expires_at>?2",
                params![app.0, now],
                |row| row.get(0),
            )
            .map_err(db)?;
        u32::try_from(count).map_err(|_| Error::CorruptLog)
    }
    fn append_owner_audit(&mut self, audit: &OwnerAudit) -> Result<[u8; 32], Error> {
        let previous: Option<Vec<u8>> = self
            .sql
            .query_row(
                "SELECT entry_hash FROM owner_audit ORDER BY seq DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(db)?;
        let previous = previous.map(fixed).transpose()?.unwrap_or([0; 32]);
        let entry = harmion_node::owner::audit_entry_hash(previous, audit);
        self.sql
            .execute(
                "INSERT INTO owner_audit
                 (at,actor,operation,target,args_hash,credential,challenge,session,result,prev_hash,entry_hash)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![
                    audit.at,
                    audit.actor,
                    audit.operation,
                    audit.target.as_ref().map(|id| id.as_slice()),
                    audit.args_hash,
                    audit.credential.as_ref().map(|id| id.as_slice()),
                    audit.challenge.as_ref().map(|id| id.as_slice()),
                    audit.session.as_ref().map(|id| id.as_slice()),
                    audit.result,
                    previous,
                    entry,
                ],
            )
            .map_err(db)?;
        Ok(entry)
    }
    fn owner_audit_entries(&mut self, limit: u32) -> Result<Vec<OwnerAudit>, Error> {
        let mut statement = self
            .sql
            .prepare(
                "SELECT seq,at,actor,operation,target,args_hash,credential,challenge,session,
                    result,prev_hash,entry_hash
                 FROM owner_audit ORDER BY seq DESC LIMIT ?1",
            )
            .map_err(db)?;
        let rows: Vec<OwnerAuditRow> = statement
            .query_map([i64::from(limit)], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            })
            .map_err(db)?
            .collect::<Result<_, _>>()
            .map_err(db)?;
        rows.into_iter()
            .map(
                |(
                    seq,
                    at,
                    actor,
                    operation,
                    target,
                    args_hash,
                    credential,
                    challenge,
                    session,
                    result,
                    prev_hash,
                    entry_hash,
                )| {
                    Ok(OwnerAudit {
                        seq: u64::try_from(seq).map_err(|_| Error::CorruptLog)?,
                        at,
                        actor,
                        operation,
                        target: target.map(fixed).transpose()?,
                        args_hash: fixed(args_hash)?,
                        credential: credential.map(fixed).transpose()?,
                        challenge: challenge.map(fixed).transpose()?,
                        session: session.map(fixed).transpose()?,
                        result,
                        prev_hash: fixed(prev_hash)?,
                        entry_hash: fixed(entry_hash)?,
                    })
                },
            )
            .collect()
    }
    fn identity(&self) -> Identity {
        self.identity
    }
    fn entries(&mut self) -> Result<Vec<LogEntry>, Error> {
        self.read_entries(
            "SELECT seq,update_id,bytes,digest FROM accept_log ORDER BY seq",
            [],
        )
    }
    fn content_entries(
        &mut self,
        content: ContentId,
        through: Option<u64>,
    ) -> Result<Vec<LogEntry>, Error> {
        let entries = self.read_entries(
            "SELECT log.seq,log.update_id,log.bytes,log.digest FROM content_records AS records
             JOIN accept_log AS log ON log.seq=records.seq WHERE records.content=?1 AND records.seq<=?2
             ORDER BY records.seq",
            params![content.0, through.map(seq).transpose()?.unwrap_or(i64::MAX)],
        )?;
        if entries
            .iter()
            .any(|entry| entry.record.update().content_id != content)
        {
            return Err(Error::CorruptLog);
        }
        Ok(entries)
    }
    fn content_history_bytes(&mut self, content: ContentId) -> Result<u64, Error> {
        let bytes: i64 = self
            .sql
            .query_row(
                "SELECT COALESCE(SUM(LENGTH(log.bytes)),0) FROM content_records AS records
                 JOIN accept_log AS log ON log.seq=records.seq WHERE records.content=?1",
                [content.0],
                |row| row.get(0),
            )
            .map_err(db)?;
        bytes.try_into().map_err(|_| Error::CorruptLog)
    }
    fn accepted_high(&mut self) -> Result<u64, Error> {
        let high: i64 = self
            .sql
            .query_row("SELECT COALESCE(MAX(seq),0) FROM accept_log", [], |r| {
                r.get(0)
            })
            .map_err(db)?;
        high.try_into().map_err(|_| Error::CorruptLog)
    }
    fn node_metrics(&mut self, now: i64) -> Result<harmion_protocol::metrics::NodeMetrics, Error> {
        self.sql
            .query_row(
                "SELECT (SELECT COUNT(DISTINCT content) FROM content_records),
                    (SELECT COUNT(*) FROM search_contents),
                    (SELECT COUNT(*) FROM accept_log),
                    (SELECT COALESCE(SUM(length(bytes)),0) FROM accept_log),
                    (SELECT COUNT(*) FROM apps WHERE revoked=0 AND expires_at>?1)",
                [now],
                |row| {
                    Ok(harmion_protocol::metrics::NodeMetrics {
                        contents: row.get::<_, i64>(0)?.to_string(),
                        visible_contents: row.get::<_, i64>(1)?.to_string(),
                        accepted_updates: row.get::<_, i64>(2)?.to_string(),
                        record_bytes: row.get::<_, i64>(3)?.to_string(),
                        active_apps: row.get::<_, i64>(4)?.to_string(),
                    })
                },
            )
            .map_err(db)
    }
    fn accepted_page(&mut self, after: u64, high: u64) -> Result<Vec<LogEntry>, Error> {
        self.read_entries(
            "WITH candidates AS (
                SELECT seq,length(bytes) AS bytes FROM accept_log
                WHERE seq>?1 AND seq<=?2 ORDER BY seq LIMIT ?3
            ), budget AS (
                SELECT seq,SUM(bytes) OVER (ORDER BY seq) AS used FROM candidates
            )
            SELECT log.seq,log.update_id,
                   CASE WHEN length(log.bytes)>?5 THEN x'' ELSE log.bytes END,log.digest
            FROM budget JOIN accept_log AS log USING(seq)
            WHERE budget.used<=?4 OR log.seq=(SELECT MIN(seq) FROM candidates)
            ORDER BY log.seq",
            params![
                seq(after)?,
                seq(high)?,
                harmion_protocol::MAX_PAGE_ENTRIES as i64,
                harmion_protocol::MAX_PAGE_RECORD_BYTES as i64,
                harmion_protocol::MAX_RECORD_BYTES as i64,
            ],
        )
    }
    fn accepted_sequence(&mut self, id: UpdateId) -> Result<Option<u64>, Error> {
        self.sql
            .query_row(
                "SELECT seq FROM accept_log WHERE update_id=?1",
                [id.0],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(db)?
            .map(|value| value.try_into().map_err(|_| Error::CorruptLog))
            .transpose()
    }
    fn accepted_count_after(&mut self, after: u64) -> Result<u64, Error> {
        self.sql
            .query_row(
                "SELECT COUNT(*) FROM accept_log WHERE seq>?1",
                [seq(after)?],
                |row| row.get::<_, i64>(0),
            )
            .map_err(db)?
            .try_into()
            .map_err(|_| Error::CorruptLog)
    }
    fn sync_observation(
        &mut self,
        node: NodeId,
    ) -> Result<Option<harmion_node::sync_status::Observation>, Error> {
        self.read_sync_observation(node)
    }
    fn put_sync_observation(
        &mut self,
        node: NodeId,
        observation: &harmion_node::sync_status::Observation,
    ) -> Result<(), Error> {
        self.write_sync_observation(node, observation)
    }
    fn sync_failure(
        &mut self,
        node: NodeId,
    ) -> Result<Option<harmion_node::sync_status::Failure>, Error> {
        self.read_sync_failure(node)
    }
    fn put_sync_failure(
        &mut self,
        node: NodeId,
        failure: Option<&harmion_node::sync_status::Failure>,
    ) -> Result<(), Error> {
        self.write_sync_failure(node, failure)
    }
    fn accepted_record(&mut self, id: UpdateId) -> Result<Option<Record>, Error> {
        Ok(self
            .read_entries(
                "SELECT seq,update_id,bytes,digest FROM accept_log WHERE update_id=?1",
                [id.0],
            )?
            .pop()
            .map(|entry| entry.record))
    }
    fn export_content_ids(
        &mut self,
        through: u64,
        after: Option<ContentId>,
        limit: u32,
    ) -> Result<Vec<ContentId>, Error> {
        let mut statement;
        let mut rows = if let Some(after) = after {
            statement = self
                .sql
                .prepare_cached(
                    "SELECT DISTINCT content FROM content_records WHERE content>?1 AND seq<=?2
                 ORDER BY content LIMIT ?3",
                )
                .map_err(db)?;
            statement
                .query(params![after.0, seq(through)?, limit])
                .map_err(db)?
        } else {
            statement = self.sql.prepare_cached(
                "SELECT DISTINCT content FROM content_records WHERE seq<=?1 ORDER BY content LIMIT ?2"
            ).map_err(db)?;
            statement.query(params![seq(through)?, limit]).map_err(db)?
        };
        let mut result = Vec::new();
        while let Some(row) = rows.next().map_err(db)? {
            result.push(ContentId(fixed(row.get(0).map_err(db)?)?));
        }
        Ok(result)
    }
    fn append(&mut self, record: &Record) -> Result<u64, Error> {
        self.sql
            .execute(
                "INSERT INTO accept_log(update_id,bytes,digest) VALUES(?1,?2,?3)",
                params![record.update().update_id.0, record.bytes(), record.digest()],
            )
            .map_err(db)?;
        let seq = self.sql.last_insert_rowid();
        self.sql
            .execute(
                "INSERT INTO content_records VALUES(?1,?2)",
                params![record.update().content_id.0, seq],
            )
            .map_err(db)?;
        Ok(seq as u64)
    }
    fn put_search_projection(&mut self, snapshot: &ContentSnapshot) -> Result<(), Error> {
        query::put_projection(self.sql, snapshot)?;
        changes::record(self.sql, snapshot.content.id)
    }
    fn change_window(&mut self) -> Result<ChangeWindow, Error> {
        changes::window(self.sql)
    }
    fn changes_after(&mut self, after: u64, limit: u32) -> Result<Vec<ContentChange>, Error> {
        changes::after(self.sql, after, limit)
    }
    fn search_content_ids(
        &mut self,
        condition: &Condition,
        read: &Filter,
        after: Option<ContentId>,
        limit: u32,
    ) -> Result<Vec<ContentId>, Error> {
        query::search(self.sql, condition, read, after, limit)
    }
    fn freeze_query(
        &mut self,
        start: QueryCursor,
        app: AppId,
        condition: &Condition,
        read: &Filter,
        now: i64,
        expires_at: i64,
    ) -> Result<(), Error> {
        query_session::freeze(self.sql, start, app, condition, read, now, expires_at)
    }
    fn query_position(&mut self, cursor: QueryCursor) -> Result<Option<QueryPosition>, Error> {
        query_session::position(self.sql, cursor)
    }
    fn discard_query(&mut self, session: QueryCursor) -> Result<(), Error> {
        query_session::discard(self.sql, session)
    }
    fn query_revisions(
        &mut self,
        position: &QueryPosition,
        limit: u32,
    ) -> Result<Vec<QueryRevision>, Error> {
        query_session::revisions(self.sql, position, limit)
    }
    fn put_query_cursor(
        &mut self,
        session: QueryCursor,
        after: ContentId,
        cursor: QueryCursor,
    ) -> Result<QueryCursor, Error> {
        query_session::put_cursor(self.sql, session, after, cursor)
    }
    fn search_ranked(
        &mut self,
        query: &SearchQuery,
        app: AppId,
        read: &Filter,
    ) -> Result<Vec<ContentId>, Error> {
        search::ranked(self.sql, query, app, read)
    }
    fn cursor(&mut self, sender: NodeId, epoch: LogEpoch) -> Result<u64, Error> {
        let cursor: Option<i64> = self
            .sql
            .query_row(
                "SELECT through FROM peer_cursors WHERE sender=?1 AND epoch=?2",
                params![sender.0, epoch.0],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?;
        cursor
            .unwrap_or(0)
            .try_into()
            .map_err(|_| Error::CorruptLog)
    }
    fn set_cursor(&mut self, sender: NodeId, epoch: LogEpoch, through: u64) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO peer_cursors(sender,epoch,through) VALUES(?1,?2,?3)
            ON CONFLICT(sender,epoch) DO UPDATE SET through=excluded.through",
                params![sender.0, epoch.0, seq(through)?],
            )
            .map_err(db)?;
        Ok(())
    }
    fn has_apps(&mut self) -> Result<bool, Error> {
        // The hidden owner principal row is internal plumbing for scoped
        // receipts/sessions and must not make seed_test_app think a user app
        // already exists.
        self.sql
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM apps WHERE app_id != ?1)",
                rusqlite::params![harmion_node::access::OWNER_APP_ID.0],
                |r| r.get(0),
            )
            .map_err(db)
    }
    fn app_by_verifier(&mut self, verifier: [u8; 32]) -> Result<Option<App>, Error> {
        let id: Option<Vec<u8>> = self
            .sql
            .query_row(
                "SELECT app_id FROM apps WHERE verifier=?1",
                [verifier],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?;
        match id {
            Some(id) => self.app_by_id(AppId(fixed(id)?)),
            None => Ok(None),
        }
    }
    fn app_by_id(&mut self, id: AppId) -> Result<Option<App>, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT verifier,expires_at,revoked,read_all,write_all,provide_patterns,call_patterns FROM apps WHERE app_id=?1",
                [id.0],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()
            .map_err(db)?;
        let Some((verifier, expires_at, revoked, read, write, provide_patterns, call_patterns)) =
            row
        else {
            return Ok(None);
        };
        Ok(Some(App {
            id,
            verifier: fixed(verifier)?,
            expires_at,
            revoked,
            grants: Grants {
                read: self.filter(id, 0, read)?,
                write: self.filter(id, 1, write)?,
                provide_patterns: stored_patterns(&provide_patterns)?,
                call_patterns: stored_patterns(&call_patterns)?,
            },
        }))
    }
    fn insert_app(&mut self, app: &App) -> Result<(), Error> {
        let provide_patterns = serde_json::to_string(&app.grants.provide_patterns)
            .map_err(|_| Error::InvalidRequest)?;
        let call_patterns =
            serde_json::to_string(&app.grants.call_patterns).map_err(|_| Error::InvalidRequest)?;
        self.sql
            .execute(
                "INSERT INTO apps(app_id,verifier,expires_at,revoked,read_all,write_all,provide_patterns,call_patterns) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    app.id.0,
                    app.verifier,
                    app.expires_at,
                    app.revoked,
                    all_flag(&app.grants.read),
                    all_flag(&app.grants.write),
                    provide_patterns,
                    call_patterns
                ],
            )
            .map_err(db)?;
        self.write_kinds(app)?;
        Ok(())
    }
    fn apps(&mut self) -> Result<Vec<App>, Error> {
        let ids: Vec<Vec<u8>> = {
            let mut statement = self
                .sql
                .prepare("SELECT app_id FROM apps ORDER BY app_id")
                .map_err(db)?;
            statement
                .query_map([], |row| row.get(0))
                .map_err(db)?
                .collect::<Result<_, _>>()
                .map_err(db)?
        };
        let mut apps = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(app) = self.app_by_id(AppId(fixed(id)?))? {
                apps.push(app);
            }
        }
        Ok(apps)
    }
    fn update_app(&mut self, app: &App) -> Result<(), Error> {
        let provide_patterns = serde_json::to_string(&app.grants.provide_patterns)
            .map_err(|_| Error::InvalidRequest)?;
        let call_patterns =
            serde_json::to_string(&app.grants.call_patterns).map_err(|_| Error::InvalidRequest)?;
        let changed = self
            .sql
            .execute(
                "UPDATE apps SET expires_at=?2,revoked=?3,read_all=?4,write_all=?5,provide_patterns=?6,call_patterns=?7 WHERE app_id=?1",
                params![
                    app.id.0,
                    app.expires_at,
                    app.revoked,
                    all_flag(&app.grants.read),
                    all_flag(&app.grants.write),
                    provide_patterns,
                    call_patterns
                ],
            )
            .map_err(db)?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        self.write_kinds(app)?;
        changes::advance_grants(self.sql, app.id)
    }
    fn interpreter_registration(
        &mut self,
        provider: ProviderId,
    ) -> Result<Option<harmion_node::interpreter::Registration>, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT provider_id,app_id,name,contract_version,manifest,status,created_at,approved_at FROM interpreters WHERE provider_id=?1",
                [provider.0],
                interpreter_row,
            )
            .optional()
            .map_err(db)?;
        row.map(interpreter_from).transpose()
    }
    fn interpreter_registration_by_app_name(
        &mut self,
        app: AppId,
        name: &str,
    ) -> Result<Option<harmion_node::interpreter::Registration>, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT provider_id,app_id,name,contract_version,manifest,status,created_at,approved_at FROM interpreters WHERE app_id=?1 AND name=?2 AND status IN (0,1)",
                params![app.0, name],
                interpreter_row,
            )
            .optional()
            .map_err(db)?;
        row.map(interpreter_from).transpose()
    }
    fn interpreter_registrations(
        &mut self,
    ) -> Result<Vec<harmion_node::interpreter::Registration>, Error> {
        let mut statement = self
            .sql
            .prepare(
                "SELECT provider_id,app_id,name,contract_version,manifest,status,created_at,approved_at FROM interpreters ORDER BY created_at,provider_id",
            )
            .map_err(db)?;
        let rows = statement
            .query_map([], interpreter_row)
            .map_err(db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db)?;
        rows.into_iter().map(interpreter_from).collect()
    }
    fn insert_interpreter_registration(
        &mut self,
        registration: &harmion_node::interpreter::Registration,
    ) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO interpreters(provider_id,app_id,name,contract_version,manifest,status,created_at,approved_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    registration.provider.0,
                    registration.app.0,
                    registration.name,
                    i64::from(registration.contract_version),
                    registration.manifest,
                    registration.status.storage(),
                    registration.created_at,
                    registration.approved_at
                ],
            )
            .map_err(db)?;
        Ok(())
    }
    fn append_interpreter_audit(
        &mut self,
        entry: &harmion_node::interpreter::InterpreterAudit,
    ) -> Result<(), Error> {
        let duration_ms: i64 = entry
            .duration_ms
            .try_into()
            .map_err(|_| Error::InvalidRequest)?;
        self.sql
            .execute(
                "INSERT INTO interpreter_audit
                 (at,caller_app_id,provider_id,name,owner_app_id,manifest_digest,invocation_id,status,duration_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    entry.at,
                    entry.caller_app_id.0,
                    entry.provider_id.0,
                    entry.name,
                    entry.owner_app_id.0,
                    entry.manifest_digest,
                    entry.invocation_id.0,
                    entry.status,
                    duration_ms,
                ],
            )
            .map_err(db)?;
        Ok(())
    }
    fn interpreter_audit_entries(
        &mut self,
        limit: u32,
    ) -> Result<Vec<harmion_node::interpreter::InterpreterAudit>, Error> {
        let mut statement = self
            .sql
            .prepare(
                "SELECT at,caller_app_id,provider_id,name,owner_app_id,manifest_digest,invocation_id,status,duration_ms
                 FROM interpreter_audit ORDER BY id DESC LIMIT ?1",
            )
            .map_err(db)?;
        let rows = statement
            .query_map([i64::from(limit)], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Vec<u8>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Vec<u8>>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })
            .map_err(db)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db)?;
        rows.into_iter()
            .map(
                |(
                    at,
                    caller_app_id,
                    provider_id,
                    name,
                    owner_app_id,
                    manifest_digest,
                    invocation_id,
                    status,
                    duration_ms,
                )| {
                    Ok(harmion_node::interpreter::InterpreterAudit {
                        at,
                        caller_app_id: AppId(fixed(caller_app_id)?),
                        provider_id: ProviderId(fixed(provider_id)?),
                        name,
                        owner_app_id: AppId(fixed(owner_app_id)?),
                        manifest_digest,
                        invocation_id: harmion_protocol::interpreter::InvocationId(fixed(
                            invocation_id,
                        )?),
                        status,
                        duration_ms: duration_ms.try_into().map_err(|_| Error::CorruptLog)?,
                    })
                },
            )
            .collect()
    }
    fn update_interpreter_registration(
        &mut self,
        registration: &harmion_node::interpreter::Registration,
    ) -> Result<(), Error> {
        let changed = self
            .sql
            .execute(
                "UPDATE interpreters SET name=?2,contract_version=?3,manifest=?4 WHERE provider_id=?1",
                params![
                    registration.provider.0,
                    registration.name,
                    i64::from(registration.contract_version),
                    registration.manifest
                ],
            )
            .map_err(db)?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
    fn approved_interpreter_by_name(
        &mut self,
        name: &str,
    ) -> Result<Option<harmion_node::interpreter::Registration>, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT provider_id,app_id,name,contract_version,manifest,status,created_at,approved_at FROM interpreters WHERE name=?1 AND status=1",
                [name],
                interpreter_row,
            )
            .optional()
            .map_err(db)?;
        row.map(interpreter_from).transpose()
    }
    fn set_interpreter_status(
        &mut self,
        provider: ProviderId,
        status: ProviderStatus,
        approved_at: Option<i64>,
    ) -> Result<(), Error> {
        let changed = self
            .sql
            .execute(
                "UPDATE interpreters SET status=?2,approved_at=?3 WHERE provider_id=?1",
                params![provider.0, status.storage(), approved_at],
            )
            .map_err(db)?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
    fn connection_request(
        &mut self,
        id: ConnectionId,
    ) -> Result<Option<harmion_node::connect::ConnectionRequest>, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT id,secret_verifier,name,redirect,web_origin,client,challenge,state,grants,provider_manifest,provider_replace,status,created_at,expires_at,approved_at,completed_at,app,provider,providers FROM connection_requests WHERE id=?1",
                [id.0],
                connection_row,
            )
            .optional()
            .map_err(db)?;
        row.map(connection_from).transpose()
    }
    fn connection_requests(
        &mut self,
    ) -> Result<Vec<harmion_node::connect::ConnectionRequest>, Error> {
        let mut statement = self
            .sql
            .prepare(
                "SELECT id,secret_verifier,name,redirect,web_origin,client,challenge,state,grants,provider_manifest,provider_replace,status,created_at,expires_at,approved_at,completed_at,app,provider,providers FROM connection_requests ORDER BY created_at DESC,id",
            )
            .map_err(db)?;
        let rows = statement
            .query_map([], connection_row)
            .map_err(db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db)?;
        rows.into_iter().map(connection_from).collect()
    }
    fn insert_connection_request(
        &mut self,
        request: &harmion_node::connect::ConnectionRequest,
    ) -> Result<(), Error> {
        let grants =
            serde_json::to_string(&harmion_protocol::GrantSpec::from(request.grants.clone()))
                .map_err(|_| Error::InvalidRequest)?;
        let providers =
            serde_json::to_string(&request.provider_ids).map_err(|_| Error::InvalidRequest)?;
        self.sql
            .execute(
                "INSERT INTO connection_requests(id,secret_verifier,name,redirect,web_origin,client,challenge,state,grants,provider_manifest,provider_replace,status,created_at,expires_at,approved_at,completed_at,app,provider,providers) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
                params![
                    request.id.0,
                    request.secret_verifier,
                    request.name,
                    request.redirect,
                    request.web_origin,
                    request.client.map(|app| app.0),
                    request.challenge,
                    request.state,
                    grants,
                    request.provider_manifest,
                    request.provider_replace,
                    request.status.storage(),
                    request.created_at,
                    request.expires_at,
                    request.approved_at,
                    request.completed_at,
                    request.app.map(|app| app.0),
                    request.provider_id.map(|provider| provider.0),
                    providers,
                ],
            )
            .map_err(db)?;
        Ok(())
    }
    fn update_connection_request(
        &mut self,
        request: &harmion_node::connect::ConnectionRequest,
    ) -> Result<(), Error> {
        let grants =
            serde_json::to_string(&harmion_protocol::GrantSpec::from(request.grants.clone()))
                .map_err(|_| Error::InvalidRequest)?;
        let providers =
            serde_json::to_string(&request.provider_ids).map_err(|_| Error::InvalidRequest)?;
        let changed = self
            .sql
            .execute(
                "UPDATE connection_requests SET secret_verifier=?2,name=?3,redirect=?4,web_origin=?5,client=?6,challenge=?7,state=?8,grants=?9,provider_manifest=?10,provider_replace=?11,status=?12,expires_at=?13,approved_at=?14,completed_at=?15,app=?16,provider=?17,providers=?18 WHERE id=?1",
                params![
                    request.id.0,
                    request.secret_verifier,
                    request.name,
                    request.redirect,
                    request.web_origin,
                    request.client.map(|app| app.0),
                    request.challenge,
                    request.state,
                    grants,
                    request.provider_manifest,
                    request.provider_replace,
                    request.status.storage(),
                    request.expires_at,
                    request.approved_at,
                    request.completed_at,
                    request.app.map(|app| app.0),
                    request.provider_id.map(|provider| provider.0),
                    providers,
                ],
            )
            .map_err(db)?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
    fn connection_request_count(&mut self, now: i64) -> Result<usize, Error> {
        let count: i64 = self
            .sql
            .query_row(
                "SELECT COUNT(*) FROM connection_requests WHERE status IN (0,1) AND expires_at>?1",
                [now],
                |row| row.get(0),
            )
            .map_err(db)?;
        count.try_into().map_err(|_| Error::CorruptLog)
    }
    fn delete_connection_request(&mut self, id: ConnectionId) -> Result<(), Error> {
        self.sql
            .execute(
                "DELETE FROM connection_requests WHERE id=?1 AND status=0",
                [id.0],
            )
            .map_err(db)?;
        Ok(())
    }
    fn prune_connection_requests(&mut self, before: i64) -> Result<usize, Error> {
        self.sql
            .execute(
                "DELETE FROM connection_requests WHERE status IN (2,3,4) AND created_at<?1",
                [before],
            )
            .map_err(db)
    }

    fn grant_generation(&mut self, app: AppId) -> Result<u64, Error> {
        changes::grant_generation(self.sql, app)
    }
    fn token(&mut self, token: &EditToken) -> Result<Option<TokenState>, Error> {
        let row = self
            .sql
            .query_row(
                "SELECT content,purpose,created_at FROM edit_tokens WHERE token=?1",
                [token.as_bytes()],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(db)?;
        let Some((content, purpose, created_at)) = row else {
            return Ok(None);
        };
        let purpose = match purpose {
            0 => TokenPurpose::Edit,
            1 => TokenPurpose::Resolve,
            2 => TokenPurpose::Manage,
            _ => return Err(Error::CorruptLog),
        };
        let mut statement = self
            .sql
            .prepare("SELECT update_id FROM token_basis WHERE token=?1 ORDER BY update_id")
            .map_err(db)?;
        let mut basis = BTreeSet::new();
        for id in statement
            .query_map([token.as_bytes()], |r| r.get::<_, Vec<u8>>(0))
            .map_err(db)?
        {
            basis.insert(UpdateId(fixed(id.map_err(db)?)?));
        }
        Ok(Some(TokenState {
            content_id: ContentId(fixed(content)?),
            basis,
            purpose,
            created_at,
        }))
    }
    fn edit_token_key(&mut self) -> Result<[u8; 32], Error> {
        let key: Vec<u8> = self
            .sql
            .query_row(
                "SELECT key FROM edit_token_key WHERE singleton=1",
                [],
                |row| row.get(0),
            )
            .map_err(db)?;
        fixed(key)
    }
    fn insert_token(&mut self, token: EditToken, state: &TokenState) -> Result<(), Error> {
        let purpose = match state.purpose {
            TokenPurpose::Edit => 0,
            TokenPurpose::Resolve => 1,
            TokenPurpose::Manage => 2,
        };
        self.sql
            .execute(
                "INSERT INTO edit_tokens(token,content,purpose,created_at) VALUES(?1,?2,?3,?4)",
                params![
                    token.as_bytes(),
                    state.content_id.0,
                    purpose,
                    state.created_at
                ],
            )
            .map_err(db)?;
        // One statement per bounded chunk instead of a round trip per basis
        // version. A V1 stored token can carry a long basis, so keep the bind
        // count under SQLite's variable limit.
        let token = token.as_bytes().to_vec();
        let basis: Vec<[u8; 32]> = state.basis.iter().map(|id| id.0).collect();
        for chunk in basis.chunks(500) {
            let mut sql = String::from("INSERT INTO token_basis VALUES");
            let mut values = Vec::with_capacity(chunk.len() * 2);
            for (index, id) in chunk.iter().enumerate() {
                if index > 0 {
                    sql.push(',');
                }
                sql.push_str("(?,?)");
                values.push(Value::Blob(token.clone()));
                values.push(Value::Blob(id.to_vec()));
            }
            self.sql
                .execute(&sql, params_from_iter(values))
                .map_err(db)?;
        }
        Ok(())
    }
    fn request(&mut self, app: AppId, request: RequestId) -> Result<Option<RequestResult>, Error> {
        let row = self.sql.query_row("SELECT request,update_id,snapshot_token,return_view,created_at FROM request_results WHERE app_id=?1 AND request_id=?2",
            params![app.0, request.0], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, bool>(3)?, r.get::<_, i64>(4)?))).optional().map_err(db)?;
        row.map(|(request, update, token, return_view, created_at)| {
            Ok(RequestResult {
                request,
                update_id: UpdateId(fixed(update)?),
                snapshot_token: EditToken(token),
                return_view,
                created_at,
            })
        })
        .transpose()
    }
    fn insert_request(
        &mut self,
        app: AppId,
        request: RequestId,
        result: &RequestResult,
    ) -> Result<(), Error> {
        self.sql
            .execute(
                "INSERT INTO request_results(app_id,request_id,request,update_id,snapshot_token,return_view,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    app.0,
                    request.0,
                    result.request,
                    result.update_id.0,
                    result.snapshot_token.0,
                    result.return_view,
                    result.created_at
                ],
            )
            .map_err(db)?;
        // The receipt budget is per App: reclaiming another App's live receipt
        // would let a retry of the same request_id commit a new update and break
        // idempotency (Low).
        let total: i64 = self
            .sql
            .query_row(
                "SELECT COALESCE(SUM(length(request)),0) FROM request_results WHERE app_id=?1",
                [app.0],
                |row| row.get(0),
            )
            .map_err(db)?;
        if total > MAX_REQUEST_RECEIPT_BYTES {
            let mut excess = total - MAX_REQUEST_RECEIPT_BYTES;
            let mut victims = Vec::new();
            {
                let mut statement = self
                    .sql
                    .prepare(
                        "SELECT rowid,length(request) FROM request_results
                         WHERE app_id=?1 AND created_at > 0 AND request_id<>?2
                         ORDER BY created_at,rowid",
                    )
                    .map_err(db)?;
                let mut rows = statement.query(params![app.0, request.0]).map_err(db)?;
                while excess > 0 {
                    let Some(row) = rows.next().map_err(db)? else {
                        break;
                    };
                    let rowid: i64 = row.get(0).map_err(db)?;
                    let length: i64 = row.get(1).map_err(db)?;
                    victims.push(rowid);
                    excess -= length;
                }
            }
            for rowid in victims {
                self.sql
                    .execute("DELETE FROM request_results WHERE rowid=?1", [rowid])
                    .map_err(db)?;
            }
        }
        Ok(())
    }
    fn gc_tokens(&mut self, cutoff: i64) -> Result<u64, Error> {
        // Receipts first: a live receipt keeps its snapshot token and basis.
        // Rows created before the retention policy carry created_at = 0 and are
        // deliberately kept rather than silently deleted.
        self.sql
            .execute(
                "DELETE FROM request_results WHERE created_at > 0 AND created_at < ?1",
                [cutoff],
            )
            .map_err(db)?;
        // A peer that started a resumable transfer and vanished leaves its staged
        // chunks behind; reclaim them once they are past the staging deadline.
        // This deliberately uses its own 24h deadline rather than `cutoff`: the
        // caller's cutoff governs 30-day token/receipt retention, and an abandoned
        // upload should not hold space for that long. `gc_tokens` is the shared
        // periodic maintenance hook. Rows from before the retention column are
        // backfilled with the migration time when the database is opened, so only
        // rows with a real timestamp are considered here.
        //
        // Reclaim a whole (sender, hash) transfer at once. `original_next_part` is
        // `count(*)`, which assumes parts 0..k are contiguous; deleting single
        // parts would leave a gap and wedge the resume for up to 24h (SR-4).
        self.sql
            .execute(
                "DELETE FROM original_incoming WHERE (sender, hash) IN (
                    SELECT sender, hash FROM original_incoming
                    GROUP BY sender, hash
                    HAVING MAX(updated_at) > 0 AND MAX(updated_at) < ?1
                )",
                [wall_micros() - ORIGINAL_STAGING_RETENTION_MICROS],
            )
            .map_err(db)?;
        self.sql
            .execute(
                "DELETE FROM token_basis WHERE token IN (
                    SELECT token FROM edit_tokens
                    WHERE created_at > 0 AND created_at < ?1
                      AND NOT EXISTS (SELECT 1 FROM request_results WHERE snapshot_token=edit_tokens.token)
                )",
                [cutoff],
            )
            .map_err(db)?;
        self.sql
            .execute(
                "DELETE FROM edit_tokens
                 WHERE created_at > 0 AND created_at < ?1
                   AND NOT EXISTS (SELECT 1 FROM request_results WHERE snapshot_token=edit_tokens.token)",
                [cutoff],
            )
            .map_err(db)
            .map(|count| count as u64)
    }
}

impl Store for SqliteStore {
    fn transaction<T>(
        &mut self,
        f: impl FnOnce(&mut dyn Transaction) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let result = f(&mut SqlTransaction {
            sql: &tx,
            identity: self.identity,
        })?;
        tx.commit().map_err(db)?;
        Ok(result)
    }
}
