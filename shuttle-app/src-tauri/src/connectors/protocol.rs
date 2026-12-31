use crate::models::EmailAttachmentInput;
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 1;

/// One action on a message that already exists on the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageOp {
    /// `None` removes this account's reaction.
    React {
        #[serde(default)]
        emoji: Option<String>,
    },
    Edit {
        text: String,
    },
    DeleteForEveryone,
    DeleteForMe,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConnectorRequest {
    Handshake {
        protocol_version: u32,
    },
    Connect {
        account_id: String,
        credentials: Value,
    },
    Disconnect {
        account_id: String,
    },
    Authenticate {
        account_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files_dir: Option<String>,
        /// The core-unsealed saved session (base64), for connectors that log in with one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_blob: Option<String>,
        /// Email only: the last send journal (base64), or empty. Its presence tells the
        /// connector that this core keeps one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        send_journal: Option<String>,
        #[serde(default)]
        credentials: Value,
    },
    SubmitAuth {
        account_id: String,
        credentials: Value,
    },
    SendMessage {
        account_id: String,
        conversation_id: String,
        text: String,
        /// Remote id of the message this one answers (a real reply, not quoted text).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_id: Option<String>,
        /// Author of that message when it is not this account (a group reply needs it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_sender: Option<String>,
        /// Local message row id; echoed back in the connector's `ok` / `error` reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// Mark the message as forwarded on networks that show it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forwarded: bool,
        /// Email-only rich HTML body; plain `text` stays the accessible fallback.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        html: Option<String>,
        /// Email-only explicit subject for a new message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<String>,
        /// Email-only attachments sent in the same message as the rich body.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<EmailAttachmentInput>,
        /// Email-only explicit primary recipients (empty = derive from the conversation/reply).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        to: Vec<String>,
        /// Email-only Cc recipients.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cc: Vec<String>,
        /// Email-only Bcc recipients (envelope only on SMTP; never shown to other recipients).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bcc: Vec<String>,
        /// Email-only provider draft id removed after a successful send.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft_id: Option<String>,
        /// Email-only request for a delivery notification header.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        delivery_receipt: bool,
        /// Email-only request for a read notification header.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        read_receipt: bool,
        /// Email-only: unix ms after which the connector must not start this send.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at: Option<i64>,
        /// Email-only display name for From.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_name: Option<String>,
        /// Email-only alias to send as; unset means the account address.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_address: Option<String>,
        /// Email-only display names for To/Cc headers, keyed by lowercase address.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        recipient_names: BTreeMap<String, String>,
    },
    SendAttachment {
        account_id: String,
        conversation_id: String,
        kind: String,
        #[serde(default)]
        caption: Option<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        filename: Option<String>,
        #[serde(default)]
        mime: Option<String>,
        #[serde(default)]
        data_base64: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        latitude: Option<f64>,
        #[serde(default)]
        longitude: Option<f64>,
        #[serde(default)]
        question: Option<String>,
        #[serde(default)]
        options: Vec<String>,
        #[serde(default)]
        max_answer: Option<i32>,
        /// Remote id of the message this one answers (see `SendMessage`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_sender: Option<String>,
        /// Local message row id; echoed back in the connector's `ok` / `error` reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// Mark the message as forwarded on networks that show it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forwarded: bool,
    },
    /// Apply `op` to the message `message_id` (remote id) in `conversation_id` (remote id).
    /// The connector answers `ok` / `error` with the same `request_id` and, on success, reports
    /// the result as the same fact an incoming change would produce (`reaction` or
    /// `message.changed`).
    MessageOp {
        account_id: String,
        conversation_id: String,
        message_id: String,
        op: MessageOp,
        request_id: String,
    },
    /// Apply a provider-backed mailbox action (archive/move/trash/delete/spam/label/read/star)
    /// to one message (remote id).
    MailAction {
        account_id: String,
        conversation_id: String,
        message_id: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder_id: Option<String>,
        request_id: String,
    },
    /// Save a rich compose draft on the mail provider. The `ok` reply carries `message_id` as
    /// the provider draft id.
    SaveDraft {
        account_id: String,
        conversation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft_id: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        to: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cc: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bcc: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        html: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<EmailAttachmentInput>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_id: Option<String>,
        request_id: String,
        /// Email-only display name for From.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_name: Option<String>,
        /// Email-only alias to send as; unset means the account address.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_address: Option<String>,
        /// Email-only display names for To/Cc headers, keyed by lowercase address.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        recipient_names: BTreeMap<String, String>,
    },
    /// Mail an iTIP reply to the organizer of an invitation.
    RespondInvite {
        account_id: String,
        conversation_id: String,
        message_id: String,
        response: String,
        ics: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_address: Option<String>,
        request_id: String,
    },
    DeleteDraft {
        account_id: String,
        draft_id: String,
        request_id: String,
    },
    /// Search the provider mailbox itself; matching messages are emitted as normal history
    /// events before the `ok` reply so the local search sees them.
    SearchMail {
        account_id: String,
        query: String,
        request_id: String,
    },
    SetMailWindow {
        account_id: String,
        months: u32,
    },
    MarkUnread {
        account_id: String,
        conversation_id: String,
    },
    MarkRead {
        account_id: String,
        conversation_id: String,
        /// Remote id of the newest inbound message in the chat, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    GetStatus {
        account_id: String,
    },
    SyncHistory {
        account_id: String,
    },
    SyncChat {
        account_id: String,
        conversation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since_message_id: Option<String>,
    },
    DownloadMedia {
        account_id: String,
        conversation_id: String,
        message_id: String,
    },
    /// Read or act on the shared post behind a message (counts, like, save, comments, share).
    /// The connector answers with a `media.social` event carrying the same `request_id`.
    MediaSocial {
        account_id: String,
        conversation_id: String,
        message_id: String,
        op: serde_json::Value,
        request_id: String,
    },
    DownloadStatusMedia {
        account_id: String,
        message_id: String,
    },
    FetchAvatar {
        account_id: String,
        conversation_id: String,
    },
    CreateGroup {
        account_id: String,
        title: String,
        participants: Vec<String>,
    },
    FetchContactProfile {
        account_id: String,
        conversation_id: String,
    },
    /// Ask whether a typed phone number is on WhatsApp. The answer is a `number.checked` event
    /// carrying the same `request_id`.
    CheckNumber {
        account_id: String,
        phone: String,
        request_id: String,
    },
    StartCall {
        account_id: String,
        conversation_id: String,
        mode: String,
        #[serde(default)]
        share_screen: bool,
        /// The id the UI carries for this call. A connector that echoes it in its `call.*`
        /// events needs no id translation in the core.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        call_id: String,
    },
    AcceptCall {
        account_id: String,
        call_id: String,
    },
    RejectCall {
        account_id: String,
        call_id: String,
    },
    HangupCall {
        account_id: String,
        call_id: String,
    },
    /// Mute or unmute a call's microphone.
    SetCallMuted {
        account_id: String,
        call_id: String,
        muted: bool,
    },
    /// Change a native call's camera/upgrade state: start, accept, reject, stop, enable or disable.
    SetCallVideo {
        account_id: String,
        call_id: String,
        action: String,
    },
    /// Toggle screen sharing on a native call (the media itself comes from the webview).
    SetCallScreenShare {
        account_id: String,
        call_id: String,
        active: bool,
    },
    /// End this app's session on the network's side. The connector answers with
    /// `session_revoked`; the core then wipes the local session and keyring secrets.
    RevokeSession {
        account_id: String,
        /// Telegram only: also call `terminateAllOtherSessions`, which signs the person's own
        /// phone and desktop clients out.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        terminate_other_sessions: bool,
    },
    /// The answer to `stored_mutes_wanted`.
    StoredMutes {
        account_id: String,
        mutes: Vec<super::whatsapp_mutes::StoredMute>,
    },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConnectorResponse {
    HandshakeOk {
        connector_id: String,
        version: String,
        capabilities: Vec<String>,
    },
    AuthRequired {
        method: String,
        qr_data: Option<String>,
        url: Option<String>,
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        account_id: Option<String>,
    },
    Status {
        account_id: String,
        status: String,
        identity: Option<String>,
    },
    Ok {
        #[serde(default)]
        request_id: Option<String>,
        /// Remote (network) id of the message a send produced.
        #[serde(default)]
        message_id: Option<String>,
        #[serde(default)]
        conversation_id: Option<String>,
        #[serde(default)]
        account_id: Option<String>,
    },
    ContactProfile {
        #[serde(default)]
        request_id: Option<String>,
        #[serde(default)]
        conversation_id: Option<String>,
        #[serde(default)]
        account_id: Option<String>,
        profile: Value,
    },
    Error {
        message: String,
        #[serde(default)]
        account_id: Option<String>,
        /// Set when the error answers a specific send request.
        #[serde(default)]
        request_id: Option<String>,
        /// Machine-readable reason, such as `send_uncertain` or `send_expired`.
        #[serde(default)]
        code: Option<String>,
    },
    /// A connector's refreshed session for the core to seal on disk. The connector never writes
    /// it: `data_base64` holds its own session state (such as the cookies of a website).
    SessionSave {
        #[serde(default)]
        account_id: Option<String>,
        data_base64: String,
    },
    /// The email connector's send ledger, to be sealed before the next line is processed.
    SendJournal {
        account_id: String,
        data_base64: String,
    },
    /// The answer to `RevokeSession`. Only `Revoked` means the network confirmed the session is
    /// invalid; `Requested` means the call was accepted but replay cannot be ruled out.
    SessionRevoked {
        account_id: String,
        status: SessionRevokeStatus,
        #[serde(default)]
        message: Option<String>,
        /// WhatsApp only: whether the separate call device may still be linked
        /// (`none`, `may_remain_linked`, `unknown`).
        #[serde(default)]
        call_device: Option<String>,
    },
    /// The connector's own database opened under the current data key (re-keyed from a restored
    /// backup's key if it had to be), so that backup's key is no longer needed for it.
    DatabaseKeyCurrent { account_id: String },
    /// WhatsApp only: asks for the mutes in GOWA's store, which GOWA itself does not report.
    StoredMutesWanted { account_id: String },
    MailToken { account_id: String, refresh_token: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRevokeStatus {
    Revoked,
    Requested,
    Failed,
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConnectorEvent {
    Event {
        event: String,
        account_id: String,
        payload: Value,
    },
}

pub fn encode_line<T: Serialize>(msg: &T) -> Result<String, serde_json::Error> {
    let mut line = serde_json::to_string(msg)?;
    line.push('\n');
    Ok(line)
}

pub fn decode_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, serde_json::Error> {
    serde_json::from_str(line.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_skip_missing_optional_fields() {
        let line = encode_line(&ConnectorRequest::SendMessage {
            account_id: "a".into(),
            conversation_id: "c".into(),
            text: "t".into(),
            reply_to_id: None,
            reply_to_sender: None,
            request_id: None,
            forwarded: false,
            html: None,
            subject: None,
            attachments: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            draft_id: None,
            expires_at: None,
            from_name: None,
            from_address: None,
            recipient_names: Default::default(),
            delivery_receipt: false,
            read_receipt: false,
        })
        .unwrap();
        assert!(!line.contains("request_id"));
        assert!(!line.contains("html"));
        assert!(!line.contains("subject"));
        assert!(!line.contains("reply_to"));
        assert!(!line.contains("forwarded"));
        let line = encode_line(&ConnectorRequest::SendMessage {
            account_id: "a".into(),
            conversation_id: "g@g.us".into(),
            text: "t".into(),
            reply_to_id: Some("ORIG".into()),
            reply_to_sender: Some("p@s.whatsapp.net".into()),
            request_id: Some("r".into()),
            forwarded: true,
            html: Some("<b>Hi</b>".into()),
            subject: Some("Hello".into()),
            attachments: vec![EmailAttachmentInput {
                filename: "a.txt".into(),
                mime: Some("text/plain".into()),
                data_base64: "QQ==".into(),
            }],
            to: vec!["you@example.org".into()],
            cc: vec!["bob@example.org".into()],
            bcc: vec!["carol@example.org".into()],
            draft_id: Some("draft-1".into()),
            expires_at: Some(1_800_000_000_000),
            from_name: Some("Sam".into()),
            from_address: None,
            recipient_names: Default::default(),
            delivery_receipt: true,
            read_receipt: true,
        })
        .unwrap();
        assert!(line.contains("\"forwarded\":true"));
        assert!(line.contains("\"html\":\"<b>Hi</b>\""));
        assert!(line.contains("\"subject\":\"Hello\""));
        assert!(line.contains("\"attachments\""));
        assert!(line.contains("\"to\":[\"you@example.org\"]"));
        assert!(line.contains("\"cc\":[\"bob@example.org\"]"));
        assert!(line.contains("\"bcc\":[\"carol@example.org\"]"));
        assert!(line.contains("\"draft_id\":\"draft-1\""));
        assert!(line.contains("\"delivery_receipt\":true"));
        assert!(line.contains("\"read_receipt\":true"));
        assert!(line.contains("\"reply_to_id\":\"ORIG\""));
        assert!(line.contains("\"reply_to_sender\":\"p@s.whatsapp.net\""));
        let line = encode_line(&ConnectorRequest::MarkRead {
            account_id: "a".into(),
            conversation_id: "c".into(),
            message_id: Some("m".into()),
        })
        .unwrap();
        assert!(line.contains("\"message_id\":\"m\""));
    }

    #[test]
    fn mail_action_and_draft_requests_round_trip() {
        let line = encode_line(&ConnectorRequest::MailAction {
            account_id: "a".into(),
            conversation_id: "mail:t".into(),
            message_id: "m".into(),
            action: "move".into(),
            folder_id: Some("Label_1".into()),
            request_id: "r1".into(),
        })
        .unwrap();
        assert!(line.contains("\"type\":\"mail_action\""));
        assert!(line.contains("\"folder_id\":\"Label_1\""));
        let line = encode_line(&ConnectorRequest::SaveDraft {
            account_id: "a".into(),
            conversation_id: "compose:x:you@example.org".into(),
            draft_id: Some("d1".into()),
            to: vec!["you@example.org".into()],
            cc: vec![],
            bcc: vec!["hidden@example.org".into()],
            subject: Some("Hi".into()),
            text: "Body".into(),
            html: Some("<p>Body</p>".into()),
            attachments: vec![],
            reply_to_id: None,
            from_name: None,
            from_address: None,
            recipient_names: Default::default(),
            request_id: "r2".into(),
        })
        .unwrap();
        assert!(line.contains("\"type\":\"save_draft\""));
        assert!(line.contains("\"bcc\":[\"hidden@example.org\"]"));
        assert!(line.contains("\"draft_id\":\"d1\""));
    }

    #[test]
    fn message_ops_cross_the_boundary_as_one_request_kind() {
        let line = |op: MessageOp| {
            let raw = encode_line(&ConnectorRequest::MessageOp {
                account_id: "acc".into(),
                conversation_id: "123@s.whatsapp.net".into(),
                message_id: "WAMID".into(),
                op,
                request_id: "op-1".into(),
            })
            .unwrap();
            serde_json::from_str::<Value>(&raw).unwrap()
        };
        let react = line(MessageOp::React {
            emoji: Some("👍".into()),
        });
        assert_eq!(
            react,
            serde_json::json!({
                "type": "message_op",
                "account_id": "acc",
                "conversation_id": "123@s.whatsapp.net",
                "message_id": "WAMID",
                "op": {"kind": "react", "emoji": "👍"},
                "request_id": "op-1",
            })
        );
        assert_eq!(
            line(MessageOp::React { emoji: None })["op"],
            serde_json::json!({"kind": "react", "emoji": null})
        );
        assert_eq!(
            line(MessageOp::Edit { text: "fixed".into() })["op"],
            serde_json::json!({"kind": "edit", "text": "fixed"})
        );
        assert_eq!(
            line(MessageOp::DeleteForEveryone)["op"],
            serde_json::json!({"kind": "delete_for_everyone"})
        );
        assert_eq!(
            line(MessageOp::DeleteForMe)["op"],
            serde_json::json!({"kind": "delete_for_me"})
        );
        let from_ui: MessageOp = serde_json::from_str(r#"{"kind":"react"}"#).unwrap();
        assert_eq!(from_ui, MessageOp::React { emoji: None });
    }

    #[test]
    fn old_and_new_replies_parse() {
        let ok: ConnectorResponse = decode_line(r#"{"type":"ok"}"#).unwrap();
        assert!(matches!(
            ok,
            ConnectorResponse::Ok {
                message_id: None,
                ..
            }
        ));
        let ok: ConnectorResponse = decode_line(
            r#"{"type":"ok","account_id":"A","request_id":"R","message_id":"X","conversation_id":"J"}"#,
        )
        .unwrap();
        match ok {
            ConnectorResponse::Ok {
                request_id,
                message_id,
                account_id,
                ..
            } => {
                assert_eq!(request_id.as_deref(), Some("R"));
                assert_eq!(message_id.as_deref(), Some("X"));
                assert_eq!(account_id.as_deref(), Some("A"));
            }
            _ => panic!("expected ok"),
        }
        let err: ConnectorResponse = decode_line(r#"{"type":"error","message":"boom"}"#).unwrap();
        assert!(matches!(
            err,
            ConnectorResponse::Error {
                request_id: None,
                ..
            }
        ));
    }

    #[test]
    fn a_session_blob_travels_beside_the_credentials_and_back() {
        let line = encode_line(&ConnectorRequest::Authenticate {
            account_id: "a".into(),
            files_dir: None,
            session_blob: Some("QUJD".into()),
            send_journal: None,
            credentials: serde_json::json!({ "email": "e" }),
        })
        .unwrap();
        assert!(line.contains("\"session_blob\":\"QUJD\""));
        let plain = encode_line(&ConnectorRequest::Authenticate {
            account_id: "a".into(),
            files_dir: None,
            session_blob: None,
            send_journal: None,
            credentials: serde_json::json!({}),
        })
        .unwrap();
        assert!(!plain.contains("session_blob"));

        let save: ConnectorResponse =
            decode_line(r#"{"type":"session_save","account_id":"a","data_base64":"QUJD"}"#)
                .unwrap();
        match save {
            ConnectorResponse::SessionSave {
                account_id,
                data_base64,
            } => {
                assert_eq!(account_id.as_deref(), Some("a"));
                assert_eq!(data_base64, "QUJD");
            }
            _ => panic!("expected a session save"),
        }
    }

    #[test]
    fn a_revoke_request_and_its_reply_cross_the_boundary() {
        let line = encode_line(&ConnectorRequest::RevokeSession {
            account_id: "acc".into(),
            terminate_other_sessions: true,
        })
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap(),
            serde_json::json!({
                "type": "revoke_session",
                "account_id": "acc",
                "terminate_other_sessions": true,
            })
        );
        let plain = encode_line(&ConnectorRequest::RevokeSession {
            account_id: "acc".into(),
            terminate_other_sessions: false,
        })
        .unwrap();
        assert!(!plain.contains("terminate_other_sessions"));

        let reply: ConnectorResponse = decode_line(
            r#"{"type":"session_revoked","account_id":"acc","status":"revoked","message":"ok"}"#,
        )
        .unwrap();
        match reply {
            ConnectorResponse::SessionRevoked {
                account_id,
                status,
                message,
                ..
            } => {
                assert_eq!(account_id, "acc");
                assert_eq!(status, SessionRevokeStatus::Revoked);
                assert_eq!(message.as_deref(), Some("ok"));
            }
            _ => panic!("expected a session revoke reply"),
        }
        let failed: ConnectorResponse = decode_line(
            r#"{"type":"session_revoked","account_id":"acc","status":"failed"}"#,
        )
        .unwrap();
        assert!(matches!(
            failed,
            ConnectorResponse::SessionRevoked {
                status: SessionRevokeStatus::Failed,
                message: None,
                ..
            }
        ));
    }

    #[test]
    fn a_rekeyed_store_is_reported_for_its_account() {
        let reply: ConnectorResponse =
            decode_line(r#"{"type":"database_key_current","account_id":"acc"}"#).unwrap();
        assert!(matches!(
            reply,
            ConnectorResponse::DatabaseKeyCurrent { account_id } if account_id == "acc"
        ));
    }
}
