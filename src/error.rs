use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone)]
pub enum LineLoginError {
    ApiError(LineApiError),
    HttpError(LineHttpError),
    SystemError(LineSystemError),
}

impl LineLoginError {
    pub fn status(&self) -> u16 {
        match self {
            LineLoginError::ApiError(e) => e.status,
            LineLoginError::HttpError(e) => e.status,
            LineLoginError::SystemError(_) => 0,
        }
    }
    pub fn api_error(&self) -> Option<&LineApiErrorResponse> {
        match self {
            LineLoginError::ApiError(e) => Some(&e.error),
            LineLoginError::HttpError(_) => None,
            LineLoginError::SystemError(_) => None,
        }
    }
}

impl fmt::Display for LineLoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LineLoginError::ApiError(e) => e.fmt(f),
            LineLoginError::HttpError(e) => e.fmt(f),
            LineLoginError::SystemError(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LineLoginError {}

impl From<LineApiError> for LineLoginError {
    fn from(value: LineApiError) -> Self {
        LineLoginError::ApiError(value)
    }
}

impl From<LineHttpError> for LineLoginError {
    fn from(value: LineHttpError) -> Self {
        LineLoginError::HttpError(value)
    }
}

impl From<LineSystemError> for LineLoginError {
    fn from(value: LineSystemError) -> Self {
        LineLoginError::SystemError(value)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct LineApiError {
    pub status: u16,
    pub error: LineApiErrorResponse,
    pub warnings: Option<Vec<String>>,
    pub http_response_body: Option<String>,
}

/// <https://developers.line.biz/ja/reference/messaging-api/#error-responses>
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct LineApiErrorResponse {
    pub error: String,
    #[serde(default)]
    pub error_description: String,
}

#[derive(Debug, Clone)]
pub struct LineHttpError {
    pub status: u16,
    pub http_response_body: Option<String>,
}

impl LineHttpError {
    pub fn new(status: u16, http_response_body: String) -> LineHttpError {
        LineHttpError {
            status,
            http_response_body: Some(http_response_body),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LineSystemError {
    pub message: Option<String>,
}

impl LineSystemError {
    pub fn new(message: String) -> LineSystemError {
        LineSystemError {
            message: Some(message),
        }
    }
}

impl fmt::Display for LineApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LINE API error (status {}): {}: {}",
            self.status, self.error.error, self.error.error_description
        )
    }
}

impl std::error::Error for LineApiError {}

impl fmt::Display for LineHttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unexpected HTTP response (status {})", self.status)
    }
}

impl std::error::Error for LineHttpError {}

impl fmt::Display for LineSystemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message.as_deref().unwrap_or("system error"))
    }
}

impl std::error::Error for LineSystemError {}
