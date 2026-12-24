//! Stable error codes and their exit statuses.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ErrorCode {
    InvalidInput,
    InvalidConfig,
    NoCaptions,
    LanguageUnavailable,
    VideoUnavailable,
    AuthRequired,
    NetworkError,
    RateLimited,
    ExtractionFailed,
    MissingDependency,
    UnsupportedPlatform,
    ModelUnavailable,
    DurationLimit,
    TranscriptionFailed,
    ModelIntegrityFailed,
    CacheError,
    IoError,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "INVALID_INPUT",
            Self::InvalidConfig => "INVALID_CONFIG",
            Self::NoCaptions => "NO_CAPTIONS",
            Self::LanguageUnavailable => "LANGUAGE_UNAVAILABLE",
            Self::VideoUnavailable => "VIDEO_UNAVAILABLE",
            Self::AuthRequired => "AUTH_REQUIRED",
            Self::NetworkError => "NETWORK_ERROR",
            Self::RateLimited => "RATE_LIMITED",
            Self::ExtractionFailed => "EXTRACTION_FAILED",
            Self::MissingDependency => "MISSING_DEPENDENCY",
            Self::UnsupportedPlatform => "UNSUPPORTED_PLATFORM",
            Self::ModelUnavailable => "MODEL_UNAVAILABLE",
            Self::DurationLimit => "DURATION_LIMIT",
            Self::TranscriptionFailed => "TRANSCRIPTION_FAILED",
            Self::ModelIntegrityFailed => "MODEL_INTEGRITY_FAILED",
            Self::CacheError => "CACHE_ERROR",
            Self::IoError => "IO_ERROR",
        }
    }

    pub fn exit_status(self) -> u8 {
        match self {
            Self::InvalidInput | Self::InvalidConfig => 2,
            Self::NoCaptions
            | Self::LanguageUnavailable
            | Self::VideoUnavailable
            | Self::AuthRequired => 3,
            Self::NetworkError | Self::RateLimited | Self::ExtractionFailed => 4,
            Self::MissingDependency | Self::UnsupportedPlatform | Self::ModelUnavailable => 5,
            Self::DurationLimit | Self::TranscriptionFailed | Self::ModelIntegrityFailed => 6,
            Self::CacheError | Self::IoError => 7,
        }
    }

    /// Whether the same request can succeed if simply repeated later.
    pub fn retryable(self) -> bool {
        matches!(self, Self::NetworkError | Self::RateLimited)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
    /// What the caller can do about it.
    pub hint: String,
}

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: hint.into(),
        }
    }
}
