use std::io::{self, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use halbarad_connection::telnet::{CharacterEncoding, TelnetOption, prompt::ServerOutputBuffer};
use halbarad_connection::{ConnectionEvent, ServerLine, ServerPrompt};
use halbarad_diagnostics::{ReplaySession, SessionStore, SessionSummary};
use halbarad_engine::{EchoMode, EngineEvent, MudEngine, SessionEngine};
use serde_json::{Map, Value, json};

pub async fn run(args: &[String]) -> Result<()> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return Ok(());
    }
    let cli = SessionCli::parse(args)?;
    let store = match &cli.db {
        Some(db) => SessionStore::open_read_only(db).await?,
        None => SessionStore::open_default().await?,
    };
    let mut out = io::stdout().lock();

    match cli.command {
        SessionCommand::List(args) => {
            let sessions = store.list_sessions(args.limit).await?;
            if args.json {
                print_session_list_json(&mut out, &sessions)?;
            } else {
                print_session_list(&mut out, &sessions)?;
            }
        }
        SessionCommand::Replay(args) => {
            let session = load_selected(&store, args.latest, args.session.as_deref()).await?;
            match args.format {
                Format::Transcript => render_transcript(&mut out, &session, &args).await?,
                Format::Events => print_events(&mut out, &session, &args)?,
                Format::Json => print_json(&mut out, &session, &args)?,
            }
        }
        SessionCommand::Simulate(args) => {
            let session = load_selected(&store, args.latest, args.session.as_deref()).await?;
            render_engine(&mut out, &session, args.format)?;
        }
    }
    Ok(())
}

async fn load_selected(
    store: &SessionStore,
    latest: bool,
    session: Option<&str>,
) -> Result<ReplaySession> {
    if latest {
        let sessions = store.list_sessions(1).await?;
        let latest = sessions
            .first()
            .context("no sessions in diagnostics database")?;
        return store
            .load_session(&latest.uuid)
            .await?
            .context("latest session disappeared");
    }
    let uuid = session.context("missing session UUID")?;
    store
        .load_session(uuid)
        .await?
        .with_context(|| format!("session not found: {uuid}"))
}

fn print_session_list_json(out: &mut impl Write, sessions: &[SessionSummary]) -> Result<()> {
    let values: Vec<Value> = sessions
        .iter()
        .map(|session| {
            json!({
                "uuid": session.uuid,
                "endpoint": session.endpoint,
                "started_at": session.started_at,
                "ended_at": session.ended_at,
                "end_reason": session.end_reason,
                "event_count": session.event_count,
            })
        })
        .collect();
    writeln!(out, "{}", Value::Array(values))?;
    Ok(())
}

fn print_session_list(out: &mut impl Write, sessions: &[SessionSummary]) -> Result<()> {
    if sessions.is_empty() {
        writeln!(out, "no sessions")?;
        return Ok(());
    }
    writeln!(
        out,
        "{:<38}  {:<24}  {:<27}  {:>8}  END",
        "SESSION", "ENDPOINT", "STARTED (UTC)", "EVENTS"
    )?;
    for session in sessions {
        writeln!(
            out,
            "{:<38}  {:<24}  {:<27}  {:>8}  {}",
            session.uuid,
            session.endpoint,
            format_epoch(session.started_at),
            session.event_count,
            session.end_reason.as_deref().unwrap_or("-"),
        )?;
    }
    Ok(())
}

async fn render_transcript(
    out: &mut impl Write,
    session: &ReplaySession,
    args: &ReplayArgs,
) -> Result<()> {
    print_header(out, session)?;
    let mut output = ServerOutputBuffer::new();
    let mut encoding = CharacterEncoding::Utf8;
    let mut previous = None;

    for event in &session.events {
        wait_for_event(args, previous, event.recorded_at).await;
        previous = Some(event.recorded_at);
        if !args.client && event.origin == "client" {
            continue;
        }
        let meta = parse_meta(event);
        match event.kind.as_str() {
            "application_data" if event.origin == "server" => {
                let payload = event.payload.as_deref().unwrap_or_default();
                if args.ansi {
                    out.write_all(payload)?;
                } else {
                    encoding = encoding_from_meta(meta.as_ref()).unwrap_or(encoding);
                    let decoded = encoding.decode(payload);
                    let mut lines = Vec::new();
                    output.feed(&decoded, &mut lines);
                    for line in lines {
                        writeln!(out, "{}", line.text)?;
                    }
                }
            }
            "application_data" => {
                if args.client {
                    let text = event
                        .preview
                        .as_deref()
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            String::from_utf8_lossy(event.payload.as_deref().unwrap_or_default())
                                .into_owned()
                        });
                    writeln!(out, "→ {text}")?;
                }
            }
            "command" => {
                if matches!(meta_str(meta.as_ref(), "command"), Some("GA" | "GoAhead"))
                    && !args.ansi
                    && let Some(prompt) = output.take_prompt()
                {
                    writeln!(out, "[prompt] {}", prompt.text)?;
                }
            }
            "charset" => {
                if let Some(next) = encoding_from_meta(meta.as_ref()) {
                    encoding = next;
                }
                writeln!(
                    out,
                    "[charset] {}",
                    meta_str(meta.as_ref(), "encoding").unwrap_or("?")
                )?;
            }
            "subnegotiation" => {
                let option = meta_str(meta.as_ref(), "option").unwrap_or("?");
                let text = meta_str(meta.as_ref(), "payload_text").unwrap_or("");
                writeln!(out, "[subnegotiation {option}] {text}")?;
            }
            "negotiation" => {
                writeln!(
                    out,
                    "[telnet] {} {}",
                    meta_str(meta.as_ref(), "command").unwrap_or("?"),
                    meta_str(meta.as_ref(), "option").unwrap_or("?"),
                )?;
            }
            "compression" => {
                writeln!(
                    out,
                    "[compression] {} enabled={}",
                    meta_str(meta.as_ref(), "option").unwrap_or("?"),
                    meta_bool(meta.as_ref(), "enabled").unwrap_or(false),
                )?;
            }
            "echo" => {
                writeln!(
                    out,
                    "[echo] enabled={} sga={}",
                    meta_bool(meta.as_ref(), "enabled").unwrap_or(false),
                    meta_bool(meta.as_ref(), "sga").unwrap_or(false),
                )?;
            }
            "gmcp_ready" => writeln!(out, "[gmcp] ready")?,
            "gmcp_disabled" => writeln!(out, "[gmcp] disabled")?,
            "error" => writeln!(
                out,
                "[error] {}",
                meta_str(meta.as_ref(), "message").unwrap_or("unknown error")
            )?,
            "secret" => writeln!(
                out,
                "[secret] {} bytes on {}",
                meta_i64(meta.as_ref(), "bytes").unwrap_or(0),
                meta_str(meta.as_ref(), "channel").unwrap_or("?"),
            )?,
            "telnet_send" => {
                let frames = meta
                    .as_ref()
                    .and_then(|meta| meta.get("frames"))
                    .map(Value::to_string)
                    .unwrap_or_else(|| "[]".to_owned());
                writeln!(out, "[telnet_send] {frames}")?;
            }
            other => writeln!(out, "[{other}]")?,
        }
    }

    if !args.ansi
        && let Some(prompt) = output.snapshot_prompt()
    {
        writeln!(out, "[prompt] {}", prompt.text)?;
    }
    Ok(())
}

/// Projects stored logical events into the connection vocabulary consumed by
/// the engine and, later, by TUI playback.
pub struct ReplaySource {
    output: ServerOutputBuffer,
    encoding: CharacterEncoding,
}

impl ReplaySource {
    pub fn new() -> Self {
        Self {
            output: ServerOutputBuffer::new(),
            encoding: CharacterEncoding::Utf8,
        }
    }

    pub fn connection_events(
        &mut self,
        event: &halbarad_diagnostics::protocol_logical::Model,
    ) -> Vec<ConnectionEvent> {
        let meta = parse_meta(event);
        match event.kind.as_str() {
            "application_data" if event.origin == "server" => {
                let payload = event.payload.as_deref().unwrap_or_default();
                self.encoding = encoding_from_meta(meta.as_ref()).unwrap_or(self.encoding);
                let decoded = self.encoding.decode(payload);
                let mut lines = Vec::new();
                self.output.feed(&decoded, &mut lines);
                lines
                    .into_iter()
                    .map(|line| {
                        ConnectionEvent::ServerLine(ServerLine {
                            text: line.text,
                            generation: line.generation,
                        })
                    })
                    .collect()
            }
            "command" if matches!(meta_str(meta.as_ref(), "command"), Some("GA" | "GoAhead")) => {
                let mut events = Vec::new();
                if let Some(prompt) = self.output.snapshot_prompt() {
                    events.push(ConnectionEvent::ServerPrompt(ServerPrompt {
                        text: prompt.text,
                        generation: prompt.generation,
                    }));
                }
                events.push(ConnectionEvent::Ready);
                events
            }
            "echo" => vec![ConnectionEvent::Echo {
                enabled: meta_bool(meta.as_ref(), "enabled").unwrap_or(false),
                sga: meta_bool(meta.as_ref(), "sga").unwrap_or(false),
            }],
            "charset" => encoding_from_meta(meta.as_ref())
                .map(ConnectionEvent::Charset)
                .into_iter()
                .collect(),
            "gmcp_ready" => vec![ConnectionEvent::GmcpReady],
            "gmcp_disabled" => vec![ConnectionEvent::GmcpDisabled],
            "subnegotiation" => {
                let option = meta_i64(meta.as_ref(), "option_byte")
                    .map(|byte| TelnetOption::from_byte(byte as u8))
                    .unwrap_or(TelnetOption::Other(0));
                vec![ConnectionEvent::Subnegotiation {
                    option,
                    payload: event.payload.clone().unwrap_or_default(),
                }]
            }
            "error" => vec![ConnectionEvent::Status(
                meta_str(meta.as_ref(), "message")
                    .unwrap_or("unknown error")
                    .to_owned(),
            )],
            _ => Vec::new(),
        }
    }
}

impl Default for ReplaySource {
    fn default() -> Self {
        Self::new()
    }
}

fn render_engine(
    out: &mut impl Write,
    session: &ReplaySession,
    format: SimulateFormat,
) -> Result<()> {
    print_header(out, session)?;
    let mut source = ReplaySource::new();
    let mut engine = SessionEngine::new();
    for event in &session.events {
        if event.origin == "client" {
            continue;
        }
        let projected = source.connection_events(event);
        if projected.is_empty() {
            continue;
        }
        let mut actions = Vec::new();
        for connection_event in projected {
            actions.extend(engine.apply(EngineEvent::Connection(connection_event)));
        }
        match format {
            SimulateFormat::State => writeln!(
                out,
                "seq={} t=+{:.3}s kind={} state={}",
                event.seq,
                relative_seconds(session, event.recorded_at),
                event.kind,
                engine_state(&engine),
            )?,
            SimulateFormat::Actions => writeln!(
                out,
                "seq={} t=+{:.3}s kind={} actions={actions:?}",
                event.seq,
                relative_seconds(session, event.recorded_at),
                event.kind,
            )?,
            SimulateFormat::Json => {
                let actions: Vec<String> =
                    actions.iter().map(|action| format!("{action:?}")).collect();
                writeln!(
                    out,
                    "{}",
                    json!({
                        "seq": event.seq,
                        "recorded_at": event.recorded_at,
                        "kind": event.kind,
                        "actions": actions,
                        "state": engine_state_json(&engine),
                    }),
                )?;
            }
        }
    }
    match format {
        SimulateFormat::State => writeln!(out, "final state={}", engine_state(&engine))?,
        SimulateFormat::Actions => {}
        SimulateFormat::Json => {
            writeln!(
                out,
                "{}",
                json!({ "final": true, "state": engine_state_json(&engine) }),
            )?;
        }
    }
    Ok(())
}

fn engine_state(engine: &SessionEngine) -> String {
    let room = engine
        .room_info()
        .and_then(|room| room.name())
        .unwrap_or("-");
    format!(
        "ready={} echo={} gmcp={:?} char={} vitals={} room={} room_chars={} group={} channels={} msdp={} mssp={}",
        engine.is_ready(),
        echo_state(engine.echo()),
        engine.gmcp_package(),
        engine.char_name().is_some(),
        engine.vitals().is_some_and(|vitals| !vitals.is_empty()),
        room,
        engine.room_chars().len(),
        engine.group().len(),
        engine.comm_channels().len(),
        engine.msdp().is_some(),
        engine.mssp().is_some(),
    )
}

fn echo_state(echo: Option<EchoMode>) -> &'static str {
    match echo {
        None => "none",
        Some(EchoMode { enabled: false, .. }) => "client",
        Some(EchoMode {
            enabled: true,
            sga: false,
        }) => "masked",
        Some(EchoMode {
            enabled: true,
            sga: true,
        }) => "character",
    }
}

fn engine_state_json(engine: &SessionEngine) -> Value {
    json!({
        "ready": engine.is_ready(),
        "echo": echo_state(engine.echo()),
        "gmcp": engine.gmcp_package(),
        "char": engine.char_name().is_some(),
        "vitals": engine.vitals().is_some_and(|vitals| !vitals.is_empty()),
        "room": engine.room_info().and_then(|room| room.name()),
        "room_chars": engine.room_chars().len(),
        "group": engine.group().len(),
        "channels": engine.comm_channels().len(),
        "msdp": engine.msdp().is_some(),
        "mssp": engine.mssp().is_some(),
    })
}

fn print_events(out: &mut impl Write, session: &ReplaySession, args: &ReplayArgs) -> Result<()> {
    print_header(out, session)?;
    for event in &session.events {
        if !args.client && event.origin == "client" {
            continue;
        }
        let meta = parse_meta(event);
        write!(
            out,
            "seq={} t=+{:.3}s origin={} kind={}",
            event.seq,
            relative_seconds(session, event.recorded_at),
            event.origin,
            event.kind,
        )?;
        if let Some(preview) = &event.preview {
            write!(out, " preview={preview:?}")?;
        }
        if let Some(meta) = meta {
            write!(out, " meta={meta}")?;
        }
        if args.payload
            && let Some(payload) = &event.payload
        {
            write!(out, " payload_hex={}", hex(payload))?;
        }
        writeln!(out)?;
    }
    Ok(())
}

fn print_json(out: &mut impl Write, session: &ReplaySession, args: &ReplayArgs) -> Result<()> {
    for event in &session.events {
        if !args.client && event.origin == "client" {
            continue;
        }
        let mut object = Map::new();
        object.insert("seq".to_owned(), json!(event.seq));
        object.insert("recorded_at".to_owned(), json!(event.recorded_at));
        object.insert("origin".to_owned(), json!(event.origin));
        object.insert("kind".to_owned(), json!(event.kind));
        if let Some(preview) = &event.preview {
            object.insert("preview".to_owned(), json!(preview));
        }
        if let Some(meta) = parse_meta(event) {
            object.insert("meta".to_owned(), meta);
        }
        if args.payload
            && let Some(payload) = &event.payload
        {
            object.insert("payload_hex".to_owned(), json!(hex(payload)));
        }
        writeln!(out, "{}", Value::Object(object))?;
    }
    Ok(())
}

fn print_header(out: &mut impl Write, session: &ReplaySession) -> Result<()> {
    let row = &session.session;
    writeln!(out, "session {}", row.uuid)?;
    writeln!(out, "endpoint {}", row.endpoint)?;
    writeln!(out, "started {}", format_epoch(row.started_at))?;
    if let Some(ended_at) = row.ended_at {
        writeln!(out, "duration {:.3}s", seconds(ended_at - row.started_at))?;
    } else {
        writeln!(out, "duration open")?;
    }
    writeln!(
        out,
        "events {} ({})",
        session.events.len(),
        row.end_reason.as_deref().unwrap_or("open")
    )?;
    writeln!(out)?;
    Ok(())
}

fn parse_meta(event: &halbarad_diagnostics::protocol_logical::Model) -> Option<Value> {
    event
        .meta
        .as_deref()
        .and_then(|meta| serde_json::from_str(meta).ok())
}

fn meta_str<'a>(meta: Option<&'a Value>, key: &str) -> Option<&'a str> {
    meta.and_then(|meta| meta.get(key)).and_then(Value::as_str)
}

fn meta_bool(meta: Option<&Value>, key: &str) -> Option<bool> {
    meta.and_then(|meta| meta.get(key)).and_then(Value::as_bool)
}

fn meta_i64(meta: Option<&Value>, key: &str) -> Option<i64> {
    meta.and_then(|meta| meta.get(key)).and_then(Value::as_i64)
}

fn encoding_from_meta(meta: Option<&Value>) -> Option<CharacterEncoding> {
    meta_str(meta, "encoding").and_then(CharacterEncoding::from_name)
}

fn relative_seconds(session: &ReplaySession, recorded_at: i64) -> f64 {
    seconds(recorded_at - session.session.started_at)
}

fn seconds(micros: i64) -> f64 {
    micros as f64 / 1_000_000.0
}

fn format_epoch(micros: i64) -> String {
    let seconds = micros.div_euclid(1_000_000);
    let millis = micros.rem_euclid(1_000_000) / 1_000;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = day_seconds / 3_600;
    let minute = (day_seconds % 3_600) / 60;
    let second = day_seconds % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{millis:03} UTC")
}

/// Convert days since the Unix epoch to a civil UTC date.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

async fn wait_for_event(args: &ReplayArgs, previous: Option<i64>, recorded_at: i64) {
    if !args.timing {
        return;
    }
    let Some(previous) = previous else {
        return;
    };
    let delta = (recorded_at - previous).max(0) as f64 / args.speed;
    let delay = delta.min(1_000_000.0) as u64;
    tokio::time::sleep(Duration::from_micros(delay)).await;
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize] as char);
        output.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    output
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Transcript,
    Events,
    Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SimulateFormat {
    State,
    Actions,
    Json,
}

struct SessionCli {
    db: Option<String>,
    command: SessionCommand,
}

enum SessionCommand {
    List(ListArgs),
    Replay(ReplayArgs),
    Simulate(SimulateArgs),
}

struct ListArgs {
    limit: usize,
    json: bool,
}

struct ReplayArgs {
    latest: bool,
    format: Format,
    client: bool,
    ansi: bool,
    payload: bool,
    timing: bool,
    speed: f64,
    session: Option<String>,
}

struct SimulateArgs {
    latest: bool,
    format: SimulateFormat,
    session: Option<String>,
}

impl SessionCli {
    fn parse(args: &[String]) -> Result<Self> {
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
        let command_name = rest.first().context("missing session command")?;
        let command_args = &rest[1..];
        let command = match command_name.as_str() {
            "list" => SessionCommand::List(ListArgs::parse(command_args)?),
            "replay" => SessionCommand::Replay(ReplayArgs::parse(command_args)?),
            "simulate" => SessionCommand::Simulate(SimulateArgs::parse(command_args)?),
            other => bail!("unknown session command: {other}"),
        };
        Ok(Self { db, command })
    }
}

impl ListArgs {
    fn parse(args: &[String]) -> Result<Self> {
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
    fn parse(args: &[String]) -> Result<Self> {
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
    fn parse(args: &[String]) -> Result<Self> {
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

fn validate_selection(latest: bool, session: Option<&str>) -> Result<()> {
    if latest && session.is_some() {
        bail!("--latest cannot be combined with a session UUID");
    }
    if !latest && session.is_none() {
        bail!("specify a session UUID or --latest");
    }
    Ok(())
}

fn print_help() {
    println!(
        "Usage: halbarad session [--db <path|url>] <COMMAND> [OPTIONS]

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
    use halbarad_diagnostics::{protocol_logical, sessions};

    fn session() -> ReplaySession {
        ReplaySession {
            session: sessions::Model {
                id: 1,
                uuid: "session".to_owned(),
                started_at: 0,
                ended_at: Some(1_000_000),
                end_reason: Some("normal".to_owned()),
                endpoint: "test:4000".to_owned(),
                client_version: "test".to_owned(),
                journal: "{}".to_owned(),
            },
            events: vec![
                protocol_logical::Model {
                    id: 1,
                    session_id: 1,
                    seq: 1,
                    origin: "server".to_owned(),
                    recorded_at: 0,
                    kind: "application_data".to_owned(),
                    payload: Some(b"\x1b[31mred\x1b[0m\n".to_vec()),
                    meta: Some(r#"{"ansi":true,"encoding":"UTF-8"}"#.to_owned()),
                    preview: Some("red\n".to_owned()),
                },
                protocol_logical::Model {
                    id: 2,
                    session_id: 1,
                    seq: 2,
                    origin: "server".to_owned(),
                    recorded_at: 1000,
                    kind: "application_data".to_owned(),
                    payload: Some(b"HP: 100> ".to_vec()),
                    meta: Some(r#"{"ansi":false,"encoding":"UTF-8"}"#.to_owned()),
                    preview: Some("HP: 100> ".to_owned()),
                },
                protocol_logical::Model {
                    id: 3,
                    session_id: 1,
                    seq: 3,
                    origin: "server".to_owned(),
                    recorded_at: 2000,
                    kind: "command".to_owned(),
                    payload: None,
                    meta: Some(r#"{"command":"GA"}"#.to_owned()),
                    preview: None,
                },
            ],
        }
    }

    fn args() -> ReplayArgs {
        ReplayArgs {
            latest: false,
            format: Format::Transcript,
            client: false,
            ansi: false,
            payload: false,
            timing: false,
            speed: 1.0,
            session: Some("session".to_owned()),
        }
    }

    #[tokio::test]
    async fn renders_transcript_with_prompt() {
        let mut output = Vec::new();
        render_transcript(&mut output, &session(), &args())
            .await
            .unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("red"));
        assert!(output.contains("[prompt] HP: 100> "));
    }

    #[test]
    fn renders_engine_state() {
        let mut output = Vec::new();
        render_engine(&mut output, &session(), SimulateFormat::State).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("final state="));
        assert!(output.contains("ready=true"));
        assert!(output.contains("echo=none"));
    }

    #[test]
    fn formats_utc_timestamps() {
        assert_eq!(format_epoch(0), "1970-01-01 00:00:00.000 UTC");
        assert_eq!(
            format_epoch(1_704_067_200_123_456),
            "2024-01-01 00:00:00.123 UTC"
        );
    }

    #[test]
    fn formats_echo_modes() {
        assert_eq!(echo_state(None), "none");
        assert_eq!(
            echo_state(Some(EchoMode {
                enabled: false,
                sga: false
            })),
            "client"
        );
        assert_eq!(
            echo_state(Some(EchoMode {
                enabled: true,
                sga: false
            })),
            "masked"
        );
        assert_eq!(
            echo_state(Some(EchoMode {
                enabled: true,
                sga: true
            })),
            "character"
        );
    }

    #[test]
    fn renders_engine_actions_and_json() {
        let mut actions = Vec::new();
        render_engine(&mut actions, &session(), SimulateFormat::Actions).unwrap();
        assert!(String::from_utf8(actions).unwrap().contains("actions="));

        let mut json = Vec::new();
        render_engine(&mut json, &session(), SimulateFormat::Json).unwrap();
        let json = String::from_utf8(json).unwrap();
        assert!(json.contains(r#""final":true"#));
        assert!(json.contains(r#""state""#));
    }

    #[test]
    fn projects_lines_prompts_and_readiness() {
        let session = session();
        let mut source = ReplaySource::new();
        assert!(matches!(
            source.connection_events(&session.events[0]).as_slice(),
            [ConnectionEvent::ServerLine(_)]
        ));
        assert!(source.connection_events(&session.events[1]).is_empty());
        assert!(matches!(
            source.connection_events(&session.events[2]).as_slice(),
            [ConnectionEvent::ServerPrompt(_), ConnectionEvent::Ready]
        ));
    }

    #[test]
    fn json_omits_payload_by_default() {
        let mut output = Vec::new();
        print_json(&mut output, &session(), &args()).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains(r#""preview":"red\n""#));
        assert!(!output.contains("payload_hex"));
    }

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
    fn parses_session_commands() {
        let cli = SessionCli::parse(&[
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
            SessionCommand::List(ListArgs {
                limit: 5,
                json: true
            })
        ));

        let cli = SessionCli::parse(&[
            "simulate".to_owned(),
            "--latest".to_owned(),
            "--format".to_owned(),
            "actions".to_owned(),
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            SessionCommand::Simulate(SimulateArgs {
                latest: true,
                format: SimulateFormat::Actions,
                ..
            })
        ));
    }
}
