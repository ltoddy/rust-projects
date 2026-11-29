//! A [`tokio_util::codec`] implementation for [JSON Lines](https://jsonlines.org/).

use std::marker::PhantomData;

use bytes::{BufMut, BytesMut};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_util::codec::{Decoder, Encoder};

use crate::error::Error;

/// A decoded record and the position of its physical line in the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedRecord<T> {
    /// The deserialized JSON value.
    pub record: T,
    /// 1-based physical line number, including blank and malformed lines.
    pub line: u64,
    /// Zero-based byte offset of the line's start, including preceding CR/LF bytes.
    pub byte_offset: u64,
}

/// Encodes `T` as one JSON value per line and decodes lines back into `T`.
///
/// When decoding, blank lines are skipped and a trailing `\r` (from `\r\n`
/// terminators) is stripped, so files produced on Windows parse the same way as
/// files produced on unix. A final line without a terminator is still emitted.
///
/// Physical lines have no length limit. An incremental scan cursor keeps
/// newline detection linear in the input size, but an unterminated line stays
/// buffered until its terminator or EOF arrives. Bound the source yourself when
/// reading untrusted input.
///
/// JSON errors carry physical line positions. The direct [`Decoder`] interface
/// remains `Item = T`, with malformed lines returned as decoder errors. The
/// reader uses a separate adapter for recovery.
pub struct JsonlCodec<T> {
    line: u64,
    bytes: u64,
    scanned: usize,
    finished: bool,
    _item: PhantomData<fn() -> T>,
}

impl<T> Default for JsonlCodec<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> std::fmt::Debug for JsonlCodec<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JsonlCodec")
            .field("line", &self.line)
            .field("bytes", &self.bytes)
            .field("scanned", &self.scanned)
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl<T> JsonlCodec<T> {
    /// Creates a codec positioned at the first line.
    pub fn new() -> Self {
        Self { line: 0, bytes: 0, scanned: 0, finished: false, _item: PhantomData }
    }

    /// Number of physical lines consumed, including blank lines.
    pub fn lines_read(&self) -> u64 {
        self.line
    }

    /// Number of logically consumed bytes, including blanks and CR/LF.
    ///
    /// Buffered bytes of an unfinished line are not counted yet.
    pub fn bytes_read(&self) -> u64 {
        self.bytes
    }

    /// Searches only the bytes after the previous scan, so each byte is visited
    /// at most once while a line is incomplete.
    fn newline(src: &[u8], start: usize) -> Option<usize> {
        src[start..].iter().position(|byte| *byte == b'\n').map(|pos| start + pos)
    }

    /// Frames errors as records so recovery does not trip FramedRead's error state.
    pub(crate) fn decode_record(
        &mut self,
        src: &mut BytesMut,
        eof: bool,
    ) -> Option<Result<LocatedRecord<T>, Error>>
    where
        T: DeserializeOwned,
    {
        if self.finished {
            return None;
        }
        loop {
            let start = self.scanned.min(src.len());
            let newline = Self::newline(src, start);
            self.scanned = src.len();
            let length = if let Some(pos) = newline {
                pos
            } else if eof && !src.is_empty() {
                src.len()
            } else {
                if eof {
                    self.finished = true;
                }
                return None;
            };

            let byte_offset = self.bytes;
            let consumed = length + usize::from(newline.is_some());
            let mut line = src.split_to(consumed);
            self.bytes += consumed as u64;
            self.line += 1;
            self.scanned = 0;
            line.truncate(length);
            if line.last() == Some(&b'\r') {
                line.truncate(line.len() - 1);
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            return Some(
                serde_json::from_slice(&line)
                    .map(|record| LocatedRecord { record, line: self.line, byte_offset })
                    .map_err(|source| Error::Json { line: self.line, byte_offset, source }),
            );
        }
    }
}

impl<T: DeserializeOwned> Decoder for JsonlCodec<T> {
    type Item = T;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        self.decode_record(src, false).transpose().map(|item| item.map(|located| located.record))
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        self.decode_record(src, true).transpose().map(|item| item.map(|located| located.record))
    }
}

impl<T: Serialize> Encoder<T> for JsonlCodec<T> {
    type Error = Error;

    fn encode(&mut self, item: T, dst: &mut BytesMut) -> Result<(), Self::Error> {
        encode_record(&item, dst)
    }
}

impl<T: Serialize> Encoder<&T> for JsonlCodec<T> {
    type Error = Error;

    fn encode(&mut self, item: &T, dst: &mut BytesMut) -> Result<(), Self::Error> {
        encode_record(item, dst)
    }
}

/// Serializes `item` and appends it plus a `\n` to `dst`.
pub(crate) fn encode_record<T: Serialize + ?Sized>(
    item: &T,
    dst: &mut BytesMut,
) -> Result<(), Error> {
    let start = dst.len();
    let result = {
        let mut writer = (&mut *dst).writer();
        serde_json::to_writer(&mut writer, item)
    };
    if let Err(source) = result {
        // Do not leave a half written record in the buffer.
        dst.truncate(start);
        return Err(Error::Serialize(source));
    }
    dst.put_u8(b'\n');
    Ok(())
}
