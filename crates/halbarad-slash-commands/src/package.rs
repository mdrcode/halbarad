use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageCommand {
    List,
    Info(String),
    Add {
        source: String,
        alias: Option<String>,
    },
    AddLocal {
        path: PathBuf,
        alias: Option<String>,
    },
    Remove(String),
    Check(Option<String>),
    Update(Option<String>),
    Load(String),
    Reload(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageCommandParseError;

impl PackageCommand {
    pub fn parse(args: &str) -> Result<Self, PackageCommandParseError> {
        let args = args.trim();
        if args.is_empty() {
            return Ok(Self::List);
        }
        let (subcommand, rest) = match args.split_once(char::is_whitespace) {
            Some((subcommand, rest)) => (subcommand, rest.trim()),
            None => (args, ""),
        };
        match subcommand {
            "info" => single_alias(rest).map(Self::Info),
            "add" => {
                let mut parts = rest.split_whitespace();
                let source = parts.next().ok_or(PackageCommandParseError)?.to_owned();
                let alias = match (parts.next(), parts.next(), parts.next()) {
                    (None, _, _) => None,
                    (Some("as"), Some(alias), None) => Some(alias.to_owned()),
                    _ => return Err(PackageCommandParseError),
                };
                Ok(Self::Add { source, alias })
            }
            "add-local" => {
                parse_add_local(rest).map(|(path, alias)| Self::AddLocal { path, alias })
            }
            "remove" => single_alias(rest).map(Self::Remove),
            "load" => single_alias(rest).map(Self::Load),
            "reload" => single_alias(rest).map(Self::Reload),
            "check" => {
                if rest.is_empty() {
                    Ok(Self::Check(None))
                } else {
                    single_alias(rest).map(|alias| Self::Check(Some(alias)))
                }
            }
            "update" => match rest {
                "" | "--all" => Ok(Self::Update(None)),
                _ => single_alias(rest).map(|alias| Self::Update(Some(alias))),
            },
            _ => Err(PackageCommandParseError),
        }
    }
}

fn parse_add_local(rest: &str) -> Result<(PathBuf, Option<String>), PackageCommandParseError> {
    if let Some(quote) = rest
        .chars()
        .next()
        .filter(|quote| matches!(quote, '"' | '\''))
    {
        let inner = &rest[1..];
        let end = inner.find(quote).ok_or(PackageCommandParseError)?;
        let path = &inner[..end];
        if path.is_empty() {
            return Err(PackageCommandParseError);
        }
        let trailing = inner[end + 1..].trim_start();
        let alias = if trailing.is_empty() {
            None
        } else {
            let alias = trailing
                .strip_prefix("as ")
                .ok_or(PackageCommandParseError)?;
            Some(parse_alias(alias)?)
        };
        return Ok((PathBuf::from(path), alias));
    }
    let (path, alias) = match rest.rsplit_once(" as ") {
        Some((path, alias)) => {
            if path.trim().is_empty() {
                return Err(PackageCommandParseError);
            }
            (path.trim(), Some(parse_alias(alias)?))
        }
        None => {
            if rest.is_empty() || rest.ends_with(" as") {
                return Err(PackageCommandParseError);
            }
            (rest, None)
        }
    };
    Ok((PathBuf::from(path), alias))
}

fn parse_alias(alias: &str) -> Result<String, PackageCommandParseError> {
    let alias = alias.trim();
    if alias.is_empty() || alias.chars().any(char::is_whitespace) {
        return Err(PackageCommandParseError);
    }
    Ok(alias.to_owned())
}

fn single_alias(rest: &str) -> Result<String, PackageCommandParseError> {
    if rest.is_empty() || rest.chars().any(char::is_whitespace) {
        return Err(PackageCommandParseError);
    }
    Ok(rest.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_package_command_forms() {
        assert_eq!(PackageCommand::parse(""), Ok(PackageCommand::List));
        assert_eq!(
            PackageCommand::parse("info acme/mume"),
            Ok(PackageCommand::Info("acme/mume".to_owned()))
        );
        assert_eq!(
            PackageCommand::parse("add https://example.test/a/b as tools"),
            Ok(PackageCommand::Add {
                source: "https://example.test/a/b".to_owned(),
                alias: Some("tools".to_owned())
            })
        );
        assert_eq!(
            PackageCommand::parse("add-local /a b/c as tools"),
            Ok(PackageCommand::AddLocal {
                path: PathBuf::from("/a b/c"),
                alias: Some("tools".to_owned())
            })
        );
        assert_eq!(
            PackageCommand::parse(r#"add-local "/a as b""#),
            Ok(PackageCommand::AddLocal {
                path: PathBuf::from("/a as b"),
                alias: None
            })
        );
        assert_eq!(
            PackageCommand::parse(r#"add-local "/a as b" as tools"#),
            Ok(PackageCommand::AddLocal {
                path: PathBuf::from("/a as b"),
                alias: Some("tools".to_owned())
            })
        );
        assert!(PackageCommand::parse(r#"add-local "/a/b" extra"#).is_err());
        assert!(PackageCommand::parse("add-local /a/b as").is_err());
        assert_eq!(
            PackageCommand::parse("update --all"),
            Ok(PackageCommand::Update(None))
        );
        assert_eq!(
            PackageCommand::parse("update tools"),
            Ok(PackageCommand::Update(Some("tools".to_owned())))
        );
        assert_eq!(
            PackageCommand::parse("check"),
            Ok(PackageCommand::Check(None))
        );
        assert!(PackageCommand::parse("bogus").is_err());
        assert!(PackageCommand::parse("add").is_err());
        assert!(PackageCommand::parse("remove a b").is_err());
    }
}
