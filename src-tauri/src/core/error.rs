use serde::Serialize;

/// Central error type. The `user_message` is what the UI shows; `detail`
/// carries the technical context for the expandable "Details" section.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Android SDK not found. Please install it or set the path in Settings.")]
    SdkNotFound,

    #[error("{tool} not found in the Android SDK. {hint}")]
    ToolMissing { tool: String, hint: String },

    #[error("Command failed: {command}")]
    CommandFailed {
        command: String,
        stdout: String,
        stderr: String,
    },

    #[error("ADB connection lost. Try restarting the emulator.")]
    AdbOffline { serial: String },

    #[error("APK install failed: {reason}")]
    InstallFailed { reason: String },

    #[error("Device did not finish booting within {timeout_secs} seconds.")]
    BootTimeout { timeout_secs: u64 },

    #[error("Instance not found.")]
    InstanceNotFound { id: String },

    #[error("Invalid name: {reason}")]
    InvalidName { reason: String },

    #[error("Database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}

/// Serialized shape sent to the frontend: friendly message + technical detail.
#[derive(Serialize)]
struct ErrorPayload {
    message: String,
    detail: Option<String>,
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let detail = match self {
            Error::CommandFailed {
                command,
                stdout,
                stderr,
            } => Some(format!("$ {command}\nstdout: {stdout}\nstderr: {stderr}")),
            Error::AdbOffline { serial } => Some(format!("serial: {serial}")),
            Error::InstanceNotFound { id } => Some(format!("instance id: {id}")),
            Error::Db(e) => Some(e.to_string()),
            Error::Io(e) => Some(e.to_string()),
            _ => None,
        };
        ErrorPayload {
            message: self.to_string(),
            detail,
        }
        .serialize(serializer)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
