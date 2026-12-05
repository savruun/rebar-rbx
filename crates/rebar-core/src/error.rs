use crate::cloud::CloudError;
use crate::codegen::Collision;
use crate::config::ConfigError;
use crate::lock::LockError;
use crate::process::ProcessError;
use crate::scan::ScanError;

/// every failure of the rebar library.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Lock(#[from] LockError),
    #[error(transparent)]
    Scan(#[from] ScanError),
    #[error("{path}: {source}")]
    Process { path: String, source: ProcessError },
    #[error(transparent)]
    Cloud(#[from] CloudError),
    #[error(transparent)]
    Collision(#[from] Collision),
    #[error("{path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("{0}")]
    Message(String),
}

impl Error {
    pub fn io(path: impl std::fmt::Display, source: std::io::Error) -> Error {
        Error::Io {
            path: path.to_string(),
            source,
        }
    }
}
