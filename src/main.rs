use std::error::Error;

use halbarad::config::ConfigDocument;
use halbarad::replay;
use halbarad_shell::ShellBindings;

mod app;
mod telemetry;

fn parse_args(args: &[String]) -> Result<(Option<&str>, Option<&str>), String> {
    let mut config = None;
    let mut endpoint = None;
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" {
            config = Some(
                args.next()
                    .ok_or_else(|| "--config requires a path".to_owned())?
                    .as_str(),
            );
        } else if endpoint.is_none() {
            endpoint = Some(arg.as_str());
        } else {
            return Err(format!("unexpected argument: {arg}"));
        }
    }
    Ok((config, endpoint))
}

fn main() -> Result<(), Box<dyn Error>> {
    let _telemetry = telemetry::init()?;
    telemetry::install_panic_hook();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("session") {
        return runtime
            .block_on(replay::run(&args[2..]))
            .map_err(|error| -> Box<dyn Error> {
                Box::new(std::io::Error::other(error.to_string()))
            });
    }

    let (config_path, endpoint) = parse_args(&args).map_err(std::io::Error::other)?;
    let (bindings, config_endpoint, scripts) = match config_path {
        Some(path) => {
            let config = ConfigDocument::from_file(path).map_err(std::io::Error::other)?;
            (config.bindings, config.endpoint, config.scripts)
        }
        None => (ShellBindings::default(), None, Vec::new()),
    };
    let endpoint = endpoint.map(str::to_owned).or(config_endpoint);

    app::run(&runtime, endpoint, bindings, scripts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_and_endpoint() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parse_args(&args(&["halbarad", "--config", "shell.toml", "host:1"])).unwrap(),
            (Some("shell.toml"), Some("host:1"))
        );
        assert!(parse_args(&args(&["halbarad", "--config"])).is_err());
    }
}
