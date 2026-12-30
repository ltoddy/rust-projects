pub mod args;
pub mod icons;
pub mod walk;

use std::borrow::Cow;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::{fs, io};

use ansi_term::Colour::{Blue, Cyan, Green, Red, Yellow};
use ansi_term::Style;
use clap::Parser;
use is_executable::IsExecutable;

use crate::args::Args;
use crate::icons::get_icon_by_path;

fn main() -> io::Result<()> {
    let args = Args::parse();

    let root = walk_root(&args.entry)?;
    let entries = walk::walk(&root, args.level, !args.all_files)?;
    let mut writer = BufWriter::new(io::stdout().lock());

    let display = root.file_name().unwrap_or(root.as_os_str());
    writeln!(writer, "{}", display.to_string_lossy())?;

    let (mut dirs, mut files) = (0, 0);
    let mut indent = Vec::new();
    for (entry, last) in entries {
        let Some(file_type) = entry.file_type() else { continue };
        let path = if root == args.entry {
            Cow::Borrowed(entry.path())
        } else {
            let relative = entry.path().strip_prefix(&root).expect("entry under walk root");
            Cow::Owned(args.entry.join(relative))
        };
        let is_dir = file_type.is_dir() || (file_type.is_symlink() && path.is_dir());
        if is_dir {
            dirs += 1;
        } else {
            files += 1;
        }

        indent.truncate(entry.depth() - 1);
        for &parent_last in &indent {
            writer.write_all(if parent_last { b"    " } else { b"|   " })?;
        }
        let branch = if last { "`-- " } else { "|-- " };
        let icon = get_icon_by_path(&path, is_dir);
        let name =
            if args.full_path { path.as_os_str() } else { path.file_name().unwrap_or_default() };
        let style = get_style_by_path(&path, file_type);
        writeln!(
            writer,
            "{branch}{}{icon} {}{}",
            style.prefix(),
            name.to_string_lossy(),
            style.suffix()
        )?;
        indent.push(last);
    }

    let dir_label = if dirs == 1 { "directory" } else { "directories" };
    let file_label = if files == 1 { "file" } else { "files" };
    writeln!(writer, "\n{dirs} {dir_label}, {files} {file_label}")?;
    writer.flush()?;

    Ok(())
}

pub fn walk_root(entry: impl AsRef<Path>) -> io::Result<PathBuf> {
    let entry = entry.as_ref();

    let file_type = fs::symlink_metadata(entry)?.file_type();
    let root = if file_type.is_symlink() {
        entry.canonicalize()?
    } else if entry == Path::new("-") {
        PathBuf::from("./-")
    } else {
        entry.to_owned()
    };
    if !file_type.is_dir() && !(file_type.is_symlink() && fs::metadata(&root)?.is_dir()) {
        return Err(io::ErrorKind::NotADirectory.into());
    }

    Ok(root)
}

fn get_style_by_path(path: impl AsRef<Path>, file_type: fs::FileType) -> Style {
    let path = path.as_ref();

    if file_type.is_dir() {
        Blue.bold()
    } else if file_type.is_symlink() {
        Cyan.normal()
    } else if path.is_executable() {
        Green.normal()
    } else if let Some(extension) = path.extension().and_then(|ext| ext.to_str()) {
        match extension.to_lowercase().as_str() {
            "tar" | "gz" | "xz" | "bz2" | "zip" | "7z" => Red.normal(),
            "jpg" | "jpeg" | "bmp" | "gif" | "png" => Yellow.normal(),
            _ => Style::new(),
        }
    } else {
        Style::new()
    }
}
