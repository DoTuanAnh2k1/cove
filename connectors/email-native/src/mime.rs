//! Rebuild a message from the parts that were fetched, so that listing mail never has to
//! download attachment bytes. Parts that were skipped keep their headers and an empty body,
//! which leaves the attachment order identical to the full message.

/// Marks a skipped part with its (approximate) decoded size.
pub const SIZE_HEADER: &str = "X-Shuttle-Size";

pub enum Node {
    /// Header block (without the blank line) and the body as transferred.
    Leaf { header: Vec<u8>, body: Vec<u8> },
    Multi {
        header: Vec<u8>,
        subtype: String,
        children: Vec<Node>,
    },
}

/// Drop the named headers, continuation lines included, and end every line with CRLF.
pub fn without_headers(block: &[u8], names: &[&str]) -> Vec<u8> {
    let mut out = Vec::with_capacity(block.len());
    let mut skipping = false;
    for line in block.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            break;
        }
        if !matches!(line.first(), Some(b' ' | b'\t')) {
            let name = line.split(|b| *b == b':').next().unwrap_or(line);
            skipping = names
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n.as_bytes()));
        }
        if !skipping {
            out.extend_from_slice(line);
            out.extend_from_slice(b"\r\n");
        }
    }
    out
}

pub fn assemble(node: Node) -> Vec<u8> {
    let mut out = Vec::new();
    write(node, &mut out);
    out
}

fn write(node: Node, out: &mut Vec<u8>) {
    match node {
        Node::Leaf { header, body } => {
            out.extend(header);
            out.extend_from_slice(b"\r\n");
            out.extend(body);
        }
        Node::Multi {
            header,
            subtype,
            children,
        } => {
            let boundary = format!("shuttle-{}", uuid::Uuid::new_v4().simple());
            let subtype: String = subtype
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || "-.+".contains(*c))
                .collect();
            out.extend(without_headers(
                &header,
                &["Content-Type", "Content-Transfer-Encoding"],
            ));
            out.extend_from_slice(
                format!("Content-Type: multipart/{subtype}; boundary=\"{boundary}\"\r\n\r\n")
                    .as_bytes(),
            );
            for child in children {
                out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
                write(child, out);
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        }
    }
}

/// Random per process, so that a sender's own header of this name is not believed.
fn token() -> &'static str {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
}

/// The value of [`SIZE_HEADER`].
pub fn size_value(size: u64) -> String {
    format!("{} {size}", token())
}

/// The server size of a part whose bytes a listing fetch left out.
pub fn left_out_size(part: &mail_parser::MessagePart<'_>) -> Option<usize> {
    part.headers
        .iter()
        .filter(|h| h.name.as_str().eq_ignore_ascii_case(SIZE_HEADER))
        .filter_map(|h| h.value.as_text()?.trim().split_once(' '))
        .find(|(from, _)| *from == token())
        .and_then(|(_, size)| size.parse().ok())
}
