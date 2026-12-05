use thiserror::Error;

/// every failure of the rebar CLI.
#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Core(#[from] rebar_core::Error),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Prompt(#[from] inquire::InquireError),

    #[error("{0}")]
    Message(String),
}

macro_rules! via_core {
    ($($from:ty),*) => {$(
        impl From<$from> for Error {
            fn from(error: $from) -> Self {
                Error::Core(error.into())
            }
        }
    )*};
}

via_core!(
    rebar_core::cloud::CloudError,
    rebar_core::config::ConfigError,
    rebar_core::lock::LockError
);
