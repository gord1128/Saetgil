use crate::guard::{ends_with_domain, is_disallowed_public_dest_ip, is_tailnet_ip};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::net::IpAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

fn default_config_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default = "default_config_version")]
    pub config_version: u32,
    pub enabled_on_startup: bool,
    pub auto_recover: bool,
    pub external_proxy_enabled: bool,
    pub external_proxy_url: String,
    pub external_proxy_username: String,
    pub external_proxy_password: String,
    /// Stage-2 through the embedded WireGuard tunnel (`wireguard/exit.conf`); wins over the proxy.
    pub wireguard_exit_enabled: bool,
    /// Stage-2 through a VPN Gate server the daemon picks; below WireGuard, above the proxy.
    pub vpngate_exit_enabled: bool,
    /// VPN Gate server the user picked (host name), tried first; empty lets the daemon pick.
    pub vpngate_server: String,
    /// VPN Gate uses university servers only, never home-line ones.
    pub vpngate_academic_only: bool,
    pub sinkhole_ips: Vec<IpAddr>,
    pub extra_split_suffixes: Vec<String>,
    pub onboarding_done: bool,
    /// Append one line per recovery to recovery.log; off keeps only the in-memory counters.
    pub recovery_log_enabled: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: default_config_version(),
            enabled_on_startup: true,
            auto_recover: true,
            external_proxy_enabled: false,
            external_proxy_url: String::new(),
            external_proxy_username: String::new(),
            external_proxy_password: String::new(),
            wireguard_exit_enabled: false,
            vpngate_exit_enabled: false,
            vpngate_server: String::new(),
            vpngate_academic_only: false,
            sinkhole_ips: Vec::new(),
            extra_split_suffixes: Vec::new(),
            onboarding_done: false,
            recovery_log_enabled: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParsedExternalProxy {
    pub use_tls: bool,
    pub host: String,
    pub port: u16,
    pub is_tailnet: bool,
    pub username: String,
    pub password: String,
}

pub fn default_config_path() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
    PathBuf::from(home)
        .join("Library")
        .join("Application Support")
        .join("Saetgil")
        .join("config.json")
}

pub fn load_config(path: &Path) -> AppConfig {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return AppConfig::default(),
        Err(err) => {
            // The file exists but cannot be read: never treat it as a fresh install,
            // and leave the unreadable file in place for inspection.
            eprintln!(
                "[config] failed to read {}: {err}; starting disabled",
                path.display()
            );
            // onboarding_done keeps the app from re-running onboarding, whose save would
            // replace the unreadable file with defaults.
            return AppConfig {
                enabled_on_startup: false,
                onboarding_done: true,
                ..AppConfig::default()
            };
        }
    };
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    match serde_json::from_slice(&bytes) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!(
                "[config] failed to parse {}: {err}; backing up and starting disabled",
                path.display()
            );
            let _ = fs::copy(path, path.with_extension("json.corrupt"));
            AppConfig {
                enabled_on_startup: false,
                onboarding_done: true,
                ..AppConfig::default()
            }
        }
    }
}

pub fn save_config(path: &Path, cfg: &AppConfig) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let json = serde_json::to_vec_pretty(cfg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = file
        .write_all(&json)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

impl AppConfig {
    pub fn parse_external_proxy(
        &self,
        allow_test_loopback: bool,
    ) -> Result<Option<ParsedExternalProxy>, String> {
        if !self.external_proxy_enabled {
            return Ok(None);
        }
        let raw = self.external_proxy_url.trim();
        if raw.is_empty() {
            return Ok(None);
        }

        let (use_tls, rest) = if let Some(r) = raw.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = raw.strip_prefix("http://") {
            (false, r)
        } else {
            return Err("proxy URL must start with https:// or http://".into());
        };

        let authority = rest.split('/').next().unwrap_or("").trim();
        if authority.is_empty() {
            return Err("missing proxy host".into());
        }
        if authority.contains('@') {
            return Err("proxy URL must not contain credentials; use username/password fields".into());
        }

        let (host, port) = split_host_port_cfg(authority, if use_tls { 443 } else { 8080 })?;
        let ip_parsed = host.parse::<IpAddr>().ok();
        let is_tailnet = ends_with_domain(&host, "ts.net")
            || ip_parsed.map(is_tailnet_ip).unwrap_or(false);
        let is_test_loopback =
            allow_test_loopback && ip_parsed.map(|ip| ip.is_loopback()).unwrap_or(false);

        if let Some(ip) = ip_parsed {
            if is_disallowed_public_dest_ip(ip) && !is_tailnet && !is_test_loopback {
                return Err("private or reserved external proxy IP is not allowed".into());
            }
        }

        if !use_tls && !is_tailnet && !is_test_loopback {
            return Err("public external proxy requires https://".into());
        }

        Ok(Some(ParsedExternalProxy {
            use_tls,
            host,
            port,
            is_tailnet,
            username: self.external_proxy_username.clone(),
            password: self.external_proxy_password.clone(),
        }))
    }
}

fn split_host_port_cfg(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    if authority.starts_with('[') {
        let end = authority
            .find(']')
            .ok_or_else(|| "invalid IPv6 host".to_string())?;
        let host = &authority[1..end];
        let rest = &authority[end + 1..];
        let port = if let Some(p) = rest.strip_prefix(':') {
            p.parse::<u16>().map_err(|_| "invalid port".to_string())?
        } else {
            default_port
        };
        return Ok((host.to_string(), port));
    }
    if let Some((h, p)) = authority.rsplit_once(':') {
        if !h.contains(':') {
            let port = p.parse::<u16>().map_err(|_| "invalid port".to_string())?;
            return Ok((h.to_string(), port));
        }
    }
    Ok((authority.to_string(), default_port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_0600_and_validation() {
        let dir = std::env::temp_dir().join(format!("saetgil-cfg-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let mut cfg = AppConfig {
            external_proxy_enabled: true,
            external_proxy_url: "http://public-proxy.example:8080".into(),
            ..Default::default()
        };
        assert!(cfg.parse_external_proxy(false).is_err());

        cfg.external_proxy_url = "http://exit-peer.tail38cc57.ts.net:8080".into();
        let parsed = cfg.parse_external_proxy(false).unwrap().unwrap();
        assert!(!parsed.use_tls && parsed.is_tailnet);

        cfg.external_proxy_url = "https://user:pass@proxy.example:8443".into();
        assert!(cfg.parse_external_proxy(false).is_err());

        cfg.external_proxy_url = "https://127.0.0.1:8443".into();
        assert!(cfg.parse_external_proxy(false).is_err());
        assert!(cfg.parse_external_proxy(true).is_ok());

        cfg.external_proxy_url = "https://proxy.example:8443".into();
        cfg.external_proxy_password = "secret".into();
        let parsed_tls = cfg.parse_external_proxy(false).unwrap().unwrap();
        assert!(parsed_tls.use_tls && !parsed_tls.is_tailnet && parsed_tls.port == 8443);

        save_config(&path, &cfg).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let loaded = load_config(&path);
        assert_eq!(loaded.external_proxy_url, cfg.external_proxy_url);
        assert_eq!(loaded.external_proxy_password, "secret");
        assert_eq!(loaded.config_version, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_config_unreadable_path_starts_disabled() {
        let dir = std::env::temp_dir().join(format!("saetgil-cfg-dir-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Reading a directory fails with a non-NotFound error; that must not be
        // mistaken for a fresh install that enables the daemon.
        let cfg = load_config(&dir);
        assert!(!cfg.enabled_on_startup);
        assert!(cfg.onboarding_done, "onboarding must not rerun and overwrite the file");
        assert!(dir.is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_config_corrupt_json_starts_disabled_with_onboarding_done() {
        let dir = std::env::temp_dir().join(format!("saetgil-cfg-corrupt-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        fs::write(&path, "{not valid json").unwrap();

        let cfg = load_config(&path);
        assert!(!cfg.enabled_on_startup);
        assert!(cfg.onboarding_done, "corrupt config must not re-run onboarding");
        let backup = fs::read_to_string(path.with_extension("json.corrupt")).unwrap();
        assert_eq!(backup, "{not valid json");
        let _ = fs::remove_dir_all(&dir);
    }
}
