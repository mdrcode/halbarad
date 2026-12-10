//! Local diagnostics for Halbarad.
//!
//! The first slice stores logical protocol events in SQLite through SeaORM.
//! Connections emit normalized records through `halbarad_connection::ProtocolEmitter`;
//! this crate owns the queue, writer, migrations, retention, and SeaORM facade.

mod config;
mod diagnostics;
mod entities;
mod journal;
mod migration;
mod retention;
mod util;
mod writer;

pub use config::{DiagnosticsConfig, JournalConfig, QueueConfig, RetentionConfig};
pub use diagnostics::{Diagnostics, DiagnosticsStats};
pub use entities::{protocol_logical, sessions};
pub use journal::ProtocolLogicalJournal;
pub use migration::Migrator;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use halbarad_connection::{
        Origin, ProtocolDetail, ProtocolEmitter, ProtocolEvent, ProtocolKind, SessionEndReason,
        SessionStart,
    };
    use halbarad_telnet::CharacterEncoding;
    use sea_orm::EntityTrait;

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
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"hello".to_vec())
                .with_detail(ProtocolDetail::ApplicationData {
                    encoding: CharacterEncoding::Utf8,
                }),
        );
        diagnostics.end_session(&id, SessionEndReason::Normal);
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].uuid, id);
        assert_eq!(sessions[0].end_reason.as_deref(), Some("normal"));
        let events = protocol_logical::Entity::find().all(&db).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].session_id, sessions[0].id);
        assert_eq!(events[0].seq, 1);
        assert_eq!(events[0].kind, "application_data");
        assert_eq!(events[0].payload.as_deref(), Some(b"hello".as_slice()));
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn formats_application_detail_in_writer() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"\x1b[31mred\x1b[0m\n".to_vec())
                .with_detail(ProtocolDetail::ApplicationData {
                    encoding: CharacterEncoding::Utf8,
                }),
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let detail: serde_json::Value =
            serde_json::from_str(event.detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["text"], "red\n");
        assert_eq!(detail["ansi"], true);
        assert_eq!(detail["encoding"], "UTF-8");
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn stores_structured_telnet_send_frames() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Client, ProtocolKind::TelnetSend)
                .with_payload(vec![255, 251, 201])
                .with_frames(vec![halbarad_telnet::OutboundFrame::Negotiation {
                    command: halbarad_telnet::Negotiation::Will,
                    option: halbarad_telnet::TelnetOption::Gmcp,
                }]),
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let detail: serde_json::Value =
            serde_json::from_str(event.detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["frames"][0]["type"], "negotiation");
        assert_eq!(detail["frames"][0]["option"], "GMCP");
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
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"hello".to_vec()),
        );
        diagnostics.end_session(&id, SessionEndReason::Normal);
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
        assert_eq!(stats.queued_bytes, 0);
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn overflow_still_records_session_end() {
        let diagnostics = Diagnostics::open(DiagnosticsConfig {
            queue: QueueConfig {
                max_bytes: 512,
                max_events: 8,
            },
            ..config()
        })
        .await
        .unwrap();
        let id = start(&diagnostics);
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(vec![b'x'; 1024]),
        );
        assert!(diagnostics.is_disabled());
        assert!(diagnostics.stats().dropped > 0);

        diagnostics.end_session(&id, SessionEndReason::Normal);
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].end_reason.as_deref(), Some("normal"));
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
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"hello".to_vec()),
        );

        diagnostics.shutdown().await;

        let db = sea_orm::Database::connect(url).await.unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].end_reason.as_deref(), Some("error"));
    }

    #[tokio::test]
    async fn failed_open_sets_failed_state() {
        let directory = tempfile::tempdir().unwrap();
        let blocker = directory.path().join("blocked");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let url = crate::config::database_url_for_path(&blocker.join("halbarad.db"));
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
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"hello".to_vec()),
        );
        diagnostics.end_session(&id, SessionEndReason::Normal);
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
    async fn redacts_sensitive_gmcp_subnegotiations() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::Subnegotiation)
                .with_payload(b"Char.Login {\"password\":\"hunter2\"}".to_vec())
                .with_detail(ProtocolDetail::Subnegotiation {
                    option: halbarad_telnet::TelnetOption::Gmcp,
                }),
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(event.payload.is_none());
        let detail: serde_json::Value =
            serde_json::from_str(event.detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["redacted"], true);
        assert!(detail.get("text").is_none());
        assert!(!detail.to_string().contains("hunter2"));
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn keeps_non_sensitive_gmcp_subnegotiations() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::Subnegotiation)
                .with_payload(b"Room.Info {\"name\":\"A dark room\"}".to_vec())
                .with_detail(ProtocolDetail::Subnegotiation {
                    option: halbarad_telnet::TelnetOption::Gmcp,
                }),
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
            Some(b"Room.Info {\"name\":\"A dark room\"}".as_slice())
        );
        let detail: serde_json::Value =
            serde_json::from_str(event.detail.as_deref().unwrap()).unwrap();
        assert!(detail.get("redacted").is_none());
        diagnostics.shutdown().await;
    }

    #[tokio::test]
    async fn events_after_end_are_dropped() {
        let diagnostics = Diagnostics::open(config()).await.unwrap();
        let id = start(&diagnostics);
        diagnostics.end_session(&id, SessionEndReason::Normal);
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"late".to_vec()),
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
            diagnostics.emit(
                &id,
                ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                    .with_payload(vec![b'x'; 128]),
            );
            diagnostics.end_session(&id, SessionEndReason::Normal);
            ids.push(id);
        }
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        diagnostics
            .prune_now(&RetentionConfig {
                max_sessions: 1,
                max_age: std::time::Duration::from_secs(86_400),
                prune_on_startup: false,
                vacuum: true,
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
        diagnostics.end_session(&first, SessionEndReason::Normal);
        let second = start(&diagnostics);
        diagnostics.end_session(&second, SessionEndReason::Normal);
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        diagnostics
            .prune_now(&RetentionConfig {
                max_sessions: 100,
                max_age: std::time::Duration::ZERO,
                prune_on_startup: false,
                vacuum: true,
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
            diagnostics.end_session(&id, SessionEndReason::Normal);
            ids.push(id);
        }
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        diagnostics
            .prune_now(&RetentionConfig {
                max_sessions: 2,
                max_age: std::time::Duration::from_secs(86_400),
                prune_on_startup: false,
                vacuum: true,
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
    use halbarad_connection::{
        Origin, ProtocolDetail, ProtocolEmitter, ProtocolEvent, ProtocolKind, SessionEndReason,
        SessionStart,
    };
    use halbarad_telnet::CharacterEncoding;
    use sea_orm::{ConnectionTrait, EntityTrait, Statement};
    use sea_orm_migration::MigratorTrait;

    use super::*;

    #[tokio::test]
    async fn creates_file_database_and_secure_permissions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("with space").join("halbarad.db");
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
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"hello".to_vec()),
        );
        diagnostics.end_session(&id, SessionEndReason::Normal);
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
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
        diagnostics.emit(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload("café 日本語".as_bytes())
                .with_detail(ProtocolDetail::ApplicationData {
                    encoding: CharacterEncoding::Utf8,
                }),
        );
        diagnostics.flush().await;

        let db = diagnostics.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.payload.as_deref(), Some("café 日本語".as_bytes()));
        assert!(event.detail.unwrap().contains("café 日本語"));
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

    use halbarad_connection::{ConnectionEvent, MudConnection, TelnetConnection};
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
        connection.set_protocol_emitter(Some(Arc::new(diagnostics.clone())));
        connection.connect(&address.to_string()).await.unwrap();

        let mut saw_line = false;
        while let Some(event) = connection.next_event().await {
            if matches!(event, ConnectionEvent::ServerLine(_)) {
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
        assert!(events.iter().any(|event| event.kind == "telnet_send"));
        diagnostics.shutdown().await;
    }
}
