use std::fmt;

#[derive(Debug)]
struct MessageError(String);

impl fmt::Display for MessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MessageError {}

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, BoxError>;

pub fn err(message: impl Into<String>) -> BoxError {
    Box::new(MessageError(message.into()))
}

pub trait ContextExt<T> {
    fn context(self, context: impl FnOnce() -> String) -> Result<T>;
}

impl<T, E: fmt::Display> ContextExt<T> for std::result::Result<T, E> {
    fn context(self, context: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|error| err(format!("{}: {error}", context())))
    }
}

impl<T> ContextExt<T> for Option<T> {
    fn context(self, context: impl FnOnce() -> String) -> Result<T> {
        self.ok_or_else(|| err(context()))
    }
}
