use super::{Error, db};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

use harmion_node::attachments::MAX_ORIGINAL_BYTES;

pub(super) fn initialize(connection: &Connection) -> Result<(), Error> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS attachment_originals (
            hash BLOB PRIMARY KEY CHECK(length(hash)=32),
            bytes BLOB NOT NULL CHECK(length(bytes)<=10485760)
        ) WITHOUT ROWID;",
        )
        .map_err(db)
}

pub(super) fn insert(connection: &Connection, hash: &[u8], bytes: &[u8]) -> Result<(), Error> {
    connection.execute(
        "INSERT INTO attachment_originals(hash, bytes) VALUES (?1, ?2) ON CONFLICT(hash) DO NOTHING",
        params![hash, bytes],
    ).map_err(db)?;
    Ok(())
}

fn verify(hash: &[u8], bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() > MAX_ORIGINAL_BYTES || Sha256::digest(bytes)[..] != *hash {
        return Err(Error::Storage("invalid attachment original".into()));
    }
    Ok(())
}

pub(super) fn restore(source: &Connection, destination: &Connection) -> Result<(), Error> {
    let mut statement = source
        .prepare("SELECT hash, bytes FROM attachment_originals")
        .map_err(db)?;
    let mut rows = statement.query([]).map_err(db)?;
    while let Some(row) = rows.next().map_err(db)? {
        let hash: Vec<u8> = row.get(0).map_err(db)?;
        let bytes: Vec<u8> = row.get(1).map_err(db)?;
        verify(&hash, &bytes)?;
        insert(destination, &hash, &bytes)?;
    }
    Ok(())
}
