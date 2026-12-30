use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Stdio};

pub fn shell(cmd: impl AsRef<str>, current_dir: impl AsRef<Path>) {
    let mut parts = cmd.as_ref().split_whitespace();
    let program = match parts.next() {
        Some(p) => p,
        None => return,
    };

    shell_with_args(program, parts, current_dir);
}

pub fn shell_with_args(
    program: impl AsRef<OsStr>,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    current_dir: impl AsRef<Path>,
) {
    let mut command = Command::new(program);
    command.args(args).current_dir(current_dir).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            eprintln!("Failed to spawn command {command:?}: {e}");
            return;
        },
    };

    if let Err(e) = child.wait() {
        eprintln!("Command failed with error: {}", e);
    }
}
