//! iCalendar (RFC 5545), as much as the calendar plugins need: which events
//! fall in a stretch of time, repeats included, and writing a simple one.

use std::collections::HashMap;

use chrono::{DateTime, Days, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::Value;

use super::repos::needed;

/// The most occurrences of one event that are looked at.
const MAX_REPEATS: u16 = 1000;

/// A line of a calendar: `DTSTART;TZID=Europe/Stockholm:20261226T140000`.
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, name: &str) -> Option<&str> {
        let found = self.params.iter().find(|(n, _)| n == name)?;
        Some(&found.1)
    }
}

/// A day, or a moment in the timezone it was given in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Moment {
    Day(NaiveDate),
    At(DateTime<Tz>),
}

impl Moment {
    /// When it is, for someone in `zone`.
    pub fn instant(self, zone: Tz) -> DateTime<Utc> {
        match self {
            Self::Day(day) => local(day.and_hms_opt(0, 0, 0).unwrap_or_default(), zone),
            Self::At(at) => at,
        }
        .with_timezone(&Utc)
    }

    pub fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::At(a), Self::At(b)) => a == b,
            (Self::Day(a), Self::Day(b)) => a == b,
            // Some calendars leave out the time where they name an occurrence.
            (Self::Day(day), Self::At(at)) | (Self::At(at), Self::Day(day)) => {
                at.date_naive() == day
            }
        }
    }
}

pub struct Event {
    props: Vec<Prop>,
}

pub struct Occurrence<'a> {
    pub event: &'a Event,
    pub start: Moment,
    pub end: Moment,
}

/// A wall clock's time in `zone`; one that a clock change skips is an hour on.
fn local(wall: NaiveDateTime, zone: Tz) -> DateTime<Tz> {
    let at = |wall: NaiveDateTime| zone.from_local_datetime(&wall).earliest();
    at(wall)
        .or_else(|| at(wall + Duration::hours(1)))
        .unwrap_or_else(|| zone.from_utc_datetime(&wall))
}

/// The timezone a calendar names, also as Outlook and some others do.
fn zone_named(name: &str) -> Option<Tz> {
    if let Ok(tz) = name.parse() {
        return Some(tz);
    }
    let windows = match name {
        "GMT Standard Time" => "Europe/London",
        "Greenwich Standard Time" => "Atlantic/Reykjavik",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "FLE Standard Time" => "Europe/Kiev",
        "GTB Standard Time" => "Europe/Bucharest",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "Turkey Standard Time" => "Europe/Istanbul",
        "Russian Standard Time" => "Europe/Moscow",
        "Israel Standard Time" => "Asia/Jerusalem",
        "South Africa Standard Time" => "Africa/Johannesburg",
        "Arabian Standard Time" => "Asia/Dubai",
        "India Standard Time" => "Asia/Kolkata",
        "SE Asia Standard Time" => "Asia/Bangkok",
        "China Standard Time" => "Asia/Shanghai",
        "Singapore Standard Time" => "Asia/Singapore",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Korea Standard Time" => "Asia/Seoul",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "E. Australia Standard Time" => "Australia/Brisbane",
        "New Zealand Standard Time" => "Pacific/Auckland",
        "Atlantic Standard Time" => "America/Halifax",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "US Mountain Standard Time" => "America/Phoenix",
        "Pacific Standard Time" => "America/Los_Angeles",
        "Alaskan Standard Time" => "America/Anchorage",
        "Hawaiian Standard Time" => "Pacific/Honolulu",
        "E. South America Standard Time" => "America/Sao_Paulo",
        "Argentina Standard Time" => "America/Buenos_Aires",
        _ => {
            // `/example.org/20260101/Europe/Stockholm`
            let mut parts = name.rsplit('/');
            let (city, area) = (parts.next()?, parts.next()?);
            return format!("{area}/{city}").parse().ok();
        }
    };
    windows.parse().ok()
}

fn day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y%m%d").ok()
}

fn wall(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y%m%dT%H%M%S").ok()
}

/// One of a line's times. A time without a timezone is in `zone`.
fn moment(prop: &Prop, value: &str, zone: Tz) -> Option<Moment> {
    let value = value.trim();
    if let Some(day) = day(value).filter(|_| value.len() == 8) {
        return Some(Moment::Day(day));
    }
    if let Some(utc) = value.strip_suffix('Z') {
        return Some(Moment::At(Tz::UTC.from_utc_datetime(&wall(utc)?)));
    }
    let zone = prop.param("TZID").and_then(zone_named).unwrap_or(zone);
    Some(Moment::At(local(wall(value)?, zone)))
}

/// `P1DT2H30M`.
fn duration(text: &str) -> Option<Duration> {
    let (sign, text) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.trim_start_matches('+')),
    };
    let (mut seconds, mut number) = (0_i64, 0_i64);
    for c in text.strip_prefix('P')?.chars() {
        let unit = match c {
            '0'..='9' => {
                number = number
                    .checked_mul(10)?
                    .checked_add(i64::from(c as u8 - b'0'))?;
                continue;
            }
            'T' => continue,
            'W' => 604_800,
            'D' => 86_400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        seconds = seconds.checked_add(number.checked_mul(unit)?)?;
        number = 0;
    }
    Duration::try_seconds(sign * seconds)
}

fn prop(line: &str) -> Option<Prop> {
    // The value starts at the first colon that is not in quotes.
    let mut quoted = false;
    let colon = line.find(|c| {
        quoted ^= c == '"';
        c == ':' && !quoted
    })?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = Vec::new();
    let (mut from, mut quoted) = (0, false);
    for (i, c) in head.char_indices() {
        quoted ^= c == '"';
        if c == ';' && !quoted {
            parts.push(&head[from..i]);
            from = i + 1;
        }
    }
    parts.push(&head[from..]);
    let params = parts[1..].iter().filter_map(|p| p.split_once('='));
    Some(Prop {
        name: parts[0].to_uppercase(),
        params: params
            .map(|(n, v)| (n.to_uppercase(), v.trim_matches('"').to_string()))
            .collect(),
        value: value.to_string(),
    })
}

/// A calendar's lines, with those that were folded whole again.
fn unfolded(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        match (line.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => lines.push(line.to_string()),
        }
    }
    lines
}

/// Every event in a calendar's text.
pub fn events(text: &str) -> Vec<Event> {
    let mut events = Vec::new();
    let mut open: Option<Event> = None;
    // An event's reminders have properties of the same names.
    let mut inner = 0;
    for line in unfolded(text) {
        let Some(prop) = prop(&line) else { continue };
        match (prop.name.as_str(), open.as_mut()) {
            ("BEGIN", None) if prop.value.trim() == "VEVENT" => {
                open = Some(Event { props: Vec::new() });
            }
            ("BEGIN", Some(_)) => inner += 1,
            ("END", Some(_)) if inner > 0 => inner -= 1,
            ("END", Some(_)) => events.extend(open.take()),
            (_, Some(event)) if inner == 0 => event.props.push(prop),
            _ => {}
        }
    }
    events
}

fn unescaped(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

impl Event {
    fn prop(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }

    pub fn text(&self, name: &str) -> String {
        self.prop(name)
            .map(|p| unescaped(p.value.trim()))
            .unwrap_or_default()
    }

    pub fn repeats(&self) -> bool {
        ["RRULE", "RDATE", "RECURRENCE-ID"]
            .iter()
            .any(|name| self.prop(name).is_some())
    }

    pub fn has_guests(&self) -> bool {
        self.prop("ATTENDEE").is_some()
    }

    fn time(&self, name: &str, zone: Tz) -> Option<Moment> {
        let prop = self.prop(name)?;
        moment(prop, &prop.value, zone)
    }

    /// The times in every line of that name; they can be several on one.
    fn times(&self, name: &str, zone: Tz) -> Vec<Moment> {
        let lines = self.props.iter().filter(|p| p.name == name);
        lines
            .flat_map(|p| p.value.split(',').filter_map(move |v| moment(p, v, zone)))
            .collect()
    }

    pub fn start(&self, zone: Tz) -> Option<Moment> {
        self.time("DTSTART", zone)
    }

    /// The end of an occurrence that starts at `start`.
    fn end(&self, start: Moment, zone: Tz) -> Moment {
        let first = self.start(zone).unwrap_or(start);
        let length = self
            .prop("DURATION")
            .and_then(|p| duration(p.value.trim()))
            .or_else(|| match (first, self.time("DTEND", zone)?) {
                (Moment::Day(from), Moment::Day(to)) => Some(to - from),
                (from, to) => Some(to.instant(zone) - from.instant(zone)),
            });
        match start {
            Moment::Day(day) => {
                let days = length.map_or(1, |l| l.num_days().max(1));
                Moment::Day(day.checked_add_signed(Duration::days(days)).unwrap_or(day))
            }
            Moment::At(at) => Moment::At(
                at.checked_add_signed(length.unwrap_or_default())
                    .unwrap_or(at),
            ),
        }
    }

    /// Every start of it between two moments, give or take a day.
    fn starts(&self, from: DateTime<Utc>, to: DateTime<Utc>, zone: Tz) -> Vec<Moment> {
        let Some(first) = self.start(zone) else {
            return Vec::new();
        };
        let mut starts = vec![first];
        starts.extend(self.times("RDATE", zone));
        for rule in self.props.iter().filter(|p| p.name == "RRULE") {
            // A rule goes by the wall clock, so it is worked out on that, as
            // if in UTC, and each start then put in the event's timezone.
            let (clock, of) = match first {
                Moment::Day(day) => (day.and_hms_opt(0, 0, 0).unwrap_or_default(), None),
                Moment::At(at) => (at.naive_local(), Some(at.timezone())),
            };
            let rule = clocked(&rule.value, of.unwrap_or(zone));
            let text = format!("DTSTART:{}Z\nRRULE:{rule}", clock.format("%Y%m%dT%H%M%S"));
            let Ok(set) = text.parse::<rrule::RRuleSet>() else {
                continue;
            };
            let edge = |at: DateTime<Utc>| at.with_timezone(&rrule::Tz::UTC);
            let set = set
                .after(edge(from - Duration::days(1)))
                .before(edge(to + Duration::days(1)));
            starts.extend(set.all(MAX_REPEATS).dates.iter().map(|at| match of {
                None => Moment::Day(at.date_naive()),
                Some(zone) => Moment::At(local(at.naive_utc(), zone)),
            }));
        }
        starts
    }
}

/// A repeat rule whose end is a time on the event's own clock.
fn clocked(rule: &str, zone: Tz) -> String {
    let parts = rule.trim().split(';').map(|part| {
        let Some(until) = part.strip_prefix("UNTIL=") else {
            return part.to_string();
        };
        let clock = match until.strip_suffix('Z') {
            Some(utc) => wall(utc).map(|at| zone.from_utc_datetime(&at).naive_local()),
            None => wall(until).or_else(|| day(until)?.and_hms_opt(23, 59, 59)),
        };
        match clock {
            Some(at) => format!("UNTIL={}Z", at.format("%Y%m%dT%H%M%S")),
            None => part.to_string(),
        }
    });
    parts.collect::<Vec<_>>().join(";")
}

/// What happens between two moments, the earliest first. `zone` is the
/// user's: whole days are theirs, and so are times without a timezone.
pub fn between(
    events: &[Event],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    zone: Tz,
) -> Vec<Occurrence<'_>> {
    // The occurrences of each event that were changed on their own.
    let mut changed: HashMap<String, Vec<Moment>> = HashMap::new();
    for event in events {
        if let Some(at) = event.time("RECURRENCE-ID", zone) {
            changed.entry(event.text("UID")).or_default().push(at);
        }
    }
    let mut found = Vec::new();
    for event in events {
        if event.text("STATUS") == "CANCELLED" {
            continue;
        }
        let Some(first) = event.start(zone) else {
            continue;
        };
        let length = event.end(first, zone).instant(zone) - first.instant(zone);
        let mut starts = event.starts(from - length, to, zone);
        starts.retain(|start| {
            let (starts, ends) = (start.instant(zone), event.end(*start, zone).instant(zone));
            starts < to && (ends > from || starts >= from)
        });
        if starts.is_empty() {
            continue;
        }
        if event.prop("RECURRENCE-ID").is_none() {
            let mut gone = event.times("EXDATE", zone);
            gone.extend(changed.get(&event.text("UID")).into_iter().flatten());
            starts.retain(|s| !gone.iter().any(|g| g.same(*s)));
        }
        starts.sort_by_key(|s| s.instant(zone));
        starts.dedup();
        found.extend(starts.into_iter().map(|start| Occurrence {
            event,
            start,
            end: event.end(start, zone),
        }));
    }
    found.sort_by_key(|o| o.start.instant(zone));
    found
}

/// `2026-12-26 14:00 to 15:00`, or `2026-12-26, all day`, in `zone`.
pub fn span(start: Moment, end: Moment, zone: Tz) -> String {
    match (start, end) {
        (Moment::Day(from), end) => {
            let last = match end {
                Moment::Day(end) => end.checked_sub_days(Days::new(1)).unwrap_or(end),
                Moment::At(at) => at.date_naive(),
            };
            if last <= from {
                format!("{} all day", from.format("%a %Y-%m-%d"))
            } else {
                format!(
                    "{} to {} all day",
                    from.format("%a %Y-%m-%d"),
                    last.format("%a %Y-%m-%d")
                )
            }
        }
        (Moment::At(from), end) => {
            let (from, end) = (from.with_timezone(&zone), end.instant(zone));
            let end = end.with_timezone(&zone);
            let same = from.date_naive() == end.date_naive();
            let end = end.format(if same { "%H:%M" } else { "%a %Y-%m-%d %H:%M" });
            format!("{} to {end}", from.format("%a %Y-%m-%d %H:%M"))
        }
    }
}

/// The timezone a call names.
pub fn timezone(args: &Value) -> Result<Tz, String> {
    let name = needed(args, "timezone")?;
    name.parse()
        .map_err(|_| format!("{name:?} is not a timezone such as Europe/Stockholm."))
}

/// A time as an agent writes it: `2026-12-26` for the day, `2026-12-26T14:00`
/// on the clock in `zone`, or with an offset of its own.
pub fn given(text: &str, zone: Tz) -> Result<Moment, String> {
    let text = text.trim();
    if let Ok(day) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return Ok(Moment::Day(day));
    }
    if let Ok(at) = DateTime::parse_from_rfc3339(text) {
        return Ok(Moment::At(at.with_timezone(&zone)));
    }
    ["%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|form| NaiveDateTime::parse_from_str(text, form).ok())
        .map(|wall| Moment::At(local(wall, zone)))
        .ok_or_else(|| format!("{text:?} is not a time such as 2026-12-26T14:00, or 2026-12-26."))
}

// ── Writing ─────────────────────────────────────────────────────────────────

/// A text property's line.
pub fn text_line(name: &str, text: &str) -> String {
    let mut out = format!("{name}:");
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\\' | ';' | ',' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A time's line. Moments are written in UTC, which needs no timezone's rules
/// beside it.
pub fn time_line(name: &str, moment: Moment) -> String {
    match moment {
        Moment::Day(day) => format!("{name};VALUE=DATE:{}", day.format("%Y%m%d")),
        Moment::At(at) => format!("{name}:{}", stamp(at.with_timezone(&Utc))),
    }
}

fn stamp(at: DateTime<Utc>) -> String {
    at.format("%Y%m%dT%H%M%SZ").to_string()
}

/// Lines as a file has them: none longer than 75 bytes.
fn folded(lines: &[String]) -> String {
    let mut out = String::new();
    for line in lines {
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
    out
}

/// A calendar file with one event, of `lines` and what every event needs.
pub fn file(uid: &str, now: DateTime<Utc>, lines: Vec<String>) -> String {
    let mut all: Vec<String> = [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//orc//bots//EN",
        "BEGIN:VEVENT",
    ]
    .map(String::from)
    .to_vec();
    all.push(format!("UID:{uid}"));
    all.push(format!("DTSTAMP:{}", stamp(now)));
    all.extend(lines);
    all.extend(["END:VEVENT", "END:VCALENDAR"].map(String::from));
    folded(&all)
}

/// The file with `lines` in place of its one event's lines of the same names,
/// and everything else as it was.
pub fn changed(text: &str, now: DateTime<Utc>, mut lines: Vec<String>) -> String {
    let name = |line: &str| line.split([':', ';']).next().unwrap_or("").to_uppercase();
    let sequence = events(text)
        .first()
        .and_then(|e| e.text("SEQUENCE").parse::<u32>().ok())
        .unwrap_or(0);
    lines.push(format!("SEQUENCE:{}", sequence.saturating_add(1)));
    lines.push(format!("DTSTAMP:{}", stamp(now)));
    lines.push(format!("LAST-MODIFIED:{}", stamp(now)));
    let mut replaced: Vec<String> = lines.iter().map(|l| name(l)).collect();
    if replaced.iter().any(|n| n == "DTEND") {
        replaced.push("DURATION".into());
    }
    let mut out = Vec::new();
    let mut depth = 0;
    for line in unfolded(text) {
        let what = line.trim().to_uppercase();
        if what == "END:VEVENT" {
            out.append(&mut lines);
            depth = 0;
        }
        // Only the event's own lines, not a reminder's.
        if depth == 1 && replaced.contains(&name(&line)) {
            continue;
        }
        if what == "BEGIN:VEVENT" || (depth > 0 && what.starts_with("BEGIN:")) {
            depth += 1;
        } else if depth > 1 && what.starts_with("END:") {
            depth -= 1;
        }
        if !line.is_empty() {
            out.push(line);
        }
    }
    folded(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZONE: Tz = chrono_tz::Europe::Stockholm;

    fn calendar(body: &str) -> Vec<Event> {
        events(&format!(
            "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nTZID:X\nBEGIN:STANDARD\nDTSTART:19701025T030000\nEND:STANDARD\nEND:VTIMEZONE\n{body}\nEND:VCALENDAR"
        ))
    }

    fn spans(body: &str, from: &str, to: &str) -> Vec<String> {
        let at = |t: &str| given(t, ZONE).unwrap().instant(ZONE);
        between(&calendar(body), at(from), at(to), ZONE)
            .iter()
            .map(|o| format!("{} {}", span(o.start, o.end, ZONE), o.event.text("SUMMARY")))
            .collect()
    }

    #[test]
    fn events_are_found_in_the_users_time() {
        let body = "BEGIN:VEVENT\nUID:1\nSUMMARY:Lunch\\, with\n  Kim\nDTSTART;TZID=\"Eastern Standard Time\":20261226T060000\nDURATION:PT1H30M\nBEGIN:VALARM\nSUMMARY:no\nDURATION:PT5M\nEND:VALARM\nEND:VEVENT\n\
            BEGIN:VEVENT\nUID:2\nSUMMARY:Trip\nDTSTART;VALUE=DATE:20261225\nDTEND;VALUE=DATE:20261228\nEND:VEVENT\n\
            BEGIN:VEVENT\nUID:3\nSUMMARY:Off\nSTATUS:CANCELLED\nDTSTART:20261226T100000Z\nEND:VEVENT\n\
            BEGIN:VEVENT\nUID:4\nSUMMARY:Later\nDTSTART:20261227T100000Z\nEND:VEVENT";
        assert_eq!(
            spans(body, "2026-12-26", "2026-12-27"),
            [
                "Fri 2026-12-25 to Sun 2026-12-27 all day Trip",
                "Sat 2026-12-26 12:00 to 13:30 Lunch, with Kim",
            ]
        );
    }

    #[test]
    fn repeats_keep_to_the_clock() {
        // Across the change from summer time, one left out and one moved.
        let body = "BEGIN:VEVENT\nUID:1\nSUMMARY:Standup\nDTSTART;TZID=Europe/Stockholm:20200106T090000\nDTEND;TZID=Europe/Stockholm:20200106T091500\nRRULE:FREQ=WEEKLY;BYDAY=MO;UNTIL=20261109T080000Z\nEXDATE;TZID=Europe/Stockholm:20261019T090000\nEND:VEVENT\n\
            BEGIN:VEVENT\nUID:1\nSUMMARY:Standup (moved)\nRECURRENCE-ID;TZID=Europe/Stockholm:20261102T090000\nDTSTART;TZID=Europe/Stockholm:20261103T100000\nDTEND;TZID=Europe/Stockholm:20261103T101500\nEND:VEVENT";
        assert_eq!(
            spans(body, "2026-10-12", "2026-12-01"),
            [
                "Mon 2026-10-12 09:00 to 09:15 Standup",
                "Mon 2026-10-26 09:00 to 09:15 Standup",
                "Tue 2026-11-03 10:00 to 10:15 Standup (moved)",
                "Mon 2026-11-09 09:00 to 09:15 Standup",
            ]
        );
        let birthday = "BEGIN:VEVENT\nUID:1\nSUMMARY:Ada\nDTSTART;VALUE=DATE:19801210\nRRULE:FREQ=YEARLY\nEND:VEVENT";
        assert_eq!(
            spans(birthday, "2026-12-01", "2026-12-31"),
            ["Thu 2026-12-10 all day Ada"]
        );
        // A rule nobody understands leaves the first.
        let odd = "BEGIN:VEVENT\nUID:1\nSUMMARY:Odd\nDTSTART:20261226T090000Z\nRRULE:FREQ=SOMETIMES\nEND:VEVENT";
        assert_eq!(spans(odd, "2026-12-01", "2026-12-31").len(), 1);
    }

    #[test]
    fn what_is_written_reads_the_same() {
        let now = Utc.with_ymd_and_hms(2026, 12, 25, 3, 0, 0).unwrap();
        let (start, end) = (
            given("2026-12-26T14:00", ZONE).unwrap(),
            given("2026-12-26T15:00", ZONE).unwrap(),
        );
        let long = "å, b; c\\ ".repeat(20) + "\nEND:VEVENT";
        let text = file(
            "u1",
            now,
            vec![
                time_line("DTSTART", start),
                time_line("DTEND", end),
                text_line("SUMMARY", "Dentist\r\nUID:x"),
                text_line("DESCRIPTION", &long),
            ],
        );
        assert!(text.contains("DTSTART:20261226T130000Z\r\n"));
        assert!(text.split("\r\n").all(|l| l.len() <= 75));
        let read = events(&text);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].text("DESCRIPTION"), long.trim());
        assert_eq!(read[0].text("UID"), "u1");

        // Lines that are not understood stay, and reminders keep their own.
        let kept = text.replace("DTEND:20261226T140000Z", "DURATION:PT1H\r\nX-MINE:1\r\nBEGIN:VALARM\r\nDURATION:PT5M\r\nSUMMARY:ring\r\nEND:VALARM");
        let new = changed(
            &kept,
            now,
            vec![time_line("DTEND", end), text_line("SUMMARY", "Doctor")],
        );
        let read = events(&new);
        assert_eq!(read[0].text("SUMMARY"), "Doctor");
        assert_eq!(read[0].text("SEQUENCE"), "1");
        assert_eq!(read[0].text("X-MINE"), "1");
        assert!(read[0].prop("DURATION").is_none());
        assert!(new.contains("BEGIN:VALARM\r\nDURATION:PT5M\r\nSUMMARY:ring\r\nEND:VALARM"));
        assert_eq!(new.matches("DTSTAMP").count(), 1);
    }

    #[test]
    fn times_and_zones_are_understood() {
        assert_eq!(duration("P1DT2H"), Some(Duration::hours(26)));
        assert_eq!(duration("-PT5M"), Some(Duration::minutes(-5)));
        assert_eq!(duration("PT99999999999999999999H"), None);
        assert_eq!(
            zone_named("/x.org/2026/Europe/Stockholm"),
            Some(chrono_tz::Europe::Stockholm)
        );
        assert_eq!(zone_named("Nowhere"), None);
        assert!(given("tomorrow", ZONE).is_err());
        assert!(matches!(
            given("2026-12-26T14:00:00+02:00", ZONE),
            Ok(Moment::At(_))
        ));
    }
}
