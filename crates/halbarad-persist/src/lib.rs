//! Local persistence for Halbarad.
//!
//! The first slice stores logical protocol events in SQLite through SeaORM.
//! Connections emit normalized records through `halbarad_connection::ProtocolSink`;
//! this crate owns the queue, writer, migrations, retention, and SeaORM facade.

mod config;
mod entities;
mod migration;
mod persist;
mod retention;
mod util;
mod writer;

pub use config::{CaptureConfig, PersistConfig, QueueConfig, RetentionConfig};
pub use entities::{protocol_logical, sessions};
pub use migration::Migrator;
pub use persist::{Persist, PersistStats};

#[cfg(test)]
mod tests {
    use halbarad_connection::{
        Origin, ProtocolDetail, ProtocolEvent, ProtocolKind, ProtocolSink, SessionEndReason,
        SessionStart,
    };
    use halbarad_telnet::CharacterEncoding;
    use sea_orm::EntityTrait;

    use super::*;

    fn config() -> PersistConfig {
        PersistConfig {
            database_url: "sqlite::memory:".to_owned(),
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..PersistConfig::default()
        }
    }

    fn start(persist: &Persist) -> String {
        persist
            .start_session(SessionStart {
                endpoint: "test:4000".to_owned(),
                client_version: "test".to_owned(),
            })
            .expect("capture enabled")
    }

    #[tokio::test]
    async fn writes_session_and_events() {
        let persist = Persist::open(config()).await.unwrap();
        let id = start(&persist);
        persist.record(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"hello".to_vec())
                .with_detail(ProtocolDetail::ApplicationData {
                    encoding: CharacterEncoding::Utf8,
                }),
        );
        persist.end_session(&id, SessionEndReason::Normal);
        persist.flush().await;

        let db = persist.db().unwrap();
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
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn formats_application_detail_in_writer() {
        let persist = Persist::open(config()).await.unwrap();
        let id = start(&persist);
        persist.record(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"\x1b[31mred\x1b[0m\n".to_vec())
                .with_detail(ProtocolDetail::ApplicationData {
                    encoding: CharacterEncoding::Utf8,
                }),
        );
        persist.flush().await;

        let db = persist.db().unwrap();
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
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn stores_structured_telnet_send_frames() {
        let persist = Persist::open(config()).await.unwrap();
        let id = start(&persist);
        persist.record(
            &id,
            ProtocolEvent::new(Origin::Client, ProtocolKind::TelnetSend)
                .with_payload(vec![255, 251, 201])
                .with_frames(vec![halbarad_telnet::OutboundFrame::Negotiation {
                    command: halbarad_telnet::Negotiation::Will,
                    option: halbarad_telnet::TelnetOption::Gmcp,
                }]),
        );
        persist.flush().await;

        let db = persist.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let detail: serde_json::Value =
            serde_json::from_str(event.detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["frames"][0]["type"], "negotiation");
        assert_eq!(detail["frames"][0]["option"], "GMCP");
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn start_returns_before_the_worker_is_ready() {
        let persist = Persist::start(config()).unwrap();
        persist.flush().await;
        assert!(persist.is_ready());
        assert!(persist.db().is_some());
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn stats_track_enqueued_and_written_commands() {
        let persist = Persist::open(config()).await.unwrap();
        let id = start(&persist);
        persist.record(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"hello".to_vec()),
        );
        persist.end_session(&id, SessionEndReason::Normal);
        persist.flush().await;

        let stats = persist.stats();
        assert!(stats.enabled);
        assert!(stats.ready);
        assert!(!stats.disabled);
        assert_eq!(stats.enqueued, 3);
        assert_eq!(stats.written, 3);
        assert_eq!(stats.dropped, 0);
        assert_eq!(stats.queued, 0);
        assert_eq!(stats.queued_bytes, 0);
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn overflow_disables_capture_without_blocking() {
        let persist = Persist::open(PersistConfig {
            queue: QueueConfig {
                max_bytes: 512,
                max_events: 8,
            },
            ..config()
        })
        .await
        .unwrap();
        let id = start(&persist);
        persist.record(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(vec![b'x'; 1024]),
        );
        assert!(persist.is_disabled());
        assert!(persist.stats().dropped > 0);
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn retention_keeps_newest_when_max_sessions_is_one() {
        let persist = Persist::open(config()).await.unwrap();
        let mut ids = Vec::new();
        for _ in 0..3 {
            let id = start(&persist);
            persist.record(
                &id,
                ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                    .with_payload(vec![b'x'; 128]),
            );
            persist.end_session(&id, SessionEndReason::Normal);
            ids.push(id);
        }
        persist.flush().await;

        let db = persist.db().unwrap();
        persist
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
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn retention_removes_old_sessions_but_keeps_newest() {
        let persist = Persist::open(config()).await.unwrap();
        let first = start(&persist);
        persist.end_session(&first, SessionEndReason::Normal);
        let second = start(&persist);
        persist.end_session(&second, SessionEndReason::Normal);
        persist.flush().await;

        let db = persist.db().unwrap();
        persist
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
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn retention_keeps_max_sessions() {
        let persist = Persist::open(config()).await.unwrap();
        let mut ids = Vec::new();
        for _ in 0..3 {
            let id = start(&persist);
            persist.end_session(&id, SessionEndReason::Normal);
            ids.push(id);
        }
        persist.flush().await;

        let db = persist.db().unwrap();
        persist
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
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn disabled_config_is_a_noop() {
        let persist = Persist::open(PersistConfig::disabled()).await.unwrap();
        assert!(!persist.is_enabled());
        assert!(persist.db().is_none());
        assert!(
            persist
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
        Origin, ProtocolDetail, ProtocolEvent, ProtocolKind, ProtocolSink, SessionEndReason,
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
        let persist = Persist::open(PersistConfig {
            database_url: url,
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..PersistConfig::default()
        })
        .await
        .unwrap();
        let id = persist
            .start_session(SessionStart {
                endpoint: "test:4000".to_owned(),
                client_version: "test".to_owned(),
            })
            .unwrap();
        persist.record(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload(b"hello".to_vec()),
        );
        persist.end_session(&id, SessionEndReason::Normal);
        persist.flush().await;

        assert!(path.exists());
        let db = persist.db().unwrap();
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
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn round_trips_utf8_text() {
        let persist = Persist::open(PersistConfig {
            database_url: "sqlite::memory:".to_owned(),
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..PersistConfig::default()
        })
        .await
        .unwrap();
        let id = persist
            .start_session(SessionStart {
                endpoint: "test:4000".to_owned(),
                client_version: "test".to_owned(),
            })
            .unwrap();
        persist.record(
            &id,
            ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
                .with_payload("café 日本語".as_bytes())
                .with_detail(ProtocolDetail::ApplicationData {
                    encoding: CharacterEncoding::Utf8,
                }),
        );
        persist.flush().await;

        let db = persist.db().unwrap();
        let event = protocol_logical::Entity::find()
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.payload.as_deref(), Some("café 日本語".as_bytes()));
        assert!(event.detail.unwrap().contains("café 日本語"));
        persist.shutdown().await;
    }

    #[tokio::test]
    async fn migrations_apply_and_rollback() {
        let directory = tempfile::tempdir().unwrap();
        let url = crate::config::database_url_for_path(&directory.path().join("migrations.db"));
        let db = sea_orm::Database::connect(url).await.unwrap();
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
        let persist = Persist::open(PersistConfig {
            database_url: "sqlite::memory:".to_owned(),
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..PersistConfig::default()
        })
        .await
        .unwrap();
        persist.shutdown().await;
        persist.shutdown().await;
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
    async fn captures_a_real_telnet_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer).await;
            stream.write_all(b"hello\r\n").await.unwrap();
            let mut sink = Vec::new();
            let _ = stream.read_to_end(&mut sink).await;
        });

        let persist = Persist::open(PersistConfig {
            database_url: "sqlite::memory:".to_owned(),
            retention: RetentionConfig {
                prune_on_startup: false,
                ..RetentionConfig::default()
            },
            ..PersistConfig::default()
        })
        .await
        .unwrap();
        let mut connection = TelnetConnection::new();
        connection.set_protocol_sink(Some(Arc::new(persist.clone())));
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
        persist.flush().await;

        assert!(saw_line);
        let db = persist.db().unwrap();
        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].end_reason.as_deref(), Some("normal"));
        let events = protocol_logical::Entity::find().all(&db).await.unwrap();
        assert!(events.iter().any(|event| event.kind == "application_data"
            && event.payload.as_deref() == Some(b"hello\r\n")));
        assert!(events.iter().any(|event| event.kind == "telnet_send"));
        persist.shutdown().await;
    }
}
