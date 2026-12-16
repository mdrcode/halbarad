use std::io;

use anyhow::Context;
use halbarad_diagnostics::{ReplaySession, SessionStore};

use super::cli::{DiagnosticsCli, DiagnosticsCommand, Format, print_help};
use super::list::{print_session_list, print_session_list_json};
use super::replay::{print_events, print_json, render_engine, render_transcript};
pub async fn run(args: &[String]) -> anyhow::Result<()> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return Ok(());
    }
    let cli = DiagnosticsCli::parse(args)?;
    let store = match &cli.db {
        Some(db) => SessionStore::open_read_only(db).await?,
        None => SessionStore::open_default().await?,
    };
    let mut out = io::stdout().lock();

    match cli.command {
        DiagnosticsCommand::List(args) => {
            let sessions = store.list_sessions(args.limit).await?;
            if args.json {
                print_session_list_json(&mut out, &sessions)?;
            } else {
                print_session_list(&mut out, &sessions)?;
            }
        }
        DiagnosticsCommand::Replay(args) => {
            let session = load_selected(&store, args.latest, args.session.as_deref()).await?;
            match args.format {
                Format::Transcript => render_transcript(&mut out, &session, &args).await?,
                Format::Events => print_events(&mut out, &session, &args)?,
                Format::Json => print_json(&mut out, &session, &args)?,
            }
        }
        DiagnosticsCommand::Simulate(args) => {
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
) -> anyhow::Result<ReplaySession> {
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
