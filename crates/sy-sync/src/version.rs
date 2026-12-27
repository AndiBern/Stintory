// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The app and the server only sync when both have the same
//! [`SYNC_VERSION`]: the data they exchange has no compatibility guarantees
//! between sync versions. Their release versions may differ; they only tell
//! the user what is installed.

use std::cmp::Ordering;

use sy_model::api::{AppInfo, UpdateNeeded};
use sy_model::remote::SYNC_VERSION;

use crate::SyncError;

/// Release version of this client (the whole workspace shares one version).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Ok if the server has the same sync version as this client.
pub fn check_version(server: &AppInfo) -> Result<(), SyncError> {
    match update_needed(SYNC_VERSION, server.sync_version) {
        None => Ok(()),
        Some(update) => Err(SyncError::VersionMismatch {
            app: VERSION.to_owned(),
            server: server.version.clone(),
            update,
        }),
    }
}

/// Which side has the older sync version (and has to be updated), if they
/// differ.
fn update_needed(app: u32, server: u32) -> Option<UpdateNeeded> {
    match app.cmp(&server) {
        Ordering::Less => Some(UpdateNeeded::App),
        Ordering::Greater => Some(UpdateNeeded::Server),
        Ordering::Equal => None,
    }
}

/// What the user has to do, for the UI. `app` and `server` are the release
/// versions.
pub fn mismatch_message(app: &str, server: &str, update: UpdateNeeded) -> String {
    let what = match update {
        UpdateNeeded::App => "Update the app to sync.",
        UpdateNeeded::Server => "Update the server to sync.",
    };
    format!("This app ({app}) and the server ({server}) can't sync with each other. {what}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(version: &str, sync_version: u32) -> AppInfo {
        AppInfo {
            name: "Stintory".into(),
            version: version.into(),
            sync_version,
            backend: sy_model::api::BackendKind::Server,
        }
    }

    fn update(server: &AppInfo) -> Option<UpdateNeeded> {
        match check_version(server) {
            Ok(()) => None,
            Err(SyncError::VersionMismatch { update, .. }) => Some(update),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn the_older_side_needs_the_update() {
        assert_eq!(
            update(&server(VERSION, SYNC_VERSION + 1)),
            Some(UpdateNeeded::App)
        );
        assert_eq!(
            update(&server(VERSION, SYNC_VERSION - 1)),
            Some(UpdateNeeded::Server)
        );
    }

    #[test]
    fn release_versions_may_differ() {
        assert_eq!(update(&server("2099.1.1", SYNC_VERSION)), None);
        assert_eq!(update(&server("0.0.0", SYNC_VERSION)), None);
    }

    #[test]
    fn servers_without_a_sync_version_need_the_update() {
        let old = r#"{"name":"Stintory","version":"0.7.0","backend":"server"}"#;
        let old: AppInfo = serde_json::from_str(old).unwrap();
        assert_eq!(update(&old), Some(UpdateNeeded::Server));
    }
}
