use std::io;
use std::path::Path;
use std::sync::Mutex;

use ignore::{DirEntry, WalkBuilder, WalkState};

pub fn walk(
    root: impl AsRef<Path>,
    depth: Option<usize>,
    hidden: bool,
) -> io::Result<Vec<(DirEntry, bool)>> {
    let entries = Mutex::new(Ok(Vec::new()));

    WalkBuilder::new(root)
        .parents(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .ignore_case_insensitive(true)
        .hidden(hidden)
        .max_depth(depth)
        .build_parallel()
        .run(|| {
            Box::new(|result| {
                match result {
                    Ok(entry) if entry.depth() > 0 => {
                        if let Ok(entries) = &mut *entries.lock().unwrap() {
                            entries.push((entry, false));
                        }
                    },
                    Err(err) if err.depth() == Some(0) => {
                        let kind = err.io_error().map_or(io::ErrorKind::Other, io::Error::kind);
                        *entries.lock().unwrap() = Err(io::Error::new(kind, err));
                        return WalkState::Quit;
                    },
                    Err(err) => eprintln!("Warning: {err}"),
                    Ok(_) => {},
                }

                WalkState::Continue
            })
        });

    let mut entries = entries.into_inner().unwrap()?;
    entries.sort_unstable_by(|(a, _), (b, _)| a.path().components().cmp(b.path().components()));

    let mut seen_at_depth = Vec::new();
    for (entry, last) in entries.iter_mut().rev() {
        let depth = entry.depth();
        seen_at_depth.resize(depth, false);
        *last = !seen_at_depth[depth - 1];
        seen_at_depth[depth - 1] = true;
    }

    Ok(entries)
}
