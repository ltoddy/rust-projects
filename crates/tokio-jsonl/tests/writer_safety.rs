//! Regression tests for this layer's write progress, retries, and cancellation.
//!
//! The scripted inner writer has no internal buffering: accepted bytes go
//! directly to its output. These tests verify no replay at the AsyncWrite
//! boundary, not complete record recovery after a buffered writer or file loses
//! bytes on an I/O or flush error.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::io;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::task::{Context, Poll};

use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};
use tokio::io::AsyncWrite;
use tokio_jsonl::{Error, JsonlWriter};

#[derive(Debug)]
enum WriteStep {
    Limit(usize),
    Error(io::ErrorKind),
    Pending,
}

#[derive(Debug, Default)]
struct State {
    output: Vec<u8>,
    writes: VecDeque<WriteStep>,
    write_inputs: Vec<Vec<u8>>,
    pending_polls: usize,
    flush_errors: VecDeque<io::ErrorKind>,
    flush_calls: usize,
    shutdown_calls: usize,
}

#[derive(Clone, Debug, Default)]
struct ScriptedWriter(Rc<RefCell<State>>);

impl ScriptedWriter {
    fn new(writes: impl IntoIterator<Item = WriteStep>) -> Self {
        Self(Rc::new(RefCell::new(State {
            writes: writes.into_iter().collect(),
            ..State::default()
        })))
    }

    fn resume(&self) {
        assert!(matches!(self.0.borrow_mut().writes.pop_front(), Some(WriteStep::Pending)));
    }

    fn assert_output(&self, expected: &[u8]) {
        assert_eq!(self.0.borrow().output, expected);
    }
}

impl AsyncWrite for ScriptedWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut state = self.0.borrow_mut();
        state.write_inputs.push(buf.to_vec());
        let written = match state.writes.pop_front() {
            Some(WriteStep::Limit(limit)) => limit.min(buf.len()),
            Some(WriteStep::Error(kind)) => {
                return Poll::Ready(Err(io::Error::new(kind, "scripted write failure")));
            },
            Some(WriteStep::Pending) => {
                // Stay pending until the test cancels the future and resumes us.
                state.writes.push_front(WriteStep::Pending);
                state.pending_polls += 1;
                return Poll::Pending;
            },
            None => buf.len(),
        };
        state.output.extend_from_slice(&buf[..written]);
        Poll::Ready(Ok(written))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut state = self.0.borrow_mut();
        state.flush_calls += 1;
        match state.flush_errors.pop_front() {
            Some(kind) => Poll::Ready(Err(io::Error::new(kind, "scripted flush failure"))),
            None => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.borrow_mut().shutdown_calls += 1;
        Poll::Ready(Ok(()))
    }
}

fn assert_io_error(error: Error, kind: io::ErrorKind) {
    match error {
        Error::Io(error) => assert_eq!(error.kind(), kind),
        other => panic!("expected {kind:?} I/O error, got {other:?}"),
    }
}

#[tokio::test]
async fn short_writes_spill_at_the_threshold_without_flushing() {
    let sink = ScriptedWriter::new([WriteStep::Limit(1), WriteStep::Limit(2), WriteStep::Limit(1)]);
    let mut writer = JsonlWriter::<_, u64>::new(sink.clone()).with_flush_threshold(1);

    writer.write(&12345).await.unwrap();
    writer.write(&67890).await.unwrap();

    assert_eq!(writer.buffered_bytes(), 0);
    sink.assert_output(b"12345\n67890\n");
    assert_eq!(sink.0.borrow().flush_calls, 0);
    assert_eq!(sink.0.borrow().write_inputs[1], b"2345\n");

    writer.close().await.unwrap();
    sink.assert_output(b"12345\n67890\n");
    assert_eq!(sink.0.borrow().flush_calls, 1);
    assert_eq!(sink.0.borrow().shutdown_calls, 1);
}

#[tokio::test]
async fn short_write_then_io_error_flush_retry_and_close_do_not_replay_prefix() {
    let sink = ScriptedWriter::new([
        WriteStep::Limit(3),
        WriteStep::Error(io::ErrorKind::BrokenPipe),
        WriteStep::Limit(2),
    ]);
    let mut writer = JsonlWriter::<_, &str>::new(sink.clone());
    let expected = b"\"first\"\n\"second\"\n";
    writer.write(&"first").await.unwrap();
    writer.write(&"second").await.unwrap();
    sink.assert_output(b"");

    assert_io_error(writer.flush().await.unwrap_err(), io::ErrorKind::BrokenPipe);
    sink.assert_output(&expected[..3]);
    assert_eq!(writer.buffered_bytes(), expected.len() - 3);
    assert_eq!(sink.0.borrow().write_inputs[1], expected[3..]);
    assert_eq!(sink.0.borrow().flush_calls, 0);

    writer.flush().await.unwrap();
    assert_eq!(sink.0.borrow().write_inputs[2], expected[3..]);
    assert_eq!(writer.buffered_bytes(), 0);
    sink.assert_output(expected);
    writer.flush().await.unwrap();
    writer.close().await.unwrap();
    sink.assert_output(expected);
    assert_eq!(sink.0.borrow().shutdown_calls, 1);
}

#[tokio::test]
async fn close_after_a_partial_flush_error_writes_only_the_remaining_suffix() {
    let sink =
        ScriptedWriter::new([WriteStep::Limit(2), WriteStep::Error(io::ErrorKind::BrokenPipe)]);
    let mut writer = JsonlWriter::<_, u64>::new(sink.clone());
    writer.encode(&12345).unwrap();

    assert_io_error(writer.flush().await.unwrap_err(), io::ErrorKind::BrokenPipe);
    assert_eq!(writer.buffered_bytes(), 4);
    sink.assert_output(b"12");

    writer.close().await.unwrap();
    assert_eq!(sink.0.borrow().write_inputs[2], b"345\n");
    sink.assert_output(b"12345\n");
    assert_eq!(sink.0.borrow().flush_calls, 1);
    assert_eq!(sink.0.borrow().shutdown_calls, 1);
}

#[tokio::test]
async fn unbuffered_inner_write_error_is_recovered_by_flushing_not_resubmitting() {
    let sink = ScriptedWriter::new([
        WriteStep::Limit(2),
        WriteStep::Error(io::ErrorKind::PermissionDenied),
    ]);
    let mut writer = JsonlWriter::<_, u64>::new(sink.clone()).with_flush_threshold(6);

    assert_io_error(writer.write(&12345).await.unwrap_err(), io::ErrorKind::PermissionDenied);
    sink.assert_output(b"12");
    assert_eq!(writer.buffered_bytes(), 4);

    // The remainder is below the threshold, but flush must still drain it.
    writer.flush().await.unwrap();
    writer.close().await.unwrap();
    sink.assert_output(b"12345\n");
}

#[tokio::test]
async fn interrupted_writes_are_retried_before_and_after_progress() {
    let sink = ScriptedWriter::new([
        WriteStep::Error(io::ErrorKind::Interrupted),
        WriteStep::Limit(2),
        WriteStep::Error(io::ErrorKind::Interrupted),
        WriteStep::Limit(1),
    ]);
    let mut writer = JsonlWriter::<_, u64>::new(sink.clone());
    writer.encode(&12345).unwrap();

    writer.flush().await.unwrap();
    assert_eq!(writer.buffered_bytes(), 0);
    sink.assert_output(b"12345\n");
    assert_eq!(sink.0.borrow().write_inputs[0], b"12345\n");
    assert_eq!(sink.0.borrow().write_inputs[1], b"12345\n");
    assert_eq!(sink.0.borrow().write_inputs[2], b"345\n");
    assert_eq!(sink.0.borrow().write_inputs[3], b"345\n");
    writer.close().await.unwrap();
    sink.assert_output(b"12345\n");
}

#[tokio::test]
async fn write_zero_is_an_io_error_and_retains_only_the_unwritten_suffix() {
    let sink = ScriptedWriter::new([WriteStep::Limit(2), WriteStep::Limit(0)]);
    let mut writer = JsonlWriter::<_, u64>::new(sink.clone());
    writer.encode(&12345).unwrap();

    assert_io_error(writer.flush().await.unwrap_err(), io::ErrorKind::WriteZero);
    assert_eq!(writer.buffered_bytes(), 4);
    sink.assert_output(b"12");
    assert_eq!(sink.0.borrow().flush_calls, 0);

    writer.flush().await.unwrap();
    writer.close().await.unwrap();
    sink.assert_output(b"12345\n");
}

#[tokio::test]
async fn inner_flush_error_does_not_restore_already_written_bytes() {
    let sink = ScriptedWriter::new([WriteStep::Limit(2), WriteStep::Limit(1)]);
    sink.0.borrow_mut().flush_errors.push_back(io::ErrorKind::Other);
    let mut writer = JsonlWriter::<_, u64>::new(sink.clone());
    writer.encode(&12345).unwrap();

    assert_io_error(writer.flush().await.unwrap_err(), io::ErrorKind::Other);
    assert_eq!(writer.buffered_bytes(), 0);
    sink.assert_output(b"12345\n");
    let write_calls = sink.0.borrow().write_inputs.len();

    writer.flush().await.unwrap();
    writer.close().await.unwrap();
    assert_eq!(sink.0.borrow().write_inputs.len(), write_calls);
    assert_eq!(sink.0.borrow().flush_calls, 3);
    assert_eq!(sink.0.borrow().shutdown_calls, 1);
    sink.assert_output(b"12345\n");
}

#[tokio::test]
async fn cancelled_flush_after_a_prefix_resumes_without_replaying_it() {
    let sink = ScriptedWriter::new([WriteStep::Limit(3), WriteStep::Pending, WriteStep::Limit(2)]);
    let mut writer = JsonlWriter::<_, &str>::new(sink.clone());
    let expected = b"\"first\"\n\"second\"\n";
    writer.encode(&"first").unwrap();
    writer.encode(&"second").unwrap();

    {
        let mut flush = pin!(writer.flush());
        poll_fn(|cx| {
            assert!(flush.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        sink.assert_output(&expected[..3]);
        assert_eq!(sink.0.borrow().pending_polls, 1);
        assert_eq!(sink.0.borrow().flush_calls, 0);
        // Leaving this scope cancels the pinned flush future while pending.
    }

    assert_eq!(writer.buffered_bytes(), expected.len() - 3);
    sink.resume();
    writer.flush().await.unwrap();
    assert_eq!(sink.0.borrow().write_inputs[2], expected[3..]);
    assert_eq!(writer.buffered_bytes(), 0);
    writer.close().await.unwrap();
    sink.assert_output(expected);
}

#[tokio::test]
async fn cancelled_write_can_leave_the_entire_record_buffered() {
    let sink = ScriptedWriter::new([WriteStep::Pending]);
    let mut writer = JsonlWriter::<_, u64>::new(sink.clone()).with_flush_threshold(1);

    {
        let mut write = pin!(writer.write(&12345));
        poll_fn(|cx| {
            assert!(write.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
    }

    assert_eq!(writer.buffered_bytes(), 6);
    sink.assert_output(b"");
    sink.resume();
    // Do not call write(&12345) again: the first call already encoded it.
    writer.flush().await.unwrap();
    writer.close().await.unwrap();
    sink.assert_output(b"12345\n");
}

#[derive(Debug)]
struct FallibleRecord {
    value: u64,
    fail: bool,
}

impl Serialize for FallibleRecord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut record = serializer.serialize_struct("FallibleRecord", 1)?;
        record.serialize_field("value", &self.value)?;
        if self.fail {
            // JSON bytes have already been emitted before this error.
            return Err(serde::ser::Error::custom("failure after serializing a field"));
        }
        record.end()
    }
}

#[tokio::test]
async fn partial_serialization_failure_rolls_back_without_losing_prior_records() {
    let sink = ScriptedWriter::default();
    let mut writer = JsonlWriter::<_, FallibleRecord>::new(sink.clone());
    writer.write(&FallibleRecord { value: 1, fail: false }).await.unwrap();
    let buffered_before = writer.buffered_bytes();

    assert!(matches!(
        writer.encode(&FallibleRecord { value: 2, fail: true }),
        Err(Error::Serialize(_))
    ));
    assert_eq!(writer.buffered_bytes(), buffered_before);
    assert!(matches!(
        writer.write(&FallibleRecord { value: 3, fail: true }).await,
        Err(Error::Serialize(_))
    ));
    assert_eq!(writer.buffered_bytes(), buffered_before);
    sink.assert_output(b"");
    assert!(sink.0.borrow().write_inputs.is_empty());

    writer.write(&FallibleRecord { value: 4, fail: false }).await.unwrap();
    writer.flush().await.unwrap();
    writer.close().await.unwrap();
    sink.assert_output(b"{\"value\":1}\n{\"value\":4}\n");
}

#[tokio::test]
async fn close_reports_flush_errors_without_shutting_down() {
    let sink = ScriptedWriter::default();
    sink.0.borrow_mut().flush_errors.push_back(io::ErrorKind::Other);
    let mut writer = JsonlWriter::<_, u64>::new(sink.clone());
    writer.encode(&12345).unwrap();

    assert_io_error(writer.close().await.unwrap_err(), io::ErrorKind::Other);
    sink.assert_output(b"12345\n");
    assert_eq!(sink.0.borrow().flush_calls, 1);
    assert_eq!(sink.0.borrow().shutdown_calls, 0);
}
