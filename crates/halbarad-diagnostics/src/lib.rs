//! Local diagnostics for Halbarad.
//!
//! The first slice stores logical protocol events in SQLite through SeaORM.
//! Connections record normalized observations through `halbarad_protocol::ProtocolJournal`;
//! this crate owns the queue, writer, migrations, retention, and SeaORM facade.

mod config;
mod diagnostics;
mod entities;
mod migration;
mod read;
mod retention;
mod util;
mod writer;

pub use config::{DiagnosticsConfig, QueueConfig, RetentionConfig};
pub use diagnostics::{Diagnostics, DiagnosticsStats};
pub use entities::{protocol_logical, sessions};
pub use read::{ReplaySession, SessionStore, SessionSummary};

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use halbarad_protocol::{
        Origin, ProtocolJournal, ProtocolObservation, SessionEndDetail, SessionStart,
    };
    use halbarad_telnet::CharacterEncoding;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    use super::*;

    fn config() -> DiagnosticsConfig {
        DiagnosticsConfig {
            database_url: "sqlite::memory:".to_owned(),
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..DiagnosticsConfig::default()
        }
    }

    fn start(diagnostics: &Diagnostics) -> String {
        diagnostics
            .start_session(SessionStart {
                endpoint: "test:4000".to_owned(),
                client_version: "test".to_owned(),
            })
            .expect("journaling enabled")
    }

    #[tokio::test]
    async fn writes_session_and_events() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: b"hello".to_vec().into(),
            },
        );
        diagnostics.end_session(&id, SessionEndDetail::Quit);
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].uuid, id);
        assert_eq!(sessions[0].end_reason.as_deref(), Some("normal"));
        assert_eq!(sessions[0].end_detail.as_deref(), Some("quit"));
        assert_eq!(sessions[0].event_count, 1);
        assert_eq!(sessions[0].payload_bytes, 5);
        let events = protocol_logical::Entity::find().all(&db).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].session_id, sessions[0].id);
        assert_eq!(events[0].seq, 1);
        assert_eq!(events[0].kind, "application_data");
        assert_eq!(events[0].payload.as_deref(), Some(b"hello".as_slice()));
        assert_eq!(events[0].payload_bytes, 5);
        assert_eq!(events[0].gmcp_module, None);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn writes_application_preview_and_meta() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: b"\x1b[31mred\x1b[0m\n".to_vec().into(),
            },
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            event.payload.as_deref(),
            Some(b"\x1b[31mred\x1b[0m\n".as_slice())
        );
        assert_eq!(event.preview.as_deref(), Some("red\n"));
        let meta: serde_json::Value = serde_json::from_str(event.meta.as_deref().unwrap()).unwrap();
        assert_eq!(meta["ansi"], true);
        assert_eq!(meta["encoding"], "UTF-8");
        assert!(meta.get("text").is_none());
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn leaves_subnegotiation_preview_null() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.record(
            &id,
            ProtocolObservation::Subnegotiation {
                origin: Origin::Server,
                option: halbarad_telnet::TelnetOption::Gmcp,
                payload: b"Room.Info {\"name\":\"A dark room\"}".to_vec().into(),
            },
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(event.preview.is_none());
        assert_eq!(event.gmcp_module.as_deref(), Some("Room.Info"));
        assert_eq!(
            event.payload_bytes,
            i64::try_from(b"Room.Info {\"name\":\"A dark room\"}".len()).unwrap()
        );
        let meta: serde_json::Value = serde_json::from_str(event.meta.as_deref().unwrap()).unwrap();
        assert_eq!(meta["option"], "GMCP");
        assert_eq!(meta["option_byte"], 201);
        assert_eq!(meta["module"], "Room.Info");
        assert!(meta.get("payload_text").is_none());
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions[0].event_count, 1);
        assert_eq!(sessions[0].payload_bytes, event.payload_bytes);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn finds_events_by_preview() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: b"\x1b[32mA dark room\x1b[0m\n".to_vec().into(),
            },
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .filter(protocol_logical::Column::Preview.contains("dark room"))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.preview.as_deref(), Some("A dark room\n"));
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn writes_client_negotiation_metadata() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.record(
            &id,
            ProtocolObservation::Negotiation {
                origin: Origin::Client,
                command: halbarad_telnet::Negotiation::Will,
                option: halbarad_telnet::TelnetOption::Gmcp,
            },
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.origin, "client");
        assert_eq!(event.kind, "negotiation");
        assert!(event.payload.is_none());
        assert!(event.preview.is_none());
        let meta: serde_json::Value = serde_json::from_str(event.meta.as_deref().unwrap()).unwrap();
        assert_eq!(meta["command"], "WILL");
        assert_eq!(meta["option"], "GMCP");
        assert_eq!(meta["option_byte"], 201);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn start_returns_before_the_worker_is_ready() {
        let diagnostics = Diagnostics::start(config()).unwrap();
        diagnostics.flush().await;
        assert!(diagnostics.is_ready());
        assert!(diagnostics.db().is_some());
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn stats_track_enqueued_and_written_commands() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: b"hello".to_vec().into(),
            },
        );
        diagnostics.end_session(&id, SessionEndDetail::Closed);
        diagnostics.flush().await;

        let stats = diagnostics.stats();
        assert!(stats.enabled);
        assert!(stats.ready);
        assert!(!stats.failed);
        assert!(!stats.disabled);
        assert_eq!(stats.enqueued, 3);
        assert_eq!(stats.written, 3);
        assert_eq!(stats.dropped, 0);
        assert_eq!(stats.queued, 0);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_closes_open_sessions() {
        let directory = tempfile::tempdir().unwrap();
        let url = crate::config::database_url_for_path(&directory.path().join("shutdown.db"));
        let diagnostics = Diagnostics::open(DiagnosticsConfig {
            database_url: url.clone(),
            ..config()
        })
        .await
        .unwrap();
        let id = start(&diagnostics);
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: b"hello".to_vec().into(),
            },
        );

        diagnostics.shutdown().await;

        let db = sea_orm::Database::connect(url).await.unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].end_reason.as_deref(), Some("error"));
        assert_eq!(sessions[0].end_detail.as_deref(), Some("shutdown"));
        assert_eq!(sessions[0].event_count, 1);
        assert_eq!(sessions[0].payload_bytes, 5);
    }

    #[tokio::test]
    async fn failed_open_sets_failed_state() {
        let directory = tempfile::tempdir().unwrap();
        let blocker = directory.path().join("blocked");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let url = crate::config::database_url_for_path(&blocker.join("halbarad-diagnostics.db"));
        let diagnostics = Diagnostics::start(DiagnosticsConfig {
            database_url: url,
            ..config()
        })
        .unwrap();

        diagnostics.flush().await;
        assert!(diagnostics.stats().failed);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn concurrent_shutdown_does_not_hang() {
        let diagnostics = Arc::new(Diagnostics::open(config()).await.unwrap());
        let first = diagnostics.clone();
        let second = diagnostics.clone();
        tokio::join!(first.shutdown(), second.shutdown());
    }

    #[tokio::test]
    async fn timestamps_are_captured_before_writing() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: b"hello".to_vec().into(),
            },
        );
        diagnostics.end_session(&id, SessionEndDetail::Closed);
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let session = sessions::Entity::find().one(&db).await.unwrap().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(session.started_at <= event.recorded_at);
        assert!(
            session
                .ended_at
                .is_some_and(|ended| ended >= event.recorded_at)
        );
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn events_after_end_are_dropped() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.end_session(&id, SessionEndDetail::Closed);
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: b"late".to_vec().into(),
            },
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        assert!(
            protocol_logical::Entity::find()
                .all(&db)
                .await
                .unwrap()
                .is_empty()
        );
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn retention_keeps_newest_when_max_sessions_is_one() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let mut ids = Vec::new();
        for _ in 0..3 {
            let id = start(&diagnostics);
            diagnostics.record(
                &id,
                ProtocolObservation::ApplicationData {
                    origin: Origin::Server,
                    encoding: CharacterEncoding::Utf8,
                    payload: vec![b'x'; 128].into(),
                },
            );
            diagnostics.end_session(&id, SessionEndDetail::Closed);
            ids.push(id);
        }
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        diagnostics
            .prune_now(&RetentionConfig {
                max_sessions: 1,
                max_age: std::time::Duration::from_secs(86_400),
                prune_on_startup: false,
            })
            .await
            .unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].uuid, ids[2]);
        let events = protocol_logical::Entity::find().all(&db).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].session_id, sessions[0].id);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn retention_removes_old_sessions_but_keeps_newest() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let first = start(&diagnostics);
        diagnostics.end_session(&first, SessionEndDetail::Closed);
        let second = start(&diagnostics);
        diagnostics.end_session(&second, SessionEndDetail::Closed);
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        diagnostics
            .prune_now(&RetentionConfig {
                max_sessions: 100,
                max_age: std::time::Duration::ZERO,
                prune_on_startup: false,
            })
            .await
            .unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].uuid, second);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn retention_keeps_max_sessions() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let mut ids = Vec::new();
        for _ in 0..3 {
            let id = start(&diagnostics);
            diagnostics.end_session(&id, SessionEndDetail::Closed);
            ids.push(id);
        }
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        diagnostics
            .prune_now(&RetentionConfig {
                max_sessions: 2,
                max_age: std::time::Duration::from_secs(86_400),
                prune_on_startup: false,
            })
            .await
            .unwrap();
        let mut sessions = sessions::Entity::find().all(&db).await.unwrap();
        sessions.sort_by_key(|session| session.id);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].uuid, ids[1]);
        assert_eq!(sessions[1].uuid, ids[2]);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn protocol_journal_tracks_journaling_enabled() {
        let disabled = Diagnostics::start(DiagnosticsConfig::disabled()).unwrap();
        assert!(disabled.protocol_journal().is_none());

        let enabled = Diagnostics::start(config()).unwrap();
        assert!(enabled.protocol_journal().is_some());
        enabled.shutdown().await;
    }

    #[tokio::test]
    async fn disabled_config_is_a_noop() {
        let diagnostics = Diagnostics::open(DiagnosticsConfig::disabled())
            .await
            .unwrap();
        assert!(!diagnostics.is_enabled());
        assert!(diagnostics.db().is_none());
        assert!(
            diagnostics
                .start_session(SessionStart {
                    endpoint: "test:4000".to_owned(),
                    client_version: "test".to_owned(),
                })
                .is_none()
        );
    }
}

#[cfg(test)]
mod file_tests {
    use halbarad_protocol::{
        Origin, ProtocolJournal, ProtocolObservation, SessionEndDetail, SessionStart,
    };
    use halbarad_telnet::CharacterEncoding;
    use sea_orm::{ConnectionTrait, EntityTrait, Statement};
    use sea_orm_migration::MigratorTrait;

    use super::*;
    use crate::migration::Migrator;

    #[tokio::test]
    async fn creates_file_database() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join("with space")
            .join("halbarad-diagnostics.db");
        let url = crate::config::database_url_for_path(&path);
        let diagnostics = Diagnostics::open(DiagnosticsConfig {
            database_url: url,
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..DiagnosticsConfig::default()
        })
        .await
        .unwrap();
        let id = diagnostics
            .start_session(SessionStart {
                endpoint: "test:4000".to_owned(),
                client_version: "test".to_owned(),
            })
            .unwrap();
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: b"hello".to_vec().into(),
            },
        );
        diagnostics.end_session(&id, SessionEndDetail::Closed);
        diagnostics.flush().await;

        assert!(path.exists());
        let db = diagnostics.db().unwrap();
        let encoding: String = db
            .query_one(Statement::from_string(
                db.get_database_backend(),
                "PRAGMA encoding",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "encoding")
            .unwrap();
        assert_eq!(encoding, "UTF-8");
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn round_trips_utf8_text() {
        let diagnostics = Diagnostics::open(DiagnosticsConfig {
            database_url: "sqlite::memory:".to_owned(),
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..DiagnosticsConfig::default()
        })
        .await
        .unwrap();
        let id = diagnostics
            .start_session(SessionStart {
                endpoint: "test:4000".to_owned(),
                client_version: "test".to_owned(),
            })
            .unwrap();
        diagnostics.record(
            &id,
            ProtocolObservation::ApplicationData {
                origin: Origin::Server,
                encoding: CharacterEncoding::Utf8,
                payload: "café 日本語".as_bytes().to_vec().into(),
            },
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.payload.as_deref(), Some("café 日本語".as_bytes()));
        assert_eq!(event.preview.as_deref(), Some("café 日本語"));
        let meta: serde_json::Value = serde_json::from_str(event.meta.as_deref().unwrap()).unwrap();
        assert!(meta.get("text").is_none());
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn migrations_apply_and_rollback() {
        let directory = tempfile::tempdir().unwrap();
        let url = crate::config::database_url_for_path(&directory.path().join("migrations.db"));
        let db = sea_orm::Database::connect(url).await.unwrap();
        Migrator::up(&db, None).await.unwrap();
        Migrator::up(&db, None).await.unwrap();
        let sessions = db
            .query_one(Statement::from_string(
                db.get_database_backend(),
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'sessions'",
            ))
            .await
            .unwrap();
        assert!(sessions.is_some());
        let columns = db
            .query_all(Statement::from_string(
                db.get_database_backend(),
                "SELECT name FROM pragma_table_info('protocol_logical')",
            ))
            .await
            .unwrap();
        let names: Vec<String> = columns
            .iter()
            .map(|row| row.try_get("", "name").unwrap())
            .collect();
        assert!(names.contains(&"meta".to_owned()));
        assert!(names.contains(&"preview".to_owned()));
        assert!(names.contains(&"gmcp_module".to_owned()));
        assert!(names.contains(&"payload_bytes".to_owned()));
        assert!(!names.contains(&"detail".to_owned()));
        let session_columns = db
            .query_all(Statement::from_string(
                db.get_database_backend(),
                "SELECT name FROM pragma_table_info('sessions')",
            ))
            .await
            .unwrap();
        let session_names: Vec<String> = session_columns
            .iter()
            .map(|row| row.try_get("", "name").unwrap())
            .collect();
        assert!(!session_names.contains(&"journal".to_owned()));
        Migrator::down(&db, None).await.unwrap();
        let sessions = db
            .query_one(Statement::from_string(
                db.get_database_backend(),
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'sessions'",
            ))
            .await
            .unwrap();
        assert!(sessions.is_none());
    }

    #[tokio::test]
    async fn shutdown_is_idempotent() {
        let diagnostics = Diagnostics::open(DiagnosticsConfig {
            database_url: "sqlite::memory:".to_owned(),
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..DiagnosticsConfig::default()
        })
        .await
        .unwrap();
        diagnostics.shutdown().await;
        diagnostics.shutdown().await;
    }
}

#[cfg(test)]
mod end_to_end_tests {
    use std::sync::Arc;

    use halbarad_connection::TelnetConnection;
    use halbarad_protocol::ProtocolEvent;
    use sea_orm::EntityTrait;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn journals_a_real_telnet_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer).await;
            stream.write_all(b"hello\r\n").await.unwrap();
            let mut received = Vec::new();
            let _ = stream.read_to_end(&mut received).await;
        });

        let diagnostics = Diagnostics::open(DiagnosticsConfig {
            database_url: "sqlite::memory:".to_owned(),
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..DiagnosticsConfig::default()
        })
        .await
        .unwrap();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_journal(Some(Arc::new(diagnostics.clone())));
        connection.connect(&address.to_string()).await.unwrap();

        let mut saw_line = false;
        while let Some(event) = connection.next_event().await {
            if matches!(event, ProtocolEvent::ServerLine(_)) {
                saw_line = true;
                break;
            }
        }
        connection.close().await.unwrap();
        server.await.unwrap();
        diagnostics.flush().await;

        assert!(saw_line);
        let db = diagnostics.db().unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].end_reason.as_deref(), Some("normal"));
        let events = protocol_logical::Entity::find().all(&db).await.unwrap();
        assert!(events.iter().any(|event| event.kind == "application_data"
            && event.payload.as_deref() == Some(b"hello\r\n")));
        assert!(
            events
                .iter()
                .any(|event| event.kind == "negotiation" && event.origin == "client")
        );
        diagnostics.shutdown().await;
    }
}
