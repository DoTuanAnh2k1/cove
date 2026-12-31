//! Rule tests for the chat state (R1-R8), against a temporary database.

use super::chat::{
    compare_conversations, compute_wa_title, ConversationEvent, IngestKind, SendReconcile,
    TitleInputs,
};
use super::*;
use chrono::Duration;
use serde_json::{json, Map, Value};

const WA_PHONE: &str = "15550001111@s.whatsapp.net";
const WA_LID: &str = "9988776655@lid";
const WA_GROUP: &str = "120363000000@g.us";

struct Fx {
    _dir: tempfile::TempDir,
    db: Database,
    account: String,
    t0: DateTime<Utc>,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let account = db.create_account("whatsapp", "WA").unwrap().id;
    Fx {
        _dir: dir,
        db,
        account,
        t0: Utc::now(),
    }
}

/// Seconds after the inbox baseline (so messages count as unread-eligible).
fn at(fx: &Fx, secs: i64) -> DateTime<Utc> {
    fx.t0 + Duration::seconds(secs)
}

/// The newest `limit` stored messages of a chat, oldest first.
fn newest(db: &Database, conversation_id: &str, limit: i64) -> Result<Vec<Message>, DbError> {
    Ok(db
        .message_page(conversation_id, &MessageAnchor::Newest, limit)?
        .messages)
}

fn names(v: Value) -> Option<Map<String, Value>> {
    Some(v.as_object().unwrap().clone())
}

fn conv_ev(remote: &str, nm: Option<Value>) -> ConversationEvent {
    ConversationEvent {
        remote_id: remote.into(),
        names: nm.and_then(names),
        conversation_type: Some(jid_type(remote)),
        ..Default::default()
    }
}

fn jid_type(remote: &str) -> ConversationType {
    super::chat::jid_conversation_type(remote)
}

fn msg(id: &str, body: &str, ts: DateTime<Utc>, from_me: bool) -> Message {
    Message {
        id: Uuid::new_v4().to_string(),
        conversation_id: String::new(),
        remote_id: Some(id.into()),
        sender_id: None,
        sender_name: Some("Someone".into()),
        direction: if from_me {
            MessageDirection::Outbound
        } else {
            MessageDirection::Inbound
        },
        body: body.into(),
        timestamp: ts,
        status: if from_me {
            MessageStatus::Sent
        } else {
            MessageStatus::Delivered
        },
        metadata: json!({ "id": id, "text": body }),
        starred: false,
        pinned: false,
        reactions: Vec::new(),
        reply: None,
    }
}

fn ingest(
    fx: &Fx,
    remote: &str,
    alts: &[&str],
    history: bool,
    m: Message,
) -> super::chat::IngestOutcome {
    let alts: Vec<String> = alts.iter().map(|s| s.to_string()).collect();
    let preview = message_preview(&m.body, &m.metadata);
    fx.db
        .ingest_message(&fx.account, remote, &alts, history, m, &preview, "Sender")
        .unwrap()
}

fn conv(fx: &Fx, remote: &str) -> Conversation {
    fx.db
        .get_conversation_by_remote(&fx.account, remote)
        .unwrap()
        .unwrap()
}

fn summary(c: &Conversation) -> (String, Option<i64>, Option<String>, i64) {
    (
        c.title.clone(),
        c.last_message_at.map(|t| t.timestamp_millis()),
        c.last_message_preview.clone(),
        c.unread_count,
    )
}

fn permutations<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut out = Vec::new();
    for i in 0..items.len() {
        let mut rest = items.to_vec();
        let head = rest.remove(i);
        for mut p in permutations(&rest) {
            p.insert(0, head.clone());
            out.push(p);
        }
    }
    out
}

#[derive(Clone)]
enum Fact {
    Conv(ConversationEvent),
    Msg {
        id: &'static str,
        body: &'static str,
        secs: i64,
        from_me: bool,
        history: bool,
    },
}

fn apply(fx: &Fx, remote: &str, f: &Fact) {
    match f {
        Fact::Conv(ev) => {
            fx.db.apply_conversation_event(&fx.account, ev).unwrap();
        }
        Fact::Msg {
            id,
            body,
            secs,
            from_me,
            history,
        } => {
            ingest(
                fx,
                remote,
                &[],
                *history,
                msg(id, body, at(fx, *secs), *from_me),
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------

#[test]
fn same_facts_in_any_order_give_same_state() {
    // Absolute times are fixed relative to one t0 shared by every run. It lies ahead of every
    // run's inbox baseline (set when its database is created), however long the runs take.
    let t0 = Utc::now() + Duration::hours(1);
    let ts = |s: i64| t0 + Duration::seconds(s);
    let ev_a = ConversationEvent {
        last_message_at: Some(ts(30)),
        preview: Some("third".into()),
        ..conv_ev(WA_PHONE, Some(json!({ "push": "Pat" })))
    };
    let ev_b = ConversationEvent {
        last_message_at: Some(ts(10)),
        preview: Some("first".into()),
        ..conv_ev(WA_PHONE, Some(json!({ "contact": "Pat Contact" })))
    };
    let facts = vec![
        Fact::Conv(ev_a),
        Fact::Conv(ev_b),
        Fact::Msg {
            id: "m1",
            body: "first",
            secs: 10,
            from_me: false,
            history: true,
        },
        Fact::Msg {
            id: "m3",
            body: "third",
            secs: 30,
            from_me: false,
            history: false,
        },
        Fact::Msg {
            id: "m2",
            body: "second",
            secs: 20,
            from_me: false,
            history: false,
        },
    ];
    let mut baseline_state = None;
    for order in permutations(&facts) {
        let mut f = fx();
        f.t0 = t0; // message times are relative to the same instant in every run
        for fact in &order {
            apply(&f, WA_PHONE, fact);
        }
        let got = summary(&conv(&f, WA_PHONE));
        match &baseline_state {
            None => baseline_state = Some(got),
            Some(want) => assert_eq!(&got, want),
        }
    }
    let (title, last, preview, unread) = baseline_state.unwrap();
    assert_eq!(title, "Pat Contact");
    assert_eq!(last, Some(ts(30).timestamp_millis()));
    assert_eq!(preview.as_deref(), Some("third"));
    assert_eq!(unread, 3);
}

#[test]
fn chat_time_never_moves_backwards() {
    let f = fx();
    let mut ev = conv_ev(WA_PHONE, Some(json!({})));
    ev.last_message_at = Some(at(&f, 50));
    ev.preview = Some("newest".into());
    f.db.apply_conversation_event(&f.account, &ev).unwrap();

    let mut older = conv_ev(WA_PHONE, Some(json!({})));
    older.last_message_at = Some(at(&f, 5));
    older.preview = Some("old".into());
    let out = f.db.apply_conversation_event(&f.account, &older).unwrap();
    assert!(!out.changed, "an older event changes nothing");

    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("old1", "older body", at(&f, 2), false),
    );
    let c = conv(&f, WA_PHONE);
    assert_eq!(
        c.last_message_at.unwrap().timestamp_millis(),
        at(&f, 50).timestamp_millis()
    );
    assert_eq!(c.last_message_preview.as_deref(), Some("newest"));
}

#[test]
fn unread_follows_the_read_marker_for_history_and_live_alike() {
    let f = fx();
    // Older than the inbox baseline: bulk history never counts.
    ingest(
        &f,
        WA_PHONE,
        &[],
        true,
        msg("h0", "ancient", f.t0 - Duration::days(1), false),
    );
    assert_eq!(conv(&f, WA_PHONE).unread_count, 0);

    ingest(
        &f,
        WA_PHONE,
        &[],
        true,
        msg("h1", "history", at(&f, 10), false),
    );
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("l1", "live", at(&f, 20), false),
    );
    assert_eq!(conv(&f, WA_PHONE).unread_count, 2);

    // An outbound message (even delivered as history) reads the chat up to its time.
    ingest(
        &f,
        WA_PHONE,
        &[],
        true,
        msg("o1", "reply", at(&f, 30), true),
    );
    assert_eq!(conv(&f, WA_PHONE).unread_count, 0);
    // A late inbound message older than the marker stays read; a newer one counts.
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("l2", "late but old", at(&f, 25), false),
    );
    assert_eq!(conv(&f, WA_PHONE).unread_count, 0);
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("l3", "new", at(&f, 40), false),
    );
    assert_eq!(conv(&f, WA_PHONE).unread_count, 1);

    // chat.read from another device clears it.
    let out =
        f.db.apply_chat_read(&f.account, WA_PHONE, &[], at(&f, 45))
            .unwrap();
    assert!(out.changed);
    assert_eq!(conv(&f, WA_PHONE).unread_count, 0);
    let again =
        f.db.apply_chat_read(&f.account, WA_PHONE, &[], at(&f, 45))
            .unwrap();
    assert!(!again.changed, "repeating the same read is a no-op");

    // Manual unread keeps at least one until the chat is read again.
    let id = conv(&f, WA_PHONE).id;
    f.db.mark_unread(&id).unwrap();
    assert_eq!(conv(&f, WA_PHONE).unread_count, 1);
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("l4", "another", at(&f, 60), false),
    );
    // Manual-unread is "at least one", not an extra: one real unread message gives 1.
    assert_eq!(conv(&f, WA_PHONE).unread_count, 1);
    f.db.mark_conversation_read(&id).unwrap();
    assert_eq!(conv(&f, WA_PHONE).unread_count, 0);
}

#[test]
fn titles_follow_the_precedence_rules() {
    let f = fx();
    let title = |remote: &str| conv(&f, remote).title;

    // Message-first creation never uses the sender's name.
    ingest(&f, WA_PHONE, &[], false, msg("a1", "hi", at(&f, 1), false));
    assert_eq!(title(WA_PHONE), "+15550001111");
    ingest(&f, WA_GROUP, &[], false, msg("g1", "hi", at(&f, 1), false));
    assert_eq!(title(WA_GROUP), "Group");

    f.db.apply_conversation_event(
        &f.account,
        &conv_ev(WA_PHONE, Some(json!({ "push": "Push" }))),
    )
    .unwrap();
    assert_eq!(title(WA_PHONE), "Push");
    f.db.apply_conversation_event(
        &f.account,
        &conv_ev(WA_PHONE, Some(json!({ "verified": "Verified Co" }))),
    )
    .unwrap();
    assert_eq!(title(WA_PHONE), "Verified Co");
    f.db.apply_conversation_event(
        &f.account,
        &conv_ev(WA_PHONE, Some(json!({ "contact": "Saved" }))),
    )
    .unwrap();
    assert_eq!(title(WA_PHONE), "Saved");
    // A later event without names (or with other keys) never erases what is known.
    f.db.apply_conversation_event(&f.account, &conv_ev(WA_PHONE, Some(json!({}))))
        .unwrap();
    assert_eq!(title(WA_PHONE), "Saved");
    // Messages never change the title of an existing chat.
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("a2", "again", at(&f, 2), false),
    );
    assert_eq!(title(WA_PHONE), "Saved");

    f.db.apply_conversation_event(
        &f.account,
        &conv_ev(WA_GROUP, Some(json!({ "subject": "Team" }))),
    )
    .unwrap();
    assert_eq!(title(WA_GROUP), "Team");

    // Address-book row in `contacts` wins over event names, via refresh too.
    f.db.upsert_contact(&f.account, WA_PHONE, "Book Name")
        .unwrap();
    f.db.refresh_titles(&f.account).unwrap();
    assert_eq!(title(WA_PHONE), "Book Name");

    // Self chat.
    let me = "15559998888@s.whatsapp.net";
    let mut ev = conv_ev(me, Some(json!({})));
    ev.is_self = true;
    f.db.apply_conversation_event(&f.account, &ev).unwrap();
    assert_eq!(title(me), "Message yourself");
    let mut ev = conv_ev(me, Some(json!({ "contact": "Me Myself" })));
    ev.is_self = true;
    f.db.apply_conversation_event(&f.account, &ev).unwrap();
    assert_eq!(title(me), "Me Myself (You)");
}

#[test]
fn title_function_cases() {
    let none = Map::new();
    let direct = ConversationType::Direct;
    let t = |names: &Map<String, Value>, stored: &str, contact: Option<&str>| {
        compute_wa_title(&TitleInputs {
            remote_id: WA_PHONE,
            conversation_type: &direct,
            is_self: false,
            names,
            contact_name: contact,
            stored_title: stored,
        })
    };
    assert_eq!(t(&none, "", None), "+15550001111");
    assert_eq!(t(&none, "+15550001111", None), "+15550001111");
    assert_eq!(t(&none, "Old Good Title", None), "Old Good Title");
    let n = names(json!({ "push": "P", "verified": "V", "contact": "C" })).unwrap();
    assert_eq!(t(&n, "x", Some("Book")), "Book");
    assert_eq!(t(&n, "x", None), "C");
}

#[test]
fn legacy_events_keep_todays_title_logic() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let acct = db.create_account("telegram", "TG").unwrap().id;
    let ev = |title: &str, history: bool| ConversationEvent {
        remote_id: "1234".into(),
        legacy_title: Some(title.into()),
        history,
        ..Default::default()
    };
    db.apply_conversation_event(&acct, &ev("Bob", false))
        .unwrap();
    db.apply_conversation_event(&acct, &ev("Robert", false))
        .unwrap();
    let c = db
        .get_conversation_by_remote(&acct, "1234")
        .unwrap()
        .unwrap();
    assert_eq!(c.title, "Bob", "a live event does not replace a good title");
    db.apply_conversation_event(&acct, &ev("Robert", true))
        .unwrap();
    let c = db
        .get_conversation_by_remote(&acct, "1234")
        .unwrap()
        .unwrap();
    assert_eq!(c.title, "Robert", "bulk sync may replace it");

    // Message-first creation for another connector falls back to the sender name.
    let m = msg("t1", "hello", Utc::now() + Duration::seconds(5), false);
    db.ingest_message(&acct, "777", &[], false, m, "hello", "Alice")
        .unwrap();
    let c = db
        .get_conversation_by_remote(&acct, "777")
        .unwrap()
        .unwrap();
    assert_eq!(c.title, "Alice");
    assert_eq!(c.unread_count, 1);
}

#[test]
fn admin_only_group_facts_merge_into_the_chat_and_never_erase() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let acct = db.create_account("whatsapp", "WA").unwrap().id;
    let group = "120363427536439238@g.us";
    let ev = |announce: Option<bool>, admin: Option<bool>| ConversationEvent {
        remote_id: group.into(),
        conversation_type: Some(ConversationType::Group),
        announce_only: announce,
        self_is_admin: admin,
        ..Default::default()
    };
    let facts = |db: &Database| {
        let md = db
            .get_conversation_by_remote(&acct, group)
            .unwrap()
            .unwrap()
            .metadata;
        (
            md.get("announce_only").and_then(Value::as_bool),
            md.get("self_is_admin").and_then(Value::as_bool),
        )
    };
    db.apply_conversation_event(&acct, &ev(Some(true), Some(false)))
        .unwrap();
    assert_eq!(facts(&db), (Some(true), Some(false)));

    // An event that says nothing about sending keeps both stored facts.
    let out = db
        .apply_conversation_event(&acct, &ev(None, None))
        .unwrap();
    assert!(
        out.conversation.is_none(),
        "an unchanged chat is not rewritten"
    );
    assert_eq!(facts(&db), (Some(true), Some(false)));

    // One fact at a time: an admin promotion, then the group opened to members.
    db.apply_conversation_event(&acct, &ev(None, Some(true)))
        .unwrap();
    assert_eq!(facts(&db), (Some(true), Some(true)));
    let out = db
        .apply_conversation_event(&acct, &ev(Some(false), None))
        .unwrap();
    assert!(out.changed);
    assert_eq!(facts(&db), (Some(false), Some(true)));

    // A chat that never reported them stays unknown, which the UI reads as writable.
    db.apply_conversation_event(
        &acct,
        &ConversationEvent {
            remote_id: "628111111111@s.whatsapp.net".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let direct = db
        .get_conversation_by_remote(&acct, "628111111111@s.whatsapp.net")
        .unwrap()
        .unwrap();
    assert!(direct.metadata.get("announce_only").is_none());
}

#[test]
fn alias_rename_and_merge() {
    let f = fx();
    // One chat known only by its LID, with a message.
    ingest(
        &f,
        WA_LID,
        &[],
        false,
        msg("x1", "hello", at(&f, 10), false),
    );
    let lid_id = conv(&f, WA_LID).id;

    // The phone JID becomes known: the row is renamed, ids and messages survive.
    let mut ev = conv_ev(WA_PHONE, Some(json!({ "push": "Pat" })));
    ev.alt_remote_ids = vec![WA_LID.into()];
    let out = f.db.apply_conversation_event(&f.account, &ev).unwrap();
    assert!(out.merged.is_empty());
    let c = conv(&f, WA_PHONE);
    assert_eq!(c.id, lid_id);
    assert!(f
        .db
        .get_conversation_by_remote(&f.account, WA_LID)
        .unwrap()
        .is_none());
    assert_eq!(c.title, "Pat");
    assert_eq!(newest(&f.db, &c.id, 10).unwrap().len(), 1);
    // A later message that still names the old JID lands in the same chat.
    ingest(
        &f,
        WA_LID,
        &[],
        false,
        msg("x2", "again", at(&f, 20), false),
    );
    assert_eq!(newest(&f.db, &c.id, 10).unwrap().len(), 2);

    // Two separate rows for one person get merged into the remote_id row.
    let other_lid = "5544332211@lid";
    ingest(
        &f,
        other_lid,
        &[],
        false,
        msg("x2", "dup of x2", at(&f, 20), false),
    );
    ingest(
        &f,
        other_lid,
        &[],
        false,
        msg("y1", "only here", at(&f, 30), false),
    );
    let other = conv(&f, other_lid);
    f.db.patch_conversation(
        &other.id,
        &ConversationPatch {
            pinned: Some(true),
            notes: Some("remember".into()),
            ..empty_patch()
        },
    )
    .unwrap();
    let todo = f.db.add_todo(&other.id, &f.account, "call", None).unwrap();
    let mut ev = conv_ev(WA_PHONE, Some(json!({})));
    ev.alt_remote_ids = vec![other_lid.into()];
    let out = f.db.apply_conversation_event(&f.account, &ev).unwrap();
    assert_eq!(out.merged.len(), 1);
    assert_eq!(out.merged[0].removed_id, other.id);
    assert_eq!(out.merged[0].into_id, c.id);
    let merged = conv(&f, WA_PHONE);
    assert!(
        merged.pinned && merged.notes == "remember",
        "gaps are filled from the other chat"
    );
    let msgs = newest(&f.db, &merged.id, 20).unwrap();
    let ids: Vec<_> = msgs.iter().filter_map(|m| m.remote_id.clone()).collect();
    assert_eq!(ids.len(), 3, "x1, x2 once, y1: {ids:?}");
    assert!(ids.contains(&"y1".to_string()));
    assert_eq!(
        merged.last_message_at.unwrap().timestamp(),
        at(&f, 30).timestamp()
    );
    assert_eq!(
        merged.unread_count,
        4 - 1,
        "x1, x2, y1 unread (3), duplicate not double counted"
    );
    assert!(f
        .db
        .get_conversation_by_remote(&f.account, other_lid)
        .unwrap()
        .is_none());
    assert!(f.db.get_conversation(&other.id).is_err());
    let todos = f.db.list_todos(&merged.id).unwrap();
    assert_eq!(todos.len(), 1);
    assert_eq!(todos[0].id, todo.id);
}

fn empty_patch() -> ConversationPatch {
    ConversationPatch {
        pinned: None,
        archived: None,
        muted: None,
        workspace_id: None,
        clear_workspace: None,
        priority_group: None,
        clear_priority: None,
        notes: None,
        notify_enabled: None,
        clear_notify: None,
        send_receipts: None,
        clear_receipts: None,
        nickname: None,
        auto_download: None,
    }
}

fn local_send(f: &Fx, conv_id: &str, body: &str, secs: i64) -> Message {
    let m = Message {
        id: Uuid::new_v4().to_string(),
        conversation_id: conv_id.into(),
        remote_id: None,
        sender_id: None,
        sender_name: Some("You".into()),
        direction: MessageDirection::Outbound,
        body: body.into(),
        timestamp: at(f, secs),
        status: MessageStatus::Pending,
        metadata: json!({}),
        starred: false,
        pinned: false,
        reactions: Vec::new(),
        reply: None,
    };
    assert!(f.db.insert_message(&m).unwrap());
    m
}

#[test]
fn receipts_move_outbound_status_forward_only() {
    let f = fx();
    f.db.apply_conversation_event(&f.account, &conv_ev(WA_PHONE, Some(json!({}))))
        .unwrap();
    let cid = conv(&f, WA_PHONE).id;
    let a = local_send(&f, &cid, "a", 10);
    let b = local_send(&f, &cid, "b", 20);
    f.db.reconcile_send_ok(Some(&f.account), &a.id, "A").unwrap();
    f.db.reconcile_send_ok(Some(&f.account), &b.id, "B").unwrap();
    let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let apply = |ids: &[String], through, st: MessageStatus| {
        f.db.apply_outbound_receipt(&f.account, WA_PHONE, &[], ids, through, &st)
            .unwrap()
    };

    let out = apply(&ids(&["A"]), None, MessageStatus::Delivered);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].status, MessageStatus::Delivered);
    // A repeat, or a lower status, changes nothing.
    assert!(apply(&ids(&["A"]), None, MessageStatus::Delivered).is_empty());
    // A read marker covers every older sent message, and only those.
    let out = apply(&[], Some(at(&f, 15)), MessageStatus::Read);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].remote_id.as_deref(), Some("A"));
    assert!(apply(&ids(&["A"]), None, MessageStatus::Delivered).is_empty());
    let out = apply(&ids(&["B"]), None, MessageStatus::Read);
    assert_eq!(out[0].status, MessageStatus::Read);
}

#[test]
fn send_ok_error_and_echo_adoption() {
    let f = fx();
    f.db.apply_conversation_event(&f.account, &conv_ev(WA_PHONE, Some(json!({}))))
        .unwrap();
    let cid = conv(&f, WA_PHONE).id;

    // ok with the remote id: row gets remote_id and status sent.
    let m = local_send(&f, &cid, "hi", 10);
    match f
        .db
        .reconcile_send_ok(Some(&f.account), &m.id, "WAID1")
        .unwrap()
    {
        SendReconcile::Updated { message, .. } => {
            assert_eq!(message.remote_id.as_deref(), Some("WAID1"));
            assert_eq!(message.status, MessageStatus::Sent);
        }
        other => panic!("{other:?}"),
    }
    // The echo of the same message is a duplicate, not a second row.
    let out = ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("WAID1", "hi", at(&f, 10), true),
    );
    assert_eq!(out.kind, IngestKind::Duplicate);
    assert_eq!(newest(&f.db, &cid, 10).unwrap().len(), 1);

    // error with request id: failed (only while pending).
    let m2 = local_send(&f, &cid, "oops", 20);
    match f.db.reconcile_send_error(None, &m2.id, false).unwrap() {
        SendReconcile::Updated { message, .. } => assert_eq!(message.status, MessageStatus::Failed),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        f.db.reconcile_send_error(None, &m.id, false).unwrap(),
        SendReconcile::Nothing
    ));

    // Echo adoption: echo arrives before the ok reply.
    let m3 = local_send(&f, &cid, "later", 40);
    let out = ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("WAID3", "later", at(&f, 41), true),
    );
    assert_eq!(out.kind, IngestKind::Adopted);
    let adopted = out.message.unwrap();
    assert_eq!(adopted.id, m3.id);
    assert_eq!(adopted.remote_id.as_deref(), Some("WAID3"));
    assert_eq!(adopted.status, MessageStatus::Sent);
    assert_eq!(newest(&f.db, &cid, 20).unwrap().len(), 3);
    // ok after adoption changes nothing.
    assert!(matches!(
        f.db.reconcile_send_ok(Some(&f.account), &m3.id, "WAID3")
            .unwrap(),
        SendReconcile::Nothing
    ));

    // Outside the 180 s window, or with another body, no adoption.
    let m4 = local_send(&f, &cid, "far", 100);
    let out = ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("WAID4", "far", at(&f, 100 + 400), true),
    );
    assert_eq!(out.kind, IngestKind::Inserted);
    let _ = m4;

    // Echo stored as its own row, then the ok reply arrives: the local row is removed.
    let m5 = local_send(&f, &cid, "five", 600);
    let out = ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("WAID5", "different body", at(&f, 601), true),
    );
    assert_eq!(out.kind, IngestKind::Inserted);
    match f
        .db
        .reconcile_send_ok(Some(&f.account), &m5.id, "WAID5")
        .unwrap()
    {
        SendReconcile::Removed { message_id, .. } => assert_eq!(message_id, m5.id),
        other => panic!("{other:?}"),
    }
    assert!(f.db.get_message(&cid, &m5.id).is_err());
}

#[test]
fn outbound_message_clears_unread() {
    let f = fx();
    ingest(&f, WA_PHONE, &[], false, msg("i1", "q", at(&f, 5), false));
    assert_eq!(conv(&f, WA_PHONE).unread_count, 1);
    let cid = conv(&f, WA_PHONE).id;
    local_send(&f, &cid, "answer", 10);
    assert_eq!(conv(&f, WA_PHONE).unread_count, 0);
}

#[test]
fn duplicate_events_perform_no_update() {
    let f = fx();
    let ev = ConversationEvent {
        last_message_at: Some(at(&f, 5)),
        preview: Some("p".into()),
        alt_remote_ids: vec![WA_LID.into()],
        ..conv_ev(WA_PHONE, Some(json!({ "push": "P" })))
    };
    f.db.apply_conversation_event(&f.account, &ev).unwrap();
    ingest(
        &f,
        WA_PHONE,
        &[WA_LID],
        false,
        msg("d1", "p", at(&f, 5), false),
    );
    let inbox = f.db.inbox(&f.account).unwrap();
    let before: i64 = inbox
        .conn
        .lock()
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap();
    let changes_before: i64 = inbox
        .conn
        .lock()
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    let out = f.db.apply_conversation_event(&f.account, &ev).unwrap();
    assert!(!out.changed && out.conversation.is_none());
    let out = ingest(
        &f,
        WA_PHONE,
        &[WA_LID],
        false,
        msg("d1", "p", at(&f, 5), false),
    );
    assert_eq!(out.kind, IngestKind::Duplicate);
    let changes_after: i64 = inbox
        .conn
        .lock()
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(changes_before, changes_after, "no row was written");
    let _ = before;
}

fn plain_conv(f: &Fx, account: &str, remote: &str, title: &str, secs: Option<i64>, pinned: bool) {
    f.db.apply_conversation_event(
        account,
        &ConversationEvent {
            remote_id: remote.into(),
            legacy_title: Some(title.into()),
            last_message_at: secs.map(|s| at(f, s)),
            pinned: Some(pinned),
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
fn sql_pagination_matches_the_rust_comparator() {
    let f = fx();
    let second = f.db.create_account("telegram", "TG").unwrap().id;
    for (i, (title, secs, pinned)) in [
        ("bravo", Some(10), false),
        ("Alpha", Some(10), false),
        ("alpha", Some(10), false),
        ("charlie", Some(50), false),
        ("pinned old", Some(1), true),
        ("no time b", None, false),
        ("No time a", None, false),
        ("delta", Some(30), false),
        ("echo", Some(30), false),
    ]
    .into_iter()
    .enumerate()
    {
        plain_conv(&f, &f.account, &format!("a{i}"), title, secs, pinned);
        plain_conv(
            &f,
            &second,
            &format!("b{i}"),
            &format!("{title} 2"),
            secs.map(|s| s + 3),
            pinned && i % 2 == 0,
        );
    }
    let all =
        f.db.list_conversations(None, None, None, false, 0, 1000)
            .unwrap();
    assert_eq!(all.len(), 18);
    let mut sorted = all.clone();
    sorted.sort_by(compare_conversations);
    assert_eq!(
        all.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
        sorted.iter().map(|c| c.id.clone()).collect::<Vec<_>>()
    );
    for (off, lim) in [(0, 5), (3, 5), (5, 7), (16, 10), (17, 1)] {
        let page =
            f.db.list_conversations(None, None, None, false, off, lim)
                .unwrap();
        let want: Vec<_> = sorted
            .iter()
            .skip(off as usize)
            .take(lim as usize)
            .map(|c| c.id.clone())
            .collect();
        assert_eq!(
            page.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
            want,
            "offset {off} limit {lim}"
        );
    }
    let one =
        f.db.list_conversations(Some(&f.account), None, None, false, 2, 4)
            .unwrap();
    let mut only: Vec<_> = sorted
        .iter()
        .filter(|c| c.account_id == f.account)
        .cloned()
        .collect();
    only.sort_by(compare_conversations);
    assert_eq!(
        one.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
        only.iter()
            .skip(2)
            .take(4)
            .map(|c| c.id.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        f.db.count_conversations(None, None, None, false).unwrap(),
        18
    );
    assert_eq!(
        f.db.count_conversations(Some(&second), None, None, false)
            .unwrap(),
        9
    );

    // Workspace filter: account override, conversation override, default.
    f.db.create_workspace("Work").unwrap();
    let ws =
        f.db.list_workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.name == "Work")
            .unwrap()
            .id;
    f.db.patch_account(
        &second,
        &AccountPatch {
            workspace_id: Some(ws.clone()),
            ..empty_account_patch()
        },
    )
    .unwrap();
    assert_eq!(
        f.db.count_conversations(None, Some(&ws), None, false)
            .unwrap(),
        9
    );
    assert_eq!(
        f.db.count_conversations(None, Some("default"), None, false)
            .unwrap(),
        9
    );
    let first_of_a =
        f.db.get_conversation_by_remote(&f.account, "a0")
            .unwrap()
            .unwrap();
    f.db.patch_conversation(
        &first_of_a.id,
        &ConversationPatch {
            workspace_id: Some(ws.clone()),
            ..empty_patch()
        },
    )
    .unwrap();
    assert_eq!(
        f.db.count_conversations(None, Some(&ws), None, false)
            .unwrap(),
        10
    );
    let listed =
        f.db.list_conversations(None, Some(&ws), None, false, 0, 100)
            .unwrap();
    assert_eq!(listed.len(), 10);
}

#[test]
fn mail_sync_window_is_per_account_and_clearable() {
    let f = fx();
    let mail = f.db.create_account("email", "Inbox").unwrap();
    let patch = |months| AccountPatch {
        mail_sync_months: Some(months),
        ..empty_account_patch()
    };
    f.db.patch_account(&mail.id, &patch(12)).unwrap();
    assert!(f.db.patch_account(&mail.id, &patch(1201)).is_err());
    assert_eq!(f.db.get_account(&mail.id).unwrap().metadata["mail_sync_months"], 12);
    assert_eq!(f.db.patch_account(&mail.id, &patch(0)).unwrap().metadata["mail_sync_months"], 0);
}

fn empty_account_patch() -> AccountPatch {
    serde_json::from_value(json!({})).unwrap()
}

#[test]
fn inline_attachments_are_read_on_demand_after_insert_and_upgrade() {
    let f = fx();
    let data = format!("data:video/mp4;base64,{}", "AAAA".repeat(128 * 1024));
    let mut sent = msg("video", "[Video]", at(&f, 10), true);
    let id = sent.id.clone();
    sent.metadata = json!({"media_type": "video", "media_data": data, "filename": "clip.mp4"});
    let outcome = ingest(&f, WA_PHONE, &[], false, sent);
    assert!(outcome.message.unwrap().metadata.get("media_data").is_none());
    let cid = conv(&f, WA_PHONE).id;
    let other_cid = ingest(&f, WA_GROUP, &[], true, msg("other", "Hey", at(&f, 1), false))
        .conversation.unwrap().id;

    let check = || {
        let page = newest(&f.db, &cid, 50).unwrap();
        assert_eq!(page[0].metadata, json!({
            "media_type": "video", "media_inline": true, "filename": "clip.mp4"
        }));
        assert_eq!(f.db.inline_message_media(&cid, &id).unwrap().as_deref(), Some(data.as_str()));
        assert_eq!(f.db.inline_message_media(&other_cid, &id).unwrap(), None);
    };
    check();

    {
        let inbox = f.db.inbox(&f.account).unwrap();
        let conn = inbox.conn.lock();
        conn.execute_batch(
            "DROP TRIGGER message_inline_media_insert;
             DROP TRIGGER message_inline_media_extract;
             DROP TRIGGER message_inline_media_revoke;
             DROP TABLE message_inline_media;
             DELETE FROM inbox_meta WHERE key = 'inline_media_v1';",
        ).unwrap();
        conn.execute(
            "UPDATE messages SET metadata = ?1 WHERE id = ?2",
            params![json!({"media_type": "video", "media_data": data, "filename": "clip.mp4"}).to_string(), id],
        ).unwrap();
        schema::migrate_inbox(&conn).unwrap();
        schema::migrate_inbox(&conn).unwrap();
    }
    check();

    change(&f, WA_PHONE, "video", MessageChange::Revoked { at: at(&f, 20) });
    assert_eq!(f.db.inline_message_media(&cid, &id).unwrap(), None);
}

#[test]
fn upgrade_migration_preserves_an_existing_badge() {
    let dir = tempfile::tempdir().unwrap();
    let (account, inbox_path) = {
        let db = Database::open(dir.path()).unwrap();
        let id = db.create_account("whatsapp", "WA").unwrap().id;
        let path = db.inbox_path(&id);
        (id, path)
    };
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", inbox_path.display()));
    }
    let base = Utc::now() - Duration::days(2);
    {
        // The pre-upgrade schema: no read marker, no inbox_meta.
        let old = Connection::open(&inbox_path).unwrap();
        old.execute_batch(
            "CREATE TABLE contacts (id TEXT PRIMARY KEY, account_id TEXT NOT NULL, remote_id TEXT NOT NULL,
                display_name TEXT NOT NULL, avatar_url TEXT, metadata TEXT NOT NULL DEFAULT '{}',
                UNIQUE(account_id, remote_id));
             CREATE TABLE conversations (id TEXT PRIMARY KEY, account_id TEXT NOT NULL, remote_id TEXT NOT NULL,
                contact_id TEXT, title TEXT NOT NULL, conversation_type TEXT NOT NULL DEFAULT 'direct',
                unread_count INTEGER NOT NULL DEFAULT 0, last_message_at TEXT, last_message_preview TEXT,
                pinned INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0,
                muted INTEGER NOT NULL DEFAULT 0, metadata TEXT NOT NULL DEFAULT '{}', updated_at TEXT,
                UNIQUE(account_id, remote_id));
             CREATE TABLE messages (id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                remote_id TEXT, sender_id TEXT, sender_name TEXT, direction TEXT NOT NULL, body TEXT NOT NULL,
                timestamp TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', metadata TEXT NOT NULL DEFAULT '{}');",
        )
        .unwrap();
        for (cid, remote, unread) in [
            ("c1", "1@s.whatsapp.net", 2_i64),
            ("c2", "2@s.whatsapp.net", 0),
        ] {
            old.execute(
                "INSERT INTO conversations (id, account_id, remote_id, title, unread_count) VALUES (?1, ?2, ?3, 't', ?4)",
                params![cid, account, remote, unread],
            )
            .unwrap();
            for i in 0..4 {
                old.execute(
                    "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
                     VALUES (?1, ?2, ?3, 'inbound', 'b', ?4)",
                    params![
                        format!("{cid}-{i}"),
                        cid,
                        format!("r{cid}{i}"),
                        (base + Duration::hours(i)).to_rfc3339()
                    ],
                )
                .unwrap();
            }
        }
    }
    let db = Database::open(dir.path()).unwrap();
    let c1 = db.get_conversation("c1").unwrap();
    assert_eq!(c1.unread_count, 2, "the badge survives the upgrade");
    // A recompute (new inbound message) keeps the old unread messages and adds the new one.
    let m = msg("fresh", "new", Utc::now() + Duration::seconds(5), false);
    db.ingest_message(&account, "1@s.whatsapp.net", &[], false, m, "new", "x")
        .unwrap();
    assert_eq!(db.get_conversation("c1").unwrap().unread_count, 3);
    // A chat with no unread stays at zero and old history stays read.
    assert_eq!(db.get_conversation("c2").unwrap().unread_count, 0);
    let m = msg("old", "old", base + Duration::minutes(10), false);
    db.ingest_message(&account, "2@s.whatsapp.net", &[], true, m, "old", "x")
        .unwrap();
    assert_eq!(db.get_conversation("c2").unwrap().unread_count, 0);
    // Reading the chat clears the badge.
    db.mark_conversation_read("c1").unwrap();
    assert_eq!(db.get_conversation("c1").unwrap().unread_count, 0);
    // Migration is idempotent.
    drop(db);
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(db.get_conversation("c1").unwrap().unread_count, 0);
}

#[test]
fn status_chats_are_not_listed() {
    let f = fx();
    plain_conv(&f, &f.account, "status@broadcast", "Status", Some(5), false);
    assert_eq!(
        f.db.count_conversations(None, None, None, false).unwrap(),
        0
    );
}

#[test]
fn send_accepted_without_a_remote_id_marks_the_row_sent_once() {
    let f = fx();
    f.db.apply_conversation_event(&f.account, &conv_ev(WA_PHONE, Some(json!({}))))
        .unwrap();
    let cid = conv(&f, WA_PHONE).id;
    let m = local_send(&f, &cid, "hello", 10);
    match f.db.mark_send_accepted(Some(&f.account), &m.id).unwrap() {
        SendReconcile::Updated { message, .. } => {
            assert_eq!(message.status, MessageStatus::Sent);
            assert!(message.remote_id.is_none());
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        f.db.mark_send_accepted(Some(&f.account), &m.id).unwrap(),
        SendReconcile::Nothing
    ));
}

#[test]
fn account_colours_and_unread_totals_are_independent() {
    let f = fx();
    let other = f.db.create_account("whatsapp", "Other").unwrap();
    let patch = AccountPatch {
        accent_color: Some("#12ab34".into()),
        ..Default::default()
    };
    let updated = f.db.patch_account(&f.account, &patch).unwrap();
    assert_eq!(updated.metadata["accent_color"], "#12ab34");
    let bad = AccountPatch {
        accent_color: Some("red".into()),
        ..Default::default()
    };
    assert!(f.db.patch_account(&f.account, &bad).is_err());
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        msg("unread-a", "Hi", at(&f, 10), false),
    );
    let totals = f.db.unread_by_account().unwrap();
    assert_eq!(totals[&f.account], 1);
    assert_eq!(totals[&other.id], 0);
}

#[test]
fn channel_messages_do_not_count_toward_sidebar_unread() {
    let f = fx();
    ingest(&f, "120363@newsletter", &[], false, msg("chan-1", "News", at(&f, 10), false));
    assert_eq!(f.db.unread_by_account().unwrap()[&f.account], 0);
    assert_eq!(f.db.total_unread().unwrap(), 0);
}

#[test]
fn newest_message_lookups_use_the_epoch_index() {
    let f = fx();
    ingest(&f, "1@s.whatsapp.net", &[], false, msg("m1", "hi", at(&f, 10), false));
    let inbox = f.db.inbox(&f.account).unwrap();
    let conn = inbox.conn.lock();
    for sql in [
        "SELECT * FROM messages WHERE conversation_id = 'c' ORDER BY unixepoch(timestamp, 'subsec') DESC, id LIMIT 1",
        "SELECT MAX(unixepoch(timestamp, 'subsec')) FROM messages WHERE conversation_id = 'c'",
        "SELECT COUNT(*) FROM messages WHERE conversation_id = 'c' AND direction = 'inbound' AND unixepoch(timestamp, 'subsec') >= 1.0",
    ] {
        let plan: String = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(plan.contains("idx_messages_conv_epoch"), "{sql} -> {plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{sql} -> {plan}");
    }
}

#[test]
fn data_profile_counts_rows_without_exposing_content() {
    let f = fx();
    ingest(&f, "1@s.whatsapp.net", &[], false, msg("m1", "hi", at(&f, 10), false));
    ingest(&f, "2@s.whatsapp.net", &[], false, msg("m2", "yo", at(&f, 11), false));
    let p = f.db.data_profile().unwrap();
    assert_eq!(p.accounts, 1);
    assert_eq!(p.conversations, 2);
    assert_eq!(p.messages, 2);
    assert_eq!(p.largest_account_messages, 2);
}

// ---------------------------------------------------------------------------------------------
// Media cache: auto-download preferences and retention bookkeeping
// ---------------------------------------------------------------------------------------------

#[test]
fn auto_download_resolution_is_chat_then_account_then_builtin() {
    let none = AutoDownloadPrefs::default();
    // Built-in: images (and stickers) on; videos, files, voice and audio off.
    assert!(AutoDownloadPrefs::allows_auto("image", &none, &none));
    assert!(AutoDownloadPrefs::allows_auto("sticker", &none, &none));
    assert!(!AutoDownloadPrefs::allows_auto("video", &none, &none));
    assert!(!AutoDownloadPrefs::allows_auto("document", &none, &none));
    assert!(!AutoDownloadPrefs::allows_auto("audio", &none, &none));
    assert!(!AutoDownloadPrefs::allows_auto("ptt", &none, &none));
    // Contacts, polls and the like are never downloadable.
    assert!(!AutoDownloadPrefs::allows_auto("location", &none, &none));
    // Account default overrides the built-in one.
    let account = AutoDownloadPrefs {
        images: Some(false),
        videos: Some(true),
        files: Some(true),
    };
    assert!(!AutoDownloadPrefs::allows_auto("image", &none, &account));
    assert!(!AutoDownloadPrefs::allows_auto("sticker", &none, &account));
    assert!(AutoDownloadPrefs::allows_auto("video", &none, &account));
    // Voice notes and audio follow Files.
    assert!(AutoDownloadPrefs::allows_auto("ptt", &none, &account));
    assert!(AutoDownloadPrefs::allows_auto("document", &none, &account));
    // A chat override beats the account, per group; unset groups inherit.
    let chat = AutoDownloadPrefs {
        images: Some(true),
        videos: Some(false),
        files: None,
    };
    assert!(AutoDownloadPrefs::allows_auto("image", &chat, &account));
    assert!(!AutoDownloadPrefs::allows_auto("video", &chat, &account));
    assert!(AutoDownloadPrefs::allows_auto("document", &chat, &account));
}

#[test]
fn auto_download_choices_persist_on_account_and_chat_and_can_be_cleared() {
    let f = fx();
    ingest(&f, WA_PHONE, &[], false, msg("m1", "hi", at(&f, 5), false));
    let c = conv(&f, WA_PHONE);
    assert!(c.auto_download.is_empty());
    assert!(f.db.get_account(&f.account).unwrap().auto_download.is_empty());

    let prefs = AutoDownloadPrefs {
        images: None,
        videos: Some(true),
        files: Some(false),
    };
    let updated = f
        .db
        .patch_conversation(
            &c.id,
            &ConversationPatch {
                auto_download: Some(prefs),
                ..empty_patch()
            },
        )
        .unwrap();
    assert_eq!(updated.auto_download, prefs);
    assert_eq!(conv(&f, WA_PHONE).auto_download, prefs);
    let acct = f
        .db
        .patch_account(
            &f.account,
            &AccountPatch {
                auto_download: Some(AutoDownloadPrefs {
                    images: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(acct.auto_download.images, Some(false));
    assert_eq!(acct.auto_download.videos, None);
    // An unrelated patch keeps the choice; an all-unset patch resets to inherit.
    f.db.patch_conversation(
        &c.id,
        &ConversationPatch {
            pinned: Some(true),
            ..empty_patch()
        },
    )
    .unwrap();
    assert_eq!(conv(&f, WA_PHONE).auto_download, prefs);
    f.db.patch_conversation(
        &c.id,
        &ConversationPatch {
            auto_download: Some(AutoDownloadPrefs::default()),
            ..empty_patch()
        },
    )
    .unwrap();
    assert!(conv(&f, WA_PHONE).auto_download.is_empty());
}

#[test]
fn purged_files_lose_their_media_path_and_nothing_else() {
    let f = fx();
    let mut gone = msg("gone", "[video]", at(&f, 5), false);
    gone.metadata = json!({
        "media_type": "video", "media_path": "/cache/a/media/gone.mp4",
        "thumbnail_path": "/cache/a/thumbs/gone.jpg", "file_length": 1234
    });
    let mut kept = msg("kept", "[image]", at(&f, 6), false);
    kept.metadata = json!({ "media_type": "image", "media_path": "/cache/a/media/kept.jpg" });
    let mut legacy = msg("legacy", "[image]", at(&f, 7), false);
    legacy.metadata = json!({ "media_type": "image", "media_path": "/Docs/shuttle/old.jpg" });
    for m in [gone, kept, legacy] {
        ingest(&f, WA_PHONE, &[], false, m);
    }
    let cid = conv(&f, WA_PHONE).id;
    let purged: std::collections::HashSet<String> =
        ["/cache/a/media/gone.mp4".to_string()].into_iter().collect();
    let affected = f.db.clear_media_paths(&purged).unwrap();
    assert_eq!(affected, vec![(f.account.clone(), 1)]);
    let gone = newest(&f.db, &cid, 50).unwrap();
    let gone = gone.iter().find(|m| m.remote_id.as_deref() == Some("gone")).unwrap();
    assert!(gone.metadata.get("media_path").is_none());
    // The thumbnail, size and type stay so the UI can draw the placeholder + download button.
    assert_eq!(gone.metadata["thumbnail_path"], "/cache/a/thumbs/gone.jpg");
    assert_eq!(gone.metadata["file_length"], 1234);
    assert_eq!(gone.metadata["media_type"], "video");
    let all = newest(&f.db, &cid, 50).unwrap();
    let path_of = |remote: &str| {
        all.iter()
            .find(|m| m.remote_id.as_deref() == Some(remote))
            .and_then(|m| m.metadata.get("media_path").cloned())
    };
    assert_eq!(path_of("kept"), Some(json!("/cache/a/media/kept.jpg")));
    assert_eq!(path_of("legacy"), Some(json!("/Docs/shuttle/old.jpg")));
    assert!(f.db.clear_media_paths(&Default::default()).unwrap().is_empty());
}

// ---------------------------------------------------------------------------------------------
// Reactions
// ---------------------------------------------------------------------------------------------

fn react(
    target: &str,
    reactor: &str,
    name: &str,
    emoji: &str,
    at: DateTime<Utc>,
    from_me: bool,
) -> super::ReactionFact {
    super::ReactionFact {
        target_remote_id: target.into(),
        reactor_id: reactor.into(),
        reactor_name: Some(name.into()),
        emoji: emoji.into(),
        at,
        from_me,
    }
}

fn listed(fx: &Fx, remote: &str) -> Vec<Message> {
    let c = conv(fx, remote);
    newest(&fx.db, &c.id, 100).unwrap()
}

#[test]
fn reactions_replace_remove_and_aggregate() {
    let f = fx();
    ingest(&f, WA_GROUP, &[], false, msg("M1", "photo", at(&f, 1), false));
    let apply = |facts: Vec<super::ReactionFact>| {
        f.db.apply_reactions(&f.account, WA_GROUP, &[], &facts).unwrap()
    };

    let out = apply(vec![
        react("M1", "111@s.whatsapp.net", "Dad", "❤️", at(&f, 10), false),
        react("M1", "222@s.whatsapp.net", "Mum", "❤️", at(&f, 11), false),
        react("M1", "me", "You", "👍", at(&f, 12), true),
    ]);
    assert_eq!(out.changed_targets, vec!["M1".to_string()]);
    let m = &listed(&f, WA_GROUP)[0];
    assert_eq!(m.reactions.len(), 2);
    assert_eq!(m.reactions[0].emoji, "❤️");
    assert_eq!(m.reactions[0].count, 2);
    assert_eq!(m.reactions[0].names, vec!["Dad", "Mum"]);
    assert!(!m.reactions[0].mine);
    assert_eq!(m.reactions[1].emoji, "👍");
    assert!(m.reactions[1].mine);
    assert_eq!(m.reactions[1].names, vec!["You"]);

    // A new reaction from the same person replaces the old one.
    apply(vec![react("M1", "111@s.whatsapp.net", "Dad", "😂", at(&f, 20), false)]);
    let m = &listed(&f, WA_GROUP)[0];
    let by: Vec<(&str, usize)> = m.reactions.iter().map(|g| (g.emoji.as_str(), g.count)).collect();
    assert!(by.contains(&("❤️", 1)) && by.contains(&("😂", 1)) && by.contains(&("👍", 1)));

    // An older fact (history replayed after a live one) never undoes the newer reaction.
    let out = apply(vec![react("M1", "111@s.whatsapp.net", "Dad", "❤️", at(&f, 5), false)]);
    assert!(out.changed_targets.is_empty());
    assert!(listed(&f, WA_GROUP)[0].reactions.iter().any(|g| g.emoji == "😂"));

    // Same emoji again is not a change.
    let out = apply(vec![react("M1", "111@s.whatsapp.net", "Dad", "😂", at(&f, 30), false)]);
    assert!(out.changed_targets.is_empty());

    // An empty emoji removes the reaction; removing again is a no-op.
    let out = apply(vec![react("M1", "111@s.whatsapp.net", "Dad", "", at(&f, 40), false)]);
    assert_eq!(out.changed_targets, vec!["M1".to_string()]);
    assert!(!listed(&f, WA_GROUP)[0].reactions.iter().any(|g| g.emoji == "😂"));
    let out = apply(vec![react("M1", "111@s.whatsapp.net", "Dad", "", at(&f, 41), false)]);
    assert!(out.changed_targets.is_empty());

    // Removing the last reaction leaves the message with none.
    apply(vec![
        react("M1", "222@s.whatsapp.net", "Mum", "", at(&f, 50), false),
        react("M1", "me", "You", "", at(&f, 51), true),
    ]);
    assert!(listed(&f, WA_GROUP)[0].reactions.is_empty());
}

#[test]
fn reaction_waits_for_its_message_and_never_moves_the_chat() {
    let f = fx();
    // The chat exists (one older message); the target message is not stored yet.
    ingest(&f, WA_PHONE, &[], false, msg("OLD", "hello", at(&f, 1), false));
    let before = summary(&conv(&f, WA_PHONE));
    assert_eq!(before.3, 1);

    let out = f
        .db
        .apply_reactions(
            &f.account,
            WA_PHONE,
            &[],
            &[react("LATE", WA_PHONE, "Bob", "❤️", at(&f, 100), false)],
        )
        .unwrap();
    assert_eq!(out.changed_targets, vec!["LATE".to_string()]);
    // A reaction is not a message: time, preview and unread are untouched.
    assert_eq!(summary(&conv(&f, WA_PHONE)), before);
    assert_eq!(listed(&f, WA_PHONE).len(), 1);

    // The target arrives later and the stored reaction attaches to it.
    ingest(&f, WA_PHONE, &[], true, msg("LATE", "the message", at(&f, 50), false));
    let msgs = listed(&f, WA_PHONE);
    let late = msgs.iter().find(|m| m.remote_id.as_deref() == Some("LATE")).unwrap();
    assert_eq!(late.reactions.len(), 1);
    assert_eq!(late.reactions[0].emoji, "❤️");
    assert_eq!(late.reactions[0].names, vec!["Bob"]);
    let old = msgs.iter().find(|m| m.remote_id.as_deref() == Some("OLD")).unwrap();
    assert!(old.reactions.is_empty());
}

#[test]
fn reaction_for_an_unknown_chat_creates_nothing() {
    let f = fx();
    let out = f
        .db
        .apply_reactions(
            &f.account,
            WA_GROUP,
            &[],
            &[react("M1", "111@s.whatsapp.net", "Dad", "❤️", at(&f, 10), false)],
        )
        .unwrap();
    assert!(out.conversation_id.is_none());
    assert!(f
        .db
        .get_conversation_by_remote(&f.account, WA_GROUP)
        .unwrap()
        .is_none());
}

#[test]
fn reactions_follow_a_chat_merge_and_resolve_through_aliases() {
    let f = fx();
    // Same person known under a LID chat and a phone chat; the LID chat has a reacted message.
    ingest(&f, WA_LID, &[], false, msg("L1", "from lid", at(&f, 1), false));
    f.db.apply_reactions(
        &f.account,
        WA_LID,
        &[],
        &[react("L1", WA_LID, "Bob", "🙏", at(&f, 5), false)],
    )
    .unwrap();
    ingest(&f, WA_PHONE, &[], false, msg("P1", "from phone", at(&f, 2), false));
    // A later event names both JIDs: the chats merge into the phone chat.
    f.db.apply_conversation_event(
        &f.account,
        &ConversationEvent {
            alt_remote_ids: vec![WA_LID.into()],
            ..conv_ev(WA_PHONE, None)
        },
    )
    .unwrap();
    let msgs = listed(&f, WA_PHONE);
    let l1 = msgs.iter().find(|m| m.remote_id.as_deref() == Some("L1")).unwrap();
    assert_eq!(l1.reactions.len(), 1, "reactions must survive the merge");

    // A reaction addressed to the retired LID jid still finds the merged chat.
    let out = f
        .db
        .apply_reactions(
            &f.account,
            WA_LID,
            &[WA_PHONE.to_string()],
            &[react("P1", "me", "You", "👍", at(&f, 9), true)],
        )
        .unwrap();
    assert_eq!(out.changed_targets, vec!["P1".to_string()]);
    assert!(listed(&f, WA_PHONE)
        .iter()
        .find(|m| m.remote_id.as_deref() == Some("P1"))
        .unwrap()
        .reactions[0]
        .mine);
}

#[test]
fn a_known_group_message_gets_its_real_author_but_no_new_row() {
    let f = fx();
    // An older build stored the message under the group's own JID.
    let mut bad = msg("G1", "hello", at(&f, 1), false);
    bad.sender_id = Some(WA_GROUP.into());
    bad.sender_name = Some("120363000000".into());
    ingest(&f, WA_GROUP, &[], true, bad);
    let before = summary(&conv(&f, WA_GROUP));

    let mut fixed = msg("G1", "hello", at(&f, 1), false);
    fixed.sender_id = Some("919742604484@s.whatsapp.net".into());
    fixed.sender_name = Some("Samah".into());
    let out = ingest(&f, WA_GROUP, &[], true, fixed);
    assert_eq!(out.kind, IngestKind::Duplicate);
    let msgs = listed(&f, WA_GROUP);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].sender_id.as_deref(), Some("919742604484@s.whatsapp.net"));
    assert_eq!(msgs[0].sender_name.as_deref(), Some("Samah"));
    assert_eq!(summary(&conv(&f, WA_GROUP)), before);

    // A real author is never overwritten by a later report.
    let mut other = msg("G1", "hello", at(&f, 1), false);
    other.sender_id = Some("919000000000@s.whatsapp.net".into());
    other.sender_name = Some("Someone else".into());
    ingest(&f, WA_GROUP, &[], true, other);
    assert_eq!(listed(&f, WA_GROUP)[0].sender_name.as_deref(), Some("Samah"));
}

// ---------------------------------------------------------------------------------------------
// Preview direction and author (chat-list arrow and group "Name:" prefix)
// ---------------------------------------------------------------------------------------------

fn group_msg(id: &str, body: &str, ts: DateTime<Utc>, from_me: bool, sender: Option<&str>) -> Message {
    let mut m = msg(id, body, ts, from_me);
    m.sender_id = sender.map(|s| s.to_string());
    m.sender_name = sender.map(|_| "Samah".to_string());
    m
}

#[test]
fn preview_direction_and_sender_follow_the_latest_message() {
    let fx = fx();
    ingest(&fx, WA_GROUP, &[], false, group_msg("g1", "Hey test", at(&fx, 1), false, Some(WA_PHONE)));
    let c = conv(&fx, WA_GROUP);
    assert_eq!(c.last_message_from_me, Some(false));
    assert_eq!(c.last_message_sender_id.as_deref(), Some(WA_PHONE));
    assert_eq!(c.last_message_sender_name.as_deref(), Some("Samah"));

    // An outbound reply replaces the preview, and the author is cleared.
    ingest(&fx, WA_GROUP, &[], false, group_msg("g2", "On my way", at(&fx, 2), true, None));
    let c = conv(&fx, WA_GROUP);
    assert_eq!(c.last_message_preview.as_deref(), Some("On my way"));
    assert_eq!(c.last_message_from_me, Some(true));
    assert_eq!(c.last_message_sender_id, None);
    assert_eq!(c.last_message_sender_name, None);

    // Same text from someone else, later: only the author changes.
    ingest(&fx, WA_GROUP, &[], false, group_msg("g3", "On my way", at(&fx, 3), false, Some(WA_PHONE)));
    let c = conv(&fx, WA_GROUP);
    assert_eq!(c.last_message_from_me, Some(false));
    assert_eq!(c.last_message_sender_id.as_deref(), Some(WA_PHONE));

    // An older history message never touches the preview or its source.
    ingest(&fx, WA_GROUP, &[], true, group_msg("g0", "ancient", at(&fx, -50), true, None));
    let c = conv(&fx, WA_GROUP);
    assert_eq!(c.last_message_preview.as_deref(), Some("On my way"));
    assert_eq!(c.last_message_from_me, Some(false));
}

#[test]
fn preview_source_is_filled_when_the_message_follows_a_conversation_event() {
    let fx = fx();
    let mut ev = conv_ev(WA_PHONE, Some(json!({ "contact": "Ann" })));
    ev.last_message_at = Some(at(&fx, 5));
    ev.preview = Some("hello".into());
    fx.db.apply_conversation_event(&fx.account, &ev).unwrap();
    // A conversation event alone does not say who wrote it.
    assert_eq!(conv(&fx, WA_PHONE).last_message_from_me, None);
    ingest(&fx, WA_PHONE, &[], false, msg("d1", "hello", at(&fx, 5), false));
    let c = conv(&fx, WA_PHONE);
    assert_eq!(c.last_message_preview.as_deref(), Some("hello"));
    assert_eq!(c.last_message_from_me, Some(false));
}

#[test]
fn preview_source_survives_migration_for_existing_rows() {
    let dir = tempfile::tempdir().unwrap();
    let account;
    {
        let db = Database::open(dir.path()).unwrap();
        account = db.create_account("whatsapp", "WA").unwrap().id;
        let t = Utc::now();
        db.ingest_message(&account, WA_PHONE, &[], false, msg("a1", "mine", t, true), "mine", "S")
            .unwrap();
        db.ingest_message(
            &account,
            WA_GROUP,
            &[],
            false,
            group_msg("a2", "theirs", t, false, Some(WA_PHONE)),
            "theirs",
            "S",
        )
        .unwrap();
    }
    // Simulate a database from before the columns: unknown source, migration not yet run.
    let path = dir.path().join("accounts").join(&account).join("inbox.sqlite");
    {
        let raw = super::cipher::open(&path, &super::inbox_db_purpose(&account)).unwrap();
        raw.execute(
            "UPDATE conversations SET last_message_from_me = NULL,
                last_message_sender_id = NULL, last_message_sender_name = NULL",
            [],
        )
        .unwrap();
        raw.execute("DELETE FROM inbox_meta WHERE key = 'preview_source_v1'", [])
            .unwrap();
    }
    let db = Database::open(dir.path()).unwrap();
    let direct = db.get_conversation_by_remote(&account, WA_PHONE).unwrap().unwrap();
    assert_eq!(direct.last_message_from_me, Some(true));
    assert_eq!(direct.last_message_sender_id, None);
    let group = db.get_conversation_by_remote(&account, WA_GROUP).unwrap().unwrap();
    assert_eq!(group.last_message_from_me, Some(false));
    assert_eq!(group.last_message_sender_id.as_deref(), Some(WA_PHONE));
    assert_eq!(group.last_message_sender_name.as_deref(), Some("Samah"));
}

// ---- replies ---------------------------------------------------------------------------

fn reply_msg(id: &str, body: &str, secs: i64, f: &Fx, reply_to: Value) -> Message {
    let mut m = msg(id, body, at(f, secs), false);
    m.metadata = json!({ "id": id, "text": body, "reply_to": reply_to });
    m
}

fn seed_chat(f: &Fx) -> String {
    f.db.apply_conversation_event(&f.account, &conv_ev(WA_PHONE, Some(json!({}))))
        .unwrap();
    conv(f, WA_PHONE).id
}

/// A chat of `count` messages whose first `ties` share one timestamp, so page boundaries land on
/// equal keys.
fn seed_long_chat(f: &Fx, count: usize, ties: usize) -> String {
    let cid = seed_chat(f);
    for i in 0..count {
        let secs = if i < ties { 1 } else { 1 + i as i64 };
        ingest(
            f,
            WA_PHONE,
            &[],
            true,
            msg(&format!("M{i:03}"), &format!("body {i}"), at(f, secs), false),
        );
    }
    cid
}

fn remote_ids(page: &MessagePage) -> Vec<String> {
    page.messages
        .iter()
        .map(|m| m.remote_id.clone().unwrap_or_default())
        .collect()
}

#[test]
fn opening_chat_pages_around_oldest_unread_beyond_the_newest_page() {
    let f = fx();
    let cid = seed_long_chat(&f, 80, 0);
    f.db.apply_chat_read(&f.account, WA_PHONE, &[], at(&f, 20))
        .unwrap();
    assert_eq!(conv(&f, WA_PHONE).unread_count, 60);

    let latest = f.db.message_page(&cid, &MessageAnchor::Newest, 50).unwrap();
    assert_eq!(latest.messages[0].remote_id.as_deref(), Some("M030"));

    let opened = f.db.message_page(&cid, &MessageAnchor::Open, 50).unwrap();
    let first_unread = opened
        .messages
        .iter()
        .find(|m| Some(&m.id) == opened.first_unread_message_id.as_ref())
        .unwrap();
    assert_eq!(first_unread.remote_id.as_deref(), Some("M020"));
    assert_eq!(opened.messages.len(), 46);
    assert_eq!(opened.messages[20].id, first_unread.id);
    assert!(opened.has_newer);

    f.db.mark_conversation_read(&cid).unwrap();
    f.db.mark_unread(&cid).unwrap();
    let reopened = f.db.message_page(&cid, &MessageAnchor::Open, 50).unwrap();
    assert!(reopened.first_unread_message_id.is_none());
    assert_eq!(remote_ids(&reopened), remote_ids(&latest));
    assert!(!reopened.has_newer);
}

#[test]
fn paging_back_through_equal_timestamps_skips_and_repeats_nothing() {
    let f = fx();
    // 12 of the 30 share a timestamp: a cursor that only compared timestamps would drop or repeat
    // the rows on either side of that run.
    let cid = seed_long_chat(&f, 30, 12);
    let first = f
        .db
        .message_page(&cid, &MessageAnchor::Newest, 7)
        .unwrap();
    assert_eq!(first.messages.len(), 7);
    assert!(first.has_older);
    assert!(!first.has_newer, "the newest page reaches the end of the chat");
    assert_eq!(remote_ids(&first), (23..30).map(|i| format!("M{i:03}")).collect::<Vec<_>>());
    let mut seen: Vec<String> = remote_ids(&first);
    let mut cursor = first.messages[0].id.clone();
    loop {
        let page = f
            .db
            .message_page(
                &cid,
                &MessageAnchor::Before {
                    message_id: cursor.clone(),
                },
                7,
            )
            .unwrap();
        assert!(page.has_newer, "one page back is never the whole chat");
        if page.messages.is_empty() {
            assert!(!page.has_older);
            break;
        }
        cursor = page.messages[0].id.clone();
        let has_older = page.has_older;
        let mut older = remote_ids(&page);
        older.extend(seen);
        seen = older;
        if !has_older {
            break;
        }
    }
    let in_one_read = newest(&f.db, &cid, 50).unwrap();
    let expected: Vec<String> = in_one_read
        .iter()
        .map(|m| m.remote_id.clone().unwrap_or_default())
        .collect();
    assert_eq!(seen.len(), 30, "no row repeated by a page boundary");
    assert_eq!(seen, expected, "the pages reproduce the whole chat, in order");
}

#[test]
fn the_last_page_says_there_is_nothing_older() {
    let f = fx();
    let cid = seed_long_chat(&f, 5, 2);
    let page = f.db.message_page(&cid, &MessageAnchor::Newest, 5).unwrap();
    assert_eq!(page.messages.len(), 5);
    assert!(!page.has_older);
    assert!(!page.has_newer);
    let page = f.db.message_page(&cid, &MessageAnchor::Newest, 2).unwrap();
    assert_eq!(page.messages.len(), 2);
    assert!(page.has_older);

    let older = f
        .db
        .message_page(
            &cid,
            &MessageAnchor::Before {
                message_id: page.messages[0].id.clone(),
            },
            10,
        )
        .unwrap();
    assert_eq!(older.messages.len(), 3, "the rest of the short chat in one page");
    assert!(!older.has_older);
    assert!(older.has_newer);
}

#[test]
fn around_a_message_has_history_on_the_side_that_exists() {
    let f = fx();
    let cid = seed_long_chat(&f, 20, 0);
    let all = newest(&f.db, &cid, 50).unwrap();

    let middle = f
        .db
        .message_page(
            &cid,
            &MessageAnchor::Around {
                message_id: all[10].id.clone(),
            },
            10,
        )
        .unwrap();
    assert_eq!(middle.messages.len(), 10);
    assert!(middle.has_older);
    assert!(middle.has_newer);
    assert!(
        remote_ids(&middle).contains(&"M010".to_string()),
        "the message jumped to is on the page"
    );
    let ids = remote_ids(&middle);
    assert_eq!(ids[4], "M010", "half the page is older, the target sits in it");

    let start = f
        .db
        .message_page(
            &cid,
            &MessageAnchor::Around {
                message_id: all[0].id.clone(),
            },
            10,
        )
        .unwrap();
    assert!(!start.has_older, "the oldest message has nothing above it");
    assert!(start.has_newer);
    assert_eq!(remote_ids(&start), (0..6).map(|i| format!("M{i:03}")).collect::<Vec<_>>());

    let end = f
        .db
        .message_page(
            &cid,
            &MessageAnchor::Around {
                message_id: all[19].id.clone(),
            },
            10,
        )
        .unwrap();
    assert!(end.has_older);
    assert!(!end.has_newer, "the newest message has nothing below it");
    assert_eq!(*remote_ids(&end).last().unwrap(), "M019");
}

#[test]
fn from_a_message_re_reads_the_same_window() {
    let f = fx();
    let cid = seed_long_chat(&f, 20, 0);
    let tail = f.db.message_page(&cid, &MessageAnchor::Newest, 6).unwrap();
    // Two messages arrive while the reader sits in that window.
    ingest(&f, WA_PHONE, &[], false, msg("NEW1", "late", at(&f, 100), false));
    ingest(&f, WA_PHONE, &[], false, msg("NEW2", "later", at(&f, 101), false));
    let again = f
        .db
        .message_page(
            &cid,
            &MessageAnchor::From {
                message_id: tail.messages[5].id.clone(),
            },
            6,
        )
        .unwrap();
    assert_eq!(
        remote_ids(&again),
        remote_ids(&tail),
        "the same span comes back, not the newest six"
    );
    assert!(again.has_newer, "rows arrived below the window");
    assert!(again.has_older);
}

#[test]
fn newer_pages_rejoin_the_live_end() {
    let f = fx();
    let cid = seed_long_chat(&f, 12, 0);
    // Start at the oldest row, as a reader who scrolled all the way up then back down would.
    let all = newest(&f.db, &cid, 12).unwrap();
    let mut cursor = all[0].id.clone();
    let mut newer_side: Vec<String> = Vec::new();
    loop {
        let page = f
            .db
            .message_page(
                &cid,
                &MessageAnchor::After {
                    message_id: cursor.clone(),
                },
                4,
            )
            .unwrap();
        if page.messages.is_empty() {
            assert!(!page.has_newer);
            break;
        }
        cursor = page.messages[page.messages.len() - 1].id.clone();
        let has_newer = page.has_newer;
        newer_side.extend(remote_ids(&page));
        if !has_newer {
            break;
        }
    }
    assert_eq!(
        newer_side,
        (1..12).map(|i| format!("M{i:03}")).collect::<Vec<_>>(),
        "the pages after the oldest row reach the live end without a gap"
    );
}

#[test]
fn a_reply_on_an_older_page_still_shows_its_quote() {
    let f = fx();
    let cid = seed_chat(&f);
    let mut orig = msg("ORIG", "from the top of the chat", at(&f, 1), false);
    orig.sender_name = Some("Bob".into());
    ingest(&f, WA_PHONE, &[], true, orig);
    for i in 0..20 {
        ingest(&f, WA_PHONE, &[], true, msg(&format!("F{i}"), "filler", at(&f, 10 + i), false));
    }
    // The reply sits in the middle: neither the newest page nor the page that holds the original.
    ingest(
        &f,
        WA_PHONE,
        &[],
        true,
        reply_msg("R1", "answering the top", 40, &f, json!({ "remote_id": "ORIG" })),
    );
    for i in 0..20 {
        ingest(&f, WA_PHONE, &[], true, msg(&format!("L{i}"), "later", at(&f, 50 + i), false));
    }
    let all = newest(&f.db, &cid, 100).unwrap();
    let reply_index = all
        .iter()
        .position(|m| m.remote_id.as_deref() == Some("R1"))
        .unwrap();
    let page = f
        .db
        .message_page(
            &cid,
            &MessageAnchor::Around {
                message_id: all[reply_index].id.clone(),
            },
            6,
        )
        .unwrap();
    let assert_no_original = |page: &MessagePage| {
        assert!(!page.messages.iter().any(|m| m.remote_id.as_deref() == Some("ORIG")));
    };
    assert_no_original(&page);
    let reply = page
        .messages
        .iter()
        .find(|m| m.remote_id.as_deref() == Some("R1"))
        .expect("the reply is on the page");
    let quote = reply.reply.clone().expect("resolved reply");
    assert!(quote.available);
    assert_eq!(quote.snippet, "from the top of the chat");
    assert_eq!(quote.sender_name.as_deref(), Some("Bob"));
    assert!(quote.message_id.is_some(), "the quote links to the stored original");
}

#[test]
fn an_anchor_that_is_gone_is_an_error_the_ui_can_recover_from() {
    let f = fx();
    let cid = seed_long_chat(&f, 3, 0);
    let err = f
        .db
        .message_page(
            &cid,
            &MessageAnchor::Before {
                message_id: "no-such-message".into(),
            },
            10,
        );
    assert!(matches!(err, Err(DbError::NotFound(_))));
}

#[test]
fn reply_quote_is_built_from_the_stored_original() {
    let f = fx();
    let cid = seed_chat(&f);
    let mut orig = msg("ORIG", "are you coming tonight?", at(&f, 1), false);
    orig.sender_name = Some("Bob".into());
    ingest(&f, WA_PHONE, &[], false, orig);
    // The connector's snippet is stale on purpose: the stored text wins.
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        reply_msg("R1", "yes!", 2, &f, json!({ "remote_id": "ORIG", "snippet": "old text" })),
    );
    let list = newest(&f.db, &cid, 10).unwrap();
    let reply = list.iter().find(|m| m.remote_id.as_deref() == Some("R1")).unwrap();
    let p = reply.reply.as_ref().expect("resolved reply");
    assert!(p.available);
    assert_eq!(p.snippet, "are you coming tonight?");
    assert_eq!(p.sender_name.as_deref(), Some("Bob"));
    assert!(!p.from_me);
    let orig_row = list.iter().find(|m| m.remote_id.as_deref() == Some("ORIG")).unwrap();
    assert_eq!(p.message_id.as_deref(), Some(orig_row.id.as_str()));
    assert!(orig_row.reply.is_none());
}

#[test]
fn reply_to_own_message_is_you_and_media_gets_a_label() {
    let f = fx();
    let cid = seed_chat(&f);
    let mut photo = msg("PHOTO", "[image]", at(&f, 1), true);
    photo.metadata = json!({ "id": "PHOTO", "media_type": "image", "thumbnail_path": "/cache/t.jpg" });
    ingest(&f, WA_PHONE, &[], false, photo);
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        reply_msg("R1", "nice", 2, &f, json!({ "remote_id": "PHOTO" })),
    );
    let list = newest(&f.db, &cid, 10).unwrap();
    let p = list
        .iter()
        .find(|m| m.remote_id.as_deref() == Some("R1"))
        .and_then(|m| m.reply.clone())
        .unwrap();
    assert!(p.from_me);
    assert_eq!(p.sender_name.as_deref(), Some("You"));
    assert_eq!(p.snippet, ""); // captionless: the UI words it "📷 Photo"
    assert_eq!(p.media_type.as_deref(), Some("image"));
    assert_eq!(p.thumbnail_path.as_deref(), Some("/cache/t.jpg"));
}

#[test]
fn reply_outside_the_loaded_window_still_resolves() {
    let f = fx();
    let cid = seed_chat(&f);
    ingest(&f, WA_PHONE, &[], true, msg("OLD", "from long ago", at(&f, 1), false));
    for i in 0..5 {
        ingest(&f, WA_PHONE, &[], true, msg(&format!("F{i}"), "filler", at(&f, 10 + i), false));
    }
    ingest(
        &f,
        WA_PHONE,
        &[],
        true,
        reply_msg("R1", "late answer", 100, &f, json!({ "remote_id": "OLD" })),
    );
    let list = newest(&f.db, &cid, 3).unwrap();
    assert_eq!(list.len(), 3);
    assert!(!list.iter().any(|m| m.remote_id.as_deref() == Some("OLD")));
    let p = list.last().unwrap().reply.clone().unwrap();
    assert!(p.available);
    assert_eq!(p.snippet, "from long ago");
}

#[test]
fn missing_original_falls_back_to_the_connector_snippet() {
    let f = fx();
    let cid = seed_chat(&f);
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        reply_msg(
            "R1",
            "ok",
            2,
            &f,
            json!({ "remote_id": "GONE", "snippet": "what time?", "sender": WA_PHONE }),
        ),
    );
    ingest(
        &f,
        WA_PHONE,
        &[],
        false,
        reply_msg(
            "R2",
            "ok",
            3,
            &f,
            json!({ "remote_id": "GONE2", "media_type": "video", "from_me": true }),
        ),
    );
    let list = newest(&f.db, &cid, 10).unwrap();
    let a = list[0].reply.clone().unwrap();
    assert!(!a.available);
    assert_eq!(a.message_id, None);
    assert_eq!(a.snippet, "what time?");
    let b = list[1].reply.clone().unwrap();
    assert_eq!(b.snippet, "");
    assert_eq!(b.media_type.as_deref(), Some("video"));
    assert_eq!(b.sender_name.as_deref(), Some("You"));
}

#[test]
fn later_report_adds_the_reply_link_to_a_stored_message() {
    let f = fx();
    let cid = seed_chat(&f);
    ingest(&f, WA_PHONE, &[], true, msg("ORIG", "q", at(&f, 1), false));
    ingest(&f, WA_PHONE, &[], true, msg("R1", "a", at(&f, 2), false));
    assert!(newest(&f.db, &cid, 10).unwrap()[1].reply.is_none());
    // History repair pass: same message again, now with the fact.
    let out = ingest(
        &f,
        WA_PHONE,
        &[],
        true,
        reply_msg("R1", "a", 2, &f, json!({ "remote_id": "ORIG" })),
    );
    assert_eq!(out.kind, IngestKind::Duplicate);
    let list = newest(&f.db, &cid, 10).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].reply.clone().unwrap().snippet, "q");
    // The chat row is untouched by a metadata-only report.
    assert_eq!(conv(&f, WA_PHONE).last_message_preview.as_deref(), Some("a"));
}

#[test]
fn reply_target_gives_the_connector_remote_id_and_group_author() {
    let f = fx();
    f.db.apply_conversation_event(&f.account, &conv_ev(WA_GROUP, Some(json!({}))))
        .unwrap();
    let cid = conv(&f, WA_GROUP).id;
    let mut orig = msg("GM1", "hello all", at(&f, 1), false);
    orig.sender_id = Some(WA_PHONE.into());
    orig.sender_name = Some("Samah".into());
    ingest(&f, WA_GROUP, &[], false, orig);
    let local = newest(&f.db, &cid, 10).unwrap()[0].id.clone();
    let t = f.db.reply_target(&local).unwrap();
    assert_eq!(t.remote_id, "GM1");
    assert_eq!(t.sender.as_deref(), Some(WA_PHONE));
    assert_eq!(t.conversation_id, cid);
    assert_eq!(t.meta["snippet"], "hello all");
    assert_eq!(t.meta["sender_name"], "Samah");
    assert_eq!(t.meta["from_me"], false);

    // A message that has no remote id yet cannot be replied to.
    let pending = local_send(&f, &cid, "still sending", 5);
    assert!(f.db.reply_target(&pending.id).is_err());
}

#[test]
fn sent_reply_keeps_its_link_when_the_echo_arrives_first_or_thinner() {
    let f = fx();
    let cid = seed_chat(&f);
    ingest(&f, WA_PHONE, &[], false, msg("ORIG", "question", at(&f, 1), false));
    let orig_local = newest(&f.db, &cid, 10).unwrap()[0].id.clone();
    let target = f.db.reply_target(&orig_local).unwrap();

    // The reply is stored locally with the link and shows it right away.
    let mut sent = Message {
        id: Uuid::new_v4().to_string(),
        conversation_id: cid.clone(),
        remote_id: None,
        sender_id: None,
        sender_name: Some("You".into()),
        direction: MessageDirection::Outbound,
        body: "answer".into(),
        timestamp: at(&f, 2),
        status: MessageStatus::Pending,
        metadata: json!({ "reply_to": target.meta }),
        starred: false,
        pinned: false,
        reactions: Vec::new(),
        reply: None,
    };
    f.db.insert_message(&sent).unwrap();
    f.db.resolve_reply(&mut sent);
    assert_eq!(sent.reply.as_ref().unwrap().snippet, "question");

    // The echo wins the race, with text WhatsApp normalised (so it is not adopted into the
    // pending row) and a bare `remote_id` link.
    let echo = {
        let mut m = msg("WA2", "answer (edited by server)", at(&f, 2), true);
        m.metadata = json!({ "id": "WA2", "text": "answer", "reply_to": { "remote_id": "ORIG" } });
        m
    };
    ingest(&f, WA_PHONE, &[], false, echo);
    // ... but the later send ack finds it and drops the local duplicate.
    match f.db.reconcile_send_ok(Some(&f.account), &sent.id, "WA2").unwrap() {
        SendReconcile::Removed { .. } => {}
        other => panic!("{other:?}"),
    }
    let list = newest(&f.db, &cid, 10).unwrap();
    assert_eq!(list.len(), 2);
    let kept = list.iter().find(|m| m.remote_id.as_deref() == Some("WA2")).unwrap();
    let p = kept.reply.clone().unwrap();
    assert_eq!(p.snippet, "question");
    assert_eq!(kept.metadata["reply_to"]["from_me"], false);

    // Adoption path: the local row survives with its own (fuller) link.
    let mut second = Message { id: Uuid::new_v4().to_string(), body: "again".into(), timestamp: at(&f, 3), ..sent.clone() };
    second.remote_id = None;
    second.reply = None;
    f.db.insert_message(&second).unwrap();
    let echo2 = {
        let mut m = msg("WA3", "again", at(&f, 3), true);
        m.metadata = json!({ "id": "WA3", "reply_to": { "remote_id": "ORIG" } });
        m
    };
    let out = ingest(&f, WA_PHONE, &[], false, echo2);
    assert_eq!(out.kind, IngestKind::Adopted);
    let adopted = out.message.unwrap();
    assert_eq!(adopted.reply.unwrap().snippet, "question");
}

#[test]
fn merging_reply_facts_keeps_known_fields() {
    let merged = merge_json_objects(
        json!({ "reply_to": { "remote_id": "A", "snippet": "kept", "from_me": true } }),
        json!({ "reply_to": { "remote_id": "A", "sender": "x@s.whatsapp.net" } }),
    );
    assert_eq!(merged["reply_to"]["snippet"], "kept");
    assert_eq!(merged["reply_to"]["sender"], "x@s.whatsapp.net");
    assert_eq!(merged["reply_to"]["from_me"], true);
}

#[test]
fn contact_picker_rows_carry_saved_flag_and_chat_facts() {
    let f = fx();
    let other = "15550002222@s.whatsapp.net";
    f.db.upsert_contact_flagged(&f.account, WA_PHONE, "Ann", Some(true)).unwrap();
    f.db.upsert_contact_flagged(&f.account, other, "Group Only", Some(false)).unwrap();
    // Re-sync with the same facts changes nothing; a flipped fact is stored.
    f.db.upsert_contact_flagged(&f.account, other, "Group Only", Some(false)).unwrap();
    f.db.apply_conversation_event(&f.account, &conv_ev(WA_PHONE, Some(json!({ "contact": "Ann" }))))
        .unwrap();

    let rows = f.db.list_contacts(&f.account).unwrap();
    let ann = rows.iter().find(|c| c.remote_id == WA_PHONE).unwrap();
    let go = rows.iter().find(|c| c.remote_id == other).unwrap();
    assert_eq!(ann.metadata["saved"], json!(true));
    assert_eq!(ann.metadata["has_chat"], json!(true));
    assert_eq!(go.metadata["saved"], json!(false));
    assert_eq!(go.metadata["has_chat"], json!(false));

    f.db.upsert_contact_flagged(&f.account, other, "Group Only", Some(true)).unwrap();
    let rows = f.db.list_contacts(&f.account).unwrap();
    assert_eq!(rows.iter().find(|c| c.remote_id == other).unwrap().metadata["saved"], json!(true));
    // A sync without the fact leaves the stored one alone.
    f.db.upsert_contact(&f.account, other, "Renamed").unwrap();
    let rows = f.db.list_contacts(&f.account).unwrap();
    let go = rows.iter().find(|c| c.remote_id == other).unwrap();
    assert_eq!(go.display_name, "Renamed");
    assert_eq!(go.metadata["saved"], json!(true));
}

fn change(f: &Fx, remote: &str, target: &str, c: super::MessageChange) -> super::chat::ChangeOutcome {
    f.db
        .apply_message_change(&f.account, remote, &[], target, &c)
        .unwrap()
}

fn by_remote(f: &Fx, remote: &str, id: &str) -> Option<Message> {
    listed(f, remote)
        .into_iter()
        .find(|m| m.remote_id.as_deref() == Some(id))
}

#[test]
fn an_edit_replaces_the_text_marks_it_and_follows_the_preview() {
    let f = fx();
    ingest(&f, WA_PHONE, &[], false, msg("M1", "first", at(&f, 1), true));
    ingest(&f, WA_PHONE, &[], false, msg("M2", "teh typo", at(&f, 2), true));
    let edit = |text: &str, secs| super::MessageChange::Edited {
        text: text.into(),
        at: at(&f, secs),
    };

    let out = change(&f, WA_PHONE, "M2", edit("the typo", 60));
    let SendReconcile::Updated { message, .. } = out.message else {
        panic!("expected an updated message");
    };
    assert_eq!(message.body, "the typo");
    assert!(message.metadata["edited_at"].is_string());
    assert_eq!(out.conversation.unwrap().last_message_preview.as_deref(), Some("the typo"));
    assert_eq!(conv(&f, WA_PHONE).last_message_at, Some(at(&f, 2)), "chat time never moves");

    let again = change(&f, WA_PHONE, "M2", edit("the typo", 60));
    assert!(matches!(again.message, SendReconcile::Nothing), "re-applied fact is a no-op");
    let older = change(&f, WA_PHONE, "M2", edit("stale", 30));
    assert!(matches!(older.message, SendReconcile::Nothing));
    assert_eq!(by_remote(&f, WA_PHONE, "M2").unwrap().body, "the typo");

    let out = change(&f, WA_PHONE, "M1", edit("first, edited", 90));
    assert!(matches!(out.message, SendReconcile::Updated { .. }));
    assert!(out.conversation.is_none(), "an older message does not own the preview");
    assert_eq!(conv(&f, WA_PHONE).last_message_preview.as_deref(), Some("the typo"));

    let unknown = change(&f, WA_PHONE, "NOPE", edit("x", 99));
    assert!(matches!(unknown.message, SendReconcile::Nothing));
}

#[test]
fn a_revoke_leaves_a_tombstone_that_a_later_sync_cannot_refill() {
    let f = fx();
    let mut photo = msg("P1", "look", at(&f, 1), false);
    photo.metadata = json!({"id": "P1", "media_type": "image", "media_path": "/c/p1.jpg"});
    ingest(&f, WA_GROUP, &[], false, photo.clone());
    f.db
        .apply_reactions(
            &f.account,
            WA_GROUP,
            &[],
            &[react("P1", "me", "You", "👍", at(&f, 2), true)],
        )
        .unwrap();

    let out = change(&f, WA_GROUP, "P1", super::MessageChange::Revoked { at: at(&f, 5) });
    let SendReconcile::Updated { message, .. } = out.message else {
        panic!("expected an updated message");
    };
    assert_eq!(message.body, "");
    assert!(super::is_revoked(&message.metadata));
    assert!(message.metadata.get("media_path").is_none());
    assert_eq!(
        out.conversation.unwrap().last_message_preview.as_deref(),
        Some("This message was deleted")
    );
    let stored = by_remote(&f, WA_GROUP, "P1").unwrap();
    assert!(stored.reactions.is_empty(), "reactions go with the content");
    assert_eq!(stored.timestamp, at(&f, 1), "the tombstone keeps its place");

    ingest(&f, WA_GROUP, &[], true, photo);
    let stored = by_remote(&f, WA_GROUP, "P1").unwrap();
    assert_eq!(stored.body, "");
    assert!(stored.metadata.get("media_type").is_none());

    let edit = super::MessageChange::Edited { text: "back".into(), at: at(&f, 9) };
    assert!(matches!(change(&f, WA_GROUP, "P1", edit).message, SendReconcile::Nothing));
    let again = super::MessageChange::Revoked { at: at(&f, 6) };
    assert!(matches!(change(&f, WA_GROUP, "P1", again).message, SendReconcile::Nothing));
}

#[test]
fn delete_for_me_removes_the_row_for_good() {
    let f = fx();
    ingest(&f, WA_PHONE, &[], false, msg("M1", "keep", at(&f, 1), false));
    ingest(&f, WA_PHONE, &[], false, msg("M2", "drop me", at(&f, 2), false));
    let local_id = by_remote(&f, WA_PHONE, "M2").unwrap().id;

    let out = change(&f, WA_PHONE, "M2", super::MessageChange::DeletedForMe);
    match out.message {
        SendReconcile::Removed { message_id, .. } => assert_eq!(message_id, local_id),
        other => panic!("expected removal, got {other:?}"),
    }
    assert_eq!(out.conversation.unwrap().last_message_preview.as_deref(), Some("keep"));
    assert!(by_remote(&f, WA_PHONE, "M2").is_none());

    let resync = ingest(&f, WA_PHONE, &[], true, msg("M2", "drop me", at(&f, 2), false));
    assert_eq!(resync.kind, IngestKind::Duplicate);
    assert!(by_remote(&f, WA_PHONE, "M2").is_none(), "a later sync does not bring it back");

    let twice = change(&f, WA_PHONE, "M2", super::MessageChange::DeletedForMe);
    assert!(matches!(twice.message, SendReconcile::Nothing));

    let early = change(&f, WA_PHONE, "M3", super::MessageChange::DeletedForMe);
    assert!(matches!(early.message, SendReconcile::Nothing));
    ingest(&f, WA_PHONE, &[], false, msg("M3", "late arrival", at(&f, 3), false));
    assert!(by_remote(&f, WA_PHONE, "M3").is_none(), "deleted before it arrived");

    let none = f
        .db
        .apply_message_change(&f.account, "unknown@s.whatsapp.net", &[], "M1", &super::MessageChange::DeletedForMe)
        .unwrap();
    assert!(matches!(none.message, SendReconcile::Nothing));
}

#[test]
fn change_facts_parse_from_the_connector_wire_shape() {
    let parse = |v: Value| serde_json::from_value::<super::MessageChange>(v).unwrap();
    assert_eq!(
        parse(json!({"kind": "edited", "text": "x", "at": "2026-01-01T00:00:00+00:00"})),
        super::MessageChange::Edited {
            text: "x".into(),
            at: "2026-01-01T00:00:00Z".parse().unwrap()
        }
    );
    assert!(matches!(
        parse(json!({"kind": "revoked", "at": "2026-01-01T00:00:00.123Z"})),
        super::MessageChange::Revoked { .. }
    ));
    assert_eq!(parse(json!({"kind": "deleted_for_me"})), super::MessageChange::DeletedForMe);
}

#[test]
fn a_group_sender_resolves_to_their_direct_chat_by_jid_or_alias_and_nothing_is_created() {
    let f = fx();
    ingest(&f, WA_LID, &[], false, msg("x1", "hello", at(&f, 10), false));
    let mut ev = conv_ev(WA_PHONE, Some(json!({ "push": "Pat" })));
    ev.alt_remote_ids = vec![WA_LID.into()];
    f.db.apply_conversation_event(&f.account, &ev).unwrap();
    ingest(&f, WA_GROUP, &[], false, msg("g1", "hi all", at(&f, 20), false));
    let chat = conv(&f, WA_PHONE).id;
    let before = f.db.count_conversations(None, None, None, false).unwrap();

    for sender in [WA_PHONE, WA_LID] {
        let found = f.db.sender_contact(&f.account, sender).unwrap();
        assert_eq!(found.conversation.map(|c| c.id), Some(chat.clone()), "{sender}");
    }

    let stranger = "15550009999@s.whatsapp.net";
    f.db.upsert_contact(&f.account, stranger, "Robin").unwrap();
    let found = f.db.sender_contact(&f.account, stranger).unwrap();
    assert!(found.conversation.is_none());
    assert_eq!(found.contact.map(|c| c.display_name).as_deref(), Some("Robin"));
    assert!(
        f.db.sender_contact(&f.account, WA_GROUP).unwrap().conversation.is_none(),
        "a group is not a direct chat"
    );
    assert_eq!(f.db.count_conversations(None, None, None, false).unwrap(), before);
}

#[test]
fn a_caption_from_a_later_report_replaces_the_placeholder_body() {
    let f = fx();
    let mut first = msg("R1", "[video]", at(&f, 10), false);
    first.metadata = json!({ "id": "R1", "text": "[video]", "media_type": "video" });
    ingest(&f, WA_GROUP, &[], false, first);

    // WhatsApp reported the video before its caption; the caption arrives with a later report.
    let mut later = msg("R1", "3 BHK, monthly", at(&f, 10), false);
    later.metadata = json!({ "id": "R1", "text": "3 BHK, monthly", "media_type": "video", "filename": "v.mp4" });
    let out = ingest(&f, WA_GROUP, &[], false, later);
    assert_eq!(out.kind, IngestKind::Duplicate);

    let c = conv(&f, WA_GROUP);
    let stored = newest(&f.db, &c.id, 10).unwrap();
    assert_eq!(stored[0].body, "3 BHK, monthly");
    assert_eq!(stored[0].metadata["media_type"], "video", "media facts still merge");
    assert_eq!(c.last_message_preview.as_deref(), Some("3 BHK, monthly"));
}

#[test]
fn media_facts_replace_an_old_text_label() {
    let f = fx();
    let mut first = msg("T1", "Photo: harbour", at(&f, 10), false);
    first.metadata = json!({ "id": "T1", "text": "Photo: harbour" });
    ingest(&f, WA_GROUP, &[], false, first);

    let mut later = msg("T1", "harbour", at(&f, 10), false);
    later.metadata = json!({ "id": "T1", "text": "harbour", "media_type": "image" });
    ingest(&f, WA_GROUP, &[], true, later);

    let c = conv(&f, WA_GROUP);
    let stored = newest(&f.db, &c.id, 10).unwrap();
    assert_eq!(stored[0].body, "harbour");
    assert_eq!(stored[0].metadata["media_type"], "image");
}

#[test]
fn stored_unknown_bodies_are_repaired_from_the_caption() {
    let dir = tempfile::tempdir().unwrap();
    let account = {
        let db = Database::open(dir.path()).unwrap();
        let account = db.create_account("whatsapp", "WA").unwrap().id;
        let mut m = msg("R1", "unknown", Utc::now(), false);
        m.metadata = json!({ "id": "R1", "text": "3 BHK, monthly", "preview": "3 BHK, monthly" });
        let preview = message_preview(&m.body, &m.metadata);
        db.ingest_message(&account, WA_GROUP, &[], false, m, &preview, "Sender")
            .unwrap();
        let mut empty = msg("R2", "unknown", Utc::now() + Duration::seconds(5), false);
        empty.metadata = json!({ "id": "R2", "text": "unknown", "preview": "unknown" });
        let preview = message_preview(&empty.body, &empty.metadata);
        db.ingest_message(&account, WA_PHONE, &[], false, empty, &preview, "Sender")
            .unwrap();
        account
    };

    let db = Database::open(dir.path()).unwrap();
    let c = db
        .get_conversation_by_remote(&account, WA_GROUP)
        .unwrap()
        .unwrap();
    let stored: Vec<String> = newest(&db, &c.id, 10)
        .unwrap()
        .into_iter()
        .map(|m| m.body)
        .collect();
    assert_eq!(stored, vec!["3 BHK, monthly".to_string()]);
    assert_eq!(c.last_message_preview.as_deref(), Some("3 BHK, monthly"));

    // A message with no caption keeps no placeholder: blank, like any bodyless message.
    let direct = db
        .get_conversation_by_remote(&account, WA_PHONE)
        .unwrap()
        .unwrap();
    let blank = newest(&db, &direct.id, 10).unwrap();
    assert_eq!(blank[0].body, "");
}

// ---------------------------------------------------------------------------------------------
// Polls: a vote is folded into the poll message, and replaying it changes nothing (R9)
// ---------------------------------------------------------------------------------------------

fn poll_msg(
    fx: &Fx,
    remote: &str,
    poll_id: &str,
    question: &str,
    options: &[(&str, &str)],
    multiple: bool,
    secs: i64,
) {
    let mut m = msg(poll_id, question, at(fx, secs), true);
    let opts: Vec<Value> = options
        .iter()
        .map(|(id, text)| json!({ "id": id, "text": text, "votes": 0, "voters": [], "mine": false }))
        .collect();
    m.metadata = json!({
        "media_type": "poll",
        "question": question,
        "poll": { "question": question, "multiple": multiple, "options": opts },
    });
    ingest(fx, remote, &[], false, m);
}

fn vote(fx: &Fx, remote: &str, poll_id: &str, voter: &str, selected: &[&str]) -> super::chat::PollOutcome {
    vote_named(fx, remote, poll_id, voter, voter, selected)
}

fn vote_named(
    fx: &Fx,
    remote: &str,
    poll_id: &str,
    voter: &str,
    name: &str,
    selected: &[&str],
) -> super::chat::PollOutcome {
    fx.db
        .apply_poll_change(
            &fx.account,
            remote,
            &[],
            poll_id,
            None,
            Some(&crate::db::PollVoteFact {
                voter_id: voter.into(),
                voter_name: Some(name.into()),
                selected: selected.iter().map(|s| s.to_string()).collect(),
            }),
        )
        .unwrap()
}

/// The stored poll of one message, as the UI reads it.
fn stored_poll(fx: &Fx, remote: &str, poll_id: &str) -> crate::models::PollData {
    let c = conv(fx, remote);
    let m = newest(&fx.db, &c.id, 50)
        .unwrap()
        .into_iter()
        .find(|m| m.remote_id.as_deref() == Some(poll_id))
        .expect("poll message is stored");
    serde_json::from_value(m.metadata.get("poll").cloned().unwrap_or_default()).unwrap()
}

fn counts(poll: &crate::models::PollData) -> Vec<u32> {
    poll.options.iter().map(|o| o.votes).collect()
}

fn three_options(fx: &Fx) {
    poll_msg(
        fx,
        WA_PHONE,
        "P1",
        "Where shall we eat?",
        &[("h1", "Pizza"), ("h2", "Sushi"), ("h3", "Tacos")],
        false,
        10,
    );
}

#[test]
fn a_poll_message_stores_its_question_and_options() {
    let fx = fx();
    three_options(&fx);
    let poll = stored_poll(&fx, WA_PHONE, "P1");
    assert_eq!(poll.question, "Where shall we eat?");
    assert_eq!(poll.options.len(), 3);
    assert_eq!(counts(&poll), vec![0, 0, 0]);
    assert!(!poll.multiple);
    assert_eq!(
        conv(&fx, WA_PHONE).last_message_preview.as_deref(),
        Some("Poll: Where shall we eat?"),
        "the chat preview names the poll"
    );
}

#[test]
fn a_first_vote_counts_once_and_names_its_voter() {
    let fx = fx();
    three_options(&fx);
    let out = vote_named(&fx, WA_PHONE, "P1", "ann@s.whatsapp.net", "Ann", &["h2"]);
    assert!(out.changed);
    let poll = stored_poll(&fx, WA_PHONE, "P1");
    assert_eq!(counts(&poll), vec![0, 1, 0]);
    assert_eq!(poll.options[1].voters[0].name.as_deref(), Some("Ann"));
    assert!(!poll.options[1].mine, "a vote by a contact is not mine");
}

#[test]
fn replaying_the_same_vote_changes_nothing() {
    let fx = fx();
    three_options(&fx);
    vote(&fx, WA_PHONE, "P1", "ann@s.whatsapp.net", &["h1"]);
    let out = vote(&fx, WA_PHONE, "P1", "ann@s.whatsapp.net", &["h1"]);
    assert!(!out.changed, "a replayed vote reports no change");
    assert_eq!(counts(&stored_poll(&fx, WA_PHONE, "P1")), vec![1, 0, 0]);
}

#[test]
fn a_changed_vote_moves_instead_of_adding_one() {
    let fx = fx();
    three_options(&fx);
    vote(&fx, WA_PHONE, "P1", "ann@s.whatsapp.net", &["h1"]);
    vote(&fx, WA_PHONE, "P1", "ann@s.whatsapp.net", &["h3"]);
    let poll = stored_poll(&fx, WA_PHONE, "P1");
    assert_eq!(counts(&poll), vec![0, 0, 1]);
    assert_eq!(poll.options[0].voters.len(), 0);
}

#[test]
fn a_multiple_select_vote_counts_on_every_option_it_picked() {
    let fx = fx();
    poll_msg(
        &fx,
        WA_PHONE,
        "P2",
        "Pick the cakes",
        &[("c1", "Chocolate"), ("c2", "Lemon"), ("c3", "Cheesecake")],
        true,
        10,
    );
    vote(&fx, WA_PHONE, "P2", "ann@s.whatsapp.net", &["c1", "c2"]);
    let poll = stored_poll(&fx, WA_PHONE, "P2");
    assert!(poll.multiple);
    assert_eq!(counts(&poll), vec![1, 1, 0]);
}

#[test]
fn my_own_vote_is_marked_mine() {
    let fx = fx();
    three_options(&fx);
    vote_named(&fx, WA_PHONE, "P1", "me", "You", &["h1"]);
    let poll = stored_poll(&fx, WA_PHONE, "P1");
    assert_eq!(counts(&poll), vec![1, 0, 0]);
    assert!(poll.options[0].mine);
    assert!(!poll.options[1].mine);
}

#[test]
fn clearing_a_vote_removes_it() {
    let fx = fx();
    three_options(&fx);
    vote(&fx, WA_PHONE, "P1", "ann@s.whatsapp.net", &["h2"]);
    let out = vote(&fx, WA_PHONE, "P1", "ann@s.whatsapp.net", &[]);
    assert!(out.changed);
    assert_eq!(counts(&stored_poll(&fx, WA_PHONE, "P1")), vec![0, 0, 0]);
}

#[test]
fn a_vote_that_arrives_before_the_poll_is_dropped_safely() {
    let fx = fx();
    three_options(&fx);
    let out = vote(&fx, WA_PHONE, "P9", "ann@s.whatsapp.net", &["h1"]);
    assert!(!out.changed, "no poll message to fold into");
    assert!(out.message.is_none());
    let stored: Vec<String> = newest(&fx.db, &conv(&fx, WA_PHONE).id, 50)
        .unwrap()
        .into_iter()
        .map(|m| m.body)
        .collect();
    assert_eq!(stored.len(), 1, "the vote did not become a message");
}

#[test]
fn an_edited_poll_keeps_the_votes_already_folded() {
    let fx = fx();
    three_options(&fx);
    vote(&fx, WA_PHONE, "P1", "ann@s.whatsapp.net", &["h1"]);
    let definition = crate::models::PollData {
        question: "Where shall we eat tonight?".into(),
        multiple: true,
        options: vec![
            crate::models::PollOptionData { id: "h1".into(), text: "Pizza place".into(), ..Default::default() },
            crate::models::PollOptionData { id: "h2".into(), text: "Sushi".into(), ..Default::default() },
            crate::models::PollOptionData { id: "h4".into(), text: "Noodles".into(), ..Default::default() },
        ],
    };
    let out = fx
        .db
        .apply_poll_change(&fx.account, WA_PHONE, &[], "P1", Some(&definition), None)
        .unwrap();
    assert!(out.changed);
    let poll = stored_poll(&fx, WA_PHONE, "P1");
    assert_eq!(poll.question, "Where shall we eat tonight?");
    assert!(poll.multiple);
    assert_eq!(counts(&poll), vec![1, 0, 0], "the vote follows its option id");
    assert_eq!(
        poll.options.iter().map(|o| o.text.as_str()).collect::<Vec<_>>(),
        vec!["Pizza place", "Sushi", "Noodles"],
        "a removed option is gone, a new one starts empty"
    );
    assert_eq!(poll.options[0].voters[0].id, "ann@s.whatsapp.net");
}

// ---------------------------------------------------------------------------------------------
// Group chats and the @mentions in their previews
// ---------------------------------------------------------------------------------------------

const MEMBER: &str = "628111111111@s.whatsapp.net";

fn mention_msg(id: &str, body: &str, ts: DateTime<Utc>, mentions: Value) -> Message {
    let mut m = msg(id, body, ts, false);
    m.metadata = json!({ "id": id, "text": body, "mentions": mentions });
    m
}

#[test]
fn a_group_with_no_messages_is_still_listed() {
    let f = fx();
    // The connector reports a joined group before anyone posts in it.
    f.db.apply_conversation_event(
        &f.account,
        &ConversationEvent {
            remote_id: WA_GROUP.into(),
            names: names(json!({ "subject": "Community" })),
            conversation_type: Some(ConversationType::Group),
            ..Default::default()
        },
    )
    .unwrap();
    let listed = f.db.list_conversations(Some(&f.account), None, None, false, 0, 30).unwrap();
    let group = listed.iter().find(|c| c.remote_id == WA_GROUP).expect("the group is listed");
    assert_eq!(group.title, "Community");
    assert_eq!(group.last_message_at, None);
    assert_eq!(group.last_message_preview, None);
}

#[test]
fn a_group_preview_shows_the_name_a_mention_names() {
    let f = fx();
    f.db.upsert_contact(&f.account, MEMBER, "Sarah Chen").unwrap();
    let m = mention_msg(
        "M1",
        "@628111111111 are we still on?",
        at(&f, 10),
        json!([{ "token": "628111111111", "jid": MEMBER }]),
    );
    ingest(&f, WA_GROUP, &[], false, m);
    assert_eq!(
        conv(&f, WA_GROUP).last_message_preview.as_deref(),
        Some("@Sarah Chen are we still on?")
    );
}

#[test]
fn a_mention_nobody_known_names_keeps_its_number() {
    let f = fx();
    let m = mention_msg(
        "M1",
        "ask @628999999999 about it",
        at(&f, 10),
        json!([{ "token": "628999999999", "jid": "628999999999@s.whatsapp.net" }]),
    );
    ingest(&f, WA_GROUP, &[], false, m);
    assert_eq!(
        conv(&f, WA_GROUP).last_message_preview.as_deref(),
        Some("ask @628999999999 about it")
);
}

#[test]
fn a_new_account_is_pending_until_its_login_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let kept = db.create_account("whatsapp", "Old").unwrap().id;
    let new = db.create_account("telegram", "New").unwrap().id;
    db.mark_setup_pending(&new).unwrap();

    // Only the account still being set up is listed as abandoned; existing accounts are safe.
    assert_eq!(db.setup_pending_account_ids().unwrap(), vec![new.clone()]);

    // A failed or half-finished login leaves it pending.
    db.update_account_status(&new, AccountStatus::AwaitingAuth).unwrap();
    assert_eq!(db.setup_pending_account_ids().unwrap(), vec![new.clone()]);

    // The first successful login keeps the account for good.
    db.update_account_status(&new, AccountStatus::Connected).unwrap();
    assert!(db.setup_pending_account_ids().unwrap().is_empty());
    assert!(db.get_account(&new).unwrap().metadata.get(SETUP_PENDING).is_none());
    assert!(db.get_account(&kept).is_ok());
}

#[test]
fn a_telegram_folder_lists_and_counts_only_its_chats() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let acct = db.create_account("telegram", "TG").unwrap().id;
    for (remote, title) in [("1", "Ann"), ("2", "Ben"), ("3", "Cy")] {
        db.apply_conversation_event(
            &acct,
            &ConversationEvent {
                remote_id: remote.into(),
                legacy_title: Some(title.into()),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let put = |remote: &str, ids: Value| {
        db.merge_conversation_metadata(&acct, remote, &json!({ "folder_ids": ids }))
            .unwrap();
    };
    put("1", json!(["10"]));
    put("2", json!(["10", "11"]));
    put("3", json!([]));

    let titles = |folder: Option<&str>| -> Vec<String> {
        let mut t: Vec<String> = db
            .list_conversations_in(Some(&acct), None, None, folder, false, 0, 50, &[])
            .unwrap()
            .into_iter()
            .map(|c| c.title)
            .collect();
        t.sort();
        t
    };
    assert_eq!(titles(None), ["Ann", "Ben", "Cy"]);
    assert_eq!(titles(Some("10")), ["Ann", "Ben"]);
    assert_eq!(titles(Some("11")), ["Ben"]);
    assert!(titles(Some("99")).is_empty());
    assert_eq!(
        db.count_conversations_in(Some(&acct), None, None, Some("10"), false, &[]).unwrap(),
        2
    );
    assert_eq!(
        db.count_conversations_in(Some(&acct), None, None, None, false, &[]).unwrap(),
        3
    );
}

#[test]
fn a_mention_gains_its_name_when_the_address_book_arrives() {
    let f = fx();
    let m = mention_msg(
        "M1",
        "@628111111111 ping",
        at(&f, 10),
        json!([{ "token": "628111111111", "jid": MEMBER }]),
    );
    ingest(&f, WA_GROUP, &[], false, m);
    assert_eq!(conv(&f, WA_GROUP).last_message_preview.as_deref(), Some("@628111111111 ping"));
    f.db.upsert_contact(&f.account, MEMBER, "Sarah Chen").unwrap();
    f.db.refresh_conversation_previews(&f.account).unwrap();
    assert_eq!(conv(&f, WA_GROUP).last_message_preview.as_deref(), Some("@Sarah Chen ping"));
}

#[test]
fn a_mention_of_this_account_reads_as_you_in_the_preview() {
    let f = fx();
    let m = mention_msg(
        "M1",
        "hey @15550001111 hello",
        at(&f, 10),
        json!([{ "token": "15550001111", "jid": WA_PHONE, "self": true }]),
    );
    ingest(&f, WA_GROUP, &[], false, m);
    assert_eq!(conv(&f, WA_GROUP).last_message_preview.as_deref(), Some("hey @You hello"));
}

#[test]
fn a_plain_at_sign_and_a_short_number_are_never_mentions() {
    let f = fx();
    let m = mention_msg("M1", "meet at @1234 today", at(&f, 10), json!([]));
    ingest(&f, WA_GROUP, &[], false, m);
    assert_eq!(conv(&f, WA_GROUP).last_message_preview.as_deref(), Some("meet at @1234 today"));
}

/// Everything an inbox search hands over, batch by batch.
fn search_batches(db: &Database, query: &str, accounts: Option<&[String]>) -> Vec<SearchResults> {
    let mut batches = Vec::new();
    db.search_inboxes(query, accounts, &mut |found| {
        batches.push(found);
        true
    })
    .unwrap();
    batches
}

fn message_ids(batches: &[SearchResults]) -> Vec<&str> {
    let hits = batches.iter().flat_map(|b| &b.messages);
    hits.map(|hit| hit.message.remote_id.as_deref().unwrap()).collect()
}

#[test]
fn inbox_search_gives_names_first_then_messages_newest_first() {
    let f = fx();
    f.db.upsert_contact(&f.account, WA_PHONE, "Sarah Chen").unwrap();
    f.db.upsert_contact(&f.account, "15550002222@s.whatsapp.net", "Sarah").unwrap();
    ingest(&f, WA_GROUP, &[], false, msg("exact", "Sarah", at(&f, 1), false));
    ingest(&f, WA_PHONE, &[], false, msg("mention", "Ask Sarah about it", at(&f, 2), false));
    let mut attachment = msg("attachment", "📎 Sarah.pdf", at(&f, 3), false);
    attachment.metadata["filename"] = json!("Sarah.pdf");
    ingest(&f, WA_GROUP, &[], false, attachment);
    ingest(&f, WA_GROUP, &[], false, msg("slip", "Is Sarha there?", at(&f, 4), false));
    ingest(&f, WA_GROUP, &[], false, msg("unrelated", "Completely unrelated", at(&f, 5), false));

    let found = search_batches(&f.db, "sarah", None);
    assert!(matches!(&found[0].names[..], [SearchNameHit::Contact(contact), SearchNameHit::Conversation(chat)]
        if contact.display_name == "Sarah" && chat.remote_id == WA_PHONE));
    assert!(found[0].messages.is_empty() && found[1..].iter().all(|b| b.names.is_empty()));
    assert_eq!(message_ids(&found), ["slip", "attachment", "mention", "exact"]);
    let hits = &found[1].messages;
    assert_eq!(hits.iter().map(|h| h.typo).collect::<Vec<_>>(), [true, false, false, false]);
    assert_eq!(hits[1].matched_filename.as_deref(), Some("Sarah.pdf"));

    assert_eq!(search_batches(&f.db, "sraah", None)[0].names.len(), 2);
    assert_eq!(message_ids(&search_batches(&f.db, "about sarah", None)), ["mention"]);
    assert!(message_ids(&search_batches(&f.db, "%", None)).is_empty());

    let room = conv(&f, WA_GROUP);
    let scoped = f.db.search_chat("sarah", &room.id).unwrap();
    let ids: Vec<_> = scoped.iter().map(|h| h.message.remote_id.as_deref().unwrap()).collect();
    assert_eq!(ids, ["exact", "attachment"]);
}

#[test]
fn names_that_match_equally_well_start_with_the_chat_used_last() {
    let f = fx();
    for (jid, name, secs) in [(WA_PHONE, "Sarah Able", 1), ("15550002222@s.whatsapp.net", "Sarah Zed", 2)] {
        f.db.upsert_contact(&f.account, jid, name).unwrap();
        ingest(&f, jid, &[], false, msg(name, "hello", at(&f, secs), false));
    }
    let found = search_batches(&f.db, "sarah", None);
    let chats: Vec<_> = found[0].names.iter().map(|hit| match hit {
        SearchNameHit::Conversation(chat) => chat.remote_id.as_str(),
        SearchNameHit::Contact(contact) => contact.remote_id.as_str(),
    }).collect();
    assert_eq!(chats, ["15550002222@s.whatsapp.net", WA_PHONE]);
}

/// Two inboxes with `count` messages each, a second apart, alternating between them.
fn two_long_inboxes(count: i64) -> (tempfile::TempDir, Database, [String; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let ids = ["A", "B"].map(|name| db.create_account("telegram", name).unwrap().id);
    let start = Utc::now() - Duration::days(400);
    for (n, id) in ids.iter().enumerate() {
        let inbox = db.inbox(id).unwrap();
        let conn = inbox.conn.lock();
        conn.execute("INSERT INTO conversations (id, account_id, remote_id, title) VALUES ('c' || ?1, ?1, 'r', 'Chat')", [id]).unwrap();
        conn.execute_batch("BEGIN").unwrap();
        for i in 0..count {
            let text = if i % 500 == 0 { "the needle is here" } else { "ordinary words in an ordinary message" };
            conn.execute(
                "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
                 VALUES (?1, 'c' || ?2, ?1, 'inbound', ?3, ?4)",
                params![format!("{n}-{i}"), id, text, (start + Duration::seconds(i * 2 + n as i64)).to_rfc3339()],
            ).unwrap();
        }
        conn.execute_batch("COMMIT").unwrap();
    }
    (dir, db, ids)
}

#[test]
fn a_long_search_shows_the_newest_first_and_stops_when_told() {
    let (_dir, db, ids) = two_long_inboxes(3500);
    let found = search_batches(&db, "needle", None);
    let filled: Vec<_> = found.iter().filter(|b| !b.messages.is_empty()).collect();
    assert!(filled.len() > 4, "results came in {} parts", filled.len());
    assert_eq!(message_ids(&found[1..2]), ["0-3000", "0-2500"]);
    let mut all = message_ids(&found);
    assert_eq!(all.len(), 14);
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 14, "no message twice");

    let only = search_batches(&db, "needle", Some(&ids[1..]));
    assert!(message_ids(&only).iter().all(|id| id.starts_with("1-")));
    assert_eq!(message_ids(&only).len(), 7);

    let mut calls = 0;
    db.search_inboxes("needle", None, &mut |_| {
        calls += 1;
        calls < 2
    }).unwrap();
    assert_eq!(calls, 2);

    // Enough recent matches: the old history is never read.
    let common = search_batches(&db, "ordinary", None);
    assert_eq!(common.len(), 3, "names, then one page of each inbox");
    assert!(common.iter().all(|b| b.messages.len() <= 100));
}

#[test]
fn inbox_search_walks_the_time_index() {
    let (_dir, db, ids) = two_long_inboxes(1);
    let inbox = db.inbox(&ids[0]).unwrap();
    let conn = inbox.conn.lock();
    for from in ["", "AND (unixepoch(timestamp, 'subsec'), id) < (1.0, 'x')"] {
        let plan: Vec<String> = conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT id, body FROM messages WHERE unixepoch(timestamp, 'subsec') IS NOT NULL {from}
                 ORDER BY unixepoch(timestamp, 'subsec') DESC, id DESC LIMIT 1000"
            ))
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(plan.iter().any(|s| s.contains("idx_messages_epoch")), "{plan:?}");
        assert!(!plan.iter().any(|s| s.contains("TEMP B-TREE")), "{plan:?}");
    }
}

#[test]
fn alias_lookup_only_reads_chats_that_have_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let account = db.create_account("telegram", "TG").unwrap().id;
    let path = dir
        .path()
        .join("accounts")
        .join(&account)
        .join("inbox.sqlite");
    let conn = super::cipher::open(&path, &super::inbox_db_purpose(&account)).unwrap();
    let sql = format!(
        "EXPLAIN QUERY PLAN SELECT id FROM conversations WHERE {}",
        super::chat::ALIAS_FILTER
    );
    let plan: Vec<String> = conn
        .prepare(&sql)
        .unwrap()
        .query_map(rusqlite::params![account, "x"], |r| r.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    // Without this index every unknown chat parses the metadata of every stored chat.
    assert!(
        plan.iter()
            .any(|step| step.contains("idx_conversations_aliased")),
        "{plan:?}"
    );
}

#[test]
fn a_shared_post_preview_names_the_post_instead_of_its_link() {
    let url = "https://www.instagram.com/reel/AbCdE12345/";
    let meta = json!({"media_type": "video", "share_url": url, "share_kind": "reel", "share_author": "someone"});
    assert_eq!(message_preview(url, &meta), "🎬 Reel from @someone");
    assert_eq!(
        message_preview(&format!("look at this\n{url}"), &meta),
        "look at this"
    );
}

// ---- SQLCipher at rest ---------------------------------------------------------------

fn plaintext_inbox_with_messages(path: &std::path::Path, account: &str, count: i64) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let conn = Connection::open(path).unwrap();
    super::schema::migrate_inbox(&conn).unwrap();
    conn.execute(
        "INSERT INTO conversations (id, account_id, remote_id, title) VALUES ('c1', ?1, 'r@x', 'Chat')",
        params![account],
    )
    .unwrap();
    for i in 0..count {
        conn.execute(
            "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
             VALUES (?1, 'c1', ?2, 'inbound', ?3, ?4)",
            params![
                format!("m{i}"),
                format!("r{i}"),
                format!("secret body {i}"),
                Utc::now().to_rfc3339()
            ],
        )
        .unwrap();
    }
}

fn add_secret_message(path: &std::path::Path, account: &str) {
    let conn = super::cipher::open(path, &super::inbox_db_purpose(account)).unwrap();
    conn.execute(
        "INSERT INTO conversations (id, account_id, remote_id, title) VALUES ('c1', ?1, 'r@x', 'Chat')",
        params![account],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
         VALUES ('m1', 'c1', 'r1', 'inbound', 'secret body 0', ?1)",
        params![Utc::now().to_rfc3339()],
    )
    .unwrap();
}

#[test]
fn core_databases_are_not_plaintext_and_only_this_install_key_opens_them() {
    let dir = tempfile::tempdir().unwrap();
    let account;
    {
        let db = Database::open(dir.path()).unwrap();
        account = db.create_account("whatsapp", "WA").unwrap().id;
    }
    let inbox = dir.path().join("accounts").join(&account).join("inbox.sqlite");
    add_secret_message(&inbox, &account);
    let app = dir.path().join("app.sqlite");
    for path in [app.as_path(), inbox.as_path()] {
        let bytes = std::fs::read(path).unwrap();
        assert_ne!(&bytes[..15], b"SQLite format 3", "{}", path.display());
    }
    let bytes = std::fs::read(&inbox).unwrap();
    assert!(
        !bytes.windows(13).any(|w| w == b"secret body 0"),
        "message text is not readable in the file"
    );
    let purpose = super::inbox_db_purpose(&account);
    assert!(!super::opens_with_data_key(&inbox, &purpose, &[9u8; 32]));
    assert!(super::opens_with_data_key(&inbox, &purpose, &[7u8; 32]));
}

#[test]
fn a_plaintext_inbox_is_encrypted_once_and_keeps_every_row() {
    let dir = tempfile::tempdir().unwrap();
    let account = "acc-legacy";
    let inbox = dir.path().join("accounts").join(account).join("inbox.sqlite");
    plaintext_inbox_with_messages(&inbox, account, 40);

    let conn = crate::db::open_test_db(&inbox, &super::inbox_db_purpose(account));
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 40);
    drop(conn);
    assert_ne!(
        std::fs::read(&inbox).unwrap()[..15],
        *b"SQLite format 3",
        "the first open seals it"
    );
    let stray = format!("{}.plaintext-bak", inbox.display());
    assert!(!std::path::Path::new(&stray).exists(), "the plaintext copy is gone");

    // A later open reads the sealed file and rewrites nothing.
    let conn = crate::db::open_test_db(&inbox, &super::inbox_db_purpose(account));
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 40, "migration is idempotent");
}

#[test]
fn an_interrupted_encryption_leaves_the_original_readable_and_the_next_start_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let account = "acc-crash";
    let inbox = dir.path().join("accounts").join(account).join("inbox.sqlite");
    plaintext_inbox_with_messages(&inbox, account, 7);
    // A crash after the encrypted copy was written leaves that copy next to the original.
    let stray = format!("{}.enc-migrating", inbox.display());
    std::fs::copy(&inbox, &stray).unwrap();

    let conn = crate::db::open_test_db(&inbox, &super::inbox_db_purpose(account));
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 7, "no row is lost across the finished migration");
    drop(conn);
    assert!(!std::path::Path::new(&stray).exists(), "the stray copy is gone");
    assert_ne!(
        std::fs::read(&inbox).unwrap()[..15],
        *b"SQLite format 3",
        "the next start completes the encryption"
    );
}

#[test]
fn a_database_with_a_key_this_install_lacks_is_reported_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let account;
    {
        let db = Database::open(dir.path()).unwrap();
        account = db.create_account("whatsapp", "WA").unwrap().id;
    }
    let inbox = dir.path().join("accounts").join(&account).join("inbox.sqlite");
    let plain = dir.path().join("plain.sqlite");
    plaintext_inbox_with_messages(&plain, &account, 3);
    std::fs::copy(&plain, &inbox).unwrap();
    super::rewrite_database(
        &inbox,
        &super::inbox_db_purpose(&account),
        None,
        &[5u8; 32],
    )
    .unwrap();
    let before = std::fs::read(&inbox).unwrap();

    let db = Database::open(dir.path()).unwrap();
    match db.inbox(&account) {
        Ok(_) => panic!("a foreign key must not open"),
        Err(e) => assert!(
            e.to_string().contains("encrypted with a key this install does not have"),
            "{e}"
        ),
    }
    assert_eq!(std::fs::read(&inbox).unwrap(), before, "the file is untouched");
}

/// Run with `cargo test --lib --release -- --ignored --nocapture a_synthetic_100mb_plaintext_inbox`.
#[test]
#[ignore]
fn a_synthetic_100mb_plaintext_inbox_reports_its_encryption_cost() {
    use std::time::Instant;
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    let account = "acc-big";
    let inbox = dir.path().join("accounts").join(account).join("inbox.sqlite");
    std::fs::create_dir_all(inbox.parent().unwrap()).unwrap();
    let body = "x".repeat(4096);
    const ROWS: i64 = 25_000;
    {
        let conn = Connection::open(&inbox).unwrap();
        super::schema::migrate_inbox(&conn).unwrap();
        conn.execute(
            "INSERT INTO conversations (id, account_id, remote_id, title) VALUES ('c1', ?1, 'r@x', 'Big')",
            params![account],
        )
        .unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        for i in 0..ROWS {
            tx.execute(
                "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
                 VALUES (?1, 'c1', ?2, 'inbound', ?3, ?4)",
                params![format!("m{i}"), format!("r{i}"), body, Utc::now().to_rfc3339()],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let size = std::fs::metadata(&inbox).unwrap().len();
    let plain_copy = dir.path().join("plain-copy.sqlite");
    std::fs::copy(&inbox, &plain_copy).unwrap();
    let started = Instant::now();
    {
        let conn = crate::db::open_test_db(&inbox, &super::inbox_db_purpose(account));
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, ROWS);
    }
    let migrate = started.elapsed();
    let started = Instant::now();
    {
        let conn = crate::db::open_test_db(&inbox, &super::inbox_db_purpose(account));
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, ROWS);
    }
    let reopen = started.elapsed();
    // The UI's hot path: the newest 50 messages of a chat.
    let query = "SELECT id, body FROM messages WHERE conversation_id = 'c1' \
                 ORDER BY unixepoch(timestamp, 'subsec') DESC LIMIT 50";
    let plain = Connection::open(&plain_copy).unwrap();
    let sealed = crate::db::open_test_db(&inbox, &super::inbox_db_purpose(account));
    let (mut plain_times, mut sealed_times) = (Vec::new(), Vec::new());
    let run = |conn: &Connection, times: &mut Vec<std::time::Duration>| {
        let started = Instant::now();
        let rows: Vec<(String, String)> = conn
            .prepare(query)
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows.len(), 50);
        times.push(started.elapsed());
    };
    for round in 0..10 {
        if round % 2 == 0 {
            run(&plain, &mut plain_times);
            run(&sealed, &mut sealed_times);
        } else {
            run(&sealed, &mut sealed_times);
            run(&plain, &mut plain_times);
        }
    }
    let mut p = plain_times.clone();
    let mut s2 = sealed_times.clone();
    p.sort();
    s2.sort();
    println!(
        "chat open query (50 rows) median of 10: plain {:?}, sealed {:?} (+{:.1}%)",
        p[p.len() / 2],
        s2[s2.len() / 2],
        (s2[s2.len() / 2].as_secs_f64() / p[p.len() / 2].as_secs_f64() - 1.0) * 100.0
    );
    let write = |conn: &Connection, base: i64| {
        let started = Instant::now();
        let tx = conn.unchecked_transaction().unwrap();
        for i in 0..200 {
            tx.execute(
                "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
                 VALUES (?1, 'c1', ?2, 'inbound', ?3, '2026-03-01T00:00:00Z')",
                params![format!("w{}", base + i), format!("rw{}", base + i), body],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        started.elapsed()
    };
    let read = |conn: &Connection, base: i64| {
        let started = Instant::now();
        for i in 0..200 {
            let got: String = conn
                .query_row(
                    "SELECT body FROM messages WHERE id = ?1",
                    params![format!("w{}", base + i)],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(got.len(), body.len());
        }
        started.elapsed()
    };
    let (mut wp, mut ws, mut rp, mut rs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for round in 0..5 {
        let base = round * 200;
        if round % 2 == 0 {
            wp.push(write(&plain, base));
            ws.push(write(&sealed, base));
        } else {
            ws.push(write(&sealed, base));
            wp.push(write(&plain, base));
        }
        if round % 2 == 0 {
            rp.push(read(&plain, base));
            rs.push(read(&sealed, base));
        } else {
            rs.push(read(&sealed, base));
            rp.push(read(&plain, base));
        }
    }
    wp.sort();
    ws.sort();
    rp.sort();
    rs.sort();
    println!(
        "on the synthetic DB, 200 inserts + 200 point reads, median of 5: write {:?} -> {:?} (+{:.1}%), read {:?} -> {:?} (+{:.1}%)",
        wp[2],
        ws[2],
        (ws[2].as_secs_f64() / wp[2].as_secs_f64() - 1.0) * 100.0,
        rp[2],
        rs[2],
        (rs[2].as_secs_f64() / rp[2].as_secs_f64() - 1.0) * 100.0
    );
    println!(
        "plaintext {:.1} MB: first open (encrypt + verify) {:?}, later open {:?}",
        size as f64 / (1024.0 * 1024.0),
        migrate,
        reopen
    );
}

/// Run with `cargo test --lib --release -- --ignored --nocapture a_sealed_inbox_micro_benchmark`.
#[test]
#[ignore]
fn a_sealed_inbox_micro_benchmark() {
    use std::time::{Duration, Instant};
    crate::crypto::use_test_key();
    const ROWS: usize = 3_000;
    const ROUNDS: usize = 5;

    fn bench(conn: &Connection, rows: usize, body: &str) -> (Duration, Duration) {
        let started = Instant::now();
        let tx = conn.unchecked_transaction().unwrap();
        for i in 0..rows {
            tx.execute(
                "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
                 VALUES (?1, 'c1', ?2, 'inbound', ?3, '2026-01-01T00:00:00Z')",
                params![format!("m{i}"), format!("r{i}"), body],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        let write = started.elapsed();

        let started = Instant::now();
        for i in 0..rows {
            let text: String = conn
                .query_row(
                    "SELECT body FROM messages WHERE id = ?1",
                    params![format!("m{i}")],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(text.len(), body.len());
        }
        (write, started.elapsed())
    }

    fn seeded(conn: &Connection) {
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")
            .unwrap();
        super::schema::migrate_inbox(conn).unwrap();
        conn.execute(
            "INSERT INTO conversations (id, account_id, remote_id, title) VALUES ('c1', 'a', 'r@x', 'Chat')",
            [],
        )
        .unwrap();
    }

    fn median(mut values: Vec<Duration>) -> Duration {
        values.sort();
        values[values.len() / 2]
    }

    let dir = tempfile::tempdir().unwrap();
    let body = "x".repeat(1024);
    let (mut pw, mut pr, mut sw, mut sr) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for round in 0..ROUNDS {
        let plain_path = dir.path().join(format!("plain{round}.sqlite"));
        let plain = Connection::open(&plain_path).unwrap();
        seeded(&plain);
        if round % 2 == 0 {
            let (w, r) = bench(&plain, ROWS, &body);

            pw.push(w);
            pr.push(r);
        }
        let sealed_path = dir.path().join(format!("sealed{round}.sqlite"));
        let sealed = crate::db::open_test_db(&sealed_path, "sqlcipher:inbox:bench");
        seeded(&sealed);
        let (w, r) = bench(&sealed, ROWS, &body);
        sw.push(w);
        sr.push(r);
        if round % 2 == 1 {
            let (w, r) = bench(&plain, ROWS, &body);
            pw.push(w);
            pr.push(r);
        }
    }
    let pct = |a: Duration, b: Duration| (b.as_secs_f64() / a.as_secs_f64() - 1.0) * 100.0;
    println!(
        "{ROWS} inserts + {ROWS} point reads, median of {ROUNDS} alternating rounds: write {:?} -> {:?} (+{:.1}%), read {:?} -> {:?} (+{:.1}%)",
        median(pw.clone()),
        median(sw.clone()),
        pct(median(pw.clone()), median(sw.clone())),
        median(pr.clone()),
        median(sr.clone()),
        pct(median(pr.clone()), median(sr.clone()))
    );
    println!(
        "range write plain {:?}..{:?} sealed {:?}..{:?}; read plain {:?}..{:?} sealed {:?}..{:?}",
        pw.iter().min().unwrap(),
        pw.iter().max().unwrap(),
        sw.iter().min().unwrap(),
        sw.iter().max().unwrap(),
        pr.iter().min().unwrap(),
        pr.iter().max().unwrap(),
        sr.iter().min().unwrap(),
        sr.iter().max().unwrap()
    );
}

/// A single-file database as builds before the split wrote it, plus `extra` SQL.
fn write_legacy_db(path: &Path, extra: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
            "CREATE TABLE accounts (id TEXT PRIMARY KEY, connector_id TEXT NOT NULL, name TEXT NOT NULL,
                identity TEXT, status TEXT NOT NULL, metadata TEXT NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE conversations (id TEXT PRIMARY KEY, account_id TEXT NOT NULL, remote_id TEXT NOT NULL,
                contact_id TEXT, title TEXT NOT NULL, conversation_type TEXT NOT NULL, unread_count INTEGER NOT NULL,
                last_message_at TEXT, last_message_preview TEXT, pinned INTEGER NOT NULL, archived INTEGER NOT NULL,
                muted INTEGER NOT NULL, metadata TEXT NOT NULL DEFAULT '{}', updated_at TEXT);
             CREATE TABLE messages (id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL, remote_id TEXT,
                sender_id TEXT, sender_name TEXT, direction TEXT NOT NULL, body TEXT NOT NULL,
                timestamp TEXT NOT NULL, status TEXT NOT NULL, metadata TEXT NOT NULL DEFAULT '{}');
             INSERT INTO accounts VALUES ('old-1', 'whatsapp', 'Old', '+1555', 'connected', '{}', '2026-01-01', '2026-01-01');
             INSERT INTO conversations VALUES ('c1', 'old-1', 'r@x', NULL, 'Chat', 'direct', 0, '2026-01-02', 'hi',
                0, 0, 0, '{}', '2026-01-02');
             INSERT INTO messages VALUES ('m1', 'c1', 'r1', NULL, 'Sam', 'inbound', 'legacy secret', '2026-01-02', 'delivered', '{}');",
        )
        .unwrap();
    conn.execute_batch(extra).unwrap();
}

fn is_plaintext_sqlite(path: &Path) -> bool {
    std::fs::read(path).unwrap()[..15] == *b"SQLite format 3"
}

#[test]
fn splitting_the_legacy_single_database_encrypts_the_inboxes_and_removes_the_plaintext_file() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("database.sqlite");
    write_legacy_db(&legacy, "");
    let db = Database::open(dir.path()).unwrap();
    let account = db.list_accounts().unwrap().remove(0).id;
    let inbox = dir.path().join("accounts").join(&account).join("inbox.sqlite");
    let conn = super::cipher::open(&inbox, &super::inbox_db_purpose(&account)).unwrap();
    let body: String = conn
        .query_row("SELECT body FROM messages WHERE id = 'm1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(body, "legacy secret");
    drop(conn);
    drop(db);
    assert!(!legacy.exists(), "the plaintext original is removed");
    assert!(!dir.path().join("database.sqlite.legacy").exists());
    assert_ne!(std::fs::read(&inbox).unwrap()[..15], *b"SQLite format 3");
}

#[test]
fn a_legacy_database_holding_rows_the_split_does_not_copy_is_kept_sealed() {
    let cases = [
        (
            "an extra table",
            "CREATE TABLE reminders (id TEXT, body TEXT); INSERT INTO reminders VALUES ('r', 'call mum');",
        ),
        (
            "a chat whose account is gone",
            "INSERT INTO conversations VALUES ('c2', 'gone', 'g@x', NULL, 'Orphan', 'direct', 0, NULL, NULL, 0, 0, 0, '{}', NULL);",
        ),
        (
            "a message whose chat is gone",
            "INSERT INTO messages VALUES ('m2', 'nochat', NULL, NULL, 'Sam', 'inbound', 'lost', '2026-01-03', 'delivered', '{}');",
        ),
        (
            "a column the split does not copy",
            "ALTER TABLE conversations ADD COLUMN notes TEXT; UPDATE conversations SET notes = 'remember this';",
        ),
    ];
    for (name, extra) in cases {
        let dir = tempfile::tempdir().unwrap();
        write_legacy_db(&dir.path().join("database.sqlite"), extra);
        let db = Database::open(dir.path()).unwrap();
        assert_eq!(db.list_accounts().unwrap().len(), 1, "{name}");
        drop(db);
        let kept = dir.path().join("database.sqlite.legacy");
        assert!(!dir.path().join("database.sqlite").exists(), "{name}");
        assert!(kept.exists(), "{name}: the original is kept");
        assert!(!is_plaintext_sqlite(&kept), "{name}: the kept copy is sealed");
        let conn = super::cipher::open(&kept, "sqlcipher:legacy").unwrap();
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert!(rows >= 1, "{name}: the sealed copy still reads");
    }
}

#[test]
fn a_plaintext_catalog_left_from_an_older_build_becomes_the_sealed_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("catalog.sqlite");
    {
        let conn = Connection::open(&catalog).unwrap();
        super::schema::migrate_catalog(&conn).unwrap();
        conn.execute(
            "INSERT INTO accounts (id, connector_id, name, status, metadata, created_at, updated_at)
             VALUES ('cat-1', 'telegram', 'From catalog', 'connected', '{}', '2026-01-01', '2026-01-01')",
            [],
        )
        .unwrap();
    }
    let db = Database::open(dir.path()).unwrap();
    let names: Vec<String> = db.list_accounts().unwrap().into_iter().map(|a| a.name).collect();
    assert_eq!(names, vec!["From catalog".to_string()]);
    drop(db);
    assert!(!catalog.exists());
    assert!(!is_plaintext_sqlite(&dir.path().join("app.sqlite")));
}

/// A plaintext catalog whose newest rows live only in its `-wal`, copied (as a crash would leave
/// it) into `dir` as `catalog.sqlite` plus companions.
fn stage_catalog_with_wal_only_rows(dir: &Path) {
    let source = tempfile::tempdir().unwrap();
    let live = source.path().join("catalog.sqlite");
    let conn = Connection::open(&live).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    super::schema::migrate_catalog(&conn).unwrap();
    conn.execute(
        "INSERT INTO accounts (id, connector_id, name, status, metadata, created_at, updated_at)
         VALUES ('wal-only', 'telegram', 'Only in the WAL', 'connected', '{}', '2026-01-01', '2026-01-01')",
        [],
    )
    .unwrap();
    let wal_len = std::fs::metadata(format!("{}-wal", live.display())).unwrap().len();
    assert!(wal_len > 0, "the account is committed in the log");
    for suffix in ["", "-wal", "-shm"] {
        let from = format!("{}{suffix}", live.display());
        if Path::new(&from).exists() {
            std::fs::copy(&from, dir.join(format!("catalog.sqlite{suffix}"))).unwrap();
        }
    }
}

#[test]
fn a_catalog_whose_rows_live_only_in_its_wal_moves_whole_to_app_sqlite() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    stage_catalog_with_wal_only_rows(dir.path());

    let db = Database::open(dir.path()).unwrap();
    let names: Vec<String> = db.list_accounts().unwrap().into_iter().map(|a| a.name).collect();
    assert_eq!(names, vec!["Only in the WAL".to_string()]);
    drop(db);
    for suffix in ["", "-wal", "-shm", "-journal"] {
        assert!(
            !dir.path().join(format!("catalog.sqlite{suffix}")).exists(),
            "catalog.sqlite{suffix} is gone"
        );
    }
}

#[test]
fn an_interruption_between_the_catalog_rename_and_its_wal_rename_loses_no_rows() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    stage_catalog_with_wal_only_rows(dir.path());
    // What an older build left when it stopped after renaming the main file only.
    std::fs::rename(
        dir.path().join("catalog.sqlite"),
        dir.path().join("app.sqlite"),
    )
    .unwrap();
    std::fs::remove_file(dir.path().join("catalog.sqlite-shm")).ok();
    assert!(dir.path().join("catalog.sqlite-wal").exists());
    assert!(!dir.path().join("app.sqlite-wal").exists());

    let db = Database::open(dir.path()).unwrap();
    let names: Vec<String> = db.list_accounts().unwrap().into_iter().map(|a| a.name).collect();
    assert_eq!(names, vec!["Only in the WAL".to_string()], "the stranded rows are recovered");
    drop(db);
    assert!(!dir.path().join("catalog.sqlite-wal").exists());
    assert!(!is_plaintext_sqlite(&dir.path().join("app.sqlite")));
}

#[test]
fn a_plaintext_rollback_journal_does_not_survive_the_encryption() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        super::schema::migrate_catalog(&conn).unwrap();
    }
    let journal = dir.path().join("app.sqlite-journal");
    std::fs::write(&journal, b"plaintext pages that must not outlive the migration").unwrap();

    super::cipher::prepare(&path, super::APP_DB_PURPOSE).unwrap();
    assert!(!journal.exists(), "the stale journal of the plaintext file is removed");
    assert!(!dir.path().join("app.sqlite.plaintext-bak").exists());
    assert!(!is_plaintext_sqlite(&path));
}

#[test]
fn plaintext_leftovers_next_to_the_sealed_catalog_are_sealed_in_place() {
    let dir = tempfile::tempdir().unwrap();
    drop(Database::open(dir.path()).unwrap());
    let catalog = dir.path().join("catalog.sqlite");
    Connection::open(&catalog)
        .unwrap()
        .execute_batch("CREATE TABLE accounts (id TEXT); INSERT INTO accounts VALUES ('old');")
        .unwrap();
    let legacy = dir.path().join("database.sqlite.legacy");
    write_legacy_db(&legacy, "");
    drop(Database::open(dir.path()).unwrap());
    for (path, purpose) in [(&catalog, "sqlcipher:app"), (&legacy, "sqlcipher:legacy")] {
        assert!(path.exists(), "{} is kept", path.display());
        assert!(!is_plaintext_sqlite(path), "{} is sealed", path.display());
        let conn = super::cipher::open(path, purpose).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }
}

#[test]
fn migrating_a_plaintext_wal_database_keeps_the_rows_that_only_lived_in_its_wal() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    let account = "acc-wal";
    let source = tempfile::tempdir().unwrap();
    let live = source.path().join("inbox.sqlite");
    {
        plaintext_inbox_with_messages(&live, account, 2);
        let conn = Connection::open(&live).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        for i in 2..5 {
            conn.execute(
                "INSERT INTO messages (id, conversation_id, remote_id, direction, body, timestamp)
                 VALUES (?1, 'c1', ?2, 'inbound', ?3, ?4)",
                params![
                    format!("m{i}"),
                    format!("r{i}"),
                    format!("secret body {i}"),
                    Utc::now().to_rfc3339()
                ],
            )
            .unwrap();
        }
        // A crash leaves the WAL (and the rows committed only there) next to the main file.
        let dest = dir.path().join("accounts").join(account).join("inbox.sqlite");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        for suffix in ["", "-wal", "-shm"] {
            let from = format!("{}{suffix}", live.display());
            if std::path::Path::new(&from).exists() {
                std::fs::copy(&from, format!("{}{suffix}", dest.display())).unwrap();
            }
        }
    }

    let conn = crate::db::open_test_db(
        &dir.path().join("accounts").join(account).join("inbox.sqlite"),
        &super::inbox_db_purpose(account),
    );
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 5, "the WAL's rows are part of the sealed copy");
}

#[test]
fn a_plaintext_catalog_from_the_previous_version_is_encrypted_and_keeps_its_accounts() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app.sqlite");
    {
        let conn = Connection::open(&app).unwrap();
        super::schema::migrate_catalog(&conn).unwrap();
        conn.execute(
            "INSERT INTO accounts (id, connector_id, name, status, created_at, updated_at)
             VALUES ('acct-old', 'whatsapp', 'Old phone', 'connected', '2026-01-01', '2026-01-01')",
            [],
        )
        .unwrap();
    }
    assert_eq!(&std::fs::read(&app).unwrap()[..15], b"SQLite format 3");

    let db = Database::open(dir.path()).unwrap();
    let accounts = db.list_accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "acct-old");
    drop(db);
    assert_ne!(
        std::fs::read(&app).unwrap()[..15],
        *b"SQLite format 3",
        "the catalog is sealed once it is opened"
    );
    assert!(!dir.path().join("app.sqlite.plaintext-bak").exists());
}

/// The rows a store still holds when only its main file survives: a crash that loses the `-wal`
/// beside it. Reading that copy is what proves the rows reached the database file itself.
fn rows_in_main_file_only(path: &Path, purpose: &str, sql: &str) -> i64 {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("main-only.sqlite");
    std::fs::copy(path, &copy).unwrap();
    let conn = super::cipher::open(&copy, purpose).unwrap();
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn the_legacy_source_is_shredded_only_after_its_rows_reach_the_files_that_keep_them() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    write_legacy_db(&dir.path().join("database.sqlite"), "");
    // The real open holds the catalog connection for the whole session, so the split is driven
    // on a catalog that is never closed and never gets a clean-close checkpoint.
    let catalog =
        super::Conn::open(&super::app_db_path(dir.path()), false, "sqlcipher:app").unwrap();
    super::migrate_legacy(dir.path(), &catalog).unwrap();
    assert!(
        !dir.path().join("database.sqlite").exists(),
        "a complete split removes the plaintext original"
    );

    assert_eq!(
        rows_in_main_file_only(
            &dir.path().join("app.sqlite"),
            "sqlcipher:app",
            "SELECT COUNT(*) FROM accounts"
        ),
        1,
        "the account row lives in the catalog file itself, not only in its write-ahead log"
    );
    assert_eq!(
        rows_in_main_file_only(
            &dir.path().join("accounts").join("old-1").join("inbox.sqlite"),
            "sqlcipher:inbox:old-1",
            "SELECT COUNT(*) FROM messages"
        ),
        1,
        "the copied message lives in the inbox file itself"
    );
}


#[test]
fn a_split_whose_rows_could_not_be_flushed_keeps_the_legacy_file_sealed_aside() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    write_legacy_db(&dir.path().join("database.sqlite"), "");
    let catalog =
        super::Conn::open(&super::app_db_path(dir.path()), false, "sqlcipher:app").unwrap();
    // The split's checkpoint waits out a busy timeout before it answers; the test does not.
    catalog.conn.lock().busy_timeout(std::time::Duration::ZERO).unwrap();

    // Hold the catalog's write-ahead log so the split cannot confirm its rows reached the file.
    let holder = crate::db::open_test_db(&super::app_db_path(dir.path()), "sqlcipher:app");
    holder.busy_timeout(std::time::Duration::ZERO).unwrap();
    holder
        .execute_batch("PRAGMA journal_mode=WAL; BEGIN; SELECT * FROM accounts;")
        .unwrap();
    super::migrate_legacy(dir.path(), &catalog).unwrap();
    holder.execute_batch("COMMIT;").unwrap();
    drop(holder);
    // `Database::open` seals the kept copy right after the split gives up on it.
    super::seal_legacy_copy(dir.path());

    // The plaintext original was not destroyed: it is kept, sealed, beside the data directory.
    let kept = dir.path().join(super::LEGACY_KEPT);
    assert!(
        !dir.path().join("database.sqlite").exists(),
        "the plaintext name is gone"
    );
    assert!(kept.exists(), "the original is kept");
    assert!(!is_plaintext_sqlite(&kept), "the kept copy is sealed");
}

#[test]
fn a_busy_write_ahead_log_is_reported_as_a_failed_checkpoint() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    let writer = crate::db::open_test_db(&path, "sqlcipher:app");
    // A FULL checkpoint waits out a busy timeout before it answers; the test does not.
    writer.busy_timeout(std::time::Duration::ZERO).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE accounts (id TEXT);
             INSERT INTO accounts VALUES ('a');",
        )
        .unwrap();

    // A reader that started before the last write holds an older read mark, so a FULL
    // checkpoint cannot copy that write into the database file and must say so.
    super::checkpoint(&writer).unwrap();
    let holder = crate::db::open_test_db(&path, "sqlcipher:app");
    holder.execute_batch("BEGIN; SELECT * FROM accounts;").unwrap();
    writer
        .execute_batch("INSERT INTO accounts VALUES ('b');")
        .unwrap();
    let err = super::checkpoint(&writer).unwrap_err();
    holder.execute_batch("COMMIT;").unwrap();
    drop(holder);

    assert!(err.to_string().contains("write-ahead log"), "{err}");
}

#[test]
fn an_idle_write_ahead_log_checkpoints_cleanly() {
    crate::crypto::use_test_key();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.sqlite");
    let conn = crate::db::open_test_db(&path, "sqlcipher:app");
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; CREATE TABLE accounts (id TEXT);
         INSERT INTO accounts VALUES ('a');",
    )
    .unwrap();
    super::checkpoint(&conn).unwrap();
}

#[test]
fn accounts_follow_the_saved_order_and_new_ones_go_last() {
    let fx = fx();
    let w = fx.account.clone();
    let a = fx.db.create_account("whatsapp", "Alpha").unwrap().id;
    let b = fx.db.create_account("telegram", "Beta").unwrap().id;
    let c = fx.db.create_account("email", "Gamma").unwrap().id;
    let ids = |fx: &Fx| fx.db.list_accounts().unwrap().into_iter().map(|x| x.id).collect::<Vec<_>>();
    assert_eq!(ids(&fx), vec![w.clone(), a.clone(), b.clone(), c.clone()]);

    fx.db.reorder_accounts(&[c.clone(), a.clone(), b.clone(), w.clone()]).unwrap();
    assert_eq!(ids(&fx), vec![c.clone(), a.clone(), b.clone(), w.clone()]);

    let d = fx.db.create_account("signal", "Aardvark").unwrap().id;
    assert_eq!(ids(&fx), vec![c, a, b, w, d]);
}

#[test]
fn mail_folders_and_unread_are_scoped_to_the_mailbox() {
    let fx = fx();
    let a = fx.db.create_account("email", "A").unwrap().id;
    let b = fx.db.create_account("email", "B").unwrap().id;
    let chat = "mail:root@example.org";
    for account in [&a,&b] {
        fx.db.ensure_conversation(account, chat, "Subject", ConversationType::Direct).unwrap();
    }
    let folders = json!(["Inbox", "Work"]);
    let conv = fx.db.apply_mail_state(&a, chat, &folders, 2).unwrap().unwrap();
    assert_eq!(conv.unread_count, 2);
    assert_eq!(conv.metadata["mail_folders"], folders);
    assert!(fx.db.apply_mail_state(&a, chat, &folders, 2).unwrap().is_none());
    let other = fx.db.apply_mail_state(&b, chat, &json!(["Archive"]), 0).unwrap().unwrap();
    assert_ne!(conv.id, other.id);
    assert_eq!(fx.db.get_conversation(&conv.id).unwrap().unread_count, 2);
    assert_eq!(fx.db.apply_mail_state(&a, chat, &folders, 0).unwrap().unwrap().unread_count, 0);
}

#[test]
fn an_email_folder_lists_and_counts_only_threads_carrying_its_id() {
    let fx = fx();
    let acct = fx.db.create_account("email", "Mail").unwrap().id;
    let mail = [
        ("mail:1", "Ann", json!(["INBOX", "Label_work"])),
        ("mail:2", "Ben", json!(["Label_work"])),
        ("mail:3", "Cy", json!(["__archive__"])),
    ];
    for (remote, title, folders) in &mail {
        fx.db.ensure_conversation(&acct, remote, title, ConversationType::Direct).unwrap();
        fx.db.apply_mail_state(&acct, remote, folders, 0).unwrap();
    }
    let titles = |folder: Option<&str>| -> Vec<String> {
        let mut t: Vec<String> = fx
            .db
            .list_conversations_in(Some(&acct), None, None, folder, false, 0, 50, &[])
            .unwrap()
            .into_iter()
            .map(|c| c.title)
            .collect();
        t.sort();
        t
    };
    assert_eq!(titles(None), ["Ann", "Ben", "Cy"]);
    assert_eq!(titles(Some("INBOX")), ["Ann"]);
    assert_eq!(titles(Some("Label_work")), ["Ann", "Ben"]);
    assert_eq!(titles(Some("__archive__")), ["Cy"]);
    assert!(titles(Some("Label_missing")).is_empty());
    let count = |folder: Option<&str>| {
        fx.db.count_conversations_in(Some(&acct), None, None, folder, false, &[]).unwrap()
    };
    assert_eq!(count(Some("Label_work")), 2);
    assert_eq!(count(Some("INBOX")), 1);
    assert_eq!(count(None), 3);
}

#[test]
fn an_email_attachment_row_is_found_by_parent_and_index() {
    let fx = fx();
    let account = fx.db.create_account("email", "Mail").unwrap().id;
    let now = Utc::now();
    let conv = fx
        .db
        .ensure_conversation(&account, "mail:thread", "Subject", ConversationType::Direct)
        .unwrap();
    for (id, index) in [("a1", 0), ("a2", 1)] {
        fx.db
            .insert_message(&Message {
                id: format!("row-{id}"),
                conversation_id: conv.id.clone(),
                remote_id: Some(format!("parent:file:{id}")),
                sender_id: None,
                sender_name: None,
                direction: MessageDirection::Inbound,
                body: "file".into(),
                timestamp: now,
                status: MessageStatus::Delivered,
                metadata: json!({
                    "email_attachment_of": "parent",
                    "email_attachment_index": index,
                    "filename": format!("{id}.pdf")
                }),
                starred: false,
                pinned: false,
                reactions: Vec::new(),
                reply: None,
            })
            .unwrap();
    }
    let found = fx
        .db
        .email_attachment_row(&conv.id, "parent", 1)
        .unwrap()
        .unwrap();
    assert_eq!(found.id, "row-a2");
    assert!(fx.db.email_attachment_row(&conv.id, "parent", 9).unwrap().is_none());
}

#[test]
fn email_rows_gain_html_in_place_and_owner_events_retitle_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let account = db.create_account("email", "Mail").unwrap().id;
    let remote = "mail:thread-1";
    let now = Utc::now();

    let out = db
        .apply_conversation_event(
            &account,
            &ConversationEvent {
                remote_id: remote.into(),
                legacy_title: Some("Quarterly update — alice@example.org".into()),
                conversation_type: Some(ConversationType::Direct),
                retitle: true,
                ..Default::default()
            },
        )
        .unwrap();
    let conversation_id = out.conversation.unwrap().id;

    // The old connector stored subject + plain text; the new one sends structured mail metadata.
    let mut legacy = msg("m1@example.org", "Quarterly update\n\nHello team", now, false);
    legacy.conversation_id = conversation_id.clone();
    legacy.metadata = json!({ "id": "m1@example.org", "text": "Hello team" });
    db.ingest_message(&account, remote, &[], false, legacy, "Quarterly update\n\nHello team", "Alice")
        .unwrap();

    let mut rich = msg("m1@example.org", "Hello team", now, false);
    rich.conversation_id = conversation_id.clone();
    rich.sender_id = Some("alice@example.org".into());
    rich.sender_name = Some("Alice".into());
    rich.metadata = json!({
        "id": "m1@example.org",
        "text": "Hello team",
        "email": true,
        "email_subject": "Quarterly update",
        "email_from": [{ "name": "Alice", "email": "alice@example.org" }],
        "email_html": "<p>Hello <b>team</b></p><img src=\"data:image/png;base64,AA==\">"
    });
    let outcome = db
        .ingest_message(&account, remote, &[], false, rich, "Hello team", "Alice")
        .unwrap();
    assert_eq!(outcome.kind, IngestKind::Adopted);
    let page = db
        .message_page(&conversation_id, &MessageAnchor::Newest, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    let stored = &page.messages[0];
    assert_eq!(stored.body, "Hello team");
    assert_eq!(stored.sender_name.as_deref(), Some("Alice"));
    assert!(stored.metadata["email_html"]
        .as_str()
        .unwrap()
        .contains("<b>team</b>"));

    // An owner title update replaces the old sender/title format.
    let out = db
        .apply_conversation_event(
            &account,
            &ConversationEvent {
                remote_id: remote.into(),
                legacy_title: Some("Re: Quarterly update".into()),
                retitle: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(out.changed);
    assert_eq!(
        db.get_conversation(&conversation_id).unwrap().title,
        "Re: Quarterly update"
    );
    let _ = now;
}

#[test]
fn email_contacts_prefer_saved_contacts_and_recent_mail_without_own_address() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let account = db.create_account("email", "Mail").unwrap().id;
    db.update_account_identity(&account, "me@example.org").unwrap();
    db.upsert_contact(&account, "saved@example.org", "Saved Person")
        .unwrap();
    let conv = db
        .ensure_conversation(&account, "mail:thread", "Subject", ConversationType::Direct)
        .unwrap();
    let mut m = msg("m1@example.org", "Hello", Utc::now(), false);
    m.conversation_id = conv.id.clone();
    m.metadata = json!({
        "id": "m1@example.org",
        "text": "Hello",
        "email": true,
        "email_subject": "Subject",
        "email_from": [{ "name": "Recent Sender", "email": "recent@example.org" }],
        "email_to": [
            { "name": "Me", "email": "me@example.org" },
            { "name": "Saved Person", "email": "saved@example.org" }
        ],
        "email_cc": [{ "name": "Cee", "email": "cc@example.org" }]
    });
    db.insert_message(&m).unwrap();

    let all = db.email_contacts(&account, "", 10).unwrap();
    assert_eq!(all[0].email, "saved@example.org");
    assert!(all
        .iter()
        .any(|c| c.email == "recent@example.org" && c.name == "Recent Sender"));
    assert!(all
        .iter()
        .any(|c| c.email == "cc@example.org" && c.name == "Cee"));
    assert!(!all.iter().any(|c| c.email == "me@example.org"));
    let recent = db.email_contacts(&account, "recent", 10).unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].email, "recent@example.org");
    let saved = db.email_contacts(&account, "saved", 10).unwrap();
    assert_eq!(saved[0].email, "saved@example.org");
}

#[test]
fn email_conversation_metadata_uses_latest_mail_and_empty_compose_discards() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    let account = db.create_account("email", "Mail").unwrap().id;
    let conv = db
        .ensure_conversation(&account, "mail:thread", "Old title", ConversationType::Direct)
        .unwrap();
    let now = Utc::now();
    let mut m = msg("m1@example.org", "Hello", now, false);
    m.conversation_id = conv.id.clone();
    m.metadata = json!({
        "id": "m1@example.org",
        "text": "Hello",
        "email": true,
        "email_subject": "Latest subject",
        "email_from": [{ "name": "Alice", "email": "alice@example.org" }],
        "email_to": [{ "name": "Me", "email": "me@example.org" }]
    });
    db.insert_message(&m).unwrap();
    db.refresh_conversation_previews(&account).unwrap();
    let stored = db.get_conversation(&conv.id).unwrap();
    assert_eq!(stored.metadata["email_last_from"][0]["email"], "alice@example.org");
    assert_eq!(stored.metadata["email_last_to"][0]["email"], "me@example.org");
    assert_eq!(stored.metadata["email_last_subject"], "Latest subject");

    let compose = db
        .ensure_conversation(&account, "compose:temp:", "New email", ConversationType::Direct)
        .unwrap();
    assert!(db
        .delete_empty_compose_conversation(&account, &compose.id)
        .unwrap());
    assert!(db.get_conversation(&compose.id).is_err());

    let used = db
        .ensure_conversation(
            &account,
            "compose:used:friend@example.org",
            "New email",
            ConversationType::Direct,
        )
        .unwrap();
    let mut sent = msg("sent", "Hi", now, true);
    sent.conversation_id = used.id.clone();
    sent.metadata = json!({ "id": "sent", "text": "Hi", "email": true });
    db.insert_message(&sent).unwrap();
    assert!(!db
        .delete_empty_compose_conversation(&account, &used.id)
        .unwrap());
    assert!(db.get_conversation(&used.id).is_ok());
    assert!(!db
        .delete_empty_compose_conversation(&account, &conv.id)
        .unwrap());
}

#[test]
fn all_chats_defaults_email_accounts_to_inbox_only() {
    let fx = fx();
    fx.db
        .ensure_conversation(&fx.account, WA_PHONE, "Chat", ConversationType::Direct)
        .unwrap();
    let work = fx.db.create_account("email", "Work").unwrap().id;
    let home = fx.db.create_account("email", "Home").unwrap().id;
    fx.db
        .merge_account_metadata(
            &work,
            &json!({
                "mail_provider": "gmail",
                "mail_folders": [
                    { "id": "INBOX", "name": "Inbox", "role": "inbox" },
                    { "id": "Label_work", "name": "Work", "role": "label" },
                    { "id": "SENT", "name": "Sent", "role": "sent" }
                ]
            }),
        )
        .unwrap();
    fx.db
        .merge_account_metadata(
            &home,
            &json!({
                "mail_provider": "graph",
                "mail_folders": [
                    { "id": "g-inbox", "name": "Inbox", "role": "inbox" },
                    { "id": "g-archive", "name": "Archive", "role": "archive" }
                ]
            }),
        )
        .unwrap();
    for (account, remote, folders) in [
        (&work, "mail:inbox", json!(["INBOX", "Label_work"])),
        (&work, "mail:label", json!(["Label_work"])),
        (&work, "mail:sent", json!(["SENT", "__all__"])),
        (&home, "mail:home", json!(["g-inbox", "__all__"])),
        (&home, "mail:arch", json!(["g-archive", "__all__"])),
    ] {
        fx.db
            .ensure_conversation(account, remote, remote, ConversationType::Direct)
            .unwrap();
        fx.db.apply_mail_state(account, remote, &folders, 0).unwrap();
    }
    fx.db
        .ensure_conversation(&work, "compose:draft:", "New email", ConversationType::Direct)
        .unwrap();

    let titles = |account: Option<&str>, folder: Option<&str>| -> Vec<String> {
        let mut rows: Vec<String> = fx
            .db
            .list_conversations_in(account, None, None, folder, false, 0, 50, &[])
            .unwrap()
            .into_iter()
            .map(|c| c.title)
            .collect();
        rows.sort();
        rows
    };
    // All Chats keeps chat networks and Inbox mail only, plus a local compose draft.
    assert_eq!(
        titles(None, None),
        ["Chat", "New email", "mail:home", "mail:inbox"]
    );
    assert_eq!(
        fx.db
            .count_conversations_in(None, None, None, None, false, &[])
            .unwrap(),
        4
    );
    // Opening a mail account on All mail (folder None) keeps every folder.
    assert_eq!(
        titles(Some(&work), None),
        ["New email", "mail:inbox", "mail:label", "mail:sent"]
    );
    // Opening a mail account on Inbox narrows to Inbox plus the local compose draft.
    assert_eq!(titles(Some(&work), Some("INBOX")), ["New email", "mail:inbox"]);
    assert_eq!(
        fx.db
            .count_conversations_in(Some(&work), None, None, Some("INBOX"), false, &[])
            .unwrap(),
        2
    );
}

/// An email row as the connector reports it.
fn mail(id: &str, from: &str, subject: &str, body: &str, ts: DateTime<Utc>) -> Message {
    let mut m = msg(id, body, ts, false);
    m.sender_id = Some(from.into());
    m.metadata = json!({ "id": id, "text": body, "email": true, "email_subject": subject });
    m
}

#[test]
fn a_second_mail_with_a_stored_id_never_replaces_the_first() {
    let fx = fx();
    let original = mail("a@x", "bob@example.org", "Plan", "original", at(&fx, 0));
    ingest(&fx, "mail:t", &[], false, original);
    let stored = || newest(&fx.db, &conv(&fx, "mail:t").id, 10).unwrap();

    let other_sender = mail("a@x", "eve@example.org", "Plan", "forged", at(&fx, 0));
    let other_subject = mail("a@x", "bob@example.org", "Pay now", "forged", at(&fx, 0));
    let much_later = mail("a@x", "bob@example.org", "Plan", "forged", at(&fx, 3 * 86_400));
    let mut ours = mail("a@x", "bob@example.org", "Plan", "forged", at(&fx, 0));
    ours.direction = MessageDirection::Outbound;
    for mut forged in [other_sender, other_subject, much_later, ours] {
        forged.metadata["email_html"] = json!("<p>forged</p>");
        ingest(&fx, "mail:t", &[], false, forged);
        let rows = stored();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "original");
        assert!(rows[0].metadata.get("email_html").is_none());
    }

    let mut richer = mail("a@x", "Bob@Example.org", "Plan", "original", at(&fx, 0));
    richer.metadata["email_html"] = json!("<p>original</p>");
    ingest(&fx, "mail:t", &[], false, richer);
    assert_eq!(stored()[0].metadata["email_html"], "<p>original</p>");
}

#[test]
fn our_own_sent_copy_may_come_back_rewritten_and_later() {
    let fx = fx();
    let mut sent = mail("s@x", "me@example.org", "", "hi", at(&fx, 0));
    sent.direction = MessageDirection::Outbound;
    ingest(&fx, "mail:t", &[], false, sent);
    let mut echo = mail("s@x", "me@example.org", "(no subject)", "hi", at(&fx, 3 * 86_400));
    echo.direction = MessageDirection::Outbound;
    echo.metadata["email_html"] = json!("<div>hi</div>");
    ingest(&fx, "mail:t", &[], false, echo);
    let rows = newest(&fx.db, &conv(&fx, "mail:t").id, 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].metadata["email_html"], "<div>hi</div>");
}

#[test]
fn sends_left_pending_by_an_earlier_run_become_uncertain() {
    let fx = fx();
    let account = fx.db.create_account("email", "Mail").unwrap().id;
    let chat = fx
        .db
        .ensure_conversation(&account, "mail:t", "Plan", ConversationType::Direct)
        .unwrap();
    let pending = |ts| {
        let mut m = msg("unused", "hi", ts, true);
        m.conversation_id = chat.id.clone();
        m.remote_id = None;
        m.status = MessageStatus::Pending;
        m.metadata = json!({ "email": true });
        fx.db.insert_message(&m).unwrap();
        m.id
    };
    let old = pending(at(&fx, -60));
    let live = pending(at(&fx, 60));
    assert_eq!(fx.db.settle_interrupted_email_sends(&account, fx.t0).unwrap(), 1);
    let old = fx.db.get_message(&chat.id, &old).unwrap();
    assert_eq!(old.status, MessageStatus::Failed);
    assert_eq!(old.metadata["email_send_uncertain"], true);
    let live = fx.db.get_message(&chat.id, &live).unwrap();
    assert_eq!(live.status, MessageStatus::Pending);
}

#[test]
fn only_new_email_accounts_get_a_sync_window() {
    let fx = fx();
    let account = fx.db.create_account("email", "Mail").unwrap();
    assert_eq!(account.metadata["mail_sync_months"], 12);
    let other = fx.db.get_account(&fx.account).unwrap();
    assert!(other.metadata.get("mail_sync_months").is_none());
}

#[test]
fn mail_stored_before_the_recipient_index_is_indexed_once() {
    let fx = fx();
    let account = fx.db.create_account("email", "Mail").unwrap().id;
    let chat = fx
        .db
        .ensure_conversation(&account, "mail:t", "Plan", ConversationType::Direct)
        .unwrap();
    let add = |id: String| {
        let mut m = msg(&id, "hi", fx.t0, false);
        m.conversation_id = chat.id.clone();
        m.metadata = json!({ "email": true, "email_from": [{ "name": "Old", "email": "old@x.org" }] });
        fx.db.insert_message(&m).unwrap();
    };
    for i in 0..450 {
        add(format!("m{i}"));
    }
    // As a database from before the index: no entries and no progress marker.
    {
        let inbox = fx.db.inbox(&account).unwrap();
        let conn = inbox.conn.lock();
        conn.execute_batch(
            "DELETE FROM email_contacts;
             UPDATE inbox_meta SET value = '0:450' WHERE key = 'email_contacts_v1';",
        )
        .unwrap();
    }
    add("new".into());
    fx.db.backfill_email_contacts(&account).unwrap();
    fx.db.backfill_email_contacts(&account).unwrap();
    let uses: i64 = fx
        .db
        .inbox(&account)
        .unwrap()
        .conn
        .lock()
        .query_row("SELECT uses FROM email_contacts WHERE address = 'old@x.org'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(uses, 451);
}

#[test]
fn a_nickname_names_the_chat_here_and_survives_new_names_from_the_network() {
    let f = fx();
    let event = |name: &str| conv_ev(WA_PHONE, Some(json!({ "push": name })));
    f.db.apply_conversation_event(&f.account, &event("Lan Anh")).unwrap();
    let id = conv(&f, WA_PHONE).id;
    let name = |n: &str| ConversationPatch { nickname: Some(n.into()), ..empty_patch() };

    let named = f.db.patch_conversation(&id, &name("  Boss ")).unwrap();
    assert_eq!((named.title.as_str(), named.nickname.as_deref()), ("Boss", Some("Boss")));
    assert_eq!(named.network_title.as_deref(), Some("Lan Anh"));

    f.db.apply_conversation_event(&f.account, &event("Lan Anh Tran")).unwrap();
    f.db.refresh_titles(&f.account).unwrap();
    let renamed = conv(&f, WA_PHONE);
    assert_eq!((renamed.title.as_str(), renamed.network_title.as_deref()), ("Boss", Some("Lan Anh Tran")));
    for query in ["Boss", "Lan Anh"] {
        assert_eq!(f.db.search(query).unwrap().len(), 1, "{query}");
    }
    // An unrelated change keeps it; an empty nickname brings the network's name back.
    let pinned = ConversationPatch { pinned: Some(true), ..empty_patch() };
    assert_eq!(f.db.patch_conversation(&id, &pinned).unwrap().title, "Boss");
    let plain = f.db.patch_conversation(&id, &name(" ")).unwrap();
    assert_eq!((plain.title.as_str(), plain.nickname, plain.network_title), ("Lan Anh Tran", None, None));
}

#[test]
fn a_theme_and_a_new_sender_name_reach_the_stored_chat() {
    let f = fx();
    f.db.apply_conversation_event(&f.account, &conv_ev(WA_PHONE, None)).unwrap();
    let theme = |t: serde_json::Value| {
        let patch = json!({ "theme": t });
        f.db.merge_conversation_metadata(&f.account, WA_PHONE, &patch).unwrap().unwrap().metadata
    };
    assert_eq!(theme(json!({ "color": "#ff0000", "picture": "/a.jpg" }))["theme"]["color"], "#ff0000");
    let next = theme(json!({ "color": "#00ff00", "picture": "" }));
    assert_eq!((next["theme"]["color"].as_str(), next["theme"]["picture"].as_str()), (Some("#00ff00"), Some("")));
    assert_eq!(theme(json!(false))["theme"], json!(false));

    let id = conv(&f, WA_PHONE).id;
    {
        let inbox = f.db.inbox(&f.account).unwrap();
        let conn = inbox.conn.lock();
        for (row, sender, direction) in [("a", "8", "inbound"), ("b", "7", "inbound"), ("c", "8", "outbound")] {
            conn.execute(
                "INSERT INTO messages (id, conversation_id, remote_id, sender_id, sender_name, direction, body, timestamp, status, metadata)
                 VALUES (?1, ?2, ?1, ?3, 'Minh', ?4, 'x', '2026-01-01T00:00:00Z', 'delivered', '{}')",
                rusqlite::params![row, id, sender, direction],
            )
            .unwrap();
        }
    }
    f.db.rename_sender(&f.account, WA_PHONE, "8", "Minh lead").unwrap();
    let inbox = f.db.inbox(&f.account).unwrap();
    let conn = inbox.conn.lock();
    let mut rows = conn.prepare("SELECT sender_name FROM messages ORDER BY id").unwrap();
    let names: Vec<String> = rows.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(names, ["Minh lead", "Minh", "Minh"]);
}
