//! Desktop notifications for snoozes whose deadline has passed.
//!
//! The node keeps the deadline attribute. This module only remembers which
//! (Content ID, deadline) pairs this device has already announced, so a
//! restart or a repeated refresh does not notify twice.

use mote_core::Capture;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const FILE: &str = "hud-notified.json";
const VERSION: u8 = 1;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Notified {
    version: u8,
    entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    id: String,
    until: i64,
}

#[derive(Debug, PartialEq, Eq)]
struct Due {
    id: String,
    until: i64,
    preview: String,
}

fn path() -> Option<PathBuf> {
    let mut path = mote::state_dir().ok()?;
    std::fs::create_dir_all(&path).ok()?;
    path.push(FILE);
    Some(path)
}

impl Notified {
    fn load() -> Self {
        let Some(path) = path() else {
            return Self::default();
        };
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice::<Self>(&bytes)
            .ok()
            .filter(|state| state.version == VERSION)
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = path() else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec(self) else {
            return;
        };
        // A unique, private temporary plus rename, so a crash cannot leave half
        // a file and two writers cannot share a temporary name.
        let _ = crate::persistence::write_private_file(&path, &bytes);
    }
}

/// Announce every due snooze once. Called from the session worker after each
/// refresh, so the Inbox return does not depend on a notification arriving.
pub fn notify_due(captures: &[Capture], now: i64) {
    let mut state = Notified::load();
    state.version = VERSION;
    let before = state.entries.clone();
    prune(captures, &mut state.entries);
    let due = due(captures, now, &state.entries);
    for item in due {
        if notify(&item) {
            state.entries.push(Entry {
                id: item.id,
                until: item.until,
            });
        }
    }
    if state.entries != before {
        state.save();
    }
}

/// Keep the announcement record while the capture still carries that deadline;
/// clearing, changing, or archiving the snooze lets a later one notify again.
/// A capture absent from the list is not evidence that its snooze was cleared:
/// the first render and an offline refresh have no captures at all, and pruning
/// those entries would announce the same deadline again after reconnect.
fn prune(captures: &[Capture], entries: &mut Vec<Entry>) {
    entries.retain(
        |entry| match captures.iter().find(|capture| capture.id == entry.id) {
            Some(capture) => !capture.archived && capture.snoozed_until_micros == Some(entry.until),
            None => true,
        },
    );
}

fn due(captures: &[Capture], now: i64, entries: &[Entry]) -> Vec<Due> {
    captures
        .iter()
        .filter_map(|capture| {
            let until = capture.snoozed_until_micros?;
            if capture.archived || until > now {
                return None;
            }
            if entries
                .iter()
                .any(|entry| entry.id == capture.id && entry.until == until)
            {
                return None;
            }
            Some(Due {
                id: capture.id.clone(),
                until,
                preview: capture.preview(60),
            })
        })
        .collect()
}

/// `--wait` keeps this thread alive while the notification is visible; the
/// action name printed by `notify-send` is what opens the capture. The entry is
/// recorded only when the process starts, so a missing notifier retries later.
fn notify(item: &Due) -> bool {
    let exe = std::env::current_exe().ok();
    let id = item.id.clone();
    let preview = item.preview.clone();
    let child = match Command::new("notify-send")
        .args([
            "--app-name=Mote",
            "--urgency=normal",
            "--action=default=開く",
            "--wait",
            "Mote",
            &preview,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!(
                capture = crate::photos::safe_id(&id),
                %error,
                "cannot start notify-send"
            );
            return false;
        }
    };
    std::thread::spawn(move || {
        let Ok(output) = child.wait_with_output() else {
            return;
        };
        if String::from_utf8_lossy(&output.stdout).trim() == "default"
            && let Some(exe) = exe
            && let Err(error) = Command::new(exe).arg("open").arg(&id).status()
        {
            tracing::warn!(
                capture = crate::photos::safe_id(&id),
                %error,
                "cannot open the capture from the notification"
            );
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capture(marker: u8, until: Option<i64>, archived: bool) -> Capture {
        let mut attributes = vec![json!({
            "namespace": "capture",
            "key": "created_at_micros",
            "value": 100i64,
        })];
        if let Some(until) = until {
            attributes.push(json!({
                "namespace": "capture",
                "key": "snoozed_until_micros",
                "value": until,
            }));
        }
        if archived {
            attributes.push(json!({"namespace": "capture", "key": "archived", "value": true}));
        }
        Capture::from_view(&json!({
            "content": {
                "id": format!("{marker:02x}{:062x}", 0),
                "body": "snoozed capture",
                "kinds": ["capture"],
                "attributes": attributes,
            },
            "conflicts": [],
            "deletion_conflict": false,
        }))
        .unwrap()
    }

    #[test]
    fn future_and_archived_snoozes_do_not_notify() {
        let captures = [
            capture(0x11, Some(200), false),
            capture(0x22, Some(100), true),
        ];
        assert!(due(&captures, 150, &[]).is_empty());
    }

    #[test]
    fn a_due_snooze_notifies_once_per_deadline() {
        let captures = [capture(0x11, Some(100), false)];
        let due_now = due(&captures, 150, &[]);
        assert_eq!(due_now.len(), 1);
        assert_eq!(due_now[0].id, captures[0].id);
        assert_eq!(due_now[0].until, 100);

        let announced = [Entry {
            id: captures[0].id.clone(),
            until: 100,
        }];
        assert!(due(&captures, 150, &announced).is_empty());

        let changed = [capture(0x11, Some(200), false)];
        assert!(due(&changed, 150, &announced).is_empty());
        assert_eq!(due(&changed, 250, &announced).len(), 1);
    }

    #[test]
    fn announcing_prunes_only_entries_that_stopped_matching() {
        let returned = [capture(0x11, Some(100), false)];
        let announced = [Entry {
            id: returned[0].id.clone(),
            until: 100,
        }];
        let mut entries = announced.to_vec();
        prune(&returned, &mut entries);
        assert_eq!(entries.len(), 1);

        let cleared = [capture(0x11, None, false)];
        let mut entries = announced.to_vec();
        prune(&cleared, &mut entries);
        assert!(entries.is_empty());

        let archived = [capture(0x11, Some(100), true)];
        let mut entries = announced.to_vec();
        prune(&archived, &mut entries);
        assert!(entries.is_empty());
    }

    #[test]
    fn an_empty_or_partial_list_keeps_announcements() {
        let announced = [Entry {
            id: capture(0x11, Some(100), false).id,
            until: 100,
        }];
        let mut entries = announced.to_vec();
        prune(&[], &mut entries);
        assert_eq!(entries, announced);

        let unrelated = [capture(0x22, Some(100), false)];
        prune(&unrelated, &mut entries);
        assert_eq!(entries, announced);
    }
}
