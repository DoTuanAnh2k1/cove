//! Calendar invitations: reading a `text/calendar` part and writing the iTIP reply.
//! Everything here comes from strangers, so it is size capped and never indexes by assumption.
use anyhow::{ensure, Context, Result};
use chrono::{Datelike, NaiveDate, NaiveDateTime, TimeDelta};
use mail_parser::{Message, MimeHeaders};
use serde_json::{json, Value};

pub const MAX_ICS: usize = 64 * 1024;
const MAX_ATTENDEES: usize = 200;

/// One content line after unfolding, so no part of it can hold a line break.
#[derive(Clone)]
struct Line {
    name: String,
    /// Parameter name (uppercased) and unquoted value.
    params: Vec<(String, String)>,
    value: String,
    raw: String,
}

impl Line {
    fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
struct Component {
    name: String,
    lines: Vec<Line>,
    children: Vec<Component>,
}

impl Component {
    fn get(&self, name: &str) -> Option<&Line> {
        self.lines.iter().find(|l| l.name == name)
    }
    fn child<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Component> {
        self.children.iter().filter(move |c| c.name == name)
    }
}

fn parse_line(raw: &str) -> Option<Line> {
    let mut quoted = false;
    let mut cuts = Vec::new();
    let mut colon = None;
    for (at, c) in raw.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => cuts.push(at),
            ':' if !quoted => {
                colon = Some(at);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let name_end = cuts.first().copied().unwrap_or(colon);
    let name = raw.get(..name_end)?.to_ascii_uppercase();
    let params = cuts
        .iter()
        .enumerate()
        .filter_map(|(i, at)| {
            let end = cuts.get(i + 1).copied().unwrap_or(colon);
            let (key, value) = raw.get(at + 1..end)?.split_once('=')?;
            Some((key.to_ascii_uppercase(), value.trim_matches('"').to_string()))
        })
        .collect();
    Some(Line {
        name,
        params,
        value: raw.get(colon + 1..)?.to_string(),
        raw: raw.to_string(),
    })
}

/// The VCALENDAR of this text, if it has one.
fn parse(text: &str) -> Option<Component> {
    let mut unfolded: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        match (line.strip_prefix([' ', '\t']), unfolded.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => unfolded.push(line.to_string()),
        }
    }
    let mut stack = vec![Component::default()];
    for line in &unfolded {
        let clean: String = line.chars().filter(|c| !c.is_control()).collect();
        let Some(line) = parse_line(&clean) else {
            continue;
        };
        match line.name.as_str() {
            "BEGIN" => {
                if stack.len() > 8 {
                    return None;
                }
                stack.push(Component {
                    name: line.value.trim().to_ascii_uppercase(),
                    ..Default::default()
                });
            }
            "END" => {
                if stack.len() > 1 {
                    let done = stack.pop()?;
                    stack.last_mut()?.children.push(done);
                }
            }
            _ => stack.last_mut()?.lines.push(line),
        }
    }
    stack
        .into_iter()
        .next()?
        .children
        .into_iter()
        .find(|c| c.name == "VCALENDAR")
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// `mailto:` address of an ORGANIZER or ATTENDEE, only if it is a plain address.
fn address(line: &Line) -> Option<String> {
    let value = line.value.trim();
    let email = value
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("mailto:"))
        .and_then(|_| value.get(7..))?;
    crate::is_address(email).then(|| email.to_string())
}

fn person(line: &Line) -> Value {
    json!({
        "name": line.param("CN").unwrap_or(""),
        "email": address(line).unwrap_or_default(),
    })
}

fn date_time(value: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(value.trim().trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()
}

/// `+0100`, `-053000`.
fn offset_seconds(value: &str) -> Option<i64> {
    let value = value.trim();
    let sign = match value.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let part = |at: usize| value.get(at..at + 2).and_then(|v| v.parse::<i64>().ok());
    Some(sign * (part(1)? * 3600 + part(3)? * 60 + part(5).unwrap_or(0)))
}

/// The nth (negative: from the end) weekday of a month.
fn nth_weekday(year: i32, month: u32, rule: &str) -> Option<NaiveDate> {
    let split = rule.len().checked_sub(2)?;
    let day = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
        .iter()
        .position(|d| rule.get(split..) == Some(d))? as u32;
    let nth: i32 = rule.get(..split)?.parse().ok()?;
    let matches = (1..=31)
        .filter_map(|d| NaiveDate::from_ymd_opt(year, month, d))
        .filter(|d| d.weekday().num_days_from_monday() == day)
        .collect::<Vec<_>>();
    let index = if nth > 0 {
        nth - 1
    } else {
        matches.len() as i32 + nth
    };
    matches.get(usize::try_from(index).ok()?).copied()
}

/// When this observance last began at or before `local`. `Err` for rules not understood.
fn onset(observance: &Component, local: NaiveDateTime) -> Result<Option<NaiveDateTime>> {
    let start = observance
        .get("DTSTART")
        .and_then(|l| date_time(&l.value))
        .context("observance without start")?;
    let Some(rule) = observance.get("RRULE") else {
        ensure!(observance.get("RDATE").is_none(), "RDATE transitions");
        return Ok((start <= local).then_some(start));
    };
    let part = |key: &str| {
        rule.value
            .split(';')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    };
    ensure!(part("FREQ") == Some("YEARLY"), "not a yearly rule");
    let month = part("BYMONTH").context("rule without month")?.parse()?;
    let until = part("UNTIL").and_then(date_time);
    for year in [local.year(), local.year() - 1] {
        let day = match (part("BYDAY"), part("BYMONTHDAY")) {
            (Some(rule), None) => nth_weekday(year, month, rule),
            (None, Some(day)) => NaiveDate::from_ymd_opt(year, month, day.parse()?),
            _ => None,
        }
        .context("unsupported rule")?;
        let at = day.and_time(start.time());
        if at >= start && at <= local && until.is_none_or(|u| at <= u) {
            return Ok(Some(at));
        }
    }
    Ok(until.filter(|u| *u <= local))
}

/// Offset of `local` according to the VTIMEZONE the invitation carries.
fn zone_offset(calendar: &Component, tzid: &str, local: NaiveDateTime) -> Option<i64> {
    let zone = calendar
        .child("VTIMEZONE")
        .find(|z| z.get("TZID").is_some_and(|l| l.value == tzid))?;
    let observances: Vec<&Component> = zone.child("STANDARD").chain(zone.child("DAYLIGHT")).collect();
    let mut latest: Option<(NaiveDateTime, i64)> = None;
    for observance in &observances {
        let to = offset_seconds(&observance.get("TZOFFSETTO")?.value)?;
        if let Some(at) = onset(observance, local).ok()? {
            if latest.is_none_or(|(best, _)| at > best) {
                latest = Some((at, to));
            }
        }
    }
    if let Some((_, offset)) = latest {
        return Some(offset);
    }
    // Before the first transition the older offset applies.
    let first = observances
        .iter()
        .min_by_key(|o| o.get("DTSTART").and_then(|l| date_time(&l.value)))?;
    offset_seconds(&first.get("TZOFFSETFROM")?.value)
}

struct Moment {
    /// ISO 8601: a date, a time with offset, or a bare local time.
    text: String,
    date: bool,
    /// The zone name when its offset could not be worked out.
    unknown_zone: Option<String>,
}

fn moment(calendar: &Component, line: &Line, add: TimeDelta) -> Option<Moment> {
    let value = line.value.trim();
    if line.param("VALUE") == Some("DATE") || value.len() == 8 {
        let date = NaiveDate::parse_from_str(value, "%Y%m%d").ok()?.checked_add_signed(add)?;
        return Some(Moment {
            text: date.to_string(),
            date: true,
            unknown_zone: None,
        });
    }
    let local = date_time(value)?;
    let tzid = line.param("TZID");
    let utc = value.ends_with('Z')
        || tzid.is_some_and(|z| ["UTC", "Etc/UTC", "GMT", "Etc/GMT"].contains(&z));
    let offset = if utc {
        Some(0)
    } else {
        tzid.and_then(|z| zone_offset(calendar, z, local))
    };
    let local = local.checked_add_signed(add)?;
    let mut text = local.format("%Y-%m-%dT%H:%M:%S").to_string();
    if let Some(offset) = offset {
        let offset = chrono::FixedOffset::east_opt(i32::try_from(offset).ok()?)?;
        text.push_str(&offset.to_string());
    }
    Some(Moment {
        text,
        date: false,
        unknown_zone: tzid.filter(|_| offset.is_none()).map(str::to_string),
    })
}

/// `P1D`, `PT1H30M`, `P2W`.
fn duration(value: &str) -> Option<TimeDelta> {
    let mut seconds: i64 = 0;
    let mut number: i64 = 0;
    for c in value.trim().strip_prefix('P')?.chars() {
        if let Some(digit) = c.to_digit(10) {
            number = number.checked_mul(10)?.checked_add(i64::from(digit))?;
            continue;
        }
        let unit = match c {
            'W' => 604_800,
            'D' => 86_400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            'T' => continue,
            _ => return None,
        };
        seconds = seconds.checked_add(number.checked_mul(unit)?)?;
        number = 0;
    }
    TimeDelta::try_seconds(seconds)
}

/// The `email_invite` object for an invitation, or nothing if this is not one.
fn describe(ics: &str) -> Option<Value> {
    if ics.len() > MAX_ICS {
        return None;
    }
    let calendar = parse(ics)?;
    let method = calendar.get("METHOD")?.value.trim().to_ascii_uppercase();
    let event = calendar.child("VEVENT").next()?;
    let text = |name: &str| event.get(name).map(|l| unescape(&l.value)).unwrap_or_default();
    let start_line = event.get("DTSTART")?;
    let start = moment(&calendar, start_line, TimeDelta::zero())?;
    let end = match event.get("DTEND") {
        Some(line) => moment(&calendar, line, TimeDelta::zero()),
        None => event
            .get("DURATION")
            .and_then(|l| duration(&l.value))
            .and_then(|d| moment(&calendar, start_line, d)),
    };
    let mut summary = text("SUMMARY");
    if let Some(zone) = &start.unknown_zone {
        // Shown as a clock time, so say whose clock: it must never pass for the reader's.
        let time = start.text.get(11..16).unwrap_or("");
        summary = format!("{summary} ({time} {zone} time; your local time may differ)");
    }
    let attendees: Vec<Value> = event
        .lines
        .iter()
        .filter(|l| l.name == "ATTENDEE")
        .take(MAX_ATTENDEES)
        .map(|l| {
            let mut who = person(l);
            who["partstat"] = json!(l.param("PARTSTAT").unwrap_or("NEEDS-ACTION"));
            who
        })
        .collect();
    let mut invite = json!({
        "method": method,
        "uid": text("UID"),
        "sequence": text("SEQUENCE").trim().parse::<u32>().unwrap_or(0),
        "status": text("STATUS"),
        "summary": summary,
        "location": text("LOCATION"),
        "organizer": event.get("ORGANIZER").map(person),
        "attendees": attendees,
        "start": start.text,
        "end": end.map(|e| e.text),
        "all_day": start.date,
        "ics": ics,
    });
    if let Some(zone) = start.unknown_zone {
        invite["time_zone_unknown"] = json!(zone);
    }
    Some(invite)
}

fn is_calendar(part: &mail_parser::MessagePart<'_>) -> bool {
    let by_type = part.content_type().is_some_and(|t| {
        let sub = t.c_subtype.as_deref().unwrap_or("");
        (t.c_type.eq_ignore_ascii_case("text") && sub.eq_ignore_ascii_case("calendar"))
            || (t.c_type.eq_ignore_ascii_case("application") && sub.eq_ignore_ascii_case("ics"))
    });
    by_type
        || part
            .attachment_name()
            .is_some_and(|n| n.to_ascii_lowercase().ends_with(".ics"))
}

pub fn from_message(m: &Message<'_>) -> Option<Value> {
    m.parts
        .iter()
        .filter(|p| is_calendar(p) && p.contents().len() <= MAX_ICS)
        .find_map(|p| describe(&String::from_utf8_lossy(p.contents())))
}

fn fold(out: &mut String, line: &str) {
    let mut width = 0;
    for c in line.chars() {
        if width + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += c.len_utf8();
    }
    out.push_str("\r\n");
}

pub struct Reply {
    pub organizer: String,
    pub attendee: String,
    pub summary: String,
    pub ics: String,
}

/// An iTIP REPLY to a REQUEST. `own` lists the user's addresses, `from` the one replying.
pub fn reply(ics: &str, partstat: &str, own: &[String], from: &str, name: &str) -> Result<Reply> {
    ensure!(ics.len() <= MAX_ICS, "This invitation is too large to answer");
    let calendar = parse(ics).context("This is not a calendar invitation")?;
    ensure!(
        calendar
            .get("METHOD")
            .is_some_and(|m| m.value.trim().eq_ignore_ascii_case("REQUEST")),
        "This invitation does not ask for an answer"
    );
    let event = calendar.child("VEVENT").next().context("The invitation has no event")?;
    let organizer = event
        .get("ORGANIZER")
        .and_then(address)
        .context("The invitation names no organizer to answer")?;
    // Answer as the address that was invited, when it is one of ours.
    let attendee = event
        .lines
        .iter()
        .filter(|l| l.name == "ATTENDEE")
        .filter_map(address)
        .find(|a| own.iter().any(|o| o.eq_ignore_ascii_case(a)))
        .unwrap_or_else(|| from.to_string());
    let uid = event.get("UID").context("The invitation has no id")?;

    let mut out = String::new();
    for line in ["BEGIN:VCALENDAR", "PRODID:-//Shuttle//Email//EN", "VERSION:2.0", "METHOD:REPLY"] {
        fold(&mut out, line);
    }
    // Only the named properties are copied, so an invitation cannot smuggle in others.
    for zone in calendar.child("VTIMEZONE") {
        fold(&mut out, "BEGIN:VTIMEZONE");
        if let Some(id) = zone.get("TZID") {
            fold(&mut out, &id.raw);
        }
        for kind in ["STANDARD", "DAYLIGHT"] {
            for observance in zone.child(kind) {
                fold(&mut out, &format!("BEGIN:{kind}"));
                for name in ["DTSTART", "TZOFFSETFROM", "TZOFFSETTO", "RRULE", "RDATE", "TZNAME"] {
                    if let Some(line) = observance.get(name) {
                        fold(&mut out, &line.raw);
                    }
                }
                fold(&mut out, &format!("END:{kind}"));
            }
        }
        fold(&mut out, "END:VTIMEZONE");
    }
    fold(&mut out, "BEGIN:VEVENT");
    fold(&mut out, &uid.raw);
    fold(
        &mut out,
        &format!("DTSTAMP:{}", chrono::Utc::now().format("%Y%m%dT%H%M%SZ")),
    );
    for name in ["SEQUENCE", "RECURRENCE-ID", "DTSTART", "DTEND", "DURATION", "RRULE", "SUMMARY"] {
        if let Some(line) = event.get(name) {
            fold(&mut out, &line.raw);
        }
    }
    fold(&mut out, &format!("ORGANIZER:mailto:{organizer}"));
    let name: String = name.chars().filter(|c| !c.is_control() && *c != '"').collect();
    let cn = if name.is_empty() {
        String::new()
    } else {
        format!(";CN=\"{name}\"")
    };
    fold(
        &mut out,
        &format!("ATTENDEE;PARTSTAT={partstat}{cn}:mailto:{attendee}"),
    );
    fold(&mut out, "END:VEVENT");
    fold(&mut out, "END:VCALENDAR");
    Ok(Reply {
        organizer,
        attendee,
        summary: event.get("SUMMARY").map(|l| unescape(&l.value)).unwrap_or_default(),
        ics: out,
    })
}
