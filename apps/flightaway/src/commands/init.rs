use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use clap::Parser;
use colored::*;

use crate::cli::Language;
use crate::shell::{shell, shell_with_args};

#[derive(Parser, Debug)]
pub struct InitArgs {
    /// Programming language (rust or python)
    #[arg(default_value_t = Language::default())]
    language: Language,

    /// Project directory path (optional, defaults to current directory)
    #[arg(default_value = ".")]
    path: PathBuf,
}

pub fn execute(args: InitArgs) {
    println!(
        "{} {}",
        format!("Initializing project in {}...", args.language).cyan(),
        format!("({})", args.path.display()).dimmed()
    );

    if !args.path.exists()
        && let Err(e) = fs::create_dir_all(&args.path)
    {
        eprintln!("{} {}", "Failed to create directory:".red(), e);
        return;
    }

    create_gitattributes(&args.path);

    match args.language {
        Language::Rust => init_rust_files(&args.path),
        Language::Python => init_python_files(&args.path),
    }
}

fn create_gitattributes(root: &Path) {
    let path = root.join(".gitattributes");
    let filename = ".gitattributes".magenta();
    let result = match File::create_new(&path) {
        Ok(mut file) => file.write_all(include_bytes!("templates/gitattributes")),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {
            println!(
                "{} {} {} {}",
                "  ℹ".dimmed(),
                filename,
                "already exists, skipping...".dimmed(),
                format!("({})", path.display()).dimmed()
            );
            return;
        },
        Err(err) => Err(err),
    };

    match result {
        Ok(()) => println!(
            "{} {} {}",
            "  ✓ Created".green(),
            filename,
            format!("({})", path.display()).dimmed()
        ),
        Err(err) => eprintln!("{} {} {}", "Failed to create".red(), filename, err),
    }
}

fn init_rust_files(root: &Path) {
    println!(
        "{} {}",
        "Creating Rust project configuration files...".blue(),
        format!("in {}", root.display()).dimmed()
    );

    let cargo_toml_path = root.join("Cargo.toml");
    if !cargo_toml_path.exists() {
        println!(
            "{} {}",
            "Running cargo init...".cyan(),
            format!("in {}", root.display()).dimmed()
        );

        shell("cargo init --vcs none", root);
        shell("git init", root);
    } else {
        println!(
            "{} {}",
            "  ℹ Cargo.toml already exists, skipping cargo init...".dimmed(),
            format!("({})", cargo_toml_path.display()).dimmed()
        );
    }

    let mut all_files_created = true;

    let files = vec![
        (".gitignore", root.join(".gitignore"), include_str!("templates/rust/.gitignore")),
        (
            "rust-toolchain.toml",
            root.join("rust-toolchain.toml"),
            include_str!("templates/rust/rust-toolchain.toml"),
        ),
        ("rustfmt.toml", root.join("rustfmt.toml"), include_str!("templates/rust/rustfmt.toml")),
    ];

    for (filename, file_path, content) in files {
        let colored_filename = filename.magenta();

        if !file_path.exists() {
            if let Err(err) = fs::write(&file_path, content) {
                eprintln!("{} {} {}", "Failed to create".red(), colored_filename, err);
                all_files_created = false;
            } else {
                println!(
                    "{} {} {}",
                    "  ✓ Created".green(),
                    colored_filename,
                    format!("({})", file_path.display()).dimmed()
                );
            }
        } else {
            println!(
                "{} {} {} {}",
                "  ℹ".dimmed(),
                colored_filename,
                "already exists, skipping...".dimmed(),
                format!("({})", file_path.display()).dimmed()
            );
        }
    }

    if !all_files_created {
        eprintln!(
            "{}",
            "Warning: Some configuration files could not be created, but initialization continues..."
                .yellow()
        );
    } else {
        println!(
            "{} {}",
            "Rust project initialized successfully!".green().bold(),
            format!("in {}", root.display()).dimmed()
        );
    }
}

fn init_python_files(root: &Path) {
    println!(
        "{} {}",
        "Creating Python project configuration files...".blue(),
        format!("in {}", root.display()).dimmed()
    );

    let pyproject_path = root.join("pyproject.toml");
    if pyproject_path.exists() {
        println!(
            "{} {}",
            "  ℹ pyproject.toml already exists, skipping uv init...".dimmed(),
            format!("({})", pyproject_path.display()).dimmed()
        );
    } else {
        println!("{} {}", "Running uv init...".cyan(), format!("in {}", root.display()).dimmed());
        shell_with_args("uv", ["init"], root);
    }

    println!(
        "{} {}",
        "Running uv add --dev ruff ty...".cyan(),
        format!("in {}", root.display()).dimmed()
    );
    shell_with_args("uv", ["add", "--dev", "ruff", "ty"], root);

    create_python_justfile(root);

    println!(
        "{} {}",
        "Python project initialized successfully!".green().bold(),
        format!("in {}", root.display()).dimmed()
    );
}

fn create_python_justfile(root: &Path) {
    let justfile_path = root.join("justfile");
    let colored_filename = "justfile".magenta();

    if !justfile_path.exists() {
        let justfile_content = include_str!("templates/python/justfile");
        if let Err(err) = fs::write(&justfile_path, justfile_content) {
            eprintln!("{} {} {}", "Failed to create".red(), colored_filename, err);
        } else {
            println!(
                "{} {} {}",
                "  ✓ Created".green(),
                colored_filename,
                format!("({})", justfile_path.display()).dimmed()
            );
        }
    } else {
        println!(
            "{} {} {} {}",
            "  ℹ".dimmed(),
            colored_filename,
            "already exists, skipping...".dimmed(),
            format!("({})", justfile_path.display()).dimmed()
        );
    }
}
