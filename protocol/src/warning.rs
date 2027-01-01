//! A warning a plugin or host reports to a person, with how to resolve it.

/// Something a person should look twice at, and a specific way to resolve it.
///
/// Every warning carries both parts: what happened, and what to do about it.
/// The message never stands alone, so a surface cannot show a warning without
/// also showing its hint.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Warning {
    /// What happened, in one line.
    pub message: String,
    /// A specific way to resolve it.
    pub hint: String,
}

impl Warning {
    /// A warning that says `message`, with `hint` to resolve it.
    #[must_use]
    pub fn new(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            hint: hint.into(),
        }
    }
}
