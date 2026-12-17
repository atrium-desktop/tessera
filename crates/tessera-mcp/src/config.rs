use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

const DEFAULT_INTERACTION_DOMAIN_LABEL: &str = "Tessera Agent";
const DEFAULT_IPC_TIMEOUT_SECS: u64 = 5;

/// The connector's tool surface, fixed before pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeMode {
    /// Explicit desktop connector with temporary control.
    Desktop,
    /// Only sandboxed apps in the connector's private virtual output.
    Workspace,
    /// A single reviewed client group anchored at the configured window.
    Window(std::num::NonZeroU64),
}

/// Runtime policy for one tessera-mcp bridge process.
#[derive(Clone, PartialEq, Eq)]
pub struct BridgeConfig {
    pub mode: BridgeMode,
    pub socket_path: PathBuf,
    pub runtime_dir: PathBuf,
    /// Display label presented to the compositor when pairing (ADR-0088).
    /// Cosmetic only: it authenticates nothing and the user may rename the
    /// principal at any time.
    pub label: String,
    /// Stable connector installation namespace. Unlike `label`, this value
    /// is never cosmetic: it partitions credentials, recovery locks, and
    /// local Interaction Domain state so unrelated MCP hosts cannot accidentally share an
    /// agent identity.
    pub instance_id: String,
    pub interaction_domain_label: String,
    /// Durable directory for the pairing identity. `None` keeps the
    /// identity session-only, which re-prompts at every start.
    pub data_dir: Option<PathBuf>,
    pub io_timeout: Duration,
    /// Revoke the managed Interaction Domain on a graceful stdio shutdown. A process killed
    /// during connector refresh leaves a recovery record for the successor.
    pub revoke_on_exit: bool,
}

impl fmt::Debug for BridgeConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BridgeConfig")
            .field("mode", &self.mode)
            .field("socket_path", &self.socket_path)
            .field("runtime_dir", &self.runtime_dir)
            .field("label", &self.label)
            .field("instance_id", &self.instance_id)
            .field("interaction_domain_label", &self.interaction_domain_label)
            .field("data_dir", &self.data_dir)
            .field("io_timeout", &self.io_timeout)
            .field("revoke_on_exit", &self.revoke_on_exit)
            .finish()
    }
}

impl BridgeConfig {
    pub fn new(
        socket_path: impl Into<PathBuf>,
        runtime_dir: impl Into<PathBuf>,
        label: impl Into<String>,
        interaction_domain_label: impl Into<String>,
    ) -> Result<Self, ConfigError> {
        let config = Self {
            mode: BridgeMode::Workspace,
            socket_path: socket_path.into(),
            runtime_dir: runtime_dir.into(),
            label: label.into(),
            instance_id: "embedded".into(),
            interaction_domain_label: interaction_domain_label.into(),
            data_dir: None,
            io_timeout: Duration::from_secs(DEFAULT_IPC_TIMEOUT_SECS),
            revoke_on_exit: false,
        };
        config.validate()?;
        Ok(config)
    }

    /// Load the bridge configuration from `TESSERA_MCP_*` variables.
    pub fn from_env() -> Result<Self, ConfigError> {
        // The runtime directory is resolved through the shared bootstrap
        // resolver (absolute-path validation per the basedir spec) and
        // fed into the lookup-based constructor alongside the other
        // environment variables, so the validation path is identical in
        // production and in tests (ADR-0147 Decision 2).
        match tessera_env::runtime_dir() {
            Ok(dir) => Self::from_lookup(|name| {
                if name == "XDG_RUNTIME_DIR" {
                    return Some(dir.as_os_str().to_os_string());
                }
                std::env::var_os(name)
            }),
            Err(error) => Err(error.into()),
        }
    }

    fn from_lookup(mut get: impl FnMut(&str) -> Option<OsString>) -> Result<Self, ConfigError> {
        // The socket name comes from the IPC contract; the runtime dir
        // is validated absolute by `validate` (ADR-0147 Decision 3).
        let runtime_dir = PathBuf::from(required_os(&mut get, "XDG_RUNTIME_DIR")?);
        // Precedence (ADR-0257): the bridge's own variable, then the
        // session-wide override under its fail-closed rule, then the default.
        let socket_path = match get("TESSERA_MCP_SOCKET") {
            Some(path) => PathBuf::from(path),
            None => match get(tessera_env::IPC_SOCKET_ENV) {
                Some(raw) => tessera_env::parse_ipc_socket(&raw)
                    .map_err(|error| invalid(tessera_env::IPC_SOCKET_ENV, error.to_string()))?,
                None => tessera_ipc::socket_paths::default_socket_path(&runtime_dir),
            },
        };
        let interaction_domain_label =
            optional_string(&mut get, "TESSERA_MCP_INTERACTION_DOMAIN_LABEL")?
                .unwrap_or_else(|| DEFAULT_INTERACTION_DOMAIN_LABEL.to_string());
        let label = optional_string(&mut get, "TESSERA_MCP_LABEL")?
            .unwrap_or_else(|| interaction_domain_label.clone());
        let instance_id = optional_string(&mut get, "TESSERA_MCP_INSTANCE_ID")?
            .ok_or(ConfigError::Missing("TESSERA_MCP_INSTANCE_ID"))?;
        let mode = match optional_string(&mut get, "TESSERA_MCP_MODE")?.as_deref() {
            Some("desktop") => BridgeMode::Desktop,
            None | Some("workspace") => BridgeMode::Workspace,
            Some(raw) => BridgeMode::Window(
                raw.strip_prefix("window:")
                    .and_then(|id| id.parse().ok())
                    .ok_or_else(|| {
                        invalid(
                            "TESSERA_MCP_MODE",
                            "expected desktop, workspace or window:<positive id>",
                        )
                    })?,
            ),
        };
        let data_dir = bridge_data_dir(&mut get);
        let io_timeout = Duration::from_secs(parse_number(
            &mut get,
            "TESSERA_MCP_IPC_TIMEOUT_SECS",
            DEFAULT_IPC_TIMEOUT_SECS,
            1,
            60,
        )?);
        let revoke_on_exit = parse_bool(&mut get, "TESSERA_MCP_REVOKE_ON_EXIT", false)?;
        let config = Self {
            mode,
            socket_path,
            runtime_dir,
            label,
            instance_id,
            interaction_domain_label,
            data_dir,
            io_timeout,
            revoke_on_exit,
        };
        config.validate()?;
        Ok(config)
    }

    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if self.socket_path.as_os_str().is_empty() {
            return Err(invalid("TESSERA_MCP_SOCKET", "path must not be empty"));
        }
        if !self.runtime_dir.is_absolute() {
            return Err(invalid(
                "XDG_RUNTIME_DIR",
                "path must be absolute so Interaction Domain recovery state is private and unambiguous",
            ));
        }
        let label = self.label.trim();
        if label.is_empty() || label.len() > 128 {
            return Err(invalid(
                "TESSERA_MCP_LABEL",
                "length must be from 1 through 128 bytes",
            ));
        }
        let interaction_domain_label = self.interaction_domain_label.trim();
        if interaction_domain_label.is_empty() || interaction_domain_label.len() > 128 {
            return Err(invalid(
                "TESSERA_MCP_INTERACTION_DOMAIN_LABEL",
                "length must be from 1 through 128 bytes",
            ));
        }
        let instance_id = self.instance_id.trim();
        if instance_id.is_empty() || instance_id.len() > 128 {
            return Err(invalid(
                "TESSERA_MCP_INSTANCE_ID",
                "length must be from 1 through 128 bytes",
            ));
        }
        if let Some(data_dir) = &self.data_dir
            && !data_dir.is_absolute()
        {
            return Err(invalid(
                "TESSERA_MCP_DATA_DIR",
                "path must be absolute so the pairing identity is private and unambiguous",
            ));
        }
        if !(Duration::from_secs(1)..=Duration::from_secs(60)).contains(&self.io_timeout) {
            return Err(invalid(
                "TESSERA_MCP_IPC_TIMEOUT_SECS",
                "expected a duration from 1 through 60 seconds",
            ));
        }
        Ok(())
    }

    pub(crate) fn state_dir(&self) -> PathBuf {
        self.runtime_dir.join("tessera-mcp")
    }
}

/// Resolve the durable identity directory: an explicit override, else the
/// XDG data home, else `$HOME/.local/share`, else session-only.
fn bridge_data_dir(get: &mut impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(dir) = get("TESSERA_MCP_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    let base = get("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| get("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    base.map(|base| base.join("tessera-mcp"))
}

fn required_os(
    get: &mut impl FnMut(&str) -> Option<OsString>,
    name: &'static str,
) -> Result<OsString, ConfigError> {
    get(name).ok_or(ConfigError::Missing(name))
}

fn optional_string(
    get: &mut impl FnMut(&str) -> Option<OsString>,
    name: &'static str,
) -> Result<Option<String>, ConfigError> {
    get(name)
        .map(|value| {
            value.into_string().map_err(|_| ConfigError::Invalid {
                name,
                message: "value is not valid UTF-8".into(),
            })
        })
        .transpose()
}

fn parse_number(
    get: &mut impl FnMut(&str) -> Option<OsString>,
    name: &'static str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, ConfigError> {
    let Some(raw) = optional_string(get, name)? else {
        return Ok(default);
    };
    let parsed = raw.parse::<u64>().map_err(|_| {
        invalid(
            name,
            format!("expected an integer from {min} through {max}"),
        )
    })?;
    if !(min..=max).contains(&parsed) {
        return Err(invalid(
            name,
            format!("expected an integer from {min} through {max}"),
        ));
    }
    Ok(parsed)
}

fn parse_bool(
    get: &mut impl FnMut(&str) -> Option<OsString>,
    name: &'static str,
    default: bool,
) -> Result<bool, ConfigError> {
    let Some(raw) = optional_string(get, name)? else {
        return Ok(default);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(invalid(name, "expected true or false")),
    }
}

fn invalid(name: &'static str, message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        name,
        message: message.into(),
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Missing(&'static str),
    Invalid {
        name: &'static str,
        message: String,
    },
    /// The XDG runtime directory failed validation (unset or relative).
    /// The message carries the underlying bootstrap error.
    RuntimeEnvironment(tessera_env::RuntimeDirError),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "required environment variable {name} is unset"),
            Self::Invalid { name, message } => write!(f, "invalid {name}: {message}"),
            Self::RuntimeEnvironment(err) => write!(f, "runtime environment: {err}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::RuntimeEnvironment(err) => Some(err),
            _ => None,
        }
    }
}

impl From<tessera_env::RuntimeDirError> for ConfigError {
    fn from(err: tessera_env::RuntimeDirError) -> Self {
        Self::RuntimeEnvironment(err)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn load(values: &[(&str, &str)]) -> Result<BridgeConfig, ConfigError> {
        let values: HashMap<String, OsString> = values
            .iter()
            .map(|(key, value)| ((*key).to_string(), OsString::from(value)))
            .collect();
        BridgeConfig::from_lookup(|name| values.get(name).cloned())
    }

    #[test]
    fn malformed_mode_never_falls_back_to_desktop() {
        for mode in ["", "window", "window:0", "workspace:42", "all"] {
            assert!(
                load(&[
                    ("XDG_RUNTIME_DIR", "/run/user/1000"),
                    ("TESSERA_MCP_INSTANCE_ID", "test"),
                    ("TESSERA_MCP_MODE", mode),
                ])
                .is_err()
            );
        }
    }

    #[test]
    fn defaults_have_no_provider_credentials_and_label_falls_back_to_interaction_domain_label() {
        let config = load(&[
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
        ])
        .expect("config");
        assert_eq!(config.mode, BridgeMode::Workspace);
        assert_eq!(config.label, "Tessera Agent");
        assert_eq!(config.interaction_domain_label, "Tessera Agent");
        assert_eq!(
            config.socket_path,
            PathBuf::from("/run/user/1000/tessera.sock")
        );
        assert!(!config.revoke_on_exit);
    }

    #[test]
    fn session_socket_override_applies_below_the_bridge_variable() {
        let config = load(&[
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
            ("TESSERA_IPC_SOCKET", "/tmp/tessera-dev/tessera.sock"),
        ])
        .expect("config");
        assert_eq!(
            config.socket_path,
            PathBuf::from("/tmp/tessera-dev/tessera.sock")
        );

        let config = load(&[
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
            ("TESSERA_MCP_SOCKET", "/run/user/1000/other.sock"),
            ("TESSERA_IPC_SOCKET", "/tmp/tessera-dev/tessera.sock"),
        ])
        .expect("config");
        assert_eq!(
            config.socket_path,
            PathBuf::from("/run/user/1000/other.sock")
        );
    }

    #[test]
    fn session_socket_override_fails_closed_and_names_its_own_variable() {
        // [INV-SETTINGS-05]: an empty or relative TESSERA_IPC_SOCKET is refused,
        // and the error names the variable the user actually set.
        for value in ["", "tessera.sock"] {
            let error = load(&[
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
                ("TESSERA_MCP_INSTANCE_ID", "test"),
                ("TESSERA_IPC_SOCKET", value),
            ])
            .expect_err("invalid override must be refused");
            let message = error.to_string();
            assert!(message.contains("TESSERA_IPC_SOCKET"), "{message}");
            assert!(!message.contains("TESSERA_MCP_SOCKET"), "{message}");
        }
    }

    #[test]
    fn label_override_and_data_dir_resolution() {
        let config = load(&[
            ("XDG_RUNTIME_DIR", "/tmp/runtime"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
            ("TESSERA_MCP_LABEL", "Codex"),
            ("TESSERA_MCP_DATA_DIR", "/tmp/identity"),
        ])
        .expect("config");
        assert_eq!(config.label, "Codex");
        assert_eq!(config.data_dir, Some(PathBuf::from("/tmp/identity")));

        let config = load(&[
            ("XDG_RUNTIME_DIR", "/tmp/runtime"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
            ("XDG_DATA_HOME", "/data"),
        ])
        .expect("config");
        assert_eq!(config.data_dir, Some(PathBuf::from("/data/tessera-mcp")));

        let config = load(&[
            ("XDG_RUNTIME_DIR", "/tmp/runtime"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
            ("HOME", "/home/u"),
        ])
        .expect("config");
        assert_eq!(
            config.data_dir,
            Some(PathBuf::from("/home/u/.local/share/tessera-mcp"))
        );
    }

    #[test]
    fn rejects_relative_runtime_directory() {
        let error = load(&[
            ("XDG_RUNTIME_DIR", "relative"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
        ])
        .expect_err("invalid");
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "XDG_RUNTIME_DIR",
                ..
            }
        ));
    }

    #[test]
    fn parses_explicit_shutdown_policy() {
        let config = load(&[
            ("XDG_RUNTIME_DIR", "/tmp/runtime"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
            ("TESSERA_MCP_REVOKE_ON_EXIT", "off"),
        ])
        .expect("config");
        assert!(!config.revoke_on_exit);
    }

    #[test]
    fn bounds_label_length() {
        let long = "x".repeat(129);
        let values = HashMap::from([
            (
                "XDG_RUNTIME_DIR".to_string(),
                OsString::from("/tmp/runtime"),
            ),
            (
                "TESSERA_MCP_INSTANCE_ID".to_string(),
                OsString::from("test"),
            ),
            ("TESSERA_MCP_LABEL".to_string(), OsString::from(long)),
        ]);
        let error =
            BridgeConfig::from_lookup(|name| values.get(name).cloned()).expect_err("long label");
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "TESSERA_MCP_LABEL",
                ..
            }
        ));
    }

    #[test]
    fn rejects_relative_data_dir() {
        let error = load(&[
            ("XDG_RUNTIME_DIR", "/tmp/runtime"),
            ("TESSERA_MCP_INSTANCE_ID", "test"),
            ("TESSERA_MCP_DATA_DIR", "relative"),
        ])
        .expect_err("invalid");
        assert!(matches!(
            error,
            ConfigError::Invalid {
                name: "TESSERA_MCP_DATA_DIR",
                ..
            }
        ));
    }

    #[test]
    fn requires_an_explicit_connector_instance_id() {
        let error = load(&[("XDG_RUNTIME_DIR", "/run/user/1000")]).expect_err("missing id");
        assert!(matches!(
            error,
            ConfigError::Missing("TESSERA_MCP_INSTANCE_ID")
        ));
    }
}
