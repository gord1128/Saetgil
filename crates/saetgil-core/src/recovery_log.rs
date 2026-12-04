use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 512 * 1024;

/// One line per recovery incident (`ts host trigger result ms`). Unlike the in-memory
/// metrics it survives daemon restarts, so blocking patterns can be judged over weeks.
pub struct RecoveryLog {
    path: PathBuf,
    file: Mutex<Option<File>>,
}

impl RecoveryLog {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            file: Mutex::new(None),
        }
    }

    pub fn default_path() -> PathBuf {
        let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
        PathBuf::from(home)
            .join("Library")
            .join("Logs")
            .join("Saetgil")
            .join("recovery.log")
    }

    pub fn record(&self, host: &str, trigger: &str, result: &str, elapsed: Duration) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let line = format!(
            "ts={ts} host={host} trigger={trigger} result={result} ms={}\n",
            elapsed.as_millis()
        );
        let mut file = self.file.lock().unwrap();
        if file.is_none() {
            *file = self.open();
        }
        let too_big = file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .is_some_and(|m| m.len() + line.len() as u64 > MAX_LOG_BYTES);
        if too_big {
            // Keep exactly one previous generation.
            *file = None;
            let _ = fs::rename(&self.path, self.path.with_extension("log.1"));
            *file = self.open();
        }
        if let Some(f) = file.as_mut() {
            if f.write_all(line.as_bytes()).is_err() {
                *file = None;
            }
        }
    }

    /// Deletes the log and its previous generation; the next record starts a fresh file.
    pub fn clear(&self) -> io::Result<()> {
        let mut file = self.file.lock().unwrap();
        *file = None;
        for path in [self.path.clone(), self.path.with_extension("log.1")] {
            if let Err(err) = fs::remove_file(&path) {
                if err.kind() != io::ErrorKind::NotFound {
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn open(&self) -> Option<File> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).ok()?;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&self.path)
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn test_recovery_log_appends_and_rotates_one_generation() {
        let dir = std::env::temp_dir().join(format!("saetgil-reclog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("recovery.log");
        let log = RecoveryLog::new(path.clone());

        log.record("blocked.example", "rst", "split", Duration::from_millis(12));
        let first = fs::read_to_string(&path).unwrap();
        assert!(first.contains("host=blocked.example trigger=rst result=split ms=12\n"));
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);

        // Existing 0755 directory is tightened to 0700 on next open/write.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let log2 = RecoveryLog::new(path.clone());
        log2.record("tighten.example", "rst", "split", Duration::from_millis(1));
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);

        let host = "h".repeat(200);
        while fs::metadata(&path).unwrap().len() < MAX_LOG_BYTES - 300 {
            log.record(&host, "rst", "fail", Duration::ZERO);
        }
        log.record(&host, "rst", "fail", Duration::ZERO);
        log.record("after.example", "blackhole", "doh", Duration::ZERO);

        let rotated = dir.join("recovery.log.1");
        assert!(rotated.exists(), "full log must rotate to .1");
        assert!(fs::metadata(&path).unwrap().len() < MAX_LOG_BYTES / 2);
        assert!(fs::read_to_string(&path).unwrap().contains("host=after.example"));

        // Clearing drops both generations, even while this logger holds the file open.
        log.clear().unwrap();
        assert!(!path.exists() && !rotated.exists());
        log.record("fresh.example", "rst", "split", Duration::ZERO);
        let fresh = fs::read_to_string(&path).unwrap();
        assert_eq!(fresh.lines().count(), 1);
        assert!(fresh.contains("host=fresh.example"));
        let _ = fs::remove_dir_all(&dir);
    }
}
