//! The queue's error type, and small helpers to build it.

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Why a queue operation failed. The message never repeats the source, so
/// print the [`source`](std::error::Error::source) chain for the full story.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The queue itself found something wrong.
    #[error("{0}")]
    Message(String),
    /// `message` says what was being done when `source` happened.
    #[error("{message}")]
    Context { message: String, source: BoxError },
    /// An error from a [`Backend`](super::engine::Backend) or a
    /// [`Check`](super::git::Check) supplied by the embedder.
    #[error(transparent)]
    Other(BoxError),
}

impl Error {
    /// Wrap any error (or a message) from a backend or check.
    pub fn other(error: impl Into<BoxError>) -> Error {
        Error::Other(error.into())
    }
}

/// A result whose error is the queue's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Say what was being done when an error (or a `None`) came up.
pub(super) trait Context<T> {
    fn context(self, message: impl Into<String>) -> Result<T>;
    fn with_context<M: Into<String>>(self, message: impl FnOnce() -> M) -> Result<T>;
}

impl<T> Context<T> for Option<T> {
    fn context(self, message: impl Into<String>) -> Result<T> {
        self.ok_or_else(|| Error::Message(message.into()))
    }
    fn with_context<M: Into<String>>(self, message: impl FnOnce() -> M) -> Result<T> {
        self.ok_or_else(|| Error::Message(message().into()))
    }
}

impl<T, E: Into<BoxError>> Context<T> for std::result::Result<T, E> {
    fn context(self, message: impl Into<String>) -> Result<T> {
        self.with_context(|| message)
    }
    fn with_context<M: Into<String>>(self, message: impl FnOnce() -> M) -> Result<T> {
        self.map_err(|e| Error::Context {
            message: message().into(),
            source: e.into(),
        })
    }
}

/// Return early with an [`Error::Message`].
macro_rules! bail {
    ($($arg:tt)*) => {
        return Err($crate::queue::Error::Message(format!($($arg)*)))
    };
}
pub(super) use bail;

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn messages_leave_the_source_to_the_chain() {
        let io = || std::io::Error::other("disk full");
        let e = Err::<(), _>(io()).context("saving").unwrap_err();
        assert_eq!(e.to_string(), "saving");
        assert_eq!(e.source().unwrap().to_string(), "disk full");

        let e = Error::other(io());
        assert_eq!(e.to_string(), "disk full");
        assert!(e.source().is_none());

        let e = None::<()>.with_context(|| "missing").unwrap_err();
        assert_eq!(e.to_string(), "missing");
        assert!(e.source().is_none());
    }
}
