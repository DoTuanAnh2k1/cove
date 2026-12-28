//! Scripted, stateful stand-ins for an IMAP server and an HTTP mail API.
use std::any::Any;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone)]
pub struct Message {
    pub uid: u32,
    pub flags: Vec<String>,
    pub date: chrono::NaiveDate,
    pub raw: Vec<u8>,
    pub modseq: u64,
}

pub struct Folder {
    pub name: String,
    pub attrs: String,
    pub messages: Vec<Message>,
    pub next_uid: u32,
}

#[derive(Default)]
pub struct Server {
    pub folders: Vec<Folder>,
    pub uidplus: bool,
    pub can_move: bool,
    /// UIDs whose body fetch is refused with NO.
    pub broken: Vec<u32>,
    /// Every command line received, across connections.
    pub log: Vec<String>,
    pub condstore: bool,
    pub modseq: u64,
    pub connections: usize,
    /// Bytes of every response.
    pub sent_bytes: usize,
    /// Raised to hang up on every open connection.
    pub epoch: u32,
    /// STATUS commands that named the selected mailbox, which RFC 3501 discourages.
    pub status_of_selected: usize,
}

impl Server {
    pub fn new(names: &[(&str, &str)]) -> Arc<Mutex<Self>> {
        let folders = names
            .iter()
            .map(|(name, attrs)| Folder {
                name: name.to_string(),
                attrs: attrs.to_string(),
                messages: Vec::new(),
                next_uid: 1,
            })
            .collect();
        Arc::new(Mutex::new(Self {
            folders,
            ..Default::default()
        }))
    }
    pub fn folder(&mut self, name: &str) -> &mut Folder {
        self.folders.iter_mut().find(|f| f.name == name).unwrap()
    }
    pub fn add(&mut self, folder: &str, raw: &str) -> u32 {
        self.add_dated(folder, raw, chrono::Utc::now().date_naive())
    }
    pub fn add_dated(&mut self, folder_name: &str, raw: &str, date: chrono::NaiveDate) -> u32 {
        let folder = self.folder(folder_name);
        let uid = folder.next_uid;
        folder.next_uid += 1;
        folder.messages.push(Message {
            uid,
            flags: Vec::new(),
            date,
            raw: raw.as_bytes().to_vec(),
            modseq: 0,
        });
        self.touch(folder_name, uid);
        uid
    }
    /// Give the message a new mod-sequence, as any change to it would.
    pub fn touch(&mut self, folder: &str, uid: u32) {
        self.modseq += 1;
        let modseq = self.modseq;
        if let Some(m) = self.folder(folder).messages.iter_mut().find(|m| m.uid == uid) {
            m.modseq = modseq;
        }
    }
    /// Commands (without their tag) that start with `prefix`.
    pub fn count(&self, prefix: &str) -> usize {
        self.log
            .iter()
            .filter(|l| l.split_once(' ').is_some_and(|(_, c)| c.starts_with(prefix)))
            .count()
    }
    pub fn uids(&mut self, folder: &str) -> Vec<u32> {
        self.folder(folder).messages.iter().map(|m| m.uid).collect()
    }
}

pub struct ImapStream {
    pub server: Arc<Mutex<Server>>,
    selected: String,
    input: Vec<u8>,
    output: std::collections::VecDeque<u8>,
    /// Command waiting for a literal of this length.
    literal: Option<(String, usize)>,
    epoch: u32,
}

impl ImapStream {
    pub fn new(server: Arc<Mutex<Server>>) -> Self {
        let epoch = {
            let mut server = server.lock().unwrap();
            server.connections += 1;
            server.epoch
        };
        Self {
            epoch,
            server,
            selected: String::new(),
            input: Vec::new(),
            output: Default::default(),
            literal: None,
        }
    }

    fn send(&mut self, text: &str) {
        self.server.lock().unwrap().sent_bytes += text.len();
        self.output.extend(text.as_bytes());
    }

    fn pump(&mut self) {
        loop {
            if let Some((line, length)) = self.literal.clone() {
                if self.input.len() < length + 2 {
                    return;
                }
                let raw: Vec<u8> = self.input.drain(..length).collect();
                self.input.drain(..2);
                self.literal = None;
                self.append(&line, raw);
                continue;
            }
            let Some(end) = self.input.windows(2).position(|w| w == b"\r\n") else {
                return;
            };
            let line = String::from_utf8_lossy(&self.input[..end]).into_owned();
            self.input.drain(..end + 2);
            self.server.lock().unwrap().log.push(line.clone());
            if let Some((head, length)) = line.strip_suffix('}').and_then(|l| l.rsplit_once('{')) {
                let length = length.trim_end_matches('+').parse().unwrap();
                self.literal = Some((head.to_string(), length));
                self.send("+ go on\r\n");
                continue;
            }
            self.command(&line);
        }
    }

    fn append(&mut self, line: &str, raw: Vec<u8>) {
        let (tag, rest) = line.split_once(' ').unwrap();
        let (name, rest) = word(rest.strip_prefix("APPEND ").unwrap());
        let flags = rest
            .split(['(', ')'])
            .nth(1)
            .map(|f| f.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        let reply = {
            let mut server = self.server.lock().unwrap();
            let uidplus = server.uidplus;
            let folder = server.folder(&name);
            let uid = folder.next_uid;
            folder.next_uid += 1;
            folder.messages.push(Message {
                uid,
                flags,
                date: chrono::Utc::now().date_naive(),
                raw,
                modseq: 0,
            });
            server.touch(&name, uid);
            if uidplus {
                format!("{tag} OK [APPENDUID 1 {uid}] done\r\n")
            } else {
                format!("{tag} OK done\r\n")
            }
        };
        self.send(&reply);
    }

    fn command(&mut self, line: &str) {
        let (tag, rest) = line.split_once(' ').unwrap();
        let (uid, rest) = match rest.strip_prefix("UID ") {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        let (verb, args) = rest.split_once(' ').unwrap_or((rest, ""));
        let mut out = String::new();
        let mut literals: Vec<u8> = Vec::new();
        let mut status = format!("{tag} OK done\r\n");
        let server = self.server.clone();
        let mut server = server.lock().unwrap();
        match verb {
            "LIST" => {
                for f in &server.folders {
                    out += &format!("* LIST ({}) \"/\" \"{}\"\r\n", f.attrs, f.name);
                }
            }
            "NOOP" => {}
            "STATUS" => {
                let name = word(args).0;
                server.status_of_selected += usize::from(name == self.selected);
                let condstore = server.condstore;
                let f = server.folder(&name);
                let unseen = f
                    .messages
                    .iter()
                    .filter(|m| !m.flags.iter().any(|f| f == "\\Seen"))
                    .count();
                let highest = f.messages.iter().map(|m| m.modseq).max().unwrap_or(1);
                let modseq = if condstore {
                    format!(" HIGHESTMODSEQ {highest}")
                } else {
                    String::new()
                };
                out += &format!(
                    "* STATUS \"{name}\" (UIDVALIDITY 1 UIDNEXT {} MESSAGES {} UNSEEN {unseen}{modseq})\r\n",
                    f.next_uid,
                    f.messages.len()
                );
            }
            "SELECT" | "EXAMINE" => {
                self.selected = word(args).0;
                match server.folders.iter().find(|f| f.name == self.selected) {
                    Some(f) => {
                        out += &format!(
                            "* {} EXISTS\r\n* OK [UIDVALIDITY 1] ok\r\n",
                            f.messages.len()
                        );
                    }
                    // A failed SELECT leaves no mailbox selected.
                    None => {
                        self.selected.clear();
                        status = format!("{tag} NO no such mailbox\r\n");
                    }
                }
            }
            "SEARCH" => {
                let folder = server.folder(&self.selected);
                let has = |m: &Message, flag: &str| m.flags.iter().any(|f| f == flag);
                let hits: Vec<String> = folder
                    .messages
                    .iter()
                    .filter(|m| {
                        let text = String::from_utf8_lossy(&m.raw);
                        let mut rest = args;
                        while !rest.trim().is_empty() {
                            let (key, after) = word(rest);
                            let (value, tail) = match key.as_str() {
                                "ALL" | "DELETED" | "UNSEEN" | "FLAGGED" => (String::new(), after),
                                "HEADER" => word(word(after).1),
                                _ => word(after),
                            };
                            rest = tail;
                            let hit = match key.as_str() {
                                "ALL" => true,
                                "DELETED" => has(m, "\\Deleted"),
                                "UNSEEN" => !has(m, "\\Seen"),
                                "FLAGGED" => has(m, "\\Flagged"),
                                "UID" => in_set(&value, m.uid),
                                "SINCE" => {
                                    m.date
                                        >= chrono::NaiveDate::parse_from_str(&value, "%d-%b-%Y")
                                            .unwrap()
                                }
                                "TEXT" | "HEADER" => text.contains(&value),
                                _ => panic!("unknown search {args}"),
                            };
                            if !hit {
                                return false;
                            }
                        }
                        true
                    })
                    .map(|m| m.uid.to_string())
                    .collect();
                out += "* SEARCH";
                for hit in hits {
                    out += &format!(" {hit}");
                }
                out += "\r\n";
            }
            "FETCH" => {
                let (set, items) = args.split_once(' ').unwrap();
                let broken = server.broken.clone();
                let since = items
                    .split_once("CHANGEDSINCE ")
                    .map(|(_, n)| n.trim_end_matches(')').parse::<u64>().unwrap());
                let items = items.split(" (CHANGEDSINCE").next().unwrap();
                let folder = server.folder(&self.selected);
                for (at, m) in folder.messages.iter().enumerate() {
                    if !in_set(set, m.uid) || since.is_some_and(|since| m.modseq <= since) {
                        continue;
                    }
                    let mut reply = format!("* {} FETCH (UID {}", at + 1, m.uid).into_bytes();
                    if items.contains("BODY") {
                        if broken.contains(&m.uid) {
                            status = format!("{tag} NO cannot read that message\r\n");
                            continue;
                        }
                        fetch_body(&mut reply, items, &m.raw);
                    } else {
                        reply.extend(format!(" FLAGS ({})", m.flags.join(" ")).bytes());
                        if items.contains("RFC822.SIZE") {
                            reply.extend(format!(" RFC822.SIZE {}", m.raw.len()).bytes());
                        }
                        if since.is_some() {
                            reply.extend(format!(" MODSEQ ({})", m.modseq).bytes());
                        }
                    }
                    reply.extend_from_slice(b")\r\n");
                    literals.extend(reply);
                }
            }
            "STORE" => {
                let mut parts = args.splitn(3, ' ');
                let (set, kind, flags) = (
                    parts.next().unwrap(),
                    parts.next().unwrap(),
                    parts.next().unwrap(),
                );
                let flags: Vec<&str> = flags.trim_matches(['(', ')']).split(' ').collect();
                server.modseq += 1;
                let modseq = server.modseq;
                for m in &mut server.folder(&self.selected).messages {
                    if !in_set(set, m.uid) {
                        continue;
                    }
                    m.modseq = modseq;
                    for flag in &flags {
                        m.flags.retain(|f| f != flag);
                        if kind.starts_with('+') {
                            m.flags.push(flag.to_string());
                        }
                    }
                }
            }
            "EXPUNGE" => {
                server.folder(&self.selected).messages.retain(|m| {
                    !(m.flags.iter().any(|f| f == "\\Deleted") && (!uid || in_set(args, m.uid)))
                });
            }
            "MOVE" | "COPY" => {
                let (set, dest) = args.split_once(' ').unwrap();
                let dest = word(dest).0;
                if verb == "MOVE" && !server.can_move {
                    status = format!("{tag} BAD unknown command\r\n");
                } else {
                    let source = server.folder(&self.selected);
                    let picked: Vec<Message> = source
                        .messages
                        .iter()
                        .filter(|m| in_set(set, m.uid))
                        .cloned()
                        .collect();
                    if verb == "MOVE" {
                        source.messages.retain(|m| !in_set(set, m.uid));
                    }
                    let dest = server.folder(&dest);
                    for mut m in picked {
                        m.uid = dest.next_uid;
                        dest.next_uid += 1;
                        dest.messages.push(m);
                    }
                }
            }
            _ => status = format!("{tag} BAD unknown command\r\n"),
        }
        drop(server);
        self.send(&out);
        self.server.lock().unwrap().sent_bytes += literals.len();
        self.output.extend(literals);
        self.send(&status);
    }
}

/// The sections named in `items`, answered from the parsed message.
fn fetch_body(reply: &mut Vec<u8>, items: &str, raw: &[u8]) {
    let message = mail_parser::MessageParser::default().parse(raw).unwrap();
    if items.contains("BODYSTRUCTURE") {
        reply.extend(format!(" BODYSTRUCTURE {}", body_structure(&message, 0)).bytes());
    }
    let mut literal = |name: &str, data: &[u8]| {
        reply.extend(format!(" {name} {{{}}}\r\n", data.len()).bytes());
        reply.extend_from_slice(data);
    };
    for section in items.split("BODY.PEEK[").skip(1) {
        let section = section.split(']').next().unwrap();
        let name = format!("BODY[{section}]");
        let root = &message.parts[0];
        match section {
            "" => literal(&name, raw),
            "HEADER" => literal(&name, &raw[..root.offset_body as usize]),
            _ => {
                let (path, mime) = match section.strip_suffix(".MIME") {
                    Some(path) => (path, true),
                    None => (section, false),
                };
                let mut part = root;
                for step in path.split('.') {
                    let step: usize = step.parse().unwrap();
                    if let mail_parser::PartType::Multipart(children) = &part.body {
                        part = &message.parts[children[step - 1] as usize];
                    }
                }
                let (from, to) = if mime {
                    (part.offset_header, part.offset_body)
                } else {
                    (part.offset_body, part.offset_end)
                };
                literal(&name, &raw[from as usize..to as usize]);
            }
        }
    }
}

fn body_structure(message: &mail_parser::Message<'_>, at: usize) -> String {
    use mail_parser::MimeHeaders;
    let part = &message.parts[at];
    let kind = part.content_type();
    let main = kind.map_or("text", |k| &k.c_type);
    let sub = kind.and_then(|k| k.c_subtype.as_deref()).unwrap_or("plain");
    if let mail_parser::PartType::Multipart(children) = &part.body {
        let children: String = children
            .iter()
            .map(|c| body_structure(message, *c as usize))
            .collect();
        return format!("({children} \"{sub}\")");
    }
    let id = part
        .content_id()
        .map_or("NIL".to_string(), |id| format!("\"<{id}>\""));
    let encoding = part.content_transfer_encoding().unwrap_or("7bit");
    let size = part.offset_end - part.offset_body;
    let lines = if main.eq_ignore_ascii_case("text") {
        " 1"
    } else {
        ""
    };
    let disposition = match part.content_disposition() {
        Some(d) => {
            let filename = d.attribute("filename").map_or("NIL".to_string(), |f| {
                format!("(\"filename\" \"{f}\")")
            });
            format!("(\"{}\" {filename})", d.c_type)
        }
        None => "NIL".to_string(),
    };
    format!("(\"{main}\" \"{sub}\" NIL {id} NIL \"{encoding}\" {size}{lines} NIL {disposition})")
}

/// First word of an argument list (quoted or atom) and the rest.
fn word(args: &str) -> (String, &str) {
    let args = args.trim_start();
    match args.strip_prefix('"') {
        Some(quoted) => {
            let (value, rest) = quoted.split_once('"').unwrap();
            (value.to_string(), rest)
        }
        None => {
            let (value, rest) = args.split_once(' ').unwrap_or((args, ""));
            (value.to_string(), rest)
        }
    }
}

fn in_set(set: &str, uid: u32) -> bool {
    set.split(',').any(|range| {
        let (from, to) = range.split_once(':').unwrap_or((range, range));
        let bound = |v: &str| v.parse().unwrap_or(u32::MAX);
        (bound(from)..=bound(to)).contains(&uid)
    })
}

impl Read for ImapStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.server.lock().unwrap().epoch != self.epoch {
            return Ok(0);
        }
        self.pump();
        let n = buf.len().min(self.output.len());
        for (slot, byte) in buf.iter_mut().zip(self.output.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}
impl Write for ImapStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.input.extend_from_slice(data);
        self.pump();
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl io_imap::client::ImapStream for ImapStream {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn set_read_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
}

/// (status, response body) for a request's method, target and body.
pub type Route = dyn FnMut(&str, &str, &str) -> (u16, String) + Send;

#[derive(Clone)]
pub struct Api {
    route: Arc<Mutex<Box<Route>>>,
    /// "METHOD target" of every request.
    pub log: Arc<Mutex<Vec<String>>>,
}

impl Api {
    pub fn new(route: impl FnMut(&str, &str, &str) -> (u16, String) + Send + 'static) -> Self {
        Self {
            route: Arc::new(Mutex::new(Box::new(route))),
            log: Default::default(),
        }
    }
    pub fn stream(&self) -> ApiStream {
        ApiStream {
            api: self.clone(),
            input: Vec::new(),
            output: Default::default(),
        }
    }
    pub fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

pub struct ApiStream {
    api: Api,
    input: Vec<u8>,
    output: std::collections::VecDeque<u8>,
}

impl ApiStream {
    fn pump(&mut self) {
        loop {
            let Some(head) = self.input.windows(4).position(|w| w == b"\r\n\r\n") else {
                return;
            };
            let headers = String::from_utf8_lossy(&self.input[..head]).into_owned();
            let length: usize = headers
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse().unwrap())
                })
                .unwrap_or(0);
            if self.input.len() < head + 4 + length {
                return;
            }
            let body = String::from_utf8_lossy(&self.input[head + 4..head + 4 + length]).into_owned();
            self.input.drain(..head + 4 + length);
            let mut first = headers.lines().next().unwrap().split(' ');
            let (method, target) = (first.next().unwrap(), first.next().unwrap());
            self.api
                .log
                .lock()
                .unwrap()
                .push(format!("{method} {target}"));
            let (status, body) = (self.api.route.lock().unwrap())(method, target, &body);
            self.output.extend(
                format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .bytes(),
            );
        }
    }
}

impl Read for ApiStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.pump();
        let n = buf.len().min(self.output.len());
        for (slot, byte) in buf.iter_mut().zip(self.output.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}
impl Write for ApiStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.input.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
