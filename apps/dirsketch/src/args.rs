use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(author, version, about)]
pub struct Args {
    #[arg(default_value = ".")]
    pub entry: PathBuf,
    #[arg(short = 'L', long = "level")]
    pub level: Option<usize>,
    #[arg(short = 'a', long = "all")]
    pub all_files: bool,
    #[arg(short = 'f', long = "full-path")]
    pub full_path: bool,
}
