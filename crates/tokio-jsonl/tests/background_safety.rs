//! Regression tests for bounded background appending and observable shutdown.
#![cfg(feature = "background")]
#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::future::{Future, poll_fn};
use std::io;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use serde::ser::SerializeSeq;
use serde::{Serialize, Serializer};
use tokio::time::timeout;
use tokio_jsonl::{
    Error, JsonlHandle, RotationConfig, SyncPolicy, WriterConfig, spawn_writer, spawn_writer_with,
};

const DEADLINE: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct PartialRecord(bool);

impl Serialize for PartialRecord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(None)?;
        seq.serialize_element(&42)?;
        if self.0 {
            return Err(serde::ser::Error::custom("intentional partial serialization"));
        }
        seq.end()
    }
}

#[tokio::test]
async fn serialization_failure_belongs_to_caller_and_never_corrupts_buffer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let handle = spawn_writer::<PartialRecord>(&path).await.unwrap();
    handle.write(PartialRecord(false)).await.unwrap();
    assert!(matches!(handle.write(PartialRecord(true)).await, Err(Error::Serialize(_))));
    assert!(!handle.is_closed());
    assert!(handle.last_error().is_none());
    handle.write_confirmed(PartialRecord(false)).await.unwrap();
    timeout(DEADLINE, handle.close()).await.unwrap().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"[42]\n[42]\n");
}

#[derive(Debug)]
struct SendNotSync(Cell<u64>);

impl Serialize for SendNotSync {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.0.get())
    }
}

#[tokio::test]
async fn send_not_sync_record_has_send_future_and_sync_handle() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<JsonlHandle<SendNotSync>>();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let handle = spawn_writer::<SendNotSync>(&path).await.unwrap();
    let clone = handle.clone();
    timeout(
        DEADLINE,
        tokio::spawn(async move {
            clone.write(SendNotSync(Cell::new(7))).await.unwrap();
            clone.write_confirmed(SendNotSync(Cell::new(8))).await.unwrap();
            clone.write_synced(SendNotSync(Cell::new(9))).await.unwrap();
        }),
    )
    .await
    .unwrap()
    .unwrap();
    handle.close().await.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"7\n8\n9\n");
}

#[tokio::test]
async fn borrowed_records_do_not_require_static_lifetime() {
    let dir = tempfile::tempdir().unwrap();
    let text = String::from("borrowed");
    let handle = spawn_writer::<&str>(dir.path().join("records.jsonl")).await.unwrap();
    handle.write(text.as_str()).await.unwrap();
    handle.close().await.unwrap();
}

#[tokio::test]
async fn cap_one_concurrency_close_drains_and_rejects_every_clone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let handle =
        spawn_writer_with::<u64>(&path, WriterConfig::new().queue_capacity(1)).await.unwrap();
    let mut workers = Vec::new();
    for worker in 0..16 {
        let clone = handle.clone();
        workers.push(tokio::spawn(async move {
            for record in 0..16 {
                clone.write(worker * 16 + record).await.unwrap();
            }
        }));
    }
    timeout(DEADLINE, async {
        for worker in workers {
            worker.await.unwrap();
        }
        let clone = handle.clone();
        let (a, b, c) = tokio::join!(handle.close(), clone.close(), handle.close());
        a.unwrap();
        b.unwrap();
        c.unwrap();
        handle.close().await.unwrap();
        assert!(handle.is_closed() && clone.is_closed());
        assert!(matches!(clone.write(999).await, Err(Error::Closed)));
        assert!(matches!(handle.write_confirmed(999).await, Err(Error::Closed)));
        assert!(matches!(handle.write_synced(999).await, Err(Error::Closed)));
        assert!(matches!(handle.flush().await, Err(Error::Closed)));
        assert!(matches!(clone.sync().await, Err(Error::Closed)));
    })
    .await
    .unwrap();
    let data = std::fs::read_to_string(path).unwrap();
    let mut records: Vec<u64> =
        data.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    records.sort_unstable();
    assert_eq!(records, (0..256).collect::<Vec<_>>());
}

#[tokio::test]
async fn cancelling_polled_close_does_not_cancel_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let handle = spawn_writer::<u64>(&path).await.unwrap();
    for record in 0..32 {
        handle.write(record).await.unwrap();
    }
    {
        let mut close = pin!(handle.close());
        poll_fn(|cx| {
            assert!(close.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
    }
    assert!(handle.is_closed());
    assert!(matches!(handle.write(999).await, Err(Error::Closed)));
    timeout(DEADLINE, handle.wait_closed()).await.unwrap().unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap().lines().count(), 32);
}

#[tokio::test]
async fn limits_reject_current_record_without_stopping_worker_or_truncating() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    std::fs::write(&path, b"0\n").unwrap();
    let handle =
        spawn_writer_with::<u64>(&path, WriterConfig::new().max_file_size(8)).await.unwrap();
    assert!(matches!(handle.write(123).await, Ok(())));
    assert!(matches!(handle.write_confirmed(12).await, Err(Error::FileSizeLimit { max_bytes: 8 })));
    handle.write(1).await.unwrap();
    assert!(matches!(handle.write(2).await, Err(Error::FileSizeLimit { max_bytes: 8 })));
    assert!(handle.last_error().is_none());
    handle.sync().await.unwrap();
    handle.close().await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"0\n123\n1\n");

    // A single record over the file cap is also rejected on the caller.
    let second =
        spawn_writer_with::<u64>(&path, WriterConfig::new().max_file_size(2)).await.unwrap();
    assert!(matches!(second.write(10).await, Err(Error::FileSizeLimit { max_bytes: 2 })));
    assert!(matches!(second.write(1).await, Err(Error::FileSizeLimit { max_bytes: 2 })));
    second.close().await.unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"0\n123\n1\n");
}

#[tokio::test]
async fn long_records_are_never_rejected_by_length() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let handle = spawn_writer_with::<String>(&path, WriterConfig::new()).await.unwrap();
    // The default configuration never limits record length, not even at 9 MiB.
    let long = "x".repeat(9 * 1024 * 1024);
    timeout(DEADLINE, handle.write(long.clone())).await.unwrap().unwrap();
    handle.write("ok".into()).await.unwrap();
    timeout(DEADLINE, handle.close()).await.unwrap().unwrap();
    let written = std::fs::read(&path).unwrap();
    assert_eq!(written.len(), long.len() + 3 + b"\"ok\"\n".len());
    assert_eq!(&written[..1], b"\"");
    assert_eq!(&written[1..1 + long.len()], long.as_bytes());
    assert_eq!(&written[1 + long.len()..], b"\"\n\"ok\"\n");
    assert!(handle.last_error().is_none());
}

#[tokio::test]
async fn invalid_public_config_is_rejected_before_file_creation_or_change() {
    let dir = tempfile::tempdir().unwrap();
    let absent = dir.path().join("absent");
    let existing = dir.path().join("existing");
    std::fs::write(&existing, b"preserved\n").unwrap();
    let invalid = [
        WriterConfig { flush_interval: Duration::ZERO, ..WriterConfig::default() },
        WriterConfig::new().flush_interval(Duration::ZERO),
        WriterConfig { flush_interval: Duration::MAX, ..WriterConfig::default() },
        WriterConfig { flush_threshold: 0, ..WriterConfig::default() },
        WriterConfig { queue_capacity: 0, ..WriterConfig::default() },
        WriterConfig { queue_capacity: usize::MAX, ..WriterConfig::default() },
        WriterConfig { max_file_size: Some(0), ..WriterConfig::default() },
        WriterConfig::new().rotation(RotationConfig { max_bytes: 0, max_files: 1 }),
        WriterConfig::new().rotation(RotationConfig { max_bytes: 1, max_files: 0 }),
        WriterConfig::new()
            .max_file_size(1)
            .rotation(RotationConfig { max_bytes: 1, max_files: 1 }),
    ];
    for config in invalid {
        for path in [&absent, &existing] {
            let error = spawn_writer_with::<u64>(path, config.clone()).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
        assert!(!absent.exists());
        assert_eq!(std::fs::read(&existing).unwrap(), b"preserved\n");
    }
    let clamped = WriterConfig::new().flush_threshold(0).queue_capacity(0);
    assert_eq!((clamped.flush_threshold, clamped.queue_capacity), (1, 1));
    assert_eq!(clamped.flush_interval, WriterConfig::default().flush_interval);
    assert!(WriterConfig::new().flush_interval(Duration::ZERO).flush_interval.is_zero());
}

fn assert_original(error: Error, original: &Arc<Error>) {
    match error {
        Error::Background(error) => assert!(Arc::ptr_eq(&error, original)),
        other => panic!("expected original background error, got {other:?}"),
    }
}

fn runtime_drop_reports_original_error(drive_worker: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let runtime_a = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let handle = runtime_a.block_on(async {
        let handle = spawn_writer_with::<u64>(
            &path,
            WriterConfig::new().flush_interval(Duration::from_secs(3600)),
        )
        .await
        .unwrap();
        if drive_worker {
            timeout(DEADLINE, handle.write(1)).await.unwrap().unwrap();
            tokio::task::yield_now().await;
        }
        // Otherwise return without yielding after spawn: current-thread spawn
        // does not poll the supervisor synchronously, so it remains unpolled.
        handle
    });
    assert!(!handle.is_closed());
    drop(runtime_a);

    let original = handle.last_error().expect("runtime drop must retain its failure");
    assert!(matches!(original.as_ref(), Error::Io(error)
        if error.kind() == io::ErrorKind::Interrupted
            && error.to_string().contains("background writer runtime/task aborted")));
    assert!(handle.is_closed());
    let runtime_b = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime_b.block_on(async {
        timeout(DEADLINE, async {
            assert_original(handle.wait_closed().await.unwrap_err(), &original);
            let clone = handle.clone();
            let (first, second) = tokio::join!(handle.close(), clone.close());
            assert_original(first.unwrap_err(), &original);
            assert_original(second.unwrap_err(), &original);
            assert_original(handle.close().await.unwrap_err(), &original);
            assert_original(handle.write(2).await.unwrap_err(), &original);
            assert_original(handle.write_confirmed(2).await.unwrap_err(), &original);
            assert_original(handle.write_synced(2).await.unwrap_err(), &original);
            assert_original(handle.flush().await.unwrap_err(), &original);
            assert_original(handle.sync().await.unwrap_err(), &original);
            assert!(Arc::ptr_eq(&handle.last_error().unwrap(), &original));
        })
        .await
        .unwrap();
    });
}

#[test]
fn runtime_drop_before_supervisor_poll_does_not_strand_completion() {
    runtime_drop_reports_original_error(false);
}

#[test]
fn runtime_drop_after_worker_admission_does_not_strand_completion() {
    runtime_drop_reports_original_error(true);
}

#[test]
fn normal_completion_disarms_guard_before_runtime_drop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let runtime_a = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let handle = runtime_a.block_on(async {
        let handle = spawn_writer::<u64>(&path).await.unwrap();
        handle.write(1).await.unwrap();
        timeout(DEADLINE, handle.close()).await.unwrap().unwrap();
        handle
    });
    drop(runtime_a);
    assert!(handle.last_error().is_none());
    let runtime_b = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime_b.block_on(async {
        timeout(DEADLINE, handle.wait_closed()).await.unwrap().unwrap();
        timeout(DEADLINE, handle.close()).await.unwrap().unwrap();
    });
    assert_eq!(std::fs::read(path).unwrap(), b"1\n");
}

// Linux /dev/full supplies real write errors; absent on macOS. Periodic and final
// sync failures are probed against a real device below.
#[cfg(unix)]
#[tokio::test]
async fn real_io_failure_is_preserved_if_dev_full_is_available() {
    if !std::path::Path::new("/dev/full").exists() {
        return;
    }
    timeout(DEADLINE, async {
        let handle = spawn_writer::<u64>("/dev/full").await.unwrap();
        handle.write(1).await.unwrap();
        let failure = handle.flush().await.unwrap_err();
        let original = handle.last_error().unwrap();
        assert!(matches!(original.as_ref(), Error::Io(_)));
        assert_original(failure, &original);
        assert_original(handle.close().await.unwrap_err(), &original);
        assert_original(handle.write(2).await.unwrap_err(), &original);
        assert_original(handle.sync().await.unwrap_err(), &original);
    })
    .await
    .unwrap();
}

// Probes the platform instead of assuming any device rejects fsync; both the
// periodic tick and the final close must surface the same original error.
#[cfg(unix)]
#[tokio::test]
async fn real_periodic_and_final_sync_failure_if_device_cannot_sync() {
    let device = std::path::Path::new("/dev/null");
    if std::fs::OpenOptions::new().write(true).open(device).unwrap().sync_all().is_ok() {
        return;
    }
    for periodic in [false, true] {
        timeout(DEADLINE, async {
            let config =
                WriterConfig::new().sync_policy(SyncPolicy::OnFlush).flush_interval(if periodic {
                    Duration::from_millis(1)
                } else {
                    Duration::from_secs(3600)
                });
            let handle = spawn_writer_with::<u64>(device, config).await.unwrap();
            let result = if periodic { handle.wait_closed().await } else { handle.close().await };
            let original = handle.last_error().expect("sync failure must be retained");
            assert!(matches!(original.as_ref(), Error::Io(_)));
            assert_original(result.unwrap_err(), &original);
            assert_original(handle.close().await.unwrap_err(), &original);
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn accepted_records_are_drained_on_close() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let handle = spawn_writer_with::<u64>(
        &path,
        WriterConfig::new().queue_capacity(1).flush_interval(Duration::from_secs(3600)),
    )
    .await
    .unwrap();
    // Admitted before close starts, so it must reach the file with the rest.
    handle.write(0).await.unwrap();
    let producer_handle = handle.clone();
    let producer = tokio::spawn(async move {
        let mut accepted = Vec::new();
        for record in 1..64u64 {
            match producer_handle.write(record).await {
                Ok(()) => accepted.push(record),
                Err(Error::Closed) => break,
                Err(error) => panic!("unexpected write failure: {error:?}"),
            }
        }
        accepted
    });
    let mut accepted = timeout(DEADLINE, async {
        // Let the producer block on the single queue slot before closing.
        tokio::task::yield_now().await;
        handle.close().await.unwrap();
        producer.await.unwrap()
    })
    .await
    .unwrap();
    accepted.insert(0, 0);
    // Every record whose write resolved successfully was drained by close.
    let expected: String = accepted.iter().map(|record| format!("{record}\n")).collect();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
}

#[tokio::test]
async fn dropping_last_handle_flushes_without_stalling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    let handle = spawn_writer::<u64>(&path).await.unwrap();
    handle.write(1).await.unwrap();
    let clone = handle.clone();
    drop(handle);
    drop(clone);
    // No handle is left to await: poll the file instead of sleeping a fixed delay.
    timeout(DEADLINE, async {
        loop {
            if tokio::fs::read(&path).await.unwrap() == b"1\n" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("dropping the last handle must flush buffered records");
}

fn archive_path(path: &std::path::Path, index: usize) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    std::path::PathBuf::from(name)
}

#[tokio::test]
async fn rotation_counts_existing_and_buffered_bytes_and_bounds_retention() {
    timeout(DEADLINE, async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("active");
        tokio::fs::write(&path, b"0\n").await.unwrap();
        tokio::fs::write(archive_path(&path, 1), b"8\n").await.unwrap();
        tokio::fs::write(archive_path(&path, 2), b"9\n").await.unwrap();
        let config = WriterConfig::new()
            .flush_interval(Duration::from_secs(3600))
            .rotation(RotationConfig { max_bytes: 4, max_files: 2 });
        let handle = spawn_writer_with::<u64>(&path, config).await.unwrap();
        // A single record over the per-file cap is rejected without touching files.
        assert!(matches!(handle.write(1234).await, Err(Error::FileSizeLimit { max_bytes: 4 })));
        handle.write(1).await.unwrap();
        assert_eq!(tokio::fs::read(&path).await.unwrap(), b"0\n");
        handle.write(2).await.unwrap();
        assert_eq!(tokio::fs::read(archive_path(&path, 1)).await.unwrap(), b"0\n1\n");
        assert_eq!(tokio::fs::read(archive_path(&path, 2)).await.unwrap(), b"8\n");
        for record in 3..8 {
            handle.write(record).await.unwrap();
        }
        handle.close().await.unwrap();
        assert_eq!(tokio::fs::read(&path).await.unwrap(), b"6\n7\n");
        assert_eq!(tokio::fs::read(archive_path(&path, 1)).await.unwrap(), b"4\n5\n");
        assert_eq!(tokio::fs::read(archive_path(&path, 2)).await.unwrap(), b"2\n3\n");
        // Retention is bounded: only the active file plus max_files archives remain.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
        assert!(handle.last_error().is_none());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rotation_keeps_preexisting_oversize_file_and_rejects_oversize_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("active");
    tokio::fs::write(&path, b"123456\n").await.unwrap();
    let config = WriterConfig::new().rotation(RotationConfig { max_bytes: 2, max_files: 1 });
    let handle = spawn_writer_with::<u64>(&path, config).await.unwrap();
    assert!(matches!(handle.write(10).await, Err(Error::FileSizeLimit { max_bytes: 2 })));
    // The oversized pre-existing file is neither truncated nor rotated yet.
    assert_eq!(tokio::fs::read(&path).await.unwrap(), b"123456\n");
    assert!(!archive_path(&path, 1).exists());
    handle.write_synced(1).await.unwrap();
    handle.close().await.unwrap();
    assert_eq!(tokio::fs::read(&path).await.unwrap(), b"1\n");
    assert_eq!(tokio::fs::read(archive_path(&path, 1)).await.unwrap(), b"123456\n");
}

#[tokio::test]
async fn rotation_shift_collision_retains_original_error_and_active() {
    // Two deterministic rotation failures without privileges or sleeps: an archive
    // slot occupied by a non-empty directory, and an active path moved away.
    for blocked_slot in [true, false] {
        timeout(DEADLINE, async {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("active");
            tokio::fs::write(&path, b"0\n").await.unwrap();
            if blocked_slot {
                tokio::fs::create_dir(archive_path(&path, 1)).await.unwrap();
                tokio::fs::write(archive_path(&path, 1).join("occupied"), b"x").await.unwrap();
            }
            let config =
                WriterConfig::new().rotation(RotationConfig { max_bytes: 2, max_files: 1 });
            let handle = spawn_writer_with::<u64>(&path, config).await.unwrap();
            let preserved = dir.path().join("preserved");
            if !blocked_slot {
                tokio::fs::rename(&path, &preserved).await.unwrap();
            }
            let result = handle.write_confirmed(1).await;
            let original = handle.last_error().expect("rotation failure must be retained");
            assert!(matches!(original.as_ref(), Error::Io(_)));
            assert_original(result.unwrap_err(), &original);
            assert_original(handle.write(2).await.unwrap_err(), &original);
            assert_original(handle.close().await.unwrap_err(), &original);
            // The failed rotation neither truncates nor relocates accepted bytes.
            let survivor = if blocked_slot { path.clone() } else { preserved };
            assert_eq!(tokio::fs::read(survivor).await.unwrap(), b"0\n");
            assert!(!archive_path(&path, 1).is_file());
        })
        .await
        .unwrap();
    }
}
