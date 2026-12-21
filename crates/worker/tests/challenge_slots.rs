//! The Worker challenge store's slot ring: no live-row eviction, a bounded
//! eight-slot cap, in-place reuse of spent slots, and no rate-row rewrite when
//! the bucket is already full.
use harmion_domain::NodeId;
use harmion_node::Error;
use harmion_node::https_peer::{ChallengeRecord, ChallengeStore, STORE_SCOPE};
use harmion_protocol::https_peer::{Commitment, PayloadClass};
use harmion_worker::{MemoryKv, WorkerChallenges};

const REQUESTER: NodeId = NodeId([3; 32]);
const TTL_MICROS: i64 = 60_000_000;

fn record(byte: u8, generation: [u8; 32], now: i64) -> ChallengeRecord {
    ChallengeRecord {
        requester: REQUESTER,
        client_nonce: [byte; 32],
        generation,
        challenge_nonce: [byte.wrapping_add(1); 32],
        challenge_request_hash: [byte.wrapping_add(2); 32],
        challenge_hash: [byte.wrapping_add(3); 32],
        commitment: Commitment {
            class: PayloadClass::Data,
            inner_length: 1,
            inner_digest: [byte.wrapping_add(4); 32],
        },
        ttl_ms: 60_000,
        expires_at: now + TTL_MICROS,
        used: false,
    }
}

fn issue(ch: &mut WorkerChallenges<MemoryKv>, byte: u8, now: i64) -> Result<(), Error> {
    ch.challenge_transaction(|tx| {
        let mut random = || Ok([7u8; 32]);
        let clock = tx.clock(now, &mut random)?;
        tx.reclaim(clock.now, 32)?;
        let nonce = [byte; 32];
        if tx.challenge(REQUESTER, nonce)?.is_some() {
            return Ok(());
        }
        if !tx.take_rate(REQUESTER, clock.now, 16, 2)? {
            return Err(Error::Storage("requester bucket exhausted".into()));
        }
        if !tx.take_rate(STORE_SCOPE, clock.now, 64, 8)? {
            return Err(Error::Storage("store bucket exhausted".into()));
        }
        tx.insert_challenge(&record(byte, clock.generation, clock.now))?;
        Ok(())
    })
}

fn consume(ch: &mut WorkerChallenges<MemoryKv>, byte: u8, now: i64) -> Result<bool, Error> {
    ch.challenge_transaction(|tx| {
        let mut random = || Ok([7u8; 32]);
        let clock = tx.clock(now, &mut random)?;
        tx.reclaim(clock.now, 32)?;
        tx.consume_challenge(REQUESTER, [byte; 32], clock.now)
    })
}

fn count(ch: &mut WorkerChallenges<MemoryKv>) -> u64 {
    ch.challenge_transaction(|tx| tx.count_challenges(Some(REQUESTER)))
        .unwrap()
}

#[test]
fn two_live_challenges_for_one_requester_are_both_kept() {
    let mut ch = WorkerChallenges::new(MemoryKv::new());
    issue(&mut ch, 1, 1_000_000).unwrap();
    issue(&mut ch, 2, 2_000_000).unwrap();
    assert_eq!(count(&mut ch), 2);
    ch.challenge_transaction(|tx| {
        assert!(tx.challenge(REQUESTER, [1; 32])?.is_some());
        assert!(tx.challenge(REQUESTER, [2; 32])?.is_some());
        Ok(())
    })
    .unwrap();
}

#[test]
fn ninth_live_challenge_is_rejected_without_evicting_any_row() {
    let mut ch = WorkerChallenges::new(MemoryKv::new());
    for byte in 1..=8 {
        issue(&mut ch, byte, i64::from(byte) * 1_000_000).unwrap();
    }
    assert_eq!(count(&mut ch), 8);
    let error = issue(&mut ch, 9, 9_000_000).unwrap_err();
    assert!(matches!(error, Error::Storage(_)), "unexpected {error:?}");
    assert_eq!(count(&mut ch), 8);
    for byte in 1..=8 {
        ch.challenge_transaction(|tx| {
            assert!(
                tx.challenge(REQUESTER, [byte; 32])?.is_some(),
                "challenge {byte} was evicted"
            );
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn spent_slot_is_reused_in_place() {
    let mut ch = WorkerChallenges::new(MemoryKv::new());
    issue(&mut ch, 1, 1_000_000).unwrap();
    assert!(consume(&mut ch, 1, 1_500_000).unwrap());
    let before = ch.host().committed_writes();
    // 9 has the same preferred slot as 1; the spent slot must be overwritten,
    // not inserted as a new row.
    issue(&mut ch, 9, 2_000_000).unwrap();
    let after = ch.host().committed_writes();
    assert_eq!(
        after - before,
        4,
        "expected one state write, two rate writes and one slot write"
    );
    assert_eq!(count(&mut ch), 1);
    assert!(
        ch.challenge_transaction(|tx| tx.challenge(REQUESTER, [1; 32]))
            .unwrap()
            .is_none()
    );
    assert!(
        ch.challenge_transaction(|tx| tx.challenge(REQUESTER, [9; 32]))
            .unwrap()
            .is_some()
    );
}

#[test]
fn spaced_requests_refresh_the_rate_clock() {
    let mut ch = WorkerChallenges::new(MemoryKv::new());
    for i in 0..5u8 {
        let now = 1_000_000 + i64::from(i) * 1_000_000;
        issue(&mut ch, i + 1, now).unwrap();
        assert!(consume(&mut ch, i + 1, now + 500_000).unwrap());
    }
    let before = ch.host().committed_writes();
    for i in 0..5u8 {
        let now = 20_000_000 + i64::from(i) * 1_000_000;
        // Same preferred slots as 1..=5, but distinct client nonces: the spent
        // rows are reused in place.
        issue(&mut ch, i + 9, now).unwrap();
        assert!(consume(&mut ch, i + 9, now + 500_000).unwrap());
    }
    let writes = ch.host().committed_writes() - before;
    // Each rate row carries its own refill timestamp, so it is rewritten on
    // every use; the bucket is full again after a second (WD-1).
    assert_eq!(
        writes, 30,
        "ten state writes, ten rate writes and ten slot updates"
    );
}

#[test]
fn burst_round_still_writes_both_rate_buckets() {
    let mut ch = WorkerChallenges::new(MemoryKv::new());
    // Warm the slots and leave the durable buckets drained, the shape a real
    // five-exchange round has when it reuses the same slots back to back.
    for i in 0..5u8 {
        let now = 1_000_000 + i64::from(i) * 100_000;
        issue(&mut ch, i + 1, now).unwrap();
        assert!(consume(&mut ch, i + 1, now + 50_000).unwrap());
    }
    let before = ch.host().committed_writes();
    for i in 0..5u8 {
        let now = 20_000_000 + i64::from(i) * 100_000;
        issue(&mut ch, i + 9, now).unwrap();
        assert!(consume(&mut ch, i + 9, now + 50_000).unwrap());
    }
    let writes = ch.host().committed_writes() - before;
    assert_eq!(
        writes, 30,
        "a sub-refill burst changes the bucket each time: state (10) + rate (10) + slot (10)"
    );
}

fn slot_record(
    requester: NodeId,
    slot: u8,
    generation: [u8; 32],
    now: i64,
    used: bool,
) -> ChallengeRecord {
    let mut nonce = [0u8; 32];
    nonce[0] = slot;
    ChallengeRecord {
        requester,
        client_nonce: nonce,
        generation,
        challenge_nonce: [slot.wrapping_add(1); 32],
        challenge_request_hash: [slot.wrapping_add(2); 32],
        challenge_hash: [slot.wrapping_add(3); 32],
        commitment: Commitment {
            class: PayloadClass::Data,
            inner_length: 1,
            inner_digest: [slot.wrapping_add(4); 32],
        },
        ttl_ms: 60_000,
        expires_at: now + TTL_MICROS,
        used,
    }
}

#[test]
fn a_requester_bucket_refills_from_its_own_clock() {
    let mut ch = WorkerChallenges::new(MemoryKv::new());
    let other = NodeId([9; 32]);
    // Drain the requester's bucket at t=0 (burst 2, refill 1/s).
    for _ in 0..2 {
        assert!(
            ch.challenge_transaction(|tx| tx.take_rate(REQUESTER, 0, 2, 1))
                .unwrap()
        );
    }
    assert!(
        !ch.challenge_transaction(|tx| tx.take_rate(REQUESTER, 0, 2, 1))
            .unwrap()
    );
    // Other scopes advance the shared authentication clock to t=900ms.
    for i in 0..5i64 {
        let at = 800_000 + i * 25_000;
        ch.challenge_transaction(|tx| {
            let mut random = || Ok([7u8; 32]);
            let clock = tx.clock(at, &mut random)?;
            assert!(tx.take_rate(other, clock.now, 16, 2)?);
            Ok(())
        })
        .unwrap();
    }
    // The requester refilled for the full two seconds since its own last use,
    // not for the 1.1s since the shared clock last moved (WD-1). Refusals do not
    // consume tokens, so two full seconds grant two tokens (RV-2).
    assert!(
        ch.challenge_transaction(|tx| tx.take_rate(REQUESTER, 2_000_000, 2, 1))
            .unwrap()
    );
    assert!(
        ch.challenge_transaction(|tx| tx.take_rate(REQUESTER, 2_000_000, 2, 1))
            .unwrap()
    );
    assert!(
        !ch.challenge_transaction(|tx| tx.take_rate(REQUESTER, 2_000_000, 2, 1))
            .unwrap()
    );
}

#[test]
fn store_live_count_pages_past_a_window_of_spent_rows() {
    let mut ch = WorkerChallenges::new(MemoryKv::new());
    ch.challenge_transaction(|tx| {
        let mut random = || Ok([7u8; 32]);
        let clock = tx.clock(0, &mut random)?;
        // 64 requesters hold spent rows: 512 rows sort before any later
        // requester, which is the window the old fixed range stopped at.
        for byte in 1..=64u8 {
            for slot in 0..8u8 {
                tx.insert_challenge(&slot_record(
                    NodeId([byte; 32]),
                    slot,
                    clock.generation,
                    clock.now,
                    true,
                ))?;
            }
        }
        // Eight more requesters hold live rows after that window.
        for byte in 65..=72u8 {
            for slot in 0..8u8 {
                tx.insert_challenge(&slot_record(
                    NodeId([byte; 32]),
                    slot,
                    clock.generation,
                    clock.now,
                    false,
                ))?;
            }
        }
        assert_eq!(tx.count_challenges(None)?, 64, "live rows past the window");
        Ok(())
    })
    .unwrap();
}
