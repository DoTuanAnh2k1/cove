//! Who a mail is from and whether two mails that share a Message-ID are the same mail.
use crate::{clean_text, field, mime, Mail};
use mail_parser::{Message, MessageParser, MimeHeaders};
use serde_json::{json, Value};

/// FNV-1a: ids built from it are persisted, so the hash must never change between builds.
pub fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Fingerprint {
    pub from: String,
    pub subject: String,
    /// The Date header, when there is one.
    pub date: Option<i64>,
    /// Text body without whitespace differences.
    pub text: u64,
    /// Text, HTML and attachments.
    pub body: u64,
    /// Text, HTML and attachment names: what a listing fetch and a full one agree on.
    #[serde(default)]
    pub light: u64,
    /// Attachment bytes were left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// Attachment names and sizes, which two listing fetches agree on.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sizes: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Fingerprint {
    pub fn of(m: &Message<'_>, from: &str, subject: &str, text: &str) -> Self {
        let text = hash(clean_text(text).as_bytes());
        let mut body = m
            .body_html(0)
            .map(|h| hash(h.as_bytes()))
            .unwrap_or_default()
            ^ text.rotate_left(1);
        let mut light = body;
        let mut partial = false;
        let mut sizes = 0u64;
        for part in m.attachments() {
            let name = hash(part.attachment_name().unwrap_or_default().as_bytes());
            let left_out = mime::left_out_size(part);
            let size = left_out.unwrap_or(part.contents().len()) as u64;
            body = body.rotate_left(7) ^ hash(part.contents());
            light = light.rotate_left(7) ^ name;
            sizes = sizes.rotate_left(7) ^ hash(&size.to_le_bytes()) ^ name.rotate_left(1);
            partial |= left_out.is_some();
        }
        Self {
            from: from.to_lowercase(),
            subject: subject.to_string(),
            date: m.date().map(|d| d.to_timestamp()),
            text,
            body,
            light,
            partial,
            sizes,
        }
    }
}

impl Fingerprint {
    /// The hash to compare with `other`'s.
    fn content(&self, other: &Self) -> u64 {
        match (self.partial || other.partial, self.light, other.light) {
            (false, ..) => self.body,
            (true, 0, _) | (true, _, 0) => self.text,
            (true, ..) => self.light,
        }
    }
}

/// What the folder and the headers say about a mail that carries the user's own address.
#[derive(Clone, Copy, Default)]
pub struct Evidence {
    /// In a Sent, Drafts or Outbox folder, or never delivered at all.
    pub filed_as_sent: bool,
    pub dmarc_pass: bool,
    pub dmarc_fail: bool,
}

/// A mail that went through a mail server carries Received. One the user's own client filed,
/// in whatever folder it is now, does not.
pub fn was_delivered(raw: &[u8]) -> bool {
    MessageParser::default()
        .parse_headers(raw)
        .is_none_or(|m| headers(&m, raw, "Received").next().is_some())
}

/// Is `new` the delivered or filed copy of a mail Shuttle sent?
pub fn copy_of_sent(sent: &Mail, new: &Mail, evidence: Evidence) -> bool {
    if !new.outbound {
        return false;
    }
    if evidence.filed_as_sent {
        return true;
    }
    if evidence.dmarc_fail {
        return false;
    }
    // Anyone the mail went to can send it back under the user's address, so every part of it
    // has to be the same.
    let same = match (&sent.fp, &new.fp) {
        (Some(a), Some(b)) => {
            !a.partial && !b.partial && a.text == b.text && a.body == b.body && a.light == b.light
        }
        _ => false,
    };
    // Without a Sent folder to vouch for it, only a mail addressed to the user (or one the
    // provider authenticated) can come back to them.
    same && sent.subject == new.subject && (sent.to_self || evidence.dmarc_pass)
}

/// Is `new` the same mail as the one already known under its Message-ID?
pub fn same_mail(known: &Mail, new: &Mail, evidence: Evidence) -> bool {
    // Claims to be the user's own mail and nothing but the header says so.
    let claimed = new.outbound && known.outbound && !evidence.filed_as_sent;
    if claimed && evidence.dmarc_fail {
        return false;
    }
    match (&known.fp, &new.fp) {
        (Some(a), Some(b)) => {
            let content = match (a.partial, b.partial) {
                (false, false) => a.body == b.body,
                (true, true) => {
                    // 0 is an entry from before sizes were stored.
                    let unknown = a.sizes == 0 || b.sizes == 0;
                    a.content(b) == b.content(a)
                        && if claimed {
                            !unknown && a.sizes == b.sizes
                        } else {
                            unknown || a.sizes == b.sizes
                        }
                }
                _ => !claimed && a.content(b) == b.content(a),
            };
            a.from == b.from
                && a.subject == b.subject
                && a.date == b.date
                && (content
                    // Providers rewrite the HTML of the user's own copies.
                    || (new.outbound && a.text == b.text && evidence.filed_as_sent))
        }
        // Indexed before fingerprints were stored.
        _ => {
            known.subject == new.subject
                && known.date == new.date
                && known.outbound == new.outbound
                && (new.outbound || known.to == new.to)
        }
    }
}

/// Built from the content, not from the provider key: that changes when a mail is moved.
pub fn suffixed_id(message_id: &str, fp: Option<&Fingerprint>) -> String {
    let content = fp
        .map(|f| {
            let body = if f.partial { f.light } else { f.body };
            format!("{}\0{}\0{:?}\0{body}", f.from, f.subject, f.date)
        })
        .unwrap_or_default();
    format!(
        "{message_id}#{:012x}",
        hash(content.as_bytes()) & 0xffff_ffff_ffff
    )
}

/// Raw values of every header with this name, topmost first.
fn headers<'a>(m: &'a Message<'_>, raw: &'a [u8], name: &'a str) -> impl Iterator<Item = String> + 'a {
    m.headers()
        .iter()
        .filter(move |h| h.name.as_str().eq_ignore_ascii_case(name))
        .filter_map(move |h| {
            raw.get(h.offset_start as usize..h.offset_end as usize)
                .map(|value| String::from_utf8_lossy(value).into_owned())
        })
}

fn without_comments(value: &str) -> String {
    let mut depth = 0u32;
    value
        .chars()
        .filter(|c| match c {
            '(' => {
                depth += 1;
                false
            }
            ')' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect()
}

/// SPF, DKIM and DMARC results from the topmost Authentication-Results header, the one the
/// user's own provider added.
pub fn auth_results(m: &Message<'_>, raw: &[u8]) -> Option<Value> {
    let header = headers(m, raw, "Authentication-Results").next()?;
    let mut found = serde_json::Map::new();
    for part in without_comments(&header).split(';') {
        let Some((method, result)) = part
            .split_whitespace()
            .next()
            .and_then(|token| token.split_once('='))
        else {
            continue;
        };
        let method = method.to_ascii_lowercase();
        let result = result.to_ascii_lowercase();
        // Several DKIM signatures: one pass is enough.
        if matches!(method.as_str(), "spf" | "dkim" | "dmarc")
            && (!found.contains_key(&method) || result == "pass")
        {
            found.insert(method, json!(result));
        }
    }
    (!found.is_empty()).then_some(Value::Object(found))
}

/// IMAP hosts whose incoming servers add Authentication-Results under this authserv-id and
/// remove forged ones.
const TRUSTED_AUTH: &[(&str, &str)] = &[
    ("imap.gmail.com", "mx.google.com"),
    ("imap.googlemail.com", "mx.google.com"),
    ("imap.fastmail.com", "messagingengine.com"),
    ("imap.mail.yahoo.com", "yahoo.com"),
    ("imap.mail.me.com", "icloud.com"),
    ("imap.gmx.com", "gmx.net"),
    ("imap.gmx.net", "gmx.net"),
];

fn trusted(c: &Value, authserv: &str) -> bool {
    if matches!(field(c, "provider"), "gmail" | "graph") {
        return true;
    }
    let Some(host) = crate::provider::endpoint(c, "imap")
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
    else {
        return false;
    };
    let authserv = authserv.to_ascii_lowercase();
    TRUSTED_AUTH.iter().any(|(imap, id)| {
        host == *imap && (authserv == *id || authserv.ends_with(&format!(".{id}")))
    })
}

/// A server that adds no Authentication-Results of its own leaves the sender's on top, so
/// only failures are believed from it.
pub fn distrust_auth(c: &Value, raw: &[u8], msg: &mut Value) {
    if msg["email_auth"].is_null() {
        return;
    }
    let authserv = MessageParser::default()
        .parse(raw)
        .and_then(|m| {
            let header = headers(&m, raw, "Authentication-Results").next()?;
            let first = without_comments(&header);
            Some(first.split(';').next()?.split_whitespace().next()?.to_string())
        })
        .unwrap_or_default();
    if trusted(c, &authserv) {
        return;
    }
    if let Some(found) = msg["email_auth"].as_object_mut() {
        found.retain(|_, result| !result.as_str().is_some_and(|r| r.contains("pass")));
        if found.is_empty() {
            msg.as_object_mut().map(|m| m.remove("email_auth"));
        }
    }
}

/// The https and mailto targets of List-Unsubscribe.
pub fn unsubscribe(m: &Message<'_>, raw: &[u8]) -> Option<Value> {
    let header = headers(m, raw, "List-Unsubscribe").next()?;
    let (mut http, mut mailto) = (None, None);
    for target in header.split('<').skip(1) {
        let Some((target, _)) = target.split_once('>') else {
            continue;
        };
        let target: String = target.chars().filter(|c| !c.is_whitespace()).collect();
        let lower = target.to_ascii_lowercase();
        if lower.starts_with("https://") && http.is_none() {
            http = Some(target);
        } else if lower.starts_with("mailto:") && mailto.is_none() {
            mailto = Some(target);
        }
    }
    if http.is_none() && mailto.is_none() {
        return None;
    }
    let one_click = http.is_some()
        && headers(m, raw, "List-Unsubscribe-Post").next().is_some_and(|v| {
            v.to_ascii_lowercase().contains("list-unsubscribe=one-click")
        });
    Some(json!({"http": http, "mailto": mailto, "one_click": one_click}))
}
