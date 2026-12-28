use crate::fetch::listing;
use crate::provider::{
    count_folders, folder_id, folder_record, push_folder_once, set_folder_counts,
    MailActionOutcome, Pulse,
};
use crate::{active, Entry, Mailbox};
use anyhow::{bail, ensure, Context, Result};
use io_msgraph::v1::{
    client::{MsgraphClientStd, MsgraphClientStdError},
    rest::users::{
        mail_folders::MsgraphMailFolder,
        messages::{
            delta::MsgraphMessagesDeltaParams, list::MsgraphMessagesListParams, MsgraphFlagStatus,
            MsgraphFollowupFlag, MsgraphMessage,
        },
    },
};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

const WELL_KNOWN: [(&str, &str); 7] = [
    ("inbox", "inbox"),
    ("sentitems", "sent"),
    ("drafts", "drafts"),
    ("deleteditems", "trash"),
    ("junkemail", "spam"),
    ("archive", "archive"),
    ("outbox", "outbox"),
];
const SELECT: &str = "id,conversationId,isRead,parentFolderId,receivedDateTime,flag";

/// Incremental sync position, persisted with the mail index.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct GraphState {
    /// Folder id -> delta link of the last completed round.
    #[serde(default)]
    pub links: HashMap<String, String>,
    /// Sync window the links were created with (their filter is baked in).
    #[serde(default)]
    pub months: u64,
    /// Folder id -> role, from the well-known folder names.
    #[serde(skip)]
    pub roles: HashMap<String, String>,
}

pub fn status(error: &MsgraphClientStdError) -> Option<u16> {
    match error {
        MsgraphClientStdError::Send(error) => error.status(),
        _ => None,
    }
}

fn error_status(error: &anyhow::Error) -> Option<u16> {
    error.downcast_ref().and_then(status)
}

fn folder_defs(g: &mut MsgraphClientStd, pulse: &mut Pulse) -> Result<Vec<MsgraphMailFolder>> {
    let mut queue: VecDeque<MsgraphMailFolder> = VecDeque::new();
    let mut page = listing(pulse, || g.mail_folders_list(&Default::default()))?.response;
    loop {
        queue.extend(page.value);
        let Some(link) = page.next_link else { break };
        page = listing(pulse, || g.page_get(&link, None))?.response;
    }
    let mut defs: Vec<MsgraphMailFolder> = Vec::new();
    while let Some(folder) = queue.pop_front() {
        ensure!(active(), "Disconnected");
        if folder.child_folder_count.unwrap_or(0) > 0 {
            let mut children = listing(pulse, || {
                g.mail_child_folders_list(&folder.id, &Default::default())
            })?
            .response;
            loop {
                queue.extend(children.value);
                let Some(link) = children.next_link else { break };
                children = listing(pulse, || g.page_get(&link, None))?.response;
            }
        }
        if folder.is_hidden == Some(true) {
            continue;
        }
        defs.push(folder);
    }
    Ok(defs)
}

/// Display names are localised, so roles come from Graph's well-known folder names.
fn well_known_roles(
    g: &mut MsgraphClientStd,
    pulse: &mut Pulse,
) -> Result<HashMap<String, String>> {
    let mut roles = HashMap::new();
    for (name, role) in WELL_KNOWN {
        match listing(pulse, || g.mail_folder_get(name)) {
            Ok(out) => {
                roles.insert(out.response.id, role.to_string());
            }
            // Not every mailbox has every well-known folder.
            Err(error) if error_status(&error) == Some(404) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(roles)
}

fn folder_catalog(defs: &[MsgraphMailFolder], roles: &HashMap<String, String>) -> Vec<Value> {
    let mut folders: Vec<Value> = defs
        .iter()
        .map(|f| {
            folder_record(
                &f.id,
                &f.display_name,
                roles.get(&f.id).map(String::as_str).unwrap_or("folder"),
                f.parent_folder_id.as_deref(),
                true,
                f.unread_item_count,
                f.total_item_count,
            )
        })
        .collect();
    push_folder_once(
        &mut folders,
        folder_record("__all__", "All mail", "all", None, true, None, None),
    );
    push_folder_once(
        &mut folders,
        folder_record("__starred__", "Starred", "starred", None, true, None, None),
    );
    if folder_id(&folders, "archive").is_none() {
        push_folder_once(
            &mut folders,
            folder_record("__archive__", "Archive", "archive", None, true, None, None),
        );
    }
    folders
}

fn finalize(entries: &mut [Entry], folders: &mut [Value], roles: &HashMap<String, String>) {
    let has_archive = roles.values().any(|role| role == "archive");
    for entry in &mut *entries {
        if !entry.folders.iter().any(|f| f == "__all__") {
            entry.folders.push("__all__".to_string());
        }
        let own: Vec<&str> = entry
            .folders
            .iter()
            .filter_map(|id| roles.get(id).map(String::as_str))
            .collect();
        if own.iter().any(|role| matches!(*role, "spam" | "trash")) {
            entry.folders.retain(|f| f != "__all__" && f != "__archive__");
            continue;
        }
        let filed = own
            .iter()
            .any(|role| matches!(*role, "inbox" | "sent" | "drafts" | "outbox"));
        if !has_archive && !filed && !entry.folders.iter().any(|f| f == "__archive__") {
            entry.folders.push("__archive__".to_string());
        }
    }
    let counts = count_folders(entries);
    for id in ["__all__", "__archive__", "__starred__"] {
        let (total, unread) = counts.get(id).copied().unwrap_or_default();
        set_folder_counts(folders, id, unread, total);
    }
}

fn starred(flag: &MsgraphFollowupFlag) -> bool {
    matches!(flag.flag_status, Some(MsgraphFlagStatus::Flagged))
}

/// Apply one delta row of `folder`. Rows may carry only the changed properties.
fn merge(entries: &mut HashMap<String, Entry>, folder: &str, msg: MsgraphMessage) {
    let old = entries.remove(&msg.id);
    let was_starred = old
        .as_ref()
        .is_some_and(|e| e.folders.iter().any(|f| f == "__starred__"));
    let mut folders = vec![folder.to_string()];
    if msg.flag.as_ref().map(starred).unwrap_or(was_starred) {
        folders.push("__starred__".to_string());
    }
    let old = old.unwrap_or_default();
    let at = msg
        .received_date_time
        .as_deref()
        .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
        .and_then(|d| u32::try_from(d.timestamp()).ok())
        .unwrap_or(old.at);
    entries.insert(
        msg.id.clone(),
        Entry {
            key: msg.id,
            thread: msg.conversation_id.or(old.thread),
            folders,
            read: msg.is_read.unwrap_or(old.read),
            at,
            ..Default::default()
        },
    );
}

/// Graph stops a filtered delta round at this many messages.
const FILTER_CAP: usize = 5000;

/// One delta round of a folder. `Ok(false)` means the stored link is no longer valid.
/// `window_start` bounds what a round without a link proves about filtered-out mail.
fn delta_folder(
    g: &mut MsgraphClientStd,
    folder: &str,
    filter: Option<&str>,
    window_start: Option<u32>,
    state: &mut GraphState,
    entries: &mut HashMap<String, Entry>,
    pulse: &mut Pulse,
) -> Result<bool> {
    let mut oldest = u32::MAX;
    let mut link = state.links.get(folder).cloned();
    let initial = link.is_none();
    let mut listed = HashSet::new();
    loop {
        ensure!(active(), "Disconnected");
        let result = listing(pulse, || match link.as_deref() {
            Some(link) => g.messages_delta_from_link_with_page_size(link, Some(250)),
            None => g.messages_delta_with_params(
                Some(folder),
                &MsgraphMessagesDeltaParams {
                    select: Some(SELECT),
                    filter,
                    expand: None,
                    max_page_size: Some(250),
                },
            ),
        });
        let page = match result {
            Ok(out) => out.response,
            Err(error) if !initial && matches!(error_status(&error), Some(400 | 410)) => {
                return Ok(false)
            }
            Err(error) if error_status(&error) == Some(404) => return Ok(true),
            Err(error) => return Err(error),
        };
        for row in page.value {
            let id = row.message.id.clone();
            if id.is_empty() {
                continue;
            }
            if row.removed.is_some() {
                // A move shows up as a removal here and an addition elsewhere, in any order.
                if entries
                    .get(&id)
                    .is_some_and(|e| e.folders.first().map(String::as_str) == Some(folder))
                {
                    entries.remove(&id);
                }
                continue;
            }
            listed.insert(id.clone());
            merge(entries, folder, row.message);
            if let Some(at) = entries.get(&id).map(|e| e.at).filter(|at| *at > 0) {
                oldest = oldest.min(at);
            }
        }
        if let Some(next) = page.next_link {
            link = Some(next);
            continue;
        }
        let Some(delta) = page.delta_link else {
            return Ok(true);
        };
        // Only a complete, unfiltered listing proves that other mail is gone. A filtered
        // round still proves it for what lies inside the window and above the server's cap.
        let floor = if !initial {
            None
        } else if filter.is_none() {
            Some(0)
        } else {
            window_start.map(|since| {
                if listed.len() >= FILTER_CAP {
                    since.max(oldest)
                } else {
                    since
                }
            })
        };
        if let Some(floor) = floor {
            entries.retain(|id, e| {
                e.folders.first().map(String::as_str) != Some(folder)
                    || listed.contains(id)
                    || e.at < floor
            });
        }
        state.links.insert(folder.to_string(), delta);
        return Ok(true);
    }
}

pub fn sync(
    g: &mut MsgraphClientStd,
    since: Option<chrono::NaiveDate>,
    state: &mut GraphState,
    previous: &[Entry],
    pulse: &mut Pulse,
) -> Result<Mailbox> {
    let defs = folder_defs(g, pulse)?;
    if state.roles.is_empty() {
        state.roles = well_known_roles(g, pulse)?;
    }
    let mut folders = folder_catalog(&defs, &state.roles);
    let present: HashSet<&str> = defs.iter().map(|f| f.id.as_str()).collect();
    state.links.retain(|id, _| present.contains(id.as_str()));
    let mut entries: HashMap<String, Entry> = previous
        .iter()
        .filter(|e| {
            e.folders
                .first()
                .is_some_and(|f| present.contains(f.as_str()))
        })
        .map(|e| (e.key.clone(), e.clone()))
        .collect();
    let filter = since.map(|d| format!("receivedDateTime ge {d}T00:00:00Z"));
    // Mail of unknown date (`at` 0) is never proven gone by a filtered round.
    let window_start = since
        .and_then(|d| u32::try_from(d.and_time(chrono::NaiveTime::MIN).and_utc().timestamp()).ok())
        .map(|start| start.max(1));
    for folder in &defs {
        let (id, filter) = (folder.id.as_str(), filter.as_deref());
        if !delta_folder(g, id, filter, window_start, state, &mut entries, pulse)? {
            state.links.remove(id);
            delta_folder(g, id, filter, window_start, state, &mut entries, pulse)?;
        }
    }
    let mut entries: Vec<Entry> = entries.into_values().collect();
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    finalize(&mut entries, &mut folders, &state.roles);
    Ok(Mailbox { entries, folders })
}

pub fn search(g: &mut MsgraphClientStd, query: &str, limit: usize) -> Result<Vec<Entry>> {
    let search = format!("\"{}\"", query.replace('"', " "));
    let page = g
        .messages_list(
            None,
            &MsgraphMessagesListParams {
                top: Some(limit.clamp(1, 100) as u32),
                select: Some(SELECT),
                search: Some(&search),
                ..Default::default()
            },
        )?
        .response;
    let mut found = HashMap::new();
    for msg in page.value.into_iter().take(limit) {
        let folder = msg.parent_folder_id.clone().unwrap_or_default();
        if !msg.id.is_empty() && !folder.is_empty() {
            merge(&mut found, &folder, msg);
        }
    }
    let mut out: Vec<Entry> = found.into_values().collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    for entry in &mut out {
        entry.folders.push("__all__".to_string());
    }
    Ok(out)
}

fn move_to(g: &mut MsgraphClientStd, e: &Entry, dest: &str) -> Result<MailActionOutcome> {
    let moved = g.message_move(&e.key, dest)?.response;
    Ok(MailActionOutcome {
        key: (!moved.id.is_empty() && moved.id != e.key).then_some(moved.id),
        ..Default::default()
    })
}

pub fn action(
    g: &mut MsgraphClientStd,
    e: &Entry,
    action: &str,
    dest_id: Option<&str>,
    folders: &[Value],
) -> Result<MailActionOutcome> {
    let real = |role: &str, well_known: &str| {
        folder_id(folders, role)
            .filter(|id| !id.starts_with("__"))
            .unwrap_or_else(|| well_known.to_string())
    };
    match action {
        "archive" => move_to(g, e, &real("archive", "archive")),
        "trash" => move_to(g, e, &real("trash", "deleteditems")),
        "spam" => move_to(g, e, &real("spam", "junkemail")),
        "move" => {
            let dest = dest_id.context("Choose a destination folder")?;
            let dest = if dest == "__archive__" {
                real("archive", "archive")
            } else if dest.starts_with("__") {
                bail!("Choose a real mail folder");
            } else {
                dest.to_string()
            };
            move_to(g, e, &dest)
        }
        "delete" => {
            if g.message_permanent_delete(&e.key).is_err() {
                g.message_delete(&e.key)?;
            }
            Ok(MailActionOutcome {
                removed: true,
                ..Default::default()
            })
        }
        "read" | "unread" => {
            g.message_update(
                &e.key,
                &MsgraphMessage {
                    is_read: Some(action == "read"),
                    ..Default::default()
                },
            )?;
            Ok(MailActionOutcome::default())
        }
        "star" | "unstar" => {
            g.message_update(
                &e.key,
                &MsgraphMessage {
                    flag: Some(MsgraphFollowupFlag {
                        flag_status: Some(if action == "star" {
                            MsgraphFlagStatus::Flagged
                        } else {
                            MsgraphFlagStatus::NotFlagged
                        }),
                    }),
                    ..Default::default()
                },
            )?;
            Ok(MailActionOutcome::default())
        }
        "add_label" | "remove_label" => bail!("Microsoft Graph mail uses folders instead of labels"),
        _ => bail!("Unknown mail action"),
    }
}
