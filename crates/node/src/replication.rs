//! Transaction-level replication primitives. The network-facing service must
//! authenticate the peer and validate membership before invoking these functions.
use crate::{
    Error,
    storage::{Transaction, accept_records},
};
use harmion_domain::NodeId;
use harmion_protocol::{LogEpoch, MAX_PAGE_ENTRIES, MAX_PAGE_RECORD_BYTES, Page};

pub fn high(tx: &mut dyn Transaction) -> Result<u64, Error> {
    tx.accepted_high()
}

pub fn page(
    tx: &mut dyn Transaction,
    epoch: LogEpoch,
    after: u64,
    high: u64,
) -> Result<Page, Error> {
    if tx.identity().epoch != epoch {
        return Err(Error::IdentityMismatch);
    }
    if after > high || high > tx.accepted_high()? {
        return Err(Error::InvalidPage);
    }
    let entries = tx.accepted_page(after, high)?;
    let through = entries.last().map_or(high, |entry| entry.seq);
    Ok(Page {
        epoch,
        after,
        through,
        high,
        entries,
    })
}

/// Commit the returned cursor before sending any ACK. A stale after asks the caller
/// to re-query the durable cursor; a lost ACK does not cause duplicate log rows.
pub fn receive(tx: &mut dyn Transaction, sender: NodeId, page: &Page) -> Result<u64, Error> {
    if sender == tx.identity().node {
        return Err(Error::IdentityMismatch);
    }
    let current = tx.cursor(sender, page.epoch)?;
    if page.after != current {
        return Err(Error::CursorMismatch { current });
    }
    validate_page(page, harmion_protocol::Record::bytes)?;
    accept_records(
        tx,
        &page
            .entries
            .iter()
            .map(|entry| entry.record.clone())
            .collect::<Vec<_>>(),
    )?;
    tx.set_cursor(sender, page.epoch, page.through)?;
    Ok(page.through)
}

pub fn validate_page<T>(page: &Page<T>, record_bytes: fn(&T) -> &[u8]) -> Result<(), Error> {
    if page.after > page.through
        || page.through > page.high
        || page.entries.len() > MAX_PAGE_ENTRIES
    {
        return Err(Error::InvalidPage);
    }
    let mut previous = page.after;
    let mut bytes = 0;
    for entry in &page.entries {
        if entry.seq <= previous || entry.seq > page.through {
            return Err(Error::InvalidPage);
        }
        previous = entry.seq;
        bytes += record_bytes(&entry.record).len();
        if bytes > MAX_PAGE_RECORD_BYTES {
            return Err(Error::InvalidPage);
        }
    }
    if page
        .entries
        .last()
        .map_or(page.through != page.high, |entry| entry.seq != page.through)
    {
        return Err(Error::InvalidPage);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_protocol::{LogEntry, Page};

    fn page(after: u64, through: u64, high: u64, entries: Vec<LogEntry<Vec<u8>>>) -> Page<Vec<u8>> {
        Page {
            epoch: LogEpoch([1; 32]),
            after,
            through,
            high,
            entries,
        }
    }

    fn entry(seq: u64, len: usize) -> LogEntry<Vec<u8>> {
        LogEntry {
            seq,
            record: vec![0; len],
        }
    }

    fn bytes(record: &Vec<u8>) -> &[u8] {
        record
    }

    #[test]
    fn validate_page_enforces_after_through_high_and_the_entry_count() {
        assert!(matches!(
            validate_page(&page(2, 1, 1, Vec::new()), bytes),
            Err(Error::InvalidPage)
        ));
        assert!(validate_page(&page(2, 2, 2, Vec::new()), bytes).is_ok());
        // Only through > high is invalid; the entry matches through so the
        // trailing consistency check would otherwise accept the page.
        assert!(matches!(
            validate_page(&page(0, 2, 1, vec![entry(2, 0)]), bytes),
            Err(Error::InvalidPage)
        ));
        let too_many: Vec<LogEntry<Vec<u8>>> = (1..=MAX_PAGE_ENTRIES as u64 + 1)
            .map(|seq| entry(seq, 0))
            .collect();
        let through = too_many.len() as u64;
        assert!(matches!(
            validate_page(&page(0, through, through, too_many), bytes),
            Err(Error::InvalidPage)
        ));
        assert!(validate_page(&page(0, 2, 2, vec![entry(1, 0), entry(2, 0)]), bytes).is_ok());
    }

    #[test]
    fn validate_page_enforces_the_cumulative_record_byte_budget() {
        let half = MAX_PAGE_RECORD_BYTES / 2;
        // Exactly at the budget is accepted.
        assert!(validate_page(&page(0, 2, 2, vec![entry(1, half), entry(2, half)]), bytes).is_ok());
        // A byte over the budget is rejected across entries even though each
        // entry alone fits.
        assert!(matches!(
            validate_page(
                &page(0, 2, 2, vec![entry(1, half + 1), entry(2, half + 1)]),
                bytes
            ),
            Err(Error::InvalidPage)
        ));
    }
}
