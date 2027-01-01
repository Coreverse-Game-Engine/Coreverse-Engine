//! `project-generator`: creates a new Coreverse project from the command line.
//!
//! ```text
//! project-generator new "My Game" --parent games --author Ada --platform linux --platform windows
//! ```

use anyhow::{Context, Result};
use camino::Utf8PathBuf;
use clap::{Parser, Subcommand};
use project_generator::{ObjectModel, Platform, ProjectOptions, generate};

/// Creates Coreverse projects.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Creates a new project in `<PARENT>/<NAME>`.
    New {
        /// The name of the project, also the name of its folder.
        name: String,
        /// The folder the project folder goes into.
        #[arg(long, default_value = ".")]
        parent: Utf8PathBuf,
        /// A short description.
        #[arg(long)]
        description: Option<String>,
        /// The author.
        #[arg(long)]
        author: Option<String>,
        /// The engine version, `major.minor.patch` (default: this engine).
        #[arg(long)]
        engine_version: Option<String>,
        /// A platform to build for (Windows, Linux, macOS, Android, iOS); repeat for several. Default: all.
        #[arg(long = "platform", value_parser = parse_platform)]
        platforms: Vec<Platform>,
        /// Use the project folder even if it exists and is not empty (nothing is deleted).
        #[arg(long)]
        overwrite: bool,
        /// The object model of the project: `ecs` or `oop`. It cannot be changed later.
        #[arg(long, default_value = "ecs")]
        object_model: ObjectModel,
    },
}

fn parse_platform(text: &str) -> Result<Platform, String> {
    text.parse::<Platform>().map_err(|err| err.to_string())
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::New {
            name,
            parent,
            description,
            author,
            engine_version,
            platforms,
            overwrite,
            object_model,
        } => {
            let mut options = ProjectOptions::new(&name)
                .overwrite(overwrite)
                .with_object_model(object_model);
            if let Some(description) = description {
                options = options.with_description(description);
            }
            if let Some(author) = author {
                options = options.with_author(author);
            }
            if let Some(version) = engine_version {
                options = options.with_engine_version(version);
            }
            if !platforms.is_empty() {
                options = options.with_platforms(platforms);
            }
            let root = generate(&parent, &options)
                .with_context(|| format!("cannot create the project `{name}` in `{parent}`"))?;
            println!("created {root}");
            Ok(())
        }
    }
}
