use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("descriptor parse error on line {line}: {message}")]
    DescriptorParse { line: usize, message: String },

    #[error("invalid descriptor model: {0}")]
    InvalidDescriptor(String),

    #[error("frame ordering error: {0}")]
    FrameOrder(String),

    #[error("project manifest error: {0}")]
    Manifest(String),

    #[error("archive error: {0}")]
    Archive(String),

    #[error("pipeline error: {0}")]
    Pipeline(String),

    #[error("FFmpeg unavailable or failed: {0}")]
    Ffmpeg(String),

    #[error("Samsung animation error: {0}")]
    Qmg(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
