use crate::guard::{ends_with_domain, is_tailnet_ip};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::net::IpAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub enabled_on_startup: bool,
    pub auto_recover: bool,
    pub external_proxy_enabled: bool,
    pub external_proxy_url: String,
    pub external_proxy_username: String,
    pub external_proxy_password: String,
    pub sinkhole_ips: Vec<IpAddr>,
    pub extra_split_suffixes: Vec<String>,
    pub onboarding_done: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            enabled_on_startup: true,
            auto_recover: true,
            external_proxy_enabled: false,
            external_proxy_url: String::new(),
            external_proxy_username: String::new(),
            external_proxy_password: String::new(),
            sinkhole_ips: Vec::new(),
            extra_split_suffixes: Vec::new(),
            onboarding_done: false,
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
        .join("FreeDNS")
        .join("config.json")
}

pub fn load_config(path: &Path) -> AppConfig {
    let Ok(bytes) = fs::read(path) else {
        return AppConfig::default();
    };
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save_config(path: &Path, cfg: &AppConfig) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let json = serde_json::to_vec_pretty(cfg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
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

        let (host, port) = split_host_port_cfg(authority, if use_tls { 443 } else { 8080 })?;
        let ip_parsed = host.parse::<IpAddr>().ok();
        let is_tailnet = ends_with_domain(&host, "ts.net")
            || ip_parsed.map(is_tailnet_ip).unwrap_or(false);
        let is_test_loopback =
            allow_test_loopback && ip_parsed.map(|ip| ip.is_loopback()).unwrap_or(false);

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
        let dir = std::env::temp_dir().join(format!("freedns-cfg-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let mut cfg = AppConfig::default();
        cfg.external_proxy_enabled = true;
        cfg.external_proxy_url = "http://public-proxy.example:8080".into();
        assert!(cfg.parse_external_proxy(false).is_err());

        cfg.external_proxy_url = "http://exit-peer.tail38cc57.ts.net:8080".into();
        let parsed = cfg.parse_external_proxy(false).unwrap().unwrap();
        assert!(!parsed.use_tls && parsed.is_tailnet);

        cfg.external_proxy_url = "https://proxy.example:8443".into();
        let parsed_tls = cfg.parse_external_proxy(false).unwrap().unwrap();
        assert!(parsed_tls.use_tls && !parsed_tls.is_tailnet && parsed_tls.port == 8443);

        save_config(&path, &cfg).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let loaded = load_config(&path);
        assert_eq!(loaded.external_proxy_url, cfg.external_proxy_url);

        let _ = fs::remove_dir_all(&dir);
    }
}
