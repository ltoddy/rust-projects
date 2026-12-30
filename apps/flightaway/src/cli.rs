use std::fmt;

use clap::{Parser, Subcommand};

use crate::commands::doctor::DoctorArgs;
use crate::commands::init::InitArgs;

#[derive(Parser, Debug)]
#[command(name = "flightaway")]
#[command(about = "A scaffolding tool for different programming languages")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Initialize a new project
    Init(InitArgs),
    /// Check environment dependencies
    Doctor(DoctorArgs),
}

#[derive(clap::ValueEnum, Clone, Debug, Default)]
pub enum Language {
    #[default]
    Rust,
    Python,
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Language::Rust => write!(f, "rust"),
            Language::Python => write!(f, "python"),
        }
    }
}
