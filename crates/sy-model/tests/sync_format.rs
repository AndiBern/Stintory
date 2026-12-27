// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Guards [`SYNC_VERSION`]: the data the desktop app and the server exchange
//! must not change without a new sync version.
//!
//! The examples below have every field set and are compared with the JSON of
//! the current sync version, `sync_format/v<SYNC_VERSION>.json`. A committed
//! file is never edited: a change needs the next version and its new file
//! (the test writes it).

use std::path::Path;

use serde_json::{Value, json};
use sy_model::api::{
    ConditionsView, LapConditions, LapSummary, OriginView, ReferenceLap, SessionDetail,
    SessionSummary, TyreCompound, TyreNames, WheelFlags, Wheels,
};
use sy_model::remote::{
    BlobHashes, CurrentDevice, DeviceInfo, ForeignLap, ForeignLapCheck, ForeignLapCheckResult, Me,
    MissingBlobs, NewDevice, SYNC_VERSION, SharedSession, SharedSessionDetail,
    SharedSessionDownload, SharedTrack, SyncChanges, SyncPush, SyncPushResult, TokenRequest,
    TokenScope, UserRef,
};
use sy_model::session::Conditions;
use sy_model::{
    BlobHash, GameId, Lap, LapFlags, LapId, Origin, Session, SessionId, SessionType, telemetry,
};
use time::OffsetDateTime;
use uuid::Uuid;

const TIME: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

fn origins() -> Vec<Origin> {
    // a new variant has to be added to the list, too
    match Origin::Own {
        Origin::Own | Origin::Imported { .. } | Origin::Synced { .. } => {}
    }
    vec![
        Origin::Own,
        Origin::Imported {
            driver_name: Some("driver".into()),
        },
        Origin::Synced {
            server: "https://laps.example.com".into(),
            owner: "owner".into(),
        },
    ]
}

fn session_types() -> Vec<SessionType> {
    // a new variant has to be added to the list, too
    match SessionType::Other {
        SessionType::Practice
        | SessionType::Qualifying
        | SessionType::Race
        | SessionType::TimeTrial
        | SessionType::Other => {}
    }
    vec![
        SessionType::Practice,
        SessionType::Qualifying,
        SessionType::Race,
        SessionType::TimeTrial,
        SessionType::Other,
    ]
}

fn token_scopes() -> Vec<TokenScope> {
    // a new variant has to be added to the list, too
    match TokenScope::Sync {
        TokenScope::Sync | TokenScope::Read => {}
    }
    vec![TokenScope::Sync, TokenScope::Read]
}

fn session() -> Session {
    Session {
        id: SessionId::derived("session"),
        game: GameId::Iracing,
        game_version: Some("game version".into()),
        track_key: "track key".into(),
        track_name: "track name".into(),
        car_key: "car key".into(),
        car_name: "car name".into(),
        session_type: SessionType::Practice,
        started_at: TIME,
        ended_at: Some(TIME),
        conditions: Conditions {
            air_temp_c: Some(1.0),
            track_temp_c: Some(2.0),
            weather: Some("weather".into()),
        },
        setup: Some(json!({})),
        session_info: Some(json!({})),
        origin: Origin::Own,
    }
}

fn lap() -> Lap {
    Lap {
        id: LapId::derived("lap"),
        session_id: SessionId::derived("session"),
        number: 1,
        lap_time_ms: Some(2),
        sector_times_ms: vec![3],
        valid: true,
        invalid_reason: Some("reason".into()),
        flags: LapFlags {
            out_lap: true,
            in_lap: true,
            incomplete: true,
            flashback: true,
        },
        blob_hash: BlobHash::of(b"telemetry"),
        sample_rate_hz: 4.0,
        sample_count: 5,
        start_time_s: Some(6.0),
        setup: Some(json!({})),
    }
}

fn user() -> UserRef {
    UserRef {
        id: Uuid::nil(),
        username: "username".into(),
        display_name: "display name".into(),
    }
}

fn me() -> Me {
    Me {
        id: Uuid::nil(),
        username: "username".into(),
        display_name: "display name".into(),
        is_admin: true,
        totp_enabled: true,
        has_passkey: true,
        must_change_password: true,
        two_factor_required: true,
    }
}

fn device() -> DeviceInfo {
    DeviceInfo {
        id: Uuid::nil(),
        scope: TokenScope::Sync,
        name: "device".into(),
        created_at: TIME,
        last_used_at: Some(TIME),
        last_ip: Some("127.0.0.1".into()),
    }
}

fn summary() -> SessionSummary {
    SessionSummary {
        id: SessionId::derived("session"),
        game: GameId::Iracing,
        track_key: "track key".into(),
        track_name: "track name".into(),
        car_key: "car key".into(),
        car_name: "car name".into(),
        session_type: SessionType::Practice,
        started_at: TIME,
        lap_count: 1,
        best_lap_ms: Some(2),
        origin: OriginView::Own,
        shared: true,
    }
}

fn wheels() -> Wheels {
    Wheels {
        fl: 1.0,
        fr: 2.0,
        rl: 3.0,
        rr: 4.0,
    }
}

fn detail() -> SessionDetail {
    SessionDetail {
        summary: summary(),
        ended_at: Some(TIME),
        game_version: Some("game version".into()),
        conditions: ConditionsView {
            air_temp_c: Some(1.0),
            track_temp_c: Some(2.0),
            weather: Some("weather".into()),
        },
        laps: vec![LapSummary {
            id: LapId::derived("lap"),
            number: 1,
            lap_time_ms: Some(2),
            sector_times_ms: vec![3],
            valid: true,
            invalid_reason: Some("reason".into()),
            out_lap: true,
            in_lap: true,
            incomplete: true,
            flashback: true,
            conditions: Some(LapConditions {
                air_temp_c: Some(1.0),
                track_temp_c: Some(2.0),
                humidity: Some(0.5),
                weather: Some("weather".into()),
                fuel_start: Some(3.0),
                fuel_used: Some(4.0),
                fuel_unit: Some("l".into()),
                tyre_temp_c: Some(wheels()),
                tyre_wear: Some(wheels()),
                tyre_flat: Some(WheelFlags {
                    fl: true,
                    fr: true,
                    rl: true,
                    rr: true,
                }),
                tyre_compound: Some(TyreCompound {
                    fl: "fl".into(),
                    fr: "fr".into(),
                    rl: "rl".into(),
                    rr: "rr".into(),
                    detail: Some("detail".into()),
                    age_laps: Some(1),
                    before: Some(TyreNames {
                        fl: "fl".into(),
                        fr: "fr".into(),
                        rl: "rl".into(),
                        rr: "rr".into(),
                    }),
                }),
            }),
        }],
    }
}

/// Everything that is exchanged, by request or answer.
fn exchanged() -> Value {
    let origin_views: Vec<OriginView> = origins().into_iter().map(Into::into).collect();
    json!({
        "syncVersion": SYNC_VERSION,
        "telemetryFormat": telemetry::FORMAT_VERSION,
        "games": GameId::ALL,
        "sessionTypes": session_types(),
        "origins": origins(),
        "originViews": origin_views,
        "tokenScopes": token_scopes(),
        "tokenRequest": TokenRequest {
            code: "code".into(),
            code_verifier: "verifier".into(),
        },
        "newDevice": NewDevice {
            token: "token".into(),
            device: device(),
            user: me(),
        },
        "currentDevice": CurrentDevice {
            device: Some(device()),
            user: me(),
        },
        "blobHashes": BlobHashes {
            hashes: vec!["hash".into()],
        },
        "missingBlobs": MissingBlobs {
            missing: vec!["hash".into()],
        },
        "push": SyncPush {
            sessions: vec![session()],
            laps: vec![lap()],
            deleted_sessions: vec![SessionId::derived("deleted")],
        },
        "pushResult": SyncPushResult {
            sessions: 1,
            laps: 2,
            deleted_sessions: 3,
        },
        "changes": SyncChanges {
            sessions: vec![session()],
            laps: vec![lap()],
            deleted_sessions: vec![SessionId::derived("deleted")],
            cursor: 1,
            more: true,
        },
        "sharedSession": SharedSession {
            summary: summary(),
            owner: user(),
        },
        "sharedSessionDetail": SharedSessionDetail {
            detail: detail(),
            owner: user(),
        },
        "sharedSessionDownload": SharedSessionDownload {
            owner: user(),
            session: session(),
            laps: vec![lap()],
        },
        "foreignLapCheck": ForeignLapCheck {
            laps: vec![ForeignLap {
                id: LapId::derived("lap"),
                owner: "owner".into(),
            }],
        },
        "foreignLapCheckResult": ForeignLapCheckResult {
            lost: vec![LapId::derived("lap")],
            setup_lost: vec![LapId::derived("lap")],
        },
        "sharedTrack": SharedTrack {
            game: GameId::Iracing,
            track_key: "track key".into(),
            track_name: "track name".into(),
            car_key: "car key".into(),
            car_name: "car name".into(),
            laps: 1,
            drivers: 2,
            best_lap_ms: Some(3),
            best_driver: Some(user()),
            own_best_lap_ms: Some(4),
            latest_at: TIME,
        },
        "referenceLap": ReferenceLap {
            lap_id: LapId::derived("lap"),
            session_id: SessionId::derived("session"),
            number: 1,
            lap_time_ms: 2,
            sector_times_ms: vec![3],
            game: GameId::Iracing,
            track_key: "track key".into(),
            track_name: "track name".into(),
            car_key: "car key".into(),
            car_name: "car name".into(),
            session_type: SessionType::Practice,
            session_started_at: TIME,
            origin: OriginView::Own,
            owner: Some(user()),
            remote: true,
        },
    })
}

#[test]
fn exchanged_data_only_changes_with_the_sync_version() {
    let name = format!("tests/sync_format/v{SYNC_VERSION}.json");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(&name);
    let now = exchanged();
    let Ok(file) = std::fs::read_to_string(&path) else {
        let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        panic!("{name} was missing and has been written: commit it and delete older versions");
    };
    let committed: Value = serde_json::from_str(&file).unwrap();
    for (key, value) in now.as_object().unwrap() {
        assert_eq!(
            Some(value),
            committed.get(key),
            "`{key}` changed: the app and the server can't sync across this change. \
             Increase SYNC_VERSION in crates/sy-model/src/remote.rs and run this test \
             again (if the increase is part of the same change already, delete {name} first)"
        );
    }
    assert_eq!(now, committed, "{name} has entries that are gone");
}
