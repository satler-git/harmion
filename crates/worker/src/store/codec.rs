use crate::kv::HostError;
use crate::sql::SqlValue;
use harmion_node::Error;

pub(super) fn host_error(error: HostError) -> Error {
    Error::Storage(error.0)
}
pub(super) fn host_error_msg(message: &str) -> HostError {
    HostError(message.into())
}
pub(super) fn value(row: &[SqlValue], index: usize) -> Result<Vec<u8>, Error> {
    match row.get(index) {
        Some(SqlValue::Blob(bytes)) => Ok(bytes.clone()),
        _ => Err(Error::CorruptLog),
    }
}
pub(super) fn text(row: &[SqlValue], index: usize) -> Result<String, Error> {
    match row.get(index) {
        Some(SqlValue::Text(value)) => Ok(value.clone()),
        _ => Err(Error::CorruptLog),
    }
}
pub(super) fn small(row: &[SqlValue], index: usize) -> Result<u8, Error> {
    match row.get(index) {
        Some(SqlValue::Int(value)) => u8::try_from(*value).map_err(|_| Error::CorruptLog),
        Some(SqlValue::Blob(bytes)) if bytes.len() == 1 => Ok(bytes[0]),
        _ => Err(Error::CorruptLog),
    }
}
pub(super) fn nonnegative(row: &[SqlValue], index: usize) -> Result<u64, Error> {
    match row.get(index) {
        Some(SqlValue::Int(value)) if *value >= 0 => Ok(*value as u64),
        _ => Err(Error::CorruptLog),
    }
}
pub(super) fn position(row: &[SqlValue], index: usize) -> Result<u64, Error> {
    let bytes = value(row, index)?;
    Ok(u64::from_be_bytes(
        bytes.try_into().map_err(|_| Error::CorruptLog)?,
    ))
}
pub(super) fn fixed(bytes: Vec<u8>) -> Result<[u8; 32], Error> {
    bytes.try_into().map_err(|_| Error::CorruptLog)
}
pub(super) fn byte(value: u8) -> SqlValue {
    SqlValue::Blob(vec![value])
}
