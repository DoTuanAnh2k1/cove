//! Sending: error codes, the at-most-once ledger, SMTP, and large uploads to Gmail and Graph.
use crate::field;
use anyhow::{anyhow, bail, ensure, Context, Result};
use bounded_static::IntoBoundedStatic;
use io_sasl::{mechanism::Sasl, rfc4616::plain::SaslPlainCreds};
use io_smtp::{
    client::{SmtpClient, SmtpClientError, SmtpClientStd},
    rfc5321::{
        data::SmtpDataError, SmtpEhloDomain, SmtpForwardPath, SmtpMailbox, SmtpReversePath,
    },
};
use serde_json::{json, Value};
use url::Url;

pub const EXPIRED: &str = "send_expired";
pub const UNCERTAIN: &str = "send_uncertain";
pub const ATTACHMENTS_NEEDED: &str = "attachments_needed";

/// A send failure the core has to tell apart from an ordinary error.
#[derive(Debug)]
pub struct SendError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for SendError {}

pub fn uncertain() -> anyhow::Error {
    SendError {
        code: UNCERTAIN,
        message: "The connection broke while the email was being sent. It may or may not have arrived; check your Sent folder before sending it again.".into(),
    }
    .into()
}

pub fn check_expiry(expires_at: Option<u64>) -> Result<()> {
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    if expires_at.is_some_and(|at| now > at) {
        return Err(SendError {
            code: EXPIRED,
            message: "The email was not sent because it waited too long. Send it again.".into(),
        }
        .into());
    }
    Ok(())
}

/// Is this a server or transport failure after which the message may still have been accepted?
pub fn may_have_been_accepted(status: Option<u16>) -> bool {
    matches!(status, None | Some(500 | 502 | 504))
}

// ------------------------------------------------------------- at-most-once

const MAX_RECORDS: usize = 500;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SendRecord {
    pub request_id: String,
    pub message_id: String,
    /// False from just before transmission until the server accepted the message.
    pub sent: bool,
    /// The sent mail, carried only in the send journal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mail: Option<crate::Mail>,
}

pub fn record(ledger: &mut Vec<SendRecord>, request_id: &str, message_id: &str) {
    ledger.retain(|r| r.request_id != request_id);
    ledger.push(SendRecord {
        request_id: request_id.to_string(),
        message_id: message_id.to_string(),
        sent: false,
        mail: None,
    });
    let excess = ledger.len().saturating_sub(MAX_RECORDS);
    ledger.drain(..excess);
}

// ------------------------------------------------------------- SMTP

fn login(c: &Value) -> &str {
    c["username"].as_str().unwrap_or(field(c, "email"))
}

fn ehlo_domain() -> Result<SmtpEhloDomain<'static>> {
    Ok(SmtpEhloDomain::try_from("localhost")?)
}

/// Authenticate with PLAIN, or LOGIN when that is all the server offers.
pub fn authenticate<S: AsRef<str>>(
    client: &mut SmtpClientStd,
    capabilities: &[S],
    c: &Value,
) -> Result<()> {
    let mechanisms: Vec<String> = capabilities
        .iter()
        .map(|line| line.as_ref().to_ascii_uppercase())
        .filter(|line| line.starts_with("AUTH ") || line.starts_with("AUTH="))
        .flat_map(|line| {
            line[5..]
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    let offers = |name: &str| mechanisms.iter().any(|m| m == name);
    let password = field(c, "password").to_string();
    let result = if mechanisms.is_empty() || offers("PLAIN") {
        let creds = SaslPlainCreds {
            authzid: None,
            authcid: login(c).into(),
            passwd: password.into(),
        };
        client
            .auth_plain(None, &creds.authcid, &creds.passwd, ehlo_domain()?)
            .map(drop)
    } else if offers("LOGIN") {
        let creds = SaslPlainCreds {
            authzid: None,
            authcid: login(c).into(),
            passwd: password.into(),
        };
        client
            .auth_login(&creds.authcid, &creds.passwd, ehlo_domain()?)
            .map(drop)
    } else {
        bail!("The outgoing mail server offers no supported sign-in method (PLAIN or LOGIN).")
    };
    result.map_err(|_| anyhow!("SMTP sign-in failed. Check the login and app password."))
}

/// Hand one message to an authenticated session.
pub fn transmit<S: AsRef<str>>(
    client: &mut SmtpClientStd,
    capabilities: &[S],
    from: &str,
    recipients: &[String],
    raw: Vec<u8>,
) -> Result<()> {
    let limit = capabilities.iter().find_map(|line| {
        let (name, value) = line.as_ref().split_once(' ')?;
        name.eq_ignore_ascii_case("SIZE")
            .then(|| value.trim().parse::<usize>().ok())
            .flatten()
    });
    if let Some(limit) = limit.filter(|limit| *limit > 0) {
        ensure!(
            raw.len() <= limit,
            "This email is {} MB but the mail server accepts at most {} MB. Remove an attachment.",
            raw.len().div_ceil(1_000_000),
            limit / 1_000_000
        );
    }
    ensure!(!recipients.is_empty(), "No recipients");
    let from = SmtpReversePath::SmtpMailbox(SmtpMailbox::try_from(from)?.into_static());
    let mut envelope = Vec::with_capacity(recipients.len());
    for recipient in recipients {
        envelope.push(SmtpForwardPath::from(SmtpMailbox::try_from(
            recipient.as_str(),
        )?.into_static()));
    }
    client.mail(from, Vec::new())?;
    for forward in envelope {
        client
            .rcpt(forward, Vec::new())
            .context("Recipient refused")?;
    }
    match client.data(raw) {
        Ok(_) => Ok(()),
        Err(SmtpClientError::Data(
            error @ (SmtpDataError::CommandRejected { .. } | SmtpDataError::BodyRejected { .. }),
        )) => Err(error.into()),
        Err(_) => Err(uncertain()),
    }
}

/// Credentials only travel over TLS: implicit on 465, otherwise a mandatory STARTTLS.
pub fn smtp(c: &Value, url: &Url, from: &str, recipients: &[String], raw: Vec<u8>) -> Result<()> {
    let mut opts = io_smtp::client::SmtpClientStdConnectOptions::default();
    opts.session.starttls = url.scheme() == "smtp";
    opts.sasl = None::<Sasl>;
    let (mut client, capabilities) = SmtpClientStd::connect(url, ehlo_domain()?, opts)?;
    authenticate(&mut client, &capabilities, c)?;
    transmit(&mut client, &capabilities, from, recipients, raw)
}

// ------------------------------------------------------------- large uploads

pub const GMAIL_SIMPLE_LIMIT: usize = 5 * 1024 * 1024;
pub const GRAPH_SIMPLE_LIMIT: usize = 3 * 1024 * 1024;
const GMAIL_CONTENT_LIMIT: usize = 25 * 1024 * 1024;
const GMAIL_RAW_LIMIT: usize = 35 * 1024 * 1024;
const GRAPH_CHUNK: usize = 10 * 320 * 1024;

pub fn check_gmail_size(raw: usize, attachments: usize) -> Result<()> {
    ensure!(
        attachments <= GMAIL_CONTENT_LIMIT && raw <= GMAIL_RAW_LIMIT,
        "Gmail accepts at most 25 MB of attachments per email. Remove an attachment or share a link."
    );
    Ok(())
}

pub struct HttpRequest<'a> {
    pub method: &'static str,
    pub url: String,
    pub token: Option<&'a str>,
    pub headers: Vec<(&'static str, String)>,
    pub body: &'a [u8],
}

pub struct HttpResponse {
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

pub type Http<'a> = dyn FnMut(HttpRequest) -> Result<HttpResponse> + 'a;

pub fn http(request: HttpRequest) -> Result<HttpResponse> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let method = reqwest::Method::from_bytes(request.method.as_bytes())?;
    let mut builder = client
        .request(method, &request.url)
        .body(request.body.to_vec());
    if let Some(token) = request.token {
        builder = builder.bearer_auth(token);
    }
    for (name, value) in request.headers {
        builder = builder.header(name, value);
    }
    let response = builder.send()?;
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = response.bytes()?.to_vec();
    Ok(HttpResponse {
        status,
        location,
        body,
    })
}

fn upload_url(url: &str) -> Result<String> {
    const HOSTS: [&str; 6] = [
        "googleapis.com",
        "google.com",
        "microsoft.com",
        "office.com",
        "office365.com",
        "outlook.com",
    ];
    let parsed = Url::parse(url)?;
    let host = parsed.host_str().unwrap_or("");
    ensure!(
        parsed.scheme() == "https"
            && HOSTS
                .iter()
                .any(|h| host == *h || host.ends_with(&format!(".{h}"))),
        "The mail server returned an unexpected upload address"
    );
    Ok(url.to_string())
}

fn accepted(response: &HttpResponse) -> Result<()> {
    ensure!(
        (200..300).contains(&response.status),
        "The mail server refused the upload (HTTP {})",
        response.status
    );
    Ok(())
}

fn json_body(response: &HttpResponse) -> Result<Value> {
    Ok(serde_json::from_slice(&response.body)?)
}

/// Gmail resumable upload. `path` is below `users/me/`; `transmits` marks the call that sends.
pub fn gmail_upload(
    http: &mut Http,
    token: &str,
    method: &'static str,
    path: &str,
    metadata: &Value,
    raw: &[u8],
    transmits: bool,
) -> Result<Value> {
    let metadata = serde_json::to_vec(metadata)?;
    let start = http(HttpRequest {
        method,
        url: format!(
            "https://gmail.googleapis.com/upload/gmail/v1/users/me/{path}?uploadType=resumable"
        ),
        token: Some(token),
        headers: vec![
            ("Content-Type", "application/json; charset=UTF-8".into()),
            ("X-Upload-Content-Type", "message/rfc822".into()),
            ("X-Upload-Content-Length", raw.len().to_string()),
        ],
        body: &metadata,
    })?;
    accepted(&start)?;
    let url = upload_url(
        start
            .location
            .as_deref()
            .context("The mail server returned no upload address")?,
    )?;
    let done = http(HttpRequest {
        method: "PUT",
        url,
        token: Some(token),
        headers: vec![("Content-Type", "message/rfc822".into())],
        body: raw,
    });
    let done = match done {
        Ok(done) if !(transmits && may_have_been_accepted(Some(done.status))) => done,
        Ok(done) if !transmits => done,
        Err(error) if !transmits => return Err(error),
        _ => return Err(uncertain()),
    };
    accepted(&done)?;
    Ok(json_body(&done).unwrap_or(Value::Null))
}

/// Send through Graph as a draft, upload each attachment, then send the draft.
/// `user` is the mailbox base (`…/v1.0/me` or `…/v1.0/users/<address>`) and `raw` the message
/// without its file attachments.
pub fn graph_upload(
    http: &mut Http,
    token: &str,
    user: &str,
    raw: &[u8],
    attachments: &[(String, String, Vec<u8>)],
    send: bool,
) -> Result<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    ensure!(
        raw.len() <= GRAPH_SIMPLE_LIMIT,
        "The inline pictures in this email are too large for Outlook. Attach them as files instead."
    );
    let encoded = STANDARD.encode(raw);
    let created = http(HttpRequest {
        method: "POST",
        url: format!("{user}/messages"),
        token: Some(token),
        headers: vec![("Content-Type", "text/plain".into())],
        body: encoded.as_bytes(),
    })?;
    accepted(&created)?;
    let id = json_body(&created)?["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .context("The mail server returned no draft id")?
        .to_string();
    let mut message = Url::parse(user)?;
    message
        .path_segments_mut()
        .map_err(|_| anyhow!("Invalid mailbox address"))?
        .extend(["messages", &id]);
    let filled = attachments.iter().try_for_each(|attachment| {
        graph_attach(http, token, message.as_str(), attachment)
    });
    if let Err(error) = filled {
        let _ = http(HttpRequest {
            method: "DELETE",
            url: message.to_string(),
            token: Some(token),
            headers: Vec::new(),
            body: &[],
        });
        return Err(error);
    }
    if !send {
        return Ok(id);
    }
    match http(HttpRequest {
        method: "POST",
        url: format!("{message}/send"),
        token: Some(token),
        headers: vec![("Content-Length", "0".into())],
        body: &[],
    }) {
        Ok(done) if !may_have_been_accepted(Some(done.status)) => {
            accepted(&done)?;
            Ok(id)
        }
        _ => Err(uncertain()),
    }
}

fn graph_attach(
    http: &mut Http,
    token: &str,
    message: &str,
    (mime, name, bytes): &(String, String, Vec<u8>),
) -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    if bytes.len() < GRAPH_SIMPLE_LIMIT {
        let body = serde_json::to_vec(&json!({
            "@odata.type": "#microsoft.graph.fileAttachment",
            "name": name,
            "contentType": mime,
            "contentBytes": STANDARD.encode(bytes),
        }))?;
        return accepted(&http(HttpRequest {
            method: "POST",
            url: format!("{message}/attachments"),
            token: Some(token),
            headers: vec![("Content-Type", "application/json".into())],
            body: &body,
        })?);
    }
    let body = serde_json::to_vec(&json!({"AttachmentItem": {
        "attachmentType": "file",
        "name": name,
        "size": bytes.len(),
        "contentType": mime,
    }}))?;
    let session = http(HttpRequest {
        method: "POST",
        url: format!("{message}/attachments/createUploadSession"),
        token: Some(token),
        headers: vec![("Content-Type", "application/json".into())],
        body: &body,
    })?;
    accepted(&session)?;
    let url = upload_url(
        json_body(&session)?["uploadUrl"]
            .as_str()
            .context("The mail server returned no upload address")?,
    )?;
    let mut start = 0;
    for chunk in bytes.chunks(GRAPH_CHUNK) {
        let end = start + chunk.len() - 1;
        // The upload address carries its own authorisation; a bearer token is refused.
        accepted(&http(HttpRequest {
            method: "PUT",
            url: url.clone(),
            token: None,
            headers: vec![
                ("Content-Type", "application/octet-stream".into()),
                ("Content-Range", format!("bytes {start}-{end}/{}", bytes.len())),
            ],
            body: chunk,
        })?)?;
        start = end + 1;
    }
    Ok(())
}
