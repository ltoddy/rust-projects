//! Public contract of the JSON Lines codec, exercised only through the
//! `tokio_util::codec` traits and the crate's exported types.

#![allow(clippy::unwrap_used)]

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::BytesMut;
use tokio::io::{AsyncRead, ReadBuf};
use tokio_jsonl::{
    Error, JsonlCodec, JsonlReader, LocatedRecord, MalformedLinePolicy, ReaderConfig,
};
use tokio_util::codec::{Decoder, Encoder};

/// Regression guard for the "scan cursor is not reset" bug: a long line
/// arriving one byte at a time must not re-scan the buffered prefix, otherwise
/// the work grows quadratically. This is a coarse guard, not a performance
/// assertion: a linear scan finishes in milliseconds even in debug builds, a
/// re-scanning one needs on the order of 1e8 byte comparisons and is markedly
/// slower.
#[test]
fn fragmented_newline_search_visits_each_byte_only_once() {
    let payload = "x".repeat(16 * 1024 - 3);
    let input = format!("\"{payload}\"\n");
    assert_eq!(input.len(), 16 * 1024);

    let mut codec = JsonlCodec::<String>::new();
    let mut src = BytesMut::new();
    let started = Instant::now();

    for (index, byte) in input.bytes().enumerate() {
        src.extend_from_slice(&[byte]);
        let item = codec.decode(&mut src).unwrap();
        if index + 1 == input.len() {
            assert_eq!(item.unwrap().len(), payload.len());
        } else {
            assert!(item.is_none());
        }
    }

    assert!(
        started.elapsed() < Duration::from_secs(5),
        "fragmented scan took {:?}",
        started.elapsed()
    );
    assert!(codec.decode_eof(&mut src).unwrap().is_none());
    assert!(src.is_empty());
    assert_eq!(codec.lines_read(), 1);
    assert_eq!(codec.bytes_read(), input.len() as u64);
}

/// Source that hands out at most `chunk` bytes per read, to drive the reader
/// through the same fragmentations as the decoder-only loops below.
struct Fragmented<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl AsyncRead for Fragmented<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let length = buf.remaining().min(self.chunk).min(self.data.len());
        let (head, tail) = self.data.split_at(length);
        buf.put_slice(head);
        self.data = tail;
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn records_blanks_crlf_and_errors_survive_any_fragmentation() {
    let input = b"\n12345678901234567890\r\n1\nbad\n\n2";

    for chunk in 1..=input.len() {
        let mut codec = JsonlCodec::<u64>::new();
        let mut src = BytesMut::new();
        let mut records = Vec::new();
        let mut errors = Vec::new();

        for fragment in input.chunks(chunk) {
            src.extend_from_slice(fragment);
            loop {
                match codec.decode(&mut src) {
                    Ok(Some(record)) => records.push((record, codec.lines_read())),
                    Ok(None) => break,
                    Err(error) => errors.push(error),
                }
            }
        }

        while let Some(item) = codec.decode_eof(&mut src).unwrap() {
            records.push((item, codec.lines_read()));
        }

        assert_eq!(
            records.iter().map(|(record, _)| *record).collect::<Vec<_>>(),
            vec![12_345_678_901_234_567_890, 1, 2]
        );
        assert_eq!(records.iter().map(|(_, line)| *line).collect::<Vec<_>>(), vec![2, 3, 6]);
        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0], Error::Json { line: 4, byte_offset: 25, .. }));
        assert_eq!(codec.lines_read(), 6);
        assert_eq!(codec.bytes_read(), input.len() as u64);

        // The direct `Decoder` interface drops positions, so read the same input
        // through the public reader to check `LocatedRecord`'s fields.
        let mut reader = JsonlReader::with_config(
            Fragmented { data: input, chunk },
            ReaderConfig::new().malformed_lines(MalformedLinePolicy::Report),
        );
        let mut located: Vec<(u64, u64, u64)> = Vec::new();
        while let Some(item) = reader.next_with_position().await {
            if let Ok(LocatedRecord { record, line, byte_offset }) = item {
                located.push((record, line, byte_offset));
            }
        }
        assert_eq!(located, vec![(12_345_678_901_234_567_890, 2, 1), (1, 3, 23), (2, 6, 30)]);
        assert_eq!(reader.lines_read(), 6);
        assert_eq!(reader.bytes_read(), input.len() as u64);
    }
}

#[test]
fn eof_is_permanent_even_for_an_empty_buffer() {
    let mut codec = JsonlCodec::<u64>::new();
    let mut src = BytesMut::new();

    assert!(codec.decode(&mut src).unwrap().is_none());
    assert!(codec.decode_eof(&mut src).unwrap().is_none());

    src.extend_from_slice(b"2\n");
    assert!(codec.decode(&mut src).unwrap().is_none());
    assert!(codec.decode_eof(&mut src).unwrap().is_none());
    assert_eq!((codec.lines_read(), codec.bytes_read()), (0, 0));
}

#[test]
fn lines_are_not_limited_by_length() {
    let long = "x".repeat(9 * 1024 * 1024);
    let mut codec = JsonlCodec::<String>::new();
    let mut src = BytesMut::from(format!("\"{long}\"").as_bytes());

    let record = codec.decode_eof(&mut src).unwrap().unwrap();
    assert_eq!(record.len(), long.len());
    assert!(src.is_empty());
}

#[test]
fn encoded_records_are_newline_terminated_and_round_trip() {
    let mut codec = JsonlCodec::<u64>::new();
    let mut bytes = BytesMut::new();

    codec.encode(7, &mut bytes).unwrap();
    codec.encode(&42, &mut bytes).unwrap();

    assert_eq!(&bytes[..], b"7\n42\n");
    assert_eq!(bytes.last(), Some(&b'\n'));

    let mut decoder = JsonlCodec::<u64>::new();
    assert_eq!(decoder.decode(&mut bytes).unwrap(), Some(7));
    assert_eq!(decoder.decode(&mut bytes).unwrap(), Some(42));
    assert_eq!(decoder.decode_eof(&mut bytes).unwrap(), None);
    assert!(bytes.is_empty());
    assert_eq!(decoder.lines_read(), 2);
}
