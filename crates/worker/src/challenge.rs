//! Durable challenge state over the Durable Object host KV boundary.
//!
//! Same semantics as the native SQLite adapter: fail-closed wall-clock reversal,
//! deterministic replay of an identical live challenge, bounded reclaim, atomic
//! unused -> used consumption, generation fencing and integer token buckets.
//!
//! The Worker keeps a bounded ring of eight slots per requester. A slot is an
//! UPSERT target: a spent or expired slot is overwritten, but a live unused slot
//! is never evicted. This preserves the v2 draft's per-requester bound and
//! duplicate-request replay while avoiding the insert+delete pair (and its
//! index updates) on every idle control exchange.
use crate::kv::{HostError, KvHost, KvTransaction};
use harmion_domain::NodeId;
use harmion_node::Error;
use harmion_node::https_peer::{
    ChallengeClock, ChallengeRecord, ChallengeStore, ChallengeTransaction,
};
use harmion_protocol::https_peer::{Commitment, PayloadClass};

const STATE_KEY: &[u8] = b"https/state";
/// Slot-ring prefix. Rows written by the previous nonce-keyed store remain
/// under `https/challenge/`; the new store ignores them and reclaims them in
/// bounded batches. Keeping the prefixes distinct also makes a rollback safe:
/// the old code never sees a slot-ring row and therefore never misparses one.
const CHALLENGE_PREFIX: &[u8] = b"https/challenge2/";
const LEGACY_CHALLENGE_PREFIX: &[u8] = b"https/challenge/";
const RATE_PREFIX: &[u8] = b"https/rate/";
const ID: usize = 32;
const SLOTS: usize = 8;
const SLOT_BYTES: usize = 1;
/// client_nonce | challenge_nonce | request_hash | challenge_hash |
/// inner_digest | class | inner_length | ttl_ms | expires_at | used.
const RECORD_BYTES: usize = ID * 5 + 1 + 4 + 4 + 8 + 1;

pub struct WorkerChallenges<H: KvHost> {
    host: H,
    /// Runtime-only non-decreasing clamp. The host must supply wall time that
    /// already advances monotonically; a stalled clock never extends a live row.
    last_now: Option<i64>,
}

impl<H: KvHost> WorkerChallenges<H> {
    pub fn new(host: H) -> Self {
        Self {
            host,
            last_now: None,
        }
    }
    pub fn host(&self) -> &H {
        &self.host
    }
    /// Simulates an ordinary activation: durable rows stay, runtime state resets.
    pub fn into_host(self) -> H {
        self.host
    }
    /// Physical durability gate, called by the host before releasing an ACK.
    pub fn sync(&mut self) -> Result<(), HostError> {
        self.host.sync()
    }
}

impl<H: KvHost> ChallengeStore for WorkerChallenges<H> {
    fn challenge_transaction<T>(
        &mut self,
        f: impl FnOnce(&mut dyn ChallengeTransaction) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let Self { host, last_now } = self;
        host.transaction(|kv| {
            let mut state = WorkerState {
                kv,
                last_now: *last_now,
                previous_high_water: 0,
            };
            let value = f(&mut state).map_err(|error| HostError(format!("{error:?}")))?;
            *last_now = state.last_now;
            Ok(value)
        })
        .map_err(|error| Error::Storage(error.0))
    }
}

struct WorkerState<'a> {
    kv: &'a mut dyn KvTransaction,
    last_now: Option<i64>,
    /// Durable high-water before the current clock observation. Task buckets
    /// use it as their refill clock, so a bucket that is already full does not
    /// need to be rewritten on every request.
    previous_high_water: i64,
}

fn host(error: HostError) -> Error {
    Error::Storage(error.0)
}
fn id(bytes: &[u8]) -> Result<[u8; ID], Error> {
    bytes.try_into().map_err(|_| Error::CorruptLog)
}
fn challenge_prefix(generation: &[u8; ID], requester: NodeId) -> Vec<u8> {
    let mut key = Vec::with_capacity(CHALLENGE_PREFIX.len() + ID * 2);
    key.extend_from_slice(CHALLENGE_PREFIX);
    key.extend_from_slice(generation);
    key.extend_from_slice(&requester.0);
    key
}
fn challenge_key(generation: &[u8; ID], requester: NodeId, slot: u8) -> Vec<u8> {
    let mut key = challenge_prefix(generation, requester);
    key.push(slot);
    key
}
fn slot_of(nonce: &[u8; ID]) -> u8 {
    nonce[0] % SLOTS as u8
}
fn rate_key(scope: NodeId) -> Vec<u8> {
    let mut key = Vec::with_capacity(RATE_PREFIX.len() + ID);
    key.extend_from_slice(RATE_PREFIX);
    key.extend_from_slice(&scope.0);
    key
}
fn encode_challenge(record: &ChallengeRecord) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(RECORD_BYTES);
    bytes.extend_from_slice(&record.client_nonce);
    bytes.extend_from_slice(&record.challenge_nonce);
    bytes.extend_from_slice(&record.challenge_request_hash);
    bytes.extend_from_slice(&record.challenge_hash);
    bytes.extend_from_slice(&record.commitment.inner_digest);
    bytes.push(record.commitment.class as u8);
    bytes.extend_from_slice(&record.commitment.inner_length.to_be_bytes());
    bytes.extend_from_slice(&record.ttl_ms.to_be_bytes());
    bytes.extend_from_slice(&record.expires_at.to_be_bytes());
    bytes.push(u8::from(record.used));
    debug_assert_eq!(bytes.len(), RECORD_BYTES);
    bytes
}
fn decode_challenge(
    requester: NodeId,
    generation: [u8; ID],
    bytes: &[u8],
) -> Result<ChallengeRecord, Error> {
    if bytes.len() != RECORD_BYTES {
        return Err(Error::CorruptLog);
    }
    Ok(ChallengeRecord {
        requester,
        client_nonce: id(&bytes[0..ID])?,
        generation,
        challenge_nonce: id(&bytes[ID..ID * 2])?,
        challenge_request_hash: id(&bytes[ID * 2..ID * 3])?,
        challenge_hash: id(&bytes[ID * 3..ID * 4])?,
        commitment: Commitment {
            class: match bytes[ID * 4 + 32] {
                0 => PayloadClass::Data,
                1 => PayloadClass::Evidence,
                _ => return Err(Error::CorruptLog),
            },
            inner_length: u32::from_be_bytes(bytes[ID * 4 + 33..ID * 4 + 37].try_into().unwrap()),
            inner_digest: id(&bytes[ID * 4..ID * 4 + 32])?,
        },
        ttl_ms: u32::from_be_bytes(bytes[ID * 4 + 37..ID * 4 + 41].try_into().unwrap()),
        expires_at: i64::from_be_bytes(bytes[ID * 4 + 41..ID * 4 + 49].try_into().unwrap()),
        used: match bytes[ID * 4 + 49] {
            0 => false,
            1 => true,
            _ => return Err(Error::CorruptLog),
        },
    })
}
fn decode_slot_row(key: &[u8], value: &[u8]) -> Result<ChallengeRecord, Error> {
    let base = CHALLENGE_PREFIX.len();
    if key.len() != base + ID * 2 + SLOT_BYTES || !key.starts_with(CHALLENGE_PREFIX) {
        return Err(Error::CorruptLog);
    }
    let generation = id(&key[base..base + ID])?;
    let requester = NodeId(id(&key[base + ID..base + ID * 2])?);
    let slot = key[base + ID * 2];
    if usize::from(slot) >= SLOTS {
        return Err(Error::CorruptLog);
    }
    decode_challenge(requester, generation, value)
}

impl WorkerState<'_> {
    fn read_state(&mut self) -> Result<Option<([u8; ID], i64)>, Error> {
        let Some(bytes) = self.kv.get(STATE_KEY).map_err(host)? else {
            return Ok(None);
        };
        if bytes.len() != ID + 8 {
            return Err(Error::CorruptLog);
        }
        Ok(Some((
            id(&bytes[..ID])?,
            i64::from_be_bytes(bytes[ID..].try_into().unwrap()),
        )))
    }
    fn write_state(&mut self, generation: [u8; ID], high_water: i64) -> Result<(), Error> {
        let mut bytes = Vec::with_capacity(ID + 8);
        bytes.extend_from_slice(&generation);
        bytes.extend_from_slice(&high_water.to_be_bytes());
        self.kv.put(STATE_KEY, bytes).map_err(host)
    }
    fn read_slots(
        &mut self,
        generation: [u8; ID],
        requester: NodeId,
    ) -> Result<[Option<ChallengeRecord>; SLOTS], Error> {
        let prefix = challenge_prefix(&generation, requester);
        let rows = self.kv.range(&prefix, SLOTS).map_err(host)?;
        let mut slots: [Option<ChallengeRecord>; SLOTS] = std::array::from_fn(|_| None);
        for (key, value) in rows {
            if key.len() != prefix.len() + SLOT_BYTES {
                return Err(Error::CorruptLog);
            }
            let index = usize::from(key[prefix.len()]);
            if index >= SLOTS || slots[index].is_some() {
                return Err(Error::CorruptLog);
            }
            slots[index] = Some(decode_challenge(requester, generation, &value)?);
        }
        Ok(slots)
    }
    fn slot_for(&mut self, record: &ChallengeRecord, now: i64) -> Result<u8, Error> {
        let slots = self.read_slots(record.generation, record.requester)?;
        if let Some(index) = slots.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|existing| existing.client_nonce == record.client_nonce)
        }) {
            return Ok(index as u8);
        }
        let preferred = usize::from(slot_of(&record.client_nonce));
        for offset in 0..SLOTS {
            let index = (preferred + offset) % SLOTS;
            match &slots[index] {
                None => return Ok(index as u8),
                Some(existing) if existing.used || existing.expires_at <= now => {
                    return Ok(index as u8);
                }
                Some(_) => {}
            }
        }
        Err(Error::Storage("challenge slots full".into()))
    }
}

impl ChallengeTransaction for WorkerState<'_> {
    fn clock(
        &mut self,
        observed_wall_micros: i64,
        random: &mut dyn FnMut() -> Result<[u8; 32], Error>,
    ) -> Result<ChallengeClock, Error> {
        let (generation, high_water) = match self.read_state()? {
            Some(state) => state,
            None => {
                let generation = random()?;
                self.write_state(generation, 0)?;
                (generation, 0)
            }
        };
        self.previous_high_water = high_water;
        if observed_wall_micros < high_water {
            return Err(Error::ClockReversal);
        }
        let now = self
            .last_now
            .map_or(observed_wall_micros, |last| observed_wall_micros.max(last));
        self.last_now = Some(now);
        if observed_wall_micros > high_water {
            self.write_state(generation, observed_wall_micros)?;
        }
        Ok(ChallengeClock { generation, now })
    }

    fn reclaim(&mut self, now: i64, limit: u32) -> Result<u32, Error> {
        let Some((generation, _)) = self.read_state()? else {
            return Ok(0);
        };
        let mut removed = 0;
        // The nonce-keyed layout is no longer read by this store. Reclaim it in
        // bounded batches so a deployment does not leave stale rows forever.
        let legacy = self
            .kv
            .range(LEGACY_CHALLENGE_PREFIX, limit as usize)
            .map_err(host)?;
        for (key, _) in legacy {
            self.kv.delete(&key).map_err(host)?;
            removed += 1;
        }
        if removed >= limit {
            return Ok(removed);
        }
        // Slot rows are kept while they are reusable: a spent row is overwritten
        // by the next challenge for that requester. Only expired rows and rows
        // from an old generation are removed here.
        let rows = self
            .kv
            .range(CHALLENGE_PREFIX, limit as usize)
            .map_err(host)?;
        for (key, value) in rows {
            if removed >= limit {
                break;
            }
            let record = decode_slot_row(&key, &value)?;
            if record.generation != generation || record.expires_at <= now {
                self.kv.delete(&key).map_err(host)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn challenge(
        &mut self,
        requester: NodeId,
        client_nonce: [u8; 32],
    ) -> Result<Option<ChallengeRecord>, Error> {
        let Some((generation, _)) = self.read_state()? else {
            return Ok(None);
        };
        for record in self
            .read_slots(generation, requester)?
            .into_iter()
            .flatten()
        {
            if record.client_nonce == client_nonce {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }

    fn insert_challenge(&mut self, record: &ChallengeRecord) -> Result<(), Error> {
        let now = self.last_now.unwrap_or(0);
        let slot = self.slot_for(record, now)?;
        self.kv
            .put(
                &challenge_key(&record.generation, record.requester, slot),
                encode_challenge(record),
            )
            .map_err(host)
    }

    fn consume_challenge(
        &mut self,
        requester: NodeId,
        client_nonce: [u8; 32],
        now: i64,
    ) -> Result<bool, Error> {
        let Some(mut record) = self.challenge(requester, client_nonce)? else {
            return Ok(false);
        };
        if record.used || record.expires_at <= now {
            return Ok(false);
        }
        record.used = true;
        self.insert_challenge(&record)?;
        Ok(true)
    }

    fn count_challenges(&mut self, requester: Option<NodeId>) -> Result<u64, Error> {
        let Some((generation, _)) = self.read_state()? else {
            return Ok(0);
        };
        let now = self.last_now.unwrap_or(0);
        let mut prefix = CHALLENGE_PREFIX.to_vec();
        prefix.extend_from_slice(&generation);
        if let Some(requester) = requester {
            prefix.extend_from_slice(&requester.0);
        }
        // Caps are at most 256 live rows. Spent rows do not count: they are
        // reusable slots, not new allocations. Page through every row: a plain
        // range window of 512 rows under-counts once more than 64 requesters
        // hold slots (WD-2).
        let mut live = 0;
        let mut after = prefix.clone();
        loop {
            let rows = self.kv.range_from(&prefix, &after, 256).map_err(host)?;
            if rows.is_empty() {
                break;
            }
            after = rows[rows.len() - 1].0.clone();
            let full = rows.len() == 256;
            for (key, value) in rows {
                let record = decode_slot_row(&key, &value)?;
                if !record.used && record.expires_at > now {
                    live += 1;
                }
            }
            if !full {
                break;
            }
        }
        Ok(live)
    }

    fn take_rate(
        &mut self,
        scope: NodeId,
        now: i64,
        burst: i64,
        refill_per_second: i64,
    ) -> Result<bool, Error> {
        if !(1..=1_000_000).contains(&burst) || !(0..=1_000_000).contains(&refill_per_second) {
            return Err(Error::InvalidRequest);
        }
        let key = rate_key(scope);
        let capacity = burst.saturating_mul(1_000_000);
        let stored = match self.kv.get(&key).map_err(host)? {
            Some(bytes) if bytes.len() == 16 => Some((
                i64::from_be_bytes(bytes[..8].try_into().unwrap()),
                i64::from_be_bytes(bytes[8..].try_into().unwrap()),
            )),
            Some(_) => return Err(Error::CorruptLog),
            None => None,
        };
        // Refill from this scope's own last use. The shared authentication clock
        // advances on every request from any scope, so using it here would shrink
        // this bucket's refill as other peers get busier (WD-1). A clock that
        // moved backwards grants no extra tokens.
        let elapsed = stored
            .map(|(_, at)| now.saturating_sub(at).max(0))
            .unwrap_or(0);
        let tokens = stored
            .map(|(tokens, _)| tokens)
            .unwrap_or(capacity)
            .saturating_add(refill_per_second.saturating_mul(elapsed))
            .min(capacity);
        let cost = 1_000_000;
        // A refused request must not consume a token: storing `tokens - cost`
        // would deepen a negative debt on every refusal and could lock out a
        // bursty client indefinitely (RV-2).
        let (allowed, remaining) = if tokens >= cost {
            (true, tokens - cost)
        } else {
            (false, tokens)
        };
        let mut bytes = Vec::with_capacity(16);
        bytes.extend_from_slice(&remaining.to_be_bytes());
        bytes.extend_from_slice(&now.to_be_bytes());
        self.kv.put(&key, bytes).map_err(host)?;
        Ok(allowed)
    }

    fn reset_generation(
        &mut self,
        random: &mut dyn FnMut() -> Result<[u8; 32], Error>,
    ) -> Result<[u8; 32], Error> {
        for prefix in [CHALLENGE_PREFIX, LEGACY_CHALLENGE_PREFIX] {
            loop {
                let rows = self.kv.range(prefix, 128).map_err(host)?;
                if rows.is_empty() {
                    break;
                }
                for (key, _) in rows {
                    self.kv.delete(&key).map_err(host)?;
                }
            }
        }
        let generation = random()?;
        // Clear the rate rows too: they carry their own refill timestamp, so a
        // stale row would restart the bucket from an old clock (WD-3).
        loop {
            let rows = self.kv.range(RATE_PREFIX, 128).map_err(host)?;
            if rows.is_empty() {
                break;
            }
            for (key, _) in rows {
                self.kv.delete(&key).map_err(host)?;
            }
        }
        // Clear the clock high-water as part of the explicit recovery, matching
        // the native store. Keeping it would leave ClockReversal in place.
        self.write_state(generation, 0)?;
        Ok(generation)
    }
}
