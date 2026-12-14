//! The one error type of `store/`, `ops/` and `search` (kh plan section 4). Frozen after T0.
//!
//! Each variant maps to one stable machine code and one exit code of the `kh` binary.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KhError {
    /// Bad arguments or a missing choice (exit 2).
    Usage(String),
    /// No token, or GitHub said 401/403 (exit 3).
    Auth(String),
    /// The file or branch changed under us, also after one retry (exit 4).
    Conflict(String),
    /// Path, id or slug does not exist (exit 5).
    NotFound(String),
    /// Content or input fails validation (exit 6).
    Invalid(String),
    /// Network unreachable (exit 1, code `net`).
    Net(String),
    /// Anything else (exit 1).
    Other(String),
}

impl KhError {
    /// Stable code for `{"error":{"code":…}}`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Usage(_) => "usage",
            Self::Auth(_) => "auth",
            Self::Conflict(_) => "conflict",
            Self::NotFound(_) => "not_found",
            Self::Invalid(_) => "invalid",
            Self::Net(_) => "net",
            Self::Other(_) => "error",
        }
    }

    /// Process exit code (plan section 4).
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) => 2,
            Self::Auth(_) => 3,
            Self::Conflict(_) => 4,
            Self::NotFound(_) => 5,
            Self::Invalid(_) => 6,
            Self::Net(_) | Self::Other(_) => 1,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Usage(m)
            | Self::Auth(m)
            | Self::Conflict(m)
            | Self::NotFound(m)
            | Self::Invalid(m)
            | Self::Net(m)
            | Self::Other(m) => m,
        }
    }

    /// `{"error":{"code":…,"message":…}}`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"error": {"code": self.code(), "message": self.message()}})
    }

    /// The error for an HTTP status that is not a success; `what` names the request.
    pub fn from_status(status: u16, what: &str) -> Self {
        let m = format!("{what}: GitHub answered {status}");
        match status {
            401 | 403 => Self::Auth(m),
            404 => Self::NotFound(m),
            409 | 422 => Self::Conflict(m),
            _ => Self::Other(m),
        }
    }
}

impl fmt::Display for KhError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for KhError {}

impl From<std::io::Error> for KhError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound(e.to_string()),
            _ => Self::Other(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_exits_are_stable() {
        let all = [
            (KhError::Usage("x".into()), "usage", 2),
            (KhError::Auth("x".into()), "auth", 3),
            (KhError::Conflict("x".into()), "conflict", 4),
            (KhError::NotFound("x".into()), "not_found", 5),
            (KhError::Invalid("x".into()), "invalid", 6),
            (KhError::Net("x".into()), "net", 1),
            (KhError::Other("x".into()), "error", 1),
        ];
        for (e, code, exit) in all {
            assert_eq!((e.code(), e.exit_code()), (code, exit));
        }
        assert_eq!(
            KhError::Conflict("a".into()).to_json().to_string(),
            r#"{"error":{"code":"conflict","message":"a"}}"#
        );
    }

    #[test]
    fn statuses_map_to_kinds() {
        assert_eq!(KhError::from_status(401, "r").code(), "auth");
        assert_eq!(KhError::from_status(403, "r").code(), "auth");
        assert_eq!(KhError::from_status(404, "r").code(), "not_found");
        assert_eq!(KhError::from_status(409, "r").code(), "conflict");
        assert_eq!(KhError::from_status(422, "r").code(), "conflict");
        assert_eq!(KhError::from_status(500, "r").code(), "error");
    }
}
