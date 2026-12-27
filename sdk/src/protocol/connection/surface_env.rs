//! What a surface says of its own environment when it connects.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The most bytes a value may have. A path has at most 4,096 on Linux.
const MOST: usize = 4096;

/// The variables that commands need to reach where the person is: their SSH agent and their
/// screen. There are no others, and `{:?}` shows only which of them are set.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SurfaceEnv {
    #[serde(rename = "SSH_AUTH_SOCK", skip_serializing_if = "Option::is_none")]
    ssh_auth_sock: Option<String>,
    #[serde(rename = "SSH_CONNECTION", skip_serializing_if = "Option::is_none")]
    ssh_connection: Option<String>,
    #[serde(rename = "DISPLAY", skip_serializing_if = "Option::is_none")]
    display: Option<String>,
    #[serde(rename = "WAYLAND_DISPLAY", skip_serializing_if = "Option::is_none")]
    wayland_display: Option<String>,
    #[serde(rename = "XAUTHORITY", skip_serializing_if = "Option::is_none")]
    xauthority: Option<String>,
}

impl SurfaceEnv {
    /// The variables that `get` has a value for. One that no command could be given, or that
    /// is over 4,096 bytes, is left out.
    #[must_use]
    pub fn of(get: impl Fn(&str) -> Option<String>) -> Self {
        let mut env = Self::default();
        for (name, slot) in env.slots() {
            *slot = get(name).filter(|value| is_usable(value));
        }
        env
    }

    /// Each variable by its name, with its value if the surface has it.
    pub fn vars(&self) -> impl Iterator<Item = (&'static str, Option<&str>)> {
        [
            ("SSH_AUTH_SOCK", self.ssh_auth_sock.as_deref()),
            ("SSH_CONNECTION", self.ssh_connection.as_deref()),
            ("DISPLAY", self.display.as_deref()),
            ("WAYLAND_DISPLAY", self.wayland_display.as_deref()),
            ("XAUTHORITY", self.xauthority.as_deref()),
        ]
        .into_iter()
    }

    fn slots(&mut self) -> [(&'static str, &mut Option<String>); 5] {
        [
            ("SSH_AUTH_SOCK", &mut self.ssh_auth_sock),
            ("SSH_CONNECTION", &mut self.ssh_connection),
            ("DISPLAY", &mut self.display),
            ("WAYLAND_DISPLAY", &mut self.wayland_display),
            ("XAUTHORITY", &mut self.xauthority),
        ]
    }
}

fn is_usable(value: &str) -> bool {
    value.len() <= MOST && !value.contains('\0')
}

/// A value can say where the person is, so no output shows one.
impl fmt::Debug for SurfaceEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let set = self.vars().filter(|(_, value)| value.is_some());
        f.write_str("SurfaceEnv ")?;
        f.debug_set().entries(set.map(|(name, _)| name)).finish()
    }
}

/// By hand, because an error that serde makes repeats what it was given.
impl<'de> Deserialize<'de> for SurfaceEnv {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut given = BTreeMap::<String, Value>::deserialize(deserializer)
            .map_err(|_| D::Error::custom("env has to be an object"))?;
        let mut env = Self::default();
        for (name, slot) in env.slots() {
            *slot = match given.remove(name) {
                None | Some(Value::Null) => None,
                Some(Value::String(value)) if is_usable(&value) => Some(value),
                Some(_) => {
                    return Err(D::Error::custom(format!(
                        "{name} in env has to be text of at most {MOST} bytes, without a NUL"
                    )));
                }
            };
        }
        Ok(env)
    }
}

#[cfg(test)]
mod tests;
