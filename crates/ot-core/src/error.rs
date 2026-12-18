use thiserror::Error;

/// Спільна помилка для всіх крейтів.
#[derive(Debug, Error)]
pub enum Error {
    #[error("помилка введення/виведення: {0}")]
    Io(#[from] std::io::Error),
    #[error("помилка JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("неправильні дані: {0}")]
    InvalidData(String),
    #[error("не знайдено: {0}")]
    NotFound(String),
    #[error("зовнішній сервіс недоступний: {0}")]
    Unavailable(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Error::InvalidData(msg.into())
    }
}
