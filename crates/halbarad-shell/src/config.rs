//! Shell template expansion and variable extraction.

use halbarad_config::RuntimeConfig;

/// Variables supplied by the shell itself, never read from Lua.
pub(crate) const BUILTIN_VARIABLES: [&str; 5] =
    ["endpoint", "app_status", "mode", "prompt", "completion"];

pub(crate) fn variable_names(config: &RuntimeConfig) -> Vec<String> {
    let mut names = Vec::new();
    let mut collect = |template: &str| {
        let mut rest = template;
        while let Some((_, name, next)) = next_binding(rest) {
            if !name.is_empty()
                && !BUILTIN_VARIABLES.contains(&name)
                && !names.iter().any(|existing| existing == name)
            {
                names.push(name.to_owned());
            }
            rest = next;
        }
    };
    collect(&config.shell_bindings.title);
    for row in &config.dock.layout.rows {
        collect(&row.left);
        collect(&row.center);
        collect(&row.right);
    }
    collect(&config.dock.input.leader);
    collect(&config.dock.input.secret_leader);
    for frame in &config.dock.input.busy_leader {
        collect(frame);
    }
    collect(&config.banner);
    names
}

/// Expand `${name}` placeholders in a shell template. Missing names expand empty.
pub(crate) fn expand_template(template: &str, variables: &[(&str, &str)]) -> String {
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((prefix, name, next)) = next_binding(rest) {
        output.push_str(prefix);
        if let Some(value) = lookup(name, variables) {
            output.push_str(value);
        }
        rest = next;
    }
    output.push_str(rest);
    output
}

fn next_binding(rest: &str) -> Option<(&str, &str, &str)> {
    let start = rest.find("${")?;
    let after = &rest[start + 2..];
    let end = after.find('}')?;
    Some((&rest[..start], &after[..end], &after[end + 1..]))
}

fn lookup<'a>(name: &str, variables: &[(&str, &'a str)]) -> Option<&'a str> {
    variables
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_known_placeholders_and_drops_unknowns() {
        assert_eq!(
            expand_template(
                "${mode}: ${app_status} @ ${endpoint} ${unknown}",
                &[
                    ("mode", "line"),
                    ("app_status", "ready"),
                    ("endpoint", "host:1")
                ]
            ),
            "line: ready @ host:1 "
        );
        assert_eq!(
            expand_template("${known} ${unknown}", &[("known", "value")]),
            "value "
        );
        assert_eq!(
            expand_template(
                "${app_status}",
                &[("app_status", "builtin"), ("app_status", "script")]
            ),
            "builtin"
        );
    }

    #[test]
    fn config_collects_unique_variable_names_from_rows_and_bindings() {
        let mut config = RuntimeConfig::default();
        config.shell_bindings.title = "${title} ${title}".to_owned();
        config.dock.layout.rows[2].left = "${char_status} ${target}".to_owned();
        config.dock.layout.rows[2].right = "${app_status}".to_owned();
        config.dock.layout.rows[3].right = "${char_status}".to_owned();
        config.dock.input.leader = "${leader}".to_owned();
        assert_eq!(
            variable_names(&config),
            ["title", "char_status", "target", "leader"]
        );
    }
}
