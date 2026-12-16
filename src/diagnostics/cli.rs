use anyhow::{Context, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Transcript,
    Events,
    Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SimulateFormat {
    State,
    Actions,
    Json,
}

pub(super) struct DiagnosticsCli {
    pub(super) db: Option<String>,
    pub(super) command: DiagnosticsCommand,
}

pub(super) enum DiagnosticsCommand {
    List(ListArgs),
    Replay(ReplayArgs),
    Simulate(SimulateArgs),
}

pub(super) struct ListArgs {
    pub(super) limit: usize,
    pub(super) json: bool,
}

pub(super) struct ReplayArgs {
    pub(super) latest: bool,
    pub(super) format: Format,
    pub(super) client: bool,
    pub(super) ansi: bool,
    pub(super) payload: bool,
    pub(super) timing: bool,
    pub(super) speed: f64,
    pub(super) session: Option<String>,
}

pub(super) struct SimulateArgs {
    pub(super) latest: bool,
    pub(super) format: SimulateFormat,
    pub(super) session: Option<String>,
}

impl DiagnosticsCli {
    pub(super) fn parse(args: &[String]) -> anyhow::Result<Self> {
        let mut db = None;
        let mut rest = Vec::new();
        let mut index = 0;
        while index < args.len() {
            if args[index] == "--db" {
                index += 1;
                db = Some(
                    args.get(index)
                        .context("--db requires a path or sqlite URL")?
                        .clone(),
                );
            } else {
                rest.push(args[index].clone());
            }
            index += 1;
        }
        let command_name = rest.first().context("missing diagnostics command")?;
        let command_args = &rest[1..];
        let command = match command_name.as_str() {
            "list" => DiagnosticsCommand::List(ListArgs::parse(command_args)?),
            "replay" => DiagnosticsCommand::Replay(ReplayArgs::parse(command_args)?),
            "simulate" => DiagnosticsCommand::Simulate(SimulateArgs::parse(command_args)?),
            other => bail!("unknown diagnostics command: {other}"),
        };
        Ok(Self { db, command })
    }
}

impl ListArgs {
    fn parse(args: &[String]) -> anyhow::Result<Self> {
        let mut parsed = Self {
            limit: 20,
            json: false,
        };
        let mut index = 0;
        while index < args.len() {
            match args[index].as_str() {
                "--limit" => {
                    index += 1;
                    parsed.limit = args
                        .get(index)
                        .context("--limit requires a positive number")?
                        .parse()
                        .context("--limit requires a positive number")?;
                    if parsed.limit == 0 {
                        bail!("--limit requires a positive number");
                    }
                }
                "--json" => parsed.json = true,
                value => bail!("unknown list option: {value}"),
            }
            index += 1;
        }
        Ok(parsed)
    }
}

impl ReplayArgs {
    fn parse(args: &[String]) -> anyhow::Result<Self> {
        let mut parsed = Self {
            latest: false,
            format: Format::Transcript,
            client: false,
            ansi: false,
            payload: false,
            timing: false,
            speed: 1.0,
            session: None,
        };
        let mut index = 0;
        while index < args.len() {
            match args[index].as_str() {
                "--latest" => parsed.latest = true,
                "--format" => {
                    index += 1;
                    parsed.format = match args.get(index).map(String::as_str) {
                        Some("transcript") => Format::Transcript,
                        Some("events") => Format::Events,
                        Some("json") => Format::Json,
                        Some(other) => bail!("unknown replay format: {other}"),
                        None => bail!("--format requires transcript, events, or json"),
                    };
                }
                "--client" => parsed.client = true,
                "--ansi" => parsed.ansi = true,
                "--payload" => parsed.payload = true,
                "--timing" => parsed.timing = true,
                "--speed" => {
                    index += 1;
                    parsed.speed = args
                        .get(index)
                        .context("--speed requires a positive number")?
                        .parse()
                        .context("--speed requires a positive number")?;
                    if parsed.speed <= 0.0 {
                        bail!("--speed requires a positive number");
                    }
                }
                value if value.starts_with('-') => bail!("unknown replay option: {value}"),
                value => {
                    if parsed.session.is_some() {
                        bail!("multiple session UUIDs provided");
                    }
                    parsed.session = Some(value.to_owned());
                }
            }
            index += 1;
        }
        validate_selection(parsed.latest, parsed.session.as_deref())?;
        if parsed.ansi && parsed.format != Format::Transcript {
            bail!("--ansi requires --format transcript");
        }
        if parsed.payload && parsed.format == Format::Transcript {
            bail!("--payload requires --format events or json");
        }
        Ok(parsed)
    }
}

impl SimulateArgs {
    fn parse(args: &[String]) -> anyhow::Result<Self> {
        let mut parsed = Self {
            latest: false,
            format: SimulateFormat::State,
            session: None,
        };
        let mut index = 0;
        while index < args.len() {
            match args[index].as_str() {
                "--latest" => parsed.latest = true,
                "--format" => {
                    index += 1;
                    parsed.format = match args.get(index).map(String::as_str) {
                        Some("state") => SimulateFormat::State,
                        Some("actions") => SimulateFormat::Actions,
                        Some("json") => SimulateFormat::Json,
                        Some(other) => bail!("unknown simulate format: {other}"),
                        None => bail!("--format requires state, actions, or json"),
                    };
                }
                value if value.starts_with('-') => bail!("unknown simulate option: {value}"),
                value => {
                    if parsed.session.is_some() {
                        bail!("multiple session UUIDs provided");
                    }
                    parsed.session = Some(value.to_owned());
                }
            }
            index += 1;
        }
        validate_selection(parsed.latest, parsed.session.as_deref())?;
        Ok(parsed)
    }
}

fn validate_selection(latest: bool, session: Option<&str>) -> anyhow::Result<()> {
    if latest && session.is_some() {
        bail!("--latest cannot be combined with a session UUID");
    }
    if !latest && session.is_none() {
        bail!("specify a session UUID or --latest");
    }
    Ok(())
}

pub(super) fn print_help() {
    println!(
        "Usage: halbarad diagnostics [--db <path|url>] <COMMAND> [OPTIONS]

Commands:
  list       List stored sessions
  replay     Replay logical protocol events; no engine
  simulate   Run the current engine over recorded server events

Global options:
  --db <path|url>       Diagnostics database override
  -h, --help            Show this help

Replay options:
  --latest              Replay the newest session
  --format <format>     transcript (default), events, or json
  --client              Include client-origin events
  --ansi                Emit raw server application bytes (transcript only)
  --payload             Include payload hex (events/json only)
  --timing              Respect recorded event timing
  --speed <factor>      Playback speed multiplier with --timing

Simulate options:
  --latest              Simulate the newest session
  --format <format>     state (default), actions, or json

List options:
  --limit <n>           Number of sessions, default 20
  --json                Emit JSON"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_latest_and_format() {
        let parsed = ReplayArgs::parse(&[
            "--latest".to_owned(),
            "--format".to_owned(),
            "json".to_owned(),
        ])
        .unwrap();
        assert!(parsed.latest);
        assert_eq!(parsed.format, Format::Json);
    }

    #[test]
    fn parses_diagnostics_commands() {
        let cli = DiagnosticsCli::parse(&[
            "--db".to_owned(),
            "db.sqlite".to_owned(),
            "list".to_owned(),
            "--limit".to_owned(),
            "5".to_owned(),
            "--json".to_owned(),
        ])
        .unwrap();
        assert_eq!(cli.db.as_deref(), Some("db.sqlite"));
        assert!(matches!(
            cli.command,
            DiagnosticsCommand::List(ListArgs {
                limit: 5,
                json: true
            })
        ));

        let cli = DiagnosticsCli::parse(&[
            "simulate".to_owned(),
            "--latest".to_owned(),
            "--format".to_owned(),
            "actions".to_owned(),
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            DiagnosticsCommand::Simulate(SimulateArgs {
                latest: true,
                format: SimulateFormat::Actions,
                ..
            })
        ));
    }
}
