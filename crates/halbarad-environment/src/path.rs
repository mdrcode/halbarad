use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Expand a leading `~` path component using the process home directory.
pub fn expand_tilde(path: &Path) -> PathBuf {
    let home = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"));
    expand_tilde_with_home(path, home)
}

fn expand_tilde_with_home(path: &Path, home: Option<OsString>) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = home
    {
        let mut expanded = PathBuf::from(home);
        expanded.push(rest);
        return expanded;
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilde_expansion_uses_home_and_leaves_other_paths_alone() {
        let home = Path::new("/home/test");
        assert_eq!(
            expand_tilde_with_home(Path::new("~/pkg"), Some(OsString::from(home))),
            home.join("pkg")
        );
        assert_eq!(
            expand_tilde_with_home(Path::new("~"), Some(OsString::from(home))),
            home
        );
        assert_eq!(
            expand_tilde_with_home(Path::new("relative/pkg"), Some(OsString::from(home))),
            PathBuf::from("relative/pkg")
        );
        assert_eq!(
            expand_tilde_with_home(Path::new("~/pkg"), None),
            PathBuf::from("~/pkg")
        );
    }
}
