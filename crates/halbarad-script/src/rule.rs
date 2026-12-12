use globset::{Glob, GlobMatcher};
use regex::Regex;

#[derive(Clone, Debug)]
pub(crate) enum Matcher {
    Literal(String),
    Glob(GlobMatcher),
    Regex(Regex),
}

impl Matcher {
    pub(crate) fn literal(pattern: &str) -> Self {
        Self::Literal(pattern.to_owned())
    }

    pub(crate) fn glob(pattern: &str) -> Result<Self, globset::Error> {
        Ok(Self::Glob(Glob::new(pattern)?.compile_matcher()))
    }

    pub(crate) fn regex(pattern: &str) -> Result<Self, regex::Error> {
        Ok(Self::Regex(Regex::new(pattern)?))
    }

    pub(crate) fn captures_alias(&self, text: &str) -> Option<Vec<String>> {
        match self {
            Self::Literal(pattern) => {
                let rest = text.strip_prefix(pattern)?;
                let boundary = rest.is_empty()
                    || rest.chars().next().is_some_and(char::is_whitespace)
                    || pattern.ends_with(char::is_whitespace);
                boundary.then(|| rest.split_whitespace().map(str::to_owned).collect())
            }
            _ => self.captures(text),
        }
    }

    pub(crate) fn captures(&self, text: &str) -> Option<Vec<String>> {
        match self {
            Self::Literal(pattern) => text.contains(pattern).then(Vec::new),
            Self::Glob(pattern) => pattern.is_match(text).then(Vec::new),
            Self::Regex(pattern) => pattern.captures(text).map(|captures| {
                captures
                    .iter()
                    .skip(1)
                    .map(|capture| {
                        capture.map_or_else(String::new, |value| value.as_str().to_owned())
                    })
                    .collect()
            }),
        }
    }
}

#[derive(Clone)]
pub(crate) struct MatchRule {
    pub(crate) id: u64,
    pub(crate) script_generation: u64,
    pub(crate) source: String,
    pub(crate) matcher: Matcher,
    pub(crate) callback: mlua::Function,
}
