//! Only the operator's environment can name a credential source.
use super::*;

fn read(path: &Path) -> Result<String> {
    if !path.is_absolute() {
        return Err("expected absolute credential path".into());
    }
    // Follow mounted secret symlinks, but check the opened inode on every read.
    let file = File::options().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    let m = file.metadata()?;
    if !m.is_file() || ![0, unsafe { libc::geteuid() }].contains(&m.uid()) || m.mode() & 0o077 != 0 {
        return Err("expected private credential file".into());
    }
    let mut data = String::new();
    file.take(65537).read_to_string(&mut data)?;
    if data.is_empty() || data.len() > 65536 {
        return Err("invalid credential length".into());
    }
    Ok(data)
}

pub async fn resolve(base: &str) -> Result<Option<String>> {
    let name = format!("{base}_FILE");
    if let Some(path) = std::env::var_os(&name) {
        let value = read(Path::new(&path)).map_err(|_| format!("check {name} path, owner and permissions (0400 or 0600)"))?;
        return Ok(Some(value.trim_end_matches(['\r', '\n']).to_owned()));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reread_private_mount_after_rotation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("token");
        let link = dir.path().join("mount");
        std::os::unix::fs::symlink(&path, &link)?;
        for token in ["first", "second"] {
            let next = dir.path().join("next");
            std::fs::write(&next, token)?;
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o600))?;
            std::fs::rename(next, &path)?;
            assert_eq!(read(&link)?, token);
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
        assert!(read(&link).is_err());
        assert!(read(Path::new("token")).is_err());
        Ok(())
    }
}
