// Minimal adapter required by the shared patchers; protocol errors are redacted.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Message(String),
}
impl AppError {
    pub fn localized(_key: &str, _zh: String, en: String) -> Self { Self::Config(en) }
    pub fn io(_path: &std::path::Path, _error: std::io::Error) -> Self {
        Self::Message("File access failed".into())
    }
}
