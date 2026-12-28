use std::path::{Path, PathBuf};

pub fn package_identity(alias: &str, path: &Path) -> String {
    format!("{alias} ({})", path.display())
}

pub fn script_identity(path: &Path, alias: Option<&str>) -> String {
    match alias {
        Some(alias) => package_identity(alias, path),
        None => path.display().to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadedScript {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_identity_is_raw_path_or_package_alias_and_path() {
        assert_eq!(
            script_identity(Path::new("/tmp/raw.luau"), None),
            "/tmp/raw.luau"
        );
        assert_eq!(
            script_identity(Path::new("/tmp/dev/main.luau"), Some("dev")),
            "dev (/tmp/dev/main.luau)"
        );
        assert_eq!(
            package_identity("dev", Path::new("/tmp/dev/main.luau")),
            "dev (/tmp/dev/main.luau)"
        );
    }
}
