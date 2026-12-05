use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

/// Roblox assets, game passes and developer products as code.
#[derive(Parser, Debug)]
#[command(name = "rebar", bin_name = "rebar", version, about, styles = crate::ui::help_styles())]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

/// the flags that every project command takes.
#[derive(Args, Debug, Clone)]
pub struct Scope {
    /// The project folder, which holds rebar.toml
    #[arg(short, long, default_value = ".")]
    pub project: PathBuf,
    /// The environment: its universe and its section of rebar.lock
    #[arg(short, long, default_value = "dev")]
    pub env: String,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Create rebar.toml and the assets folder
    Init {
        #[arg(short, long, default_value = ".")]
        project: PathBuf,
    },
    /// Show what a sync would create, update and remove
    Plan {
        #[command(flatten)]
        scope: Scope,
        /// Skip the API key check and the drift check of passes and products
        #[arg(long)]
        offline: bool,
    },
    /// Apply the plan, then write the generated code
    Sync {
        #[command(flatten)]
        scope: Scope,
        /// Where the assets go
        #[arg(short, long, value_enum, default_value_t = Target::Cloud)]
        target: Target,
        /// The Robux to accept for an upload that costs some
        #[arg(long)]
        expected_price: Option<u64>,
        /// Archive removed assets and take removed passes off sale without asking
        #[arg(short, long)]
        yes: bool,
        /// Uploads at once
        #[arg(long, default_value_t = 8)]
        workers: usize,
    },
    /// Fail when rebar.lock or the generated code is out of date (for CI)
    Check {
        #[command(flatten)]
        scope: Scope,
    },
    /// Add the passes and products of the experience to rebar.toml
    Import {
        #[command(flatten)]
        scope: Scope,
    },
    /// Sync again each time a file changes
    Watch {
        #[command(flatten)]
        scope: Scope,
        #[arg(short, long, value_enum, default_value_t = Target::Studio)]
        target: Target,
    },
    /// Store an Open Cloud API key in the OS keychain
    Login {
        /// Store the key for this environment only
        #[arg(short, long)]
        env: Option<String>,
    },
    /// Remove a stored API key from the OS keychain
    Logout {
        #[arg(short, long)]
        env: Option<String>,
    },
    /// Check the config, the API key and the Studio install
    Doctor {
        #[command(flatten)]
        scope: Scope,
    },
    /// Upload one file and print its asset ID
    Upload {
        file: PathBuf,
        #[command(flatten)]
        scope: Scope,
        /// Upload as this user, in place of the creator in rebar.toml
        #[arg(long, conflicts_with = "group")]
        user: Option<u64>,
        /// Upload as this group, in place of the creator in rebar.toml
        #[arg(long)]
        group: Option<u64>,
        /// Leave transparent pixels as they are
        #[arg(long)]
        no_bleed: bool,
        /// Print the Creator Store link in place of the ID
        #[arg(long)]
        link: bool,
        #[arg(long)]
        expected_price: Option<u64>,
    },
    /// Adopt the asset IDs of an Asphalt lockfile
    Migrate {
        #[command(flatten)]
        scope: Scope,
        /// The Asphalt lockfile
        #[arg(default_value = "asphalt.lock.toml")]
        lockfile: PathBuf,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Upload to Roblox through Open Cloud
    Cloud,
    /// Copy into Roblox Studio's content folder, with no upload
    Studio,
    /// Write the processed files to .rebar-debug, with no upload
    Debug,
}
