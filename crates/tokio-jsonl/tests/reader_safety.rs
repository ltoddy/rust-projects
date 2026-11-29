//! Regression tests for position-aware, cancellation-safe and unbounded reading.

#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

use bytes::BytesMut;
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};
use tokio_jsonl::{
    Error, JsonlCodec, JsonlReader, LocatedRecord, MalformedLinePolicy, ReaderConfig, ReaderStream,
};
use tokio_stream::{Stream, StreamExt};
use tokio_util::codec::Decoder;

const KIB: usize = 1024;
const MIB: usize = 1024 * 1024;

#[derive(Debug)]
struct Fragmented {
    input: Vec<u8>,
    position: usize,
    chunk: usize,
}

impl Fragmented {
    fn new(input: impl AsRef<[u8]>, chunk: usize) -> Self {
        Self { input: input.as_ref().to_vec(), position: 0, chunk }
    }
}

impl AsyncRead for Fragmented {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let length = self.chunk.min(buf.remaining()).min(self.input.len() - self.position);
        buf.put_slice(&self.input[self.position..self.position + length]);
        self.position += length;
        Poll::Ready(Ok(()))
    }
}

#[derive(Debug)]
enum Step {
    Data(&'static [u8]),
    Eof,
    Io,
}

#[derive(Debug)]
struct Resumable {
    steps: VecDeque<Step>,
    polls: Arc<AtomicUsize>,
}

impl Resumable {
    fn new(steps: impl IntoIterator<Item = Step>) -> (Self, Arc<AtomicUsize>) {
        let polls = Arc::new(AtomicUsize::new(0));
        (Self { steps: steps.into_iter().collect(), polls: polls.clone() }, polls)
    }
}

impl AsyncRead for Resumable {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.polls.fetch_add(1, Ordering::SeqCst);
        match self.steps.pop_front().unwrap_or(Step::Eof) {
            Step::Data(bytes) => {
                let length = bytes.len().min(buf.remaining());
                buf.put_slice(&bytes[..length]);
                if length < bytes.len() {
                    self.steps.push_front(Step::Data(&bytes[length..]));
                }
                Poll::Ready(Ok(()))
            },
            Step::Eof => Poll::Ready(Ok(())),
            Step::Io => Poll::Ready(Err(std::io::Error::other("test failure"))),
        }
    }
}

/// Lines are no longer bounded, so configuration only carries a policy.
fn config(policy: MalformedLinePolicy) -> ReaderConfig {
    ReaderConfig::new().malformed_lines(policy)
}

fn located(record: u64, line: u64, byte_offset: u64) -> LocatedRecord<u64> {
    LocatedRecord { record, line, byte_offset }
}

fn assert_json(error: Error, line: u64, byte_offset: u64) {
    match error {
        Error::Json { line: got_line, byte_offset: got_offset, .. } => {
            assert_eq!((got_line, got_offset), (line, byte_offset));
        },
        other => panic!("expected JSON error, got {other:?}"),
    }
}

/// Polls a `next`-style future exactly once and asserts it made no progress.
async fn assert_pending_once<F: Future>(mut future: Pin<&mut F>, what: &str) {
    poll_fn(|cx| {
        assert!(future.as_mut().poll(cx).is_pending(), "{what} made progress too early");
        Poll::Ready(())
    })
    .await;
}

#[test]
fn default_config_only_carries_malformed_lines() {
    assert_eq!(ReaderConfig::new(), ReaderConfig::default());
    assert_eq!(ReaderConfig::default().malformed_lines, MalformedLinePolicy::Stop);
    for policy in
        [MalformedLinePolicy::Stop, MalformedLinePolicy::Report, MalformedLinePolicy::Skip]
    {
        assert_eq!(config(policy).malformed_lines, policy);
        assert_eq!(config(policy), ReaderConfig::default().malformed_lines(policy));
    }
}

#[tokio::test]
async fn fragmented_offsets_include_blank_lines_crlf_and_unterminated_tail() {
    let input = b"\n\r\n  \n10\r\n\t\n20\n30";
    for chunk in 1..=input.len() {
        let mut reader = JsonlReader::<_, u64>::new(Fragmented::new(input, chunk));
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(10, 4, 6));
        assert_eq!((reader.lines_read(), reader.bytes_read()), (4, 10));
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(20, 6, 12));
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(30, 7, 15));
        assert!(reader.next().await.is_none());
        assert_eq!((reader.lines_read(), reader.bytes_read(), reader.skipped_lines()), (7, 17, 0));
        for _ in 0..4 {
            assert!(reader.next_with_position().await.is_none());
        }
    }
}

#[tokio::test]
async fn default_strict_failure_is_permanent_even_with_buffered_good_records() {
    let mut reader = JsonlReader::<_, u64>::new(b"1\nbad\n2\n3".as_slice());
    assert_eq!(reader.next().await.unwrap().unwrap(), 1);
    assert_json(reader.next_with_position().await.unwrap().unwrap_err(), 2, 2);
    for _ in 0..8 {
        assert!(reader.next().await.is_none());
        assert!(reader.next_with_position().await.is_none());
        assert_eq!((reader.lines_read(), reader.bytes_read(), reader.skipped_lines()), (2, 6, 0));
    }
}

#[tokio::test]
async fn report_recovers_from_malformed_lines_with_correct_offsets() {
    // Line 4 is long, but length is no longer special: it is just bad JSON.
    let input = b"\nno\r\n7\n12345more\r\n8\nbad";
    for chunk in [1, 2, 3, 5, 64] {
        let mut reader = JsonlReader::<_, u64>::with_config(
            Fragmented::new(input, chunk),
            config(MalformedLinePolicy::Report),
        );
        assert_json(reader.next().await.unwrap().unwrap_err(), 2, 1);
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(7, 3, 5));
        assert_json(reader.next().await.unwrap().unwrap_err(), 4, 7);
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(8, 5, 18));
        assert_json(reader.next().await.unwrap().unwrap_err(), 6, 20);
        assert!(reader.next().await.is_none());
        assert_eq!((reader.lines_read(), reader.bytes_read(), reader.skipped_lines()), (6, 23, 0));
        assert!(reader.next().await.is_none());
    }
}

#[tokio::test]
async fn skip_counts_only_suppressed_bad_lines_not_blanks() {
    let input = b"\nno\r\n7\n12345more\r\n\n8\nbad";
    let mut reader = JsonlReader::<_, u64>::with_config(
        Fragmented::new(input, 1),
        config(MalformedLinePolicy::Skip),
    );
    assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(7, 3, 5));
    assert_eq!(reader.skipped_lines(), 1);
    assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(8, 6, 19));
    assert_eq!(reader.skipped_lines(), 2);
    assert!(reader.next().await.is_none());
    assert_eq!((reader.lines_read(), reader.bytes_read(), reader.skipped_lines()), (7, 24, 3));
}

#[tokio::test]
async fn unterminated_tail_is_never_emitted_before_eof_or_a_newline() {
    let (mut sender, input) = tokio::io::duplex(64);
    let mut reader = JsonlReader::<_, u64>::with_config(input, config(MalformedLinePolicy::Report));
    sender.write_all(b"12345").await.unwrap();
    {
        let mut next = std::pin::pin!(reader.next());
        assert_pending_once(next.as_mut(), "partial line without LF").await;
    }
    assert_eq!((reader.lines_read(), reader.bytes_read()), (0, 0));
    sender.write_all(b"6789\n9\n").await.unwrap();
    assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(123456789, 1, 0));
    assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(9, 2, 10));
    drop(sender);
    assert!(reader.next().await.is_none());
    assert_eq!((reader.lines_read(), reader.bytes_read()), (2, 12));
}

#[tokio::test]
async fn eof_during_a_partial_line_yields_one_record_and_no_phantom_line() {
    for policy in [MalformedLinePolicy::Report, MalformedLinePolicy::Skip] {
        let mut reader =
            JsonlReader::<_, u64>::with_config(Fragmented::new(b"\n123456789", 1), config(policy));
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(123456789, 2, 1));
        assert!(reader.next().await.is_none());
        assert_eq!((reader.lines_read(), reader.bytes_read()), (2, 10));
        assert_eq!(reader.skipped_lines(), 0);
        assert!(reader.next().await.is_none());
    }
}

#[tokio::test]
async fn malformed_eof_is_reported_once_or_skipped_under_each_policy() {
    for policy in
        [MalformedLinePolicy::Stop, MalformedLinePolicy::Report, MalformedLinePolicy::Skip]
    {
        let mut reader =
            JsonlReader::<_, u64>::with_config(Fragmented::new(b"1\nbad", 1), config(policy));
        assert_eq!(reader.next().await.unwrap().unwrap(), 1);
        if policy != MalformedLinePolicy::Skip {
            assert_json(reader.next().await.unwrap().unwrap_err(), 2, 2);
        }
        for _ in 0..4 {
            assert!(reader.next().await.is_none());
        }
        assert_eq!((reader.lines_read(), reader.bytes_read()), (2, 5));
        assert_eq!(reader.skipped_lines(), u64::from(policy == MalformedLinePolicy::Skip));
    }
}

#[tokio::test]
async fn eof_bad_then_good_and_final_bad_recovers_as_stream_items() {
    let (input, polls) =
        Resumable::new([Step::Data(b"bad\n1\nbad"), Step::Eof, Step::Data(b"2\n")]);
    let mut stream = ReaderStream::<_, u64>::new(input, config(MalformedLinePolicy::Report));
    assert_json(stream.next().await.unwrap().unwrap_err(), 1, 0);
    assert_eq!(stream.next().await.unwrap().unwrap(), located(1, 2, 4));
    assert_json(stream.next().await.unwrap().unwrap_err(), 3, 6);
    assert!(stream.next().await.is_none());
    let at_eof = polls.load(Ordering::SeqCst);
    for _ in 0..8 {
        assert!(stream.next().await.is_none(), "EOF None must be permanent");
    }
    assert_eq!(polls.load(Ordering::SeqCst), at_eof);
}

#[tokio::test]
async fn newline_and_crlf_boundaries_keep_offsets_across_fragment_sizes() {
    // No byte limit: every line here is a valid record, including the CRLF ones.
    for chunk in 1..=6 {
        let mut reader = JsonlReader::<_, u64>::with_config(
            Fragmented::new(b"1234\n1234\r\n2\r\n3", chunk),
            config(MalformedLinePolicy::Report),
        );
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(1234, 1, 0));
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(1234, 2, 5));
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(2, 3, 11));
        assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(3, 4, 14));
        assert!(reader.next().await.is_none());
        assert_eq!((reader.lines_read(), reader.bytes_read()), (4, 15));
    }
}

#[tokio::test]
async fn whitespace_lines_are_skipped_and_never_counted_as_skipped() {
    let mut reader = JsonlReader::<_, u64>::with_config(
        Fragmented::new(b"    \n     \n1\n", 1),
        config(MalformedLinePolicy::Report),
    );
    assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(1, 3, 11));
    assert!(reader.next().await.is_none());
    assert_eq!((reader.lines_read(), reader.bytes_read(), reader.skipped_lines()), (3, 13, 0));
}

#[tokio::test]
async fn records_are_measured_in_bytes_not_unicode_characters() {
    let mut reader = JsonlReader::<_, String>::with_config(
        Fragmented::new("\"é\"\n\"éé\"\n\"a\"", 1),
        config(MalformedLinePolicy::Report),
    );
    let first = reader.next_with_position().await.unwrap().unwrap();
    assert_eq!((first.record.as_str(), first.line, first.byte_offset), ("é", 1, 0));
    assert_eq!(first.record.len(), 2, "é is two UTF-8 bytes");
    let second = reader.next_with_position().await.unwrap().unwrap();
    assert_eq!((second.record.as_str(), second.line, second.byte_offset), ("éé", 2, 5));
    assert_eq!(second.record.len(), 4);
    let tail = reader.next_with_position().await.unwrap().unwrap();
    assert_eq!((tail.record.as_str(), tail.line, tail.byte_offset), ("a", 3, 12));
    assert!(reader.next().await.is_none());
    assert_eq!(reader.bytes_read(), 15);
}

#[tokio::test]
async fn one_mib_string_line_is_decoded_without_a_limit() {
    let payload = "a".repeat(MIB);
    let input = format!("\"{payload}\"\n");
    let mut reader = JsonlReader::<_, String>::new(Fragmented::new(input.as_bytes(), 64 * KIB));
    let record = reader.next_with_position().await.unwrap().unwrap();
    assert_eq!(record.record.len(), MIB);
    assert_eq!((record.line, record.byte_offset), (1, 0));
    assert!(reader.next().await.is_none());
    assert_eq!((reader.lines_read(), reader.bytes_read()), (1, (MIB + 3) as u64));
}

#[tokio::test]
async fn nine_mib_input_without_newline_is_one_record_at_eof() {
    // Accepts more than the old 8 MiB default limit.
    let payload = "a".repeat(9 * MIB);
    let input = format!("\"{payload}\"");
    assert!(!input.contains('\n'));
    let mut reader = JsonlReader::<_, String>::new(Fragmented::new(input.as_bytes(), 64 * KIB));
    let record = reader.next_with_position().await.unwrap().unwrap();
    assert_eq!(record.record.len(), 9 * MIB);
    assert_eq!((record.line, record.byte_offset), (1, 0));
    let expected_bytes = (9 * MIB + 2) as u64;
    assert_eq!((reader.lines_read(), reader.bytes_read()), (1, expected_bytes));
    for _ in 0..3 {
        assert!(reader.next().await.is_none());
    }
    assert_eq!(
        (reader.lines_read(), reader.bytes_read(), reader.skipped_lines()),
        (1, expected_bytes, 0)
    );
}

#[tokio::test]
async fn oversized_whitespace_line_is_skipped_without_counting() {
    let mut input = vec![b' '; MIB];
    input.extend_from_slice(b"\n1\n");
    let mut reader = JsonlReader::<_, u64>::new(Fragmented::new(input.as_slice(), 64 * KIB));
    assert_eq!(
        reader.next_with_position().await.unwrap().unwrap(),
        located(1, 2, (MIB + 1) as u64)
    );
    assert!(reader.next().await.is_none());
    assert_eq!(
        (reader.lines_read(), reader.bytes_read(), reader.skipped_lines()),
        (2, (MIB + 3) as u64, 0)
    );
}

#[tokio::test]
async fn fragmented_256_kib_record_reports_no_progress_until_terminated() {
    let (mut sender, input) = tokio::io::duplex(64 * KIB);
    let mut stream = ReaderStream::<_, String>::new(input, ReaderConfig::new());
    let payload = "b".repeat(256 * KIB);
    let line = format!("\"{payload}\"");
    for chunk in line.as_bytes().chunks(KIB) {
        sender.write_all(chunk).await.unwrap();
        let poll = poll_fn(|cx| Poll::Ready(Pin::new(&mut stream).poll_next(cx))).await;
        assert!(poll.is_pending(), "record completed before the line ended: {poll:?}");
        assert_eq!(stream.lines_read(), 0, "no complete line yet");
        assert_eq!(stream.bytes_read(), 0, "buffered bytes are not counted yet");
    }
    drop(sender);
    let record = stream.next().await.unwrap().unwrap();
    assert_eq!(record.record.len(), 256 * KIB);
    assert_eq!((record.line, record.byte_offset), (1, 0));
    assert!(stream.next().await.is_none());
    assert_eq!((stream.lines_read(), stream.bytes_read()), (1, (256 * KIB + 2) as u64));
}

#[tokio::test]
async fn io_errors_are_fatal_under_all_policies_without_repolling() {
    for policy in
        [MalformedLinePolicy::Stop, MalformedLinePolicy::Report, MalformedLinePolicy::Skip]
    {
        let (input, polls) = Resumable::new([Step::Data(b"1\n"), Step::Io, Step::Data(b"2\n")]);
        let mut reader = JsonlReader::<_, u64>::with_config(input, config(policy));
        assert_eq!(reader.next().await.unwrap().unwrap(), 1);
        assert!(matches!(reader.next().await.unwrap(), Err(Error::Io(_))));
        let at_failure = polls.load(Ordering::SeqCst);
        for _ in 0..5 {
            assert!(reader.next().await.is_none());
        }
        assert_eq!(polls.load(Ordering::SeqCst), at_failure);
    }
}

#[tokio::test]
async fn eof_none_never_revives_a_resumable_source() {
    for policy in
        [MalformedLinePolicy::Stop, MalformedLinePolicy::Report, MalformedLinePolicy::Skip]
    {
        let (input, polls) = Resumable::new([Step::Data(b"1"), Step::Eof, Step::Data(b"2\n")]);
        let mut reader = JsonlReader::<_, u64>::with_config(input, config(policy));
        assert_eq!(reader.next().await.unwrap().unwrap(), 1);
        assert!(reader.next().await.is_none());
        let at_eof = polls.load(Ordering::SeqCst);
        for _ in 0..6 {
            assert!(reader.next_with_position().await.is_none());
        }
        assert_eq!(polls.load(Ordering::SeqCst), at_eof);
        assert_eq!((reader.lines_read(), reader.bytes_read()), (1, 1));
    }
}

#[tokio::test]
async fn cancelled_next_keeps_partial_records_and_scan_state() {
    let (mut sender, input) = tokio::io::duplex(64);
    let mut reader = JsonlReader::<_, u64>::new(input);
    sender.write_all(b"12").await.unwrap();
    {
        let mut next = std::pin::pin!(reader.next());
        assert_pending_once(next.as_mut(), "partial record").await;
    }
    assert_eq!((reader.lines_read(), reader.bytes_read()), (0, 0));
    sender.write_all(b"3\n4\n").await.unwrap();
    assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(123, 1, 0));
    assert_eq!(reader.next().await.unwrap().unwrap(), 4);
    drop(sender);
    assert!(reader.next().await.is_none());
}

#[tokio::test]
async fn cancelled_skip_next_keeps_buffered_progress_and_counts() {
    let (mut sender, input) = tokio::io::duplex(64);
    let mut reader = JsonlReader::<_, u64>::with_config(input, config(MalformedLinePolicy::Skip));
    sender.write_all(b"bad\n123456789").await.unwrap();
    {
        let mut next = std::pin::pin!(reader.next_with_position());
        assert_pending_once(next.as_mut(), "buffered partial line").await;
    }
    // Only the finished bad line is consumed; the partial line stays buffered.
    assert_eq!((reader.skipped_lines(), reader.lines_read(), reader.bytes_read()), (1, 1, 4));
    let _: &tokio::io::DuplexStream = reader.inner().get_ref();
    sender.write_all(b"xx\n2\n").await.unwrap();
    assert_eq!(reader.next_with_position().await.unwrap().unwrap(), located(2, 3, 16));
    assert_eq!(reader.skipped_lines(), 2);
    drop(sender);
    assert!(reader.next().await.is_none());
    assert_eq!(reader.bytes_read(), 18);
}

#[tokio::test]
async fn stream_reports_bad_lines_as_flat_results() {
    let mut stream =
        ReaderStream::<_, u64>::new(b"bad\n1\n".as_slice(), config(MalformedLinePolicy::Report));
    assert_json(stream.next().await.unwrap().unwrap_err(), 1, 0);
    assert_eq!(stream.next().await.unwrap().unwrap(), located(1, 2, 4));
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn into_inner_preserves_buffered_records_with_safe_stream_type() {
    let mut reader = JsonlReader::<_, u64>::new(b"1\n2\n".as_slice());
    assert_eq!(reader.next().await.unwrap().unwrap(), 1);
    let mut inner: ReaderStream<_, u64> = reader.into_inner();
    assert_eq!((inner.lines_read(), inner.bytes_read()), (1, 2));
    assert_eq!(inner.next().await.unwrap().unwrap(), located(2, 2, 2));
    assert_eq!((inner.lines_read(), inner.bytes_read()), (2, 4));
    assert!(inner.next().await.is_none());
}

#[test]
fn direct_codec_still_has_decoder_item_t() {
    fn assert_item<D: Decoder<Item = u64, Error = Error>>(_: &D) {}
    let mut codec = JsonlCodec::<u64>::new();
    assert_item(&codec);
    let mut src = BytesMut::from(b"\n1\nbad\n2".as_slice());
    assert_eq!(codec.decode(&mut src).unwrap(), Some(1));
    assert_json(codec.decode(&mut src).unwrap_err(), 3, 3);
    assert_eq!(codec.decode_eof(&mut src).unwrap(), Some(2));
    assert!(codec.decode_eof(&mut src).unwrap().is_none());
    assert_eq!((codec.lines_read(), codec.bytes_read()), (4, 8));
}

#[derive(Debug)]
struct InfiniteNoLf {
    polls: Arc<AtomicUsize>,
    prefix: Option<&'static [u8]>,
}

impl InfiniteNoLf {
    fn new(prefix: Option<&'static [u8]>) -> (Self, Arc<AtomicUsize>) {
        let polls = Arc::new(AtomicUsize::new(0));
        (Self { polls: polls.clone(), prefix }, polls)
    }
}

impl AsyncRead for InfiniteNoLf {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let count = self.polls.fetch_add(1, Ordering::SeqCst) + 1;
        // Bound a regression's work instead of hanging or exhausting test memory.
        assert!(count <= 32, "terminated stream kept polling an infinite source");
        if let Some(prefix) = self.prefix.take() {
            assert!(buf.remaining() >= prefix.len());
            buf.put_slice(prefix);
        } else {
            let bytes = [b'x'; 16];
            let length = buf.remaining().min(bytes.len());
            buf.put_slice(&bytes[..length]);
        }
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn strict_failure_into_inner_never_polls_infinite_no_lf_source() {
    // Length is unbounded now, so an endless unterminated source is not a failure
    // by itself; a malformed first line still is, and must stay permanent.
    for prefix in [Some(b"bad\n".as_slice()), Some(b"bad\n2\n".as_slice())] {
        let (input, polls) = InfiniteNoLf::new(prefix);
        let mut reader =
            JsonlReader::<_, u64>::with_config(input, config(MalformedLinePolicy::Stop));
        assert_json(reader.next().await.unwrap().unwrap_err(), 1, 0);
        let at_failure = polls.load(Ordering::SeqCst);
        let position = (reader.lines_read(), reader.bytes_read(), reader.skipped_lines());
        assert_eq!(at_failure, 1);
        assert!(reader.next_with_position().await.is_none());
        let mut stream = reader.into_inner();
        for _ in 0..100 {
            assert!(StreamExt::next(&mut stream).await.is_none());
            assert_eq!(
                (stream.lines_read(), stream.bytes_read(), stream.skipped_lines()),
                position
            );
        }
        assert_eq!(polls.load(Ordering::SeqCst), at_failure);
    }
}

#[tokio::test]
async fn directly_constructed_strict_stream_never_polls_after_failure() {
    for prefix in [Some(b"bad\n".as_slice()), Some(b"bad\n2\n".as_slice())] {
        let (input, polls) = InfiniteNoLf::new(prefix);
        let mut stream = ReaderStream::<_, u64>::new(input, config(MalformedLinePolicy::Stop));
        assert!(stream.next().await.unwrap().is_err());
        let at_failure = polls.load(Ordering::SeqCst);
        let source: &InfiniteNoLf = stream.get_ref();
        assert!(Arc::ptr_eq(&source.polls, &polls));
        for _ in 0..100 {
            assert!(stream.next().await.is_none());
        }
        assert_eq!(polls.load(Ordering::SeqCst), at_failure);
    }
}

#[tokio::test]
async fn io_failure_before_or_after_into_inner_never_repolls_under_any_policy() {
    for policy in
        [MalformedLinePolicy::Stop, MalformedLinePolicy::Report, MalformedLinePolicy::Skip]
    {
        for fail_before_unwrap in [false, true] {
            let (input, polls) = Resumable::new([Step::Data(b"1\n"), Step::Io, Step::Data(b"2\n")]);
            let mut reader = JsonlReader::<_, u64>::with_config(input, config(policy));
            assert_eq!(reader.next().await.unwrap().unwrap(), 1);
            if fail_before_unwrap {
                assert!(matches!(reader.next().await.unwrap(), Err(Error::Io(_))));
            }
            let mut stream = reader.into_inner();
            if !fail_before_unwrap {
                assert!(matches!(stream.next().await.unwrap(), Err(Error::Io(_))));
            }
            let at_failure = polls.load(Ordering::SeqCst);
            for _ in 0..8 {
                assert!(stream.next().await.is_none());
            }
            assert_eq!(polls.load(Ordering::SeqCst), at_failure);
            assert_eq!((stream.lines_read(), stream.bytes_read()), (1, 2));
        }
    }
}

#[tokio::test]
async fn eof_before_or_after_into_inner_never_repolls_under_any_policy() {
    for policy in
        [MalformedLinePolicy::Stop, MalformedLinePolicy::Report, MalformedLinePolicy::Skip]
    {
        for eof_before_unwrap in [false, true] {
            let (input, polls) = Resumable::new([Step::Data(b"1"), Step::Eof, Step::Data(b"2\n")]);
            let mut reader = JsonlReader::<_, u64>::with_config(input, config(policy));
            assert_eq!(reader.next().await.unwrap().unwrap(), 1);
            if eof_before_unwrap {
                assert!(reader.next().await.is_none());
            }
            let mut stream = reader.into_inner();
            assert!(stream.next().await.is_none());
            let at_eof = polls.load(Ordering::SeqCst);
            for _ in 0..8 {
                assert!(stream.next().await.is_none());
            }
            assert_eq!(polls.load(Ordering::SeqCst), at_eof);
            assert_eq!((stream.lines_read(), stream.bytes_read()), (1, 1));
        }
    }
}

#[tokio::test]
async fn report_and_skip_work_with_stream_combinators() {
    for policy in [MalformedLinePolicy::Report, MalformedLinePolicy::Skip] {
        let mut stream = ReaderStream::<_, u64>::new(
            Fragmented::new(b"bad\n1\n123456x\n2\n3", 1),
            config(policy),
        );
        let (records, failures): (Vec<_>, usize) = (&mut stream)
            .map(|item| match item {
                Ok(record) => (Some(record), false),
                Err(_) => (None, true),
            })
            .fold((Vec::new(), 0), |(mut records, failures), (record, failed)| {
                if let Some(record) = record {
                    records.push(record);
                }
                (records, failures + usize::from(failed))
            })
            .await;
        assert_eq!(records, vec![located(1, 2, 4), located(2, 4, 14), located(3, 5, 16)]);
        assert_eq!(failures, if policy == MalformedLinePolicy::Report { 2 } else { 0 });
        assert_eq!(stream.skipped_lines(), if policy == MalformedLinePolicy::Skip { 2 } else { 0 });
        assert_eq!((stream.lines_read(), stream.bytes_read()), (5, 17));
        assert!(stream.next().await.is_none());
    }
}

#[tokio::test]
async fn stream_and_reader_do_not_require_record_unpin() {
    #[derive(Debug, serde::Deserialize)]
    struct PinnedRecord {
        value: u64,
        #[serde(skip)]
        _pin: std::marker::PhantomPinned,
    }

    fn assert_unpin<U: Unpin>(_: &U) {}
    let mut stream =
        ReaderStream::<_, PinnedRecord>::new(b"{\"value\":1}\n".as_slice(), ReaderConfig::new());
    assert_unpin(&stream);
    assert_eq!(stream.next().await.unwrap().unwrap().record.value, 1);
    assert!(stream.next().await.is_none());
    let mut reader = JsonlReader::<_, PinnedRecord>::new(b"{\"value\":2}\n".as_slice());
    assert_eq!(reader.next().await.unwrap().unwrap().value, 2);
    assert!(reader.into_inner().next().await.is_none());
}
