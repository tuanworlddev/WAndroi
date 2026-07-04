//! Per-instance HTTP proxy — set/clear the Android global `http_proxy` via adb
//! so each instance can route traffic through a different proxy (e.g. a
//! different egress IP per game account).
//!
//! Android's global http_proxy has no built-in authentication; if a proxy
//! needs a username/password the caller should surface a warning (see
//! [`ProxyConfig::needs_auth`]).

use serde::{Deserialize, Serialize};

use super::error::{Error, Result};
use super::exec;
use super::paths;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyConfig {
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

impl ProxyConfig {
    /// `host:port` as Android's `settings put global http_proxy` expects.
    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// Android's global http_proxy can't carry credentials; a proxy with auth
    /// may not work without an in-guest proxy app.
    pub fn needs_auth(&self) -> bool {
        self.username.as_deref().is_some_and(|u| !u.is_empty())
    }
}

/// The `adb -s <serial> shell settings …` argv for setting or clearing the
/// proxy. Pure/testable. `None` clears; `Some` sets host:port.
pub fn proxy_argv(serial: &str, proxy: Option<&ProxyConfig>) -> Vec<Vec<String>> {
    let base = |rest: &[&str]| -> Vec<String> {
        let mut a = vec!["-s".to_string(), serial.to_string(), "shell".to_string()];
        a.extend(rest.iter().map(|s| s.to_string()));
        a
    };
    match proxy {
        Some(p) => {
            let ep = p.endpoint();
            vec![
                base(&["settings", "put", "global", "http_proxy", &ep]),
                base(&[
                    "settings",
                    "put",
                    "global",
                    "global_http_proxy_host",
                    &p.host,
                ]),
                base(&[
                    "settings",
                    "put",
                    "global",
                    "global_http_proxy_port",
                    &p.port.to_string(),
                ]),
                base(&[
                    "settings",
                    "put",
                    "global",
                    "global_http_proxy_exclusion_list",
                    "",
                ]),
            ]
        }
        None => vec![
            base(&["settings", "put", "global", "http_proxy", ":0"]),
            base(&["settings", "delete", "global", "global_http_proxy_host"]),
            base(&["settings", "delete", "global", "global_http_proxy_port"]),
        ],
    }
}

/// Apply (or clear with `None`) the proxy on the running instance identified by
/// its adb `serial`.
pub fn apply_proxy(serial: &str, proxy: Option<&ProxyConfig>) -> Result<()> {
    let adb = paths::adb_bin();
    if !adb.is_file() {
        return Err(Error::Other("internal adb not installed".into()));
    }
    for argv in proxy_argv(serial, proxy) {
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        exec::run_ok(&adb.to_string_lossy(), &refs, None)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ProxyConfig {
        ProxyConfig {
            host: "10.0.0.9".into(),
            port: 8888,
            username: None,
            password: None,
        }
    }

    #[test]
    fn sets_http_proxy() {
        let cmds = proxy_argv("emulator-5554", Some(&cfg()));
        assert_eq!(
            cmds[0],
            vec![
                "-s",
                "emulator-5554",
                "shell",
                "settings",
                "put",
                "global",
                "http_proxy",
                "10.0.0.9:8888"
            ]
        );
        // includes host + port + exclusion list
        assert!(cmds
            .iter()
            .any(|c| c.contains(&"global_http_proxy_host".to_string())));
        assert!(cmds
            .iter()
            .any(|c| c.contains(&"global_http_proxy_exclusion_list".to_string())));
    }

    #[test]
    fn clears_proxy() {
        let cmds = proxy_argv("emulator-5554", None);
        assert!(cmds[0].contains(&":0".to_string()));
        assert!(cmds.iter().any(|c| c.contains(&"delete".to_string())));
    }

    #[test]
    fn endpoint_and_auth() {
        let mut c = cfg();
        assert_eq!(c.endpoint(), "10.0.0.9:8888");
        assert!(!c.needs_auth());
        c.username = Some("user".into());
        assert!(c.needs_auth());
        c.username = Some(String::new());
        assert!(!c.needs_auth());
    }
}
