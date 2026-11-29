//! One-shot helpers that mirror [`std::fs`] / [`tokio::fs`].

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::AsyncWrite;

use crate::error::Error;
use crate::reader::JsonlReader;
use crate::writer::JsonlWriter;

/// Reads every record from `path` into memory.
///
/// This is the `fs::read_to_string` of this crate: the whole file is decoded
/// into a `Vec`. The default strict reader rejects malformed JSON, and
/// [`Error::Json`] carries the physical line number and byte offset. Lines are
/// not length-limited, so only read files you are willing to buffer.
///
/// Use [`JsonlReader`] for larger inputs or configurable malformed-line recovery.
/// Reader EOF is permanent: it does not follow later appends.
pub async fn read_all<T>(path: impl AsRef<Path>) -> Result<Vec<T>, Error>
where
    T: DeserializeOwned,
{
    let mut reader = JsonlReader::<_, T>::open(path).await?;
    let mut records = Vec::new();
    while let Some(record) = reader.next().await {
        records.push(record?);
    }
    Ok(records)
}

/// Truncates `path` (creating it if missing) and writes `records` to it.
///
/// Records that were already in the file are discarded immediately; use
/// [`append_all`] to keep them. This operation is not atomic or transactional:
/// failure can leave an empty file, a prefix of the records, or a partial tail.
/// Successful completion flushes and closes, but does not call `sync_all`.
/// After a file write/flush error, stop appending and inspect or repair the tail;
/// a successful retry does not prove complete record recovery.
pub async fn write_all<T>(
    path: impl AsRef<Path>,
    records: impl IntoIterator<Item = T>,
) -> Result<(), Error>
where
    T: Serialize,
{
    let writer = JsonlWriter::<_, T>::create(path).await?;
    write_records(writer, records).await
}

/// Appends `records` to `path`, creating it if missing.
///
/// The file is opened in append mode, so existing bytes are kept. Neither a
/// record nor the whole call is atomic: concurrent writers can interleave, and
/// failure can leave an appended prefix or partial tail. Use one writer per file.
/// Successful completion flushes and closes, but does not call `sync_all`.
/// After a file write/flush error, stop appending and inspect or repair the tail;
/// a successful retry does not prove complete record recovery.
pub async fn append_all<T>(
    path: impl AsRef<Path>,
    records: impl IntoIterator<Item = T>,
) -> Result<(), Error>
where
    T: Serialize,
{
    let writer = JsonlWriter::<_, T>::open(path).await?;
    write_records(writer, records).await
}

async fn write_records<W, T>(
    mut writer: JsonlWriter<W, T>,
    records: impl IntoIterator<Item = T>,
) -> Result<(), Error>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    for record in records {
        if let Err(err) = writer.encode(&record) {
            // Keep the records that were already accepted, then report.
            writer.flush().await?;
            return Err(err);
        }
        writer.spill_if_full().await?;
    }
    writer.close().await
}
