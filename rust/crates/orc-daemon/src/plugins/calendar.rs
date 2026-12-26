//! The user's calendars, in two ways:
//!
//! - [`CalendarPlugin`]: a CalDAV account (Nextcloud, iCloud, Fastmail,
//!   Radicale and others), which can be read and changed.
//! - [`CalendarLinkPlugin`]: the secret links Google, Outlook and others give a
//!   calendar, which can only be read.
//!
//! An event is changed or deleted by its id together with its title and start.
//! Those are what the user is shown when asked, so they are compared with the
//! event before anything is done to it.

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use reqwest::{Method, StatusCode, header};
use roxmltree::{Document, Node};
use serde_json::{Value, json};
use url::Url;

use super::ical::{self, Moment, span};
use super::repos::{MAX_ANSWER, needed, word};
use super::{Answer, Described, Field, Kind, Plugin, Tool, web};
use crate::bots::cut;

pub struct CalendarPlugin;
pub struct CalendarLinkPlugin;

/// The most events one answer lists.
const MAX_EVENTS: usize = 200;
/// The most of an event's notes in a list.
const MAX_NOTES: usize = 500;
const MAX_DAYS: i64 = 400;
const MAX_LINKS: usize = 10;

const ZONE: (&str, &str, bool) = (
    "timezone",
    "The user's timezone, such as Europe/Stockholm: their messages come with it.",
    true,
);
const ID: (&str, &str, bool) = ("id", "The event's id, from list_events.", true);
const TITLE: (&str, &str, bool) = ("title", "The event's title as it is now.", true);
const START: (&str, &str, bool) = (
    "start",
    "When it starts now, such as 2026-12-26T14:00, or 2026-12-26 for a whole day.",
    true,
);

const LIST_EVENTS: Tool = Tool {
    name: "list_events",
    description: "What is in the user's calendars, the earliest first, repeating events included.",
    args: &[
        ZONE,
        (
            "from",
            "The first day, as 2026-12-26; today if left out.",
            false,
        ),
        (
            "to",
            "The last day, included; a week after the first if left out.",
            false,
        ),
        (
            "query",
            "Only events with this text in their title, place or notes.",
            false,
        ),
    ],
    writes: false,
};

const TOOLS: &[Tool] = &[
    Tool {
        name: "list_calendars",
        description: "The user's calendars you can use.",
        args: &[],
        writes: false,
    },
    LIST_EVENTS,
    Tool {
        name: "create_event",
        description: "Add an event that does not repeat. The user is asked first.",
        args: &[
            ("title", "Its title.", true),
            (
                "start",
                "When it starts, such as 2026-12-26T14:00 on the user's clock, or 2026-12-26 for a whole day.",
                true,
            ),
            (
                "end",
                "When it ends, in the same form; for whole days the last day.",
                true,
            ),
            ZONE,
            (
                "calendar",
                "The calendar's name, if the user has several.",
                false,
            ),
            ("location", "Where it is.", false),
            ("notes", "Notes on it.", false),
        ],
        writes: true,
    },
    Tool {
        name: "change_event",
        description: "Change an event that does not repeat and has no guests. Give only the \
            new_ values that change. The user is asked first.",
        args: &[
            ID,
            TITLE,
            START,
            ZONE,
            ("new_title", "Its new title.", false),
            (
                "new_start",
                "When it starts instead. Needs new_end too.",
                false,
            ),
            (
                "new_end",
                "When it ends instead; for whole days the last day.",
                false,
            ),
            ("new_location", "Where it is instead.", false),
            ("new_notes", "The notes instead of those it has.", false),
        ],
        writes: true,
    },
    Tool {
        name: "delete_event",
        description: "Delete an event that does not repeat and has no guests. The user is asked first.",
        args: &[ID, TITLE, START, ZONE],
        writes: true,
    },
];

impl Plugin for CalendarPlugin {
    fn id(&self) -> &'static str {
        "calendar"
    }

    fn name(&self) -> &'static str {
        "Calendar"
    }

    fn about(&self) -> &'static str {
        "See and plan your days with a CalDAV calendar: iCloud, Nextcloud, Fastmail and others. Asks before it adds, changes or deletes events."
    }

    fn fields(&self) -> &'static [Field] {
        &[
            Field {
                id: "server",
                label: "Server",
                kind: Kind::Address,
                placeholder: "https://caldav.icloud.com",
                help: "The CalDAV address of the account, or of one calendar.",
            },
            Field {
                id: "user",
                label: "User name",
                kind: Kind::Address,
                placeholder: "",
                help: "Often your email address.",
            },
            Field {
                id: "password",
                label: "Password",
                kind: Kind::Secret,
                placeholder: "",
                help: "Make an app password for orc in the account's settings; iCloud and Fastmail take nothing else. orc keeps it on the daemon's computer.",
            },
            Field {
                id: "calendars",
                label: "Calendars",
                kind: Kind::Text,
                placeholder: "Home, Work",
                help: "Leave it empty for all of them.",
            },
        ]
    }

    fn check(&self, settings: &Value) -> Result<Value, String> {
        let server = web::address(word(settings, "server"))?;
        let user = needed(settings, "user").map_err(|_| "The user name is missing.")?;
        if user.contains(':') {
            return Err("A user name has no colon in it.".into());
        }
        // Passwords can start or end with a space, so it is stored as given.
        let password = word(settings, "password");
        if password.trim().is_empty() {
            return Err("The password is missing.".into());
        }
        let calendars = names(settings).join(", ");
        Ok(json!({
            "server": server.as_str(), "user": user, "password": password, "calendars": calendars,
        }))
    }

    fn try_out<'a>(&'a self, settings: &'a Value) -> Answer<'a, Result<(), String>> {
        Box::pin(async move {
            Account(settings).calendars().await?;
            Ok(())
        })
    }

    fn tools(&self) -> &'static [Tool] {
        TOOLS
    }

    fn describe(&self, tool: &str, args: &Value) -> Option<Described> {
        let text = |key: &str| word(args, key).trim();
        let zone = ical::timezone(args).unwrap_or(Tz::UTC);
        let at = |from: &str, to: &str| match times(text(from), text(to), zone) {
            Ok((start, end)) => format!("{} ({zone})", span(start, end, zone)),
            Err(_) => format!("{} to {}", text(from), text(to)),
        };
        let now = match ical::given(text("start"), zone) {
            Ok(Moment::At(at)) => format!("{} ({zone})", at.format("%a %Y-%m-%d %H:%M")),
            Ok(Moment::Day(day)) => day.format("%a %Y-%m-%d").to_string(),
            Err(_) => text("start").to_string(),
        };
        let lines = |of: &[(&str, &str)]| {
            let filled = of.iter().filter(|(key, _)| !text(key).is_empty());
            filled
                .map(|(key, label)| format!("{label}: {}", text(key)))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let (summary, text) = match tool {
            "create_event" => (
                format!(
                    "add {:?} to your calendar: {}",
                    text("title"),
                    at("start", "end")
                ),
                lines(&[
                    ("calendar", "Calendar"),
                    ("location", "Place"),
                    ("notes", "Notes"),
                ]),
            ),
            "change_event" => {
                let mut to = lines(&[("new_title", "Title")]);
                if !text("new_start").is_empty() || !text("new_end").is_empty() {
                    to.push_str(&format!("\nTime: {}", at("new_start", "new_end")));
                }
                to.push('\n');
                to.push_str(&lines(&[("new_location", "Place"), ("new_notes", "Notes")]));
                (
                    format!("change {:?} on {now}", text("title")),
                    to.trim().to_string(),
                )
            }
            "delete_event" => (
                format!("delete {:?} on {now}", text("title")),
                String::new(),
            ),
            _ => return None,
        };
        Some(Described { summary, text })
    }

    fn problem(&self) -> Answer<'_, Option<String>> {
        Box::pin(async { None })
    }

    fn call<'a>(
        &'a self,
        settings: &'a Value,
        tool: &'a str,
        args: &'a Value,
    ) -> Answer<'a, Result<String, String>> {
        Box::pin(async move {
            let account = Account(settings);
            let answer = match tool {
                "list_calendars" => {
                    let calendars = account.calendars().await?;
                    let names = calendars.iter().map(|c| format!("- {}", c.name));
                    names.collect::<Vec<_>>().join("\n")
                }
                "list_events" => {
                    let range = Range::of(args, Utc::now())?;
                    let mut sources = Vec::new();
                    for calendar in account.calendars().await? {
                        for (id, text) in account.events(&calendar, &range).await? {
                            sources.push(Source {
                                calendar: calendar.name.clone(),
                                id,
                                events: ical::events(&text),
                            });
                        }
                    }
                    range.listed(&sources)
                }
                "create_event" => account.create(args).await?,
                "change_event" => account.change(args).await?,
                "delete_event" => account.delete(args).await?,
                _ => return Err(format!("There is no tool {tool}.")),
            };
            Ok(cut(&answer, MAX_ANSWER))
        })
    }
}

impl Plugin for CalendarLinkPlugin {
    fn id(&self) -> &'static str {
        "calendarlink"
    }

    fn name(&self) -> &'static str {
        "Calendar link"
    }

    fn about(&self) -> &'static str {
        "See your days through a calendar's secret link, as Google Calendar and Outlook have. It can only read."
    }

    fn fields(&self) -> &'static [Field] {
        &[Field {
            id: "links",
            label: "Links",
            kind: Kind::Secret,
            placeholder: "https://calendar.google.com/calendar/ical/…/basic.ics",
            help: "In Google Calendar it is the calendar's \"Secret address in iCal format\"; in Outlook, publish the calendar and copy the ICS link. Separate several with spaces. Whoever has a link can read the calendar; orc keeps it on the daemon's computer.",
        }]
    }

    fn check(&self, settings: &Value) -> Result<Value, String> {
        let mut links = Vec::new();
        for link in word(settings, "links").split_whitespace() {
            let link = link.replacen("webcal://", "https://", 1);
            // Said without the link, which is a secret.
            let url = web::address(&link).map_err(|_| "That is not a calendar's link.")?;
            links.push(url.to_string());
        }
        if links.is_empty() {
            return Err("The link is missing.".into());
        }
        if links.len() > MAX_LINKS {
            return Err(format!("Give {MAX_LINKS} links at most."));
        }
        Ok(json!({ "links": links.join(" ") }))
    }

    fn try_out<'a>(&'a self, settings: &'a Value) -> Answer<'a, Result<(), String>> {
        Box::pin(async move { linked(settings).await.map(|_| ()) })
    }

    fn tools(&self) -> &'static [Tool] {
        &[LIST_EVENTS]
    }

    fn describe(&self, _tool: &str, _args: &Value) -> Option<Described> {
        None
    }

    fn problem(&self) -> Answer<'_, Option<String>> {
        Box::pin(async { None })
    }

    fn call<'a>(
        &'a self,
        settings: &'a Value,
        tool: &'a str,
        args: &'a Value,
    ) -> Answer<'a, Result<String, String>> {
        Box::pin(async move {
            if tool != LIST_EVENTS.name {
                return Err(format!("There is no tool {tool}."));
            }
            let range = Range::of(args, Utc::now())?;
            Ok(cut(&range.listed(&linked(settings).await?), MAX_ANSWER))
        })
    }
}

/// The calendars behind the links.
async fn linked(settings: &Value) -> Result<Vec<Source>, String> {
    let mut sources = Vec::new();
    for link in word(settings, "links").split_whitespace() {
        let answer = web::send(web::client()?.get(link)).await?;
        let text = String::from_utf8_lossy(&answer.body);
        if !answer.status.is_success() {
            return Err(format!(
                "A calendar's link does not work (the server answered {}). The user can copy it anew into the bot's plugins.",
                answer.status
            ));
        }
        if !text
            .trim_start()
            .trim_start_matches('\u{feff}')
            .starts_with("BEGIN:VCALENDAR")
        {
            return Err("A link leads to something that is not a calendar.".into());
        }
        let name = text.lines().find_map(|l| l.strip_prefix("X-WR-CALNAME:"));
        sources.push(Source {
            calendar: name.unwrap_or("Calendar").trim().to_string(),
            id: String::new(),
            events: ical::events(&text),
        });
    }
    Ok(sources)
}

/// Events that came together: a calendar's, or those of one file in it.
struct Source {
    calendar: String,
    /// What to change them by; empty where that is not possible.
    id: String,
    events: Vec<ical::Event>,
}

/// What a list is asked for.
struct Range {
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    zone: Tz,
    query: String,
}

impl Range {
    fn of(args: &Value, now: DateTime<Utc>) -> Result<Self, String> {
        let zone = ical::timezone(args)?;
        let day = |key: &str| match needed(args, key) {
            Ok(text) => ical::given(&text, zone).map(Some),
            Err(_) => Ok(None),
        };
        let today = Moment::Day(now.with_timezone(&zone).date_naive());
        let from = day("from")?.unwrap_or(today).instant(zone);
        let to = match day("to")? {
            Some(Moment::Day(last)) => Moment::Day(last.succ_opt().unwrap_or(last)).instant(zone),
            Some(at) => at.instant(zone),
            None => from + Duration::days(7),
        };
        if to <= from {
            return Err("to must not be before from.".into());
        }
        if to - from > Duration::days(MAX_DAYS) {
            return Err("Ask for a year at most.".into());
        }
        let query = word(args, "query").trim().to_lowercase();
        Ok(Self {
            from,
            to,
            zone,
            query,
        })
    }

    fn listed(&self, sources: &[Source]) -> String {
        let mut found: Vec<(DateTime<Utc>, String)> = Vec::new();
        for source in sources {
            for o in ical::between(&source.events, self.from, self.to, self.zone) {
                let [title, place, notes] =
                    ["SUMMARY", "LOCATION", "DESCRIPTION"].map(|name| o.event.text(name));
                let all = format!("{title}\n{place}\n{notes}").to_lowercase();
                if !all.contains(&self.query) {
                    continue;
                }
                let mut line = format!(
                    "- {}: {title:?} in {}",
                    span(o.start, o.end, self.zone),
                    source.calendar
                );
                if !place.is_empty() {
                    line.push_str(&format!(", at {place}"));
                }
                if o.event.repeats() {
                    line.push_str(", repeats");
                }
                if o.event.has_guests() {
                    line.push_str(", has guests");
                }
                if let Some(name) = o.event.unknown_zone() {
                    line.push_str(&format!(
                        ", in the timezone {name:?}, which orc does not know, so the time can be wrong"
                    ));
                }
                if !source.id.is_empty() {
                    line.push_str(&format!(", id {}", source.id));
                }
                if !notes.trim().is_empty() {
                    let notes = cut(notes.trim(), MAX_NOTES).replace('\n', "\n  ");
                    line.push_str(&format!("\n  {notes}"));
                }
                found.push((o.start.instant(self.zone), line));
            }
        }
        if found.is_empty() {
            return "Nothing in that time.".into();
        }
        found.sort_by_key(|(at, _)| *at);
        let more = found.len().saturating_sub(MAX_EVENTS);
        let lines = found.into_iter().take(MAX_EVENTS).map(|(_, line)| line);
        let mut out = lines.collect::<Vec<_>>().join("\n");
        if more > 0 {
            out.push_str(&format!("\n({more} more; ask for less time.)"));
        }
        out
    }
}

/// An event's start and end, from the first and last day or two times.
fn times(start: &str, end: &str, zone: Tz) -> Result<(Moment, Moment), String> {
    let (start, end) = (ical::given(start, zone)?, ical::given(end, zone)?);
    match (start, end) {
        (Moment::Day(from), Moment::Day(last)) if last >= from => {
            Ok((start, Moment::Day(last.succ_opt().unwrap_or(last))))
        }
        (Moment::At(from), Moment::At(to)) if to >= from => Ok((start, end)),
        (Moment::Day(_), Moment::At(_)) | (Moment::At(_), Moment::Day(_)) => {
            Err("Give both start and end a time, or neither.".into())
        }
        _ => Err("It must not end before it starts.".into()),
    }
}

/// The calendars the user limits the bot to; none is all.
fn names(settings: &Value) -> Vec<String> {
    let names = word(settings, "calendars").split(',').map(str::trim);
    names.filter(|n| !n.is_empty()).map(String::from).collect()
}

// ── CalDAV ──────────────────────────────────────────────────────────────────

const DAV: &str = "DAV:";
const CAL: &str = "urn:ietf:params:xml:ns:caldav";

/// What an account is asked about each thing in it.
const PROPS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop>
<d:resourcetype/><d:displayname/><d:current-user-principal/><c:calendar-home-set/><c:supported-calendar-component-set/>
</d:prop></d:propfind>"#;

struct Account<'a>(&'a Value);

struct Calendar {
    name: String,
    /// Ends with a slash.
    url: Url,
}

/// Something in an account, as a PROPFIND tells of it.
struct Found {
    url: Url,
    name: String,
    /// It is a calendar, and one for events.
    calendar: bool,
    principal: Option<String>,
    home: Option<String>,
}

struct Reply {
    status: StatusCode,
    text: String,
    location: Option<String>,
    etag: Option<String>,
}

/// Where a server says something is. The password goes there, so it has to be
/// the same server, or over https another of the same domain (iCloud's
/// calendars are on a different host than its front door).
fn leads(from: &Url, href: &str) -> Result<Url, String> {
    let to = from
        .join(href)
        .map_err(|_| "The server gave an address that is none.".to_string())?;
    let same = to.origin() == from.origin();
    let sibling = || {
        let (Some(a), Some(b)) = (from.host_str(), to.host_str()) else {
            return false;
        };
        let domain = a.split_once('.').map_or("", |(_, domain)| domain);
        let both = from.scheme() == "https" && to.scheme() == "https";
        both && domain.contains('.') && b.ends_with(&format!(".{domain}"))
    };
    if same || sibling() {
        Ok(to)
    } else {
        Err(format!(
            "The server sends orc on to {}, where it does not take the user's password.",
            to.host_str().unwrap_or("another place")
        ))
    }
}

fn child<'a>(node: Node<'a, 'a>, space: &str, name: &str) -> Option<Node<'a, 'a>> {
    node.descendants().find(|n| n.has_tag_name((space, name)))
}

/// The `href` in the property `name`.
fn href(node: Node, space: &str, name: &str) -> Option<String> {
    let href = child(child(node, space, name)?, DAV, "href")?;
    Some(href.text()?.trim().to_string())
}

fn responses<'a>(doc: &'a Document) -> impl Iterator<Item = Node<'a, 'a>> {
    doc.descendants()
        .filter(|n| n.has_tag_name((DAV, "response")))
}

fn xml(text: &str) -> Result<Document<'_>, String> {
    Document::parse(text).map_err(|_| "That server does not answer as CalDAV does.".into())
}

fn found(at: &Url, text: &str) -> Result<Vec<Found>, String> {
    let doc = xml(text)?;
    let mut all = Vec::new();
    for node in responses(&doc) {
        let Some(path) = child(node, DAV, "href").and_then(|n| n.text()) else {
            continue;
        };
        let types = child(node, DAV, "resourcetype");
        let kinds = child(node, CAL, "supported-calendar-component-set");
        let events = kinds.is_none_or(|set| {
            let mut kinds = set.descendants().filter_map(|n| n.attribute("name"));
            let mut any = false;
            kinds.any(|k| {
                any = true;
                k == "VEVENT"
            }) || !any
        });
        let mut url = leads(at, path.trim())?;
        if !url.path().ends_with('/') {
            url.set_path(&format!("{}/", url.path()));
        }
        let name = child(node, DAV, "displayname").and_then(|n| n.text());
        let last = url.path().trim_end_matches('/').rsplit('/').next();
        all.push(Found {
            name: name.or(last).unwrap_or("Calendar").trim().to_string(),
            calendar: events && types.is_some_and(|t| child(t, CAL, "calendar").is_some()),
            principal: href(node, DAV, "current-user-principal"),
            home: href(node, CAL, "calendar-home-set"),
            url,
        });
    }
    Ok(all)
}

impl Account<'_> {
    async fn ask(
        &self,
        method: &str,
        url: &Url,
        headers: &[(&'static str, &str)],
        body: String,
    ) -> Result<Reply, String> {
        let method = Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
        let mut request = web::client()?
            .request(method, url.clone())
            .basic_auth(word(self.0, "user"), Some(word(self.0, "password")))
            .body(body);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let answer = web::send(request).await?;
        let header = |name| Some(answer.headers.get(name)?.to_str().ok()?.to_string());
        if answer.status == StatusCode::UNAUTHORIZED {
            return Err("The calendar server does not accept the user name and password. The user can set them anew in the bot's plugins; many need an app password.".into());
        }
        Ok(Reply {
            location: header(header::LOCATION),
            etag: header(header::ETAG),
            status: answer.status,
            text: String::from_utf8_lossy(&answer.body).into_owned(),
        })
    }

    async fn propfind(&self, url: &Url, depth: &str) -> Result<Reply, String> {
        let headers = [("depth", depth), ("content-type", "application/xml")];
        self.ask("PROPFIND", url, &headers, PROPS.into()).await
    }

    /// What is at `url`, or the one place it sends to; `None` if nothing answers.
    async fn look(&self, url: &Url) -> Result<Option<(Url, Found)>, String> {
        let mut url = url.clone();
        for _ in 0..3 {
            let reply = self.propfind(&url, "0").await?;
            if reply.status.is_redirection() {
                let to = reply.location.unwrap_or_default();
                url = leads(&url, &to)?;
                continue;
            }
            if reply.status != StatusCode::MULTI_STATUS {
                return Ok(None);
            }
            let first = found(&url, &reply.text)?.into_iter().next();
            return Ok(first.map(|f| (url, f)));
        }
        Ok(None)
    }

    /// The calendars the bot can use; never none.
    async fn calendars(&self) -> Result<Vec<Calendar>, String> {
        let server = Url::parse(word(self.0, "server")).map_err(|e| e.to_string())?;
        let known = server
            .join("/.well-known/caldav")
            .map_err(|e| e.to_string())?;
        let mut all = Vec::new();
        for start in [server, known] {
            let Some((at, first)) = self.look(&start).await? else {
                continue;
            };
            if first.calendar {
                all.push(first);
                break;
            }
            let home = match (first.home, first.principal) {
                (Some(home), _) => Some(leads(&at, &home)?),
                (None, Some(principal)) => {
                    let principal = leads(&at, &principal)?;
                    match self.look(&principal).await? {
                        Some((
                            at,
                            Found {
                                home: Some(home), ..
                            },
                        )) => Some(leads(&at, &home)?),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some(home) = home {
                let reply = self.propfind(&home, "1").await?;
                let there = found(&home, &reply.text)?;
                all.extend(there.into_iter().filter(|f| f.calendar));
                break;
            }
        }
        if all.is_empty() {
            return Err("There is no calendar at that address.".into());
        }
        let only = names(self.0);
        let has = |name: &str| only.iter().any(|n| n.to_lowercase() == name.to_lowercase());
        let missing = only.iter().find(|n| {
            let there = |f: &Found| f.name.to_lowercase() == n.to_lowercase();
            !all.iter().any(there)
        });
        if let Some(name) = missing {
            let there: Vec<&str> = all.iter().map(|f| f.name.as_str()).collect();
            return Err(format!(
                "There is no calendar {name:?}. There are: {}.",
                there.join(", ")
            ));
        }
        all.retain(|f| only.is_empty() || has(&f.name));
        let calendars = all.into_iter().map(|f| Calendar {
            name: f.name,
            url: f.url,
        });
        Ok(calendars.collect())
    }

    /// The files with something in that time, by address.
    async fn events(
        &self,
        calendar: &Calendar,
        range: &Range,
    ) -> Result<Vec<(String, String)>, String> {
        let stamp = |at: DateTime<Utc>| at.format("%Y%m%dT%H%M%SZ");
        let query = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-data/></d:prop>
<c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{}" end="{}"/></c:comp-filter></c:comp-filter></c:filter>
</c:calendar-query>"#,
            // Whole days are the server's to place, so a day more on both sides.
            stamp(range.from - Duration::days(1)),
            stamp(range.to + Duration::days(1)),
        );
        let headers = [("depth", "1"), ("content-type", "application/xml")];
        let reply = self.ask("REPORT", &calendar.url, &headers, query).await?;
        if reply.status != StatusCode::MULTI_STATUS {
            return Err(format!(
                "The calendar {} could not be read: the server answered {}.",
                calendar.name, reply.status
            ));
        }
        let doc = xml(&reply.text)?;
        let mut files = Vec::new();
        for node in responses(&doc) {
            let path = child(node, DAV, "href").and_then(|n| n.text());
            let data = child(node, CAL, "calendar-data").and_then(|n| n.text());
            if let (Some(path), Some(data)) = (path, data) {
                let url = leads(&calendar.url, path.trim())?;
                files.push((url.to_string(), data.to_string()));
            }
        }
        Ok(files)
    }

    /// The event a call names, its file and the file's version (if the server
    /// has a dependable one), once it is clear that it is the one the user was
    /// asked about.
    async fn event(&self, args: &Value) -> Result<(Url, String, Option<String>), String> {
        let zone = ical::timezone(args)?;
        let (id, title) = (needed(args, "id")?, needed(args, "title")?);
        let start = ical::given(&needed(args, "start")?, zone)?;
        let url = Url::parse(&id).ok().filter(|u| u.as_str() == id);
        let calendars = self.calendars().await?;
        let within = |url: &Url| {
            calendars.iter().any(|c| {
                let name = url.as_str().strip_prefix(c.url.as_str()).unwrap_or("");
                !name.is_empty()
                    && !name.contains(['/', '?', '#'])
                    && !name.to_lowercase().contains("%2f")
            })
        };
        let url = url
            .filter(within)
            .ok_or("There is no event with that id. Take it from list_events.")?;
        let reply = self.ask("GET", &url, &[], String::new()).await?;
        if !reply.status.is_success() {
            return Err("There is no event with that id any more.".into());
        }
        let events = ical::events(&reply.text);
        let [event] = events.as_slice() else {
            return Err("That event repeats, which orc cannot change. The user has to.".into());
        };
        if event.repeats() {
            return Err("That event repeats, which orc cannot change. The user has to.".into());
        }
        if event.has_guests() {
            return Err("That event has guests, whom the calendar may write to about a change. The user has to change it.".into());
        }
        let starts = event.start(zone).ok_or("That event has no start.")?;
        let whole = |m: Moment| matches!(m, Moment::Day(_));
        if event.text("SUMMARY").trim() != title
            || whole(starts) != whole(start)
            || !starts.same(start)
        {
            return Err(format!(
                "That id is of {:?} on {}, not of what the user was asked about.",
                event.text("SUMMARY"),
                span(starts, starts, zone)
            ));
        }
        let etag = reply.etag.filter(|e| !e.starts_with("W/"));
        Ok((url, reply.text, etag))
    }

    /// The version that must still be there when the file `text` is replaced.
    /// Where the server has none, the file is read once more, so that a change
    /// made elsewhere is not lost unnoticed.
    async fn version(&self, url: &Url, text: &str, etag: Option<String>) -> Result<String, String> {
        if let Some(etag) = etag {
            return Ok(etag);
        }
        let now = self.ask("GET", url, &[], String::new()).await?;
        if !now.status.is_success() || now.text != text {
            return Err(CHANGED.into());
        }
        Ok("*".into())
    }

    async fn create(&self, args: &Value) -> Result<String, String> {
        let zone = ical::timezone(args)?;
        let title = needed(args, "title")?;
        let (start, end) = times(&needed(args, "start")?, &needed(args, "end")?, zone)?;
        let calendars = self.calendars().await?;
        let named = needed(args, "calendar").ok();
        let calendar = match (&named, calendars.as_slice()) {
            (None, [one]) => Some(one),
            (None, _) => None,
            (Some(name), all) => all
                .iter()
                .find(|c| c.name.to_lowercase() == name.to_lowercase()),
        };
        let calendar = calendar.ok_or_else(|| {
            let names: Vec<&str> = calendars.iter().map(|c| c.name.as_str()).collect();
            format!("Say in which calendar: {}.", names.join(", "))
        })?;
        let mut lines = vec![
            ical::time_line("DTSTART", start),
            ical::time_line("DTEND", end),
            ical::text_line("SUMMARY", &title),
        ];
        for (key, name) in [("location", "LOCATION"), ("notes", "DESCRIPTION")] {
            if let Ok(text) = needed(args, key) {
                lines.push(ical::text_line(name, &text));
            }
        }
        let uid = uuid::Uuid::new_v4().to_string();
        let file = ical::file(&uid, Utc::now(), lines);
        let url = calendar
            .url
            .join(&format!("{uid}.ics"))
            .map_err(|e| e.to_string())?;
        self.put(&url, ("if-none-match", "*"), file).await?;
        Ok(format!(
            "Added {title:?} to {}: {}. Its id is {url}",
            calendar.name,
            span(start, end, zone)
        ))
    }

    async fn change(&self, args: &Value) -> Result<String, String> {
        let zone = ical::timezone(args)?;
        let mut lines = Vec::new();
        match (needed(args, "new_start"), needed(args, "new_end")) {
            (Ok(start), Ok(end)) => {
                let (start, end) = times(&start, &end, zone)?;
                lines.push(ical::time_line("DTSTART", start));
                lines.push(ical::time_line("DTEND", end));
            }
            (Err(_), Err(_)) => {}
            _ => return Err("Give both new_start and new_end.".into()),
        }
        for (key, name) in [
            ("new_title", "SUMMARY"),
            ("new_location", "LOCATION"),
            ("new_notes", "DESCRIPTION"),
        ] {
            if let Ok(text) = needed(args, key) {
                lines.push(ical::text_line(name, &text));
            }
        }
        if lines.is_empty() {
            return Err("Say what to change, with one of the new_ values.".into());
        }
        let (url, text, etag) = self.event(args).await?;
        let file = ical::changed(&text, Utc::now(), lines);
        let etag = self.version(&url, &text, etag).await?;
        self.put(&url, ("if-match", &etag), file).await?;
        Ok("Changed it.".into())
    }

    async fn delete(&self, args: &Value) -> Result<String, String> {
        let (url, text, etag) = self.event(args).await?;
        let etag = self.version(&url, &text, etag).await?;
        let headers = [("if-match", etag.as_str())];
        let reply = self.ask("DELETE", &url, &headers, String::new()).await?;
        done(&reply)?;
        Ok("Deleted it.".into())
    }

    async fn put(&self, url: &Url, only: (&'static str, &str), file: String) -> Result<(), String> {
        let headers = [only, ("content-type", "text/calendar; charset=utf-8")];
        done(&self.ask("PUT", url, &headers, file).await?)
    }
}

const CHANGED: &str = "The event was changed meanwhile. List the events again.";

/// Whether a change was made.
fn done(reply: &Reply) -> Result<(), String> {
    match reply.status {
        status if status.is_success() => Ok(()),
        StatusCode::PRECONDITION_FAILED => Err(CHANGED.into()),
        StatusCode::FORBIDDEN => Err("The user's account may not change that calendar.".into()),
        status => Err(format!("The calendar server answered {status}.")),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::http::{HeaderMap, Method as Verb, StatusCode as Status, Uri};
    use axum::response::{IntoResponse, Response};

    use super::*;

    type Files = Arc<Mutex<BTreeMap<String, String>>>;

    fn multistatus(responses: &str) -> Response {
        let text = format!(
            r#"<?xml version="1.0"?><multistatus xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">{responses}</multistatus>"#
        );
        (Status::MULTI_STATUS, text).into_response()
    }

    fn thing(path: &str, props: &str) -> String {
        format!(
            "<response><href>{path}</href><propstat><prop>{props}</prop><status>HTTP/1.1 200 OK</status></propstat></response>"
        )
    }

    /// A small CalDAV server with a Home and a Work calendar and a list of tasks.
    async fn fake() -> (Value, Files) {
        let files = Files::default();
        let kept = files.clone();
        let answer = async move |verb: Verb, uri: Uri, headers: HeaderMap, body: String| {
            // kim:pass
            if headers.get("authorization").and_then(|h| h.to_str().ok())
                != Some("Basic a2ltOnBhc3M=")
            {
                return Status::UNAUTHORIZED.into_response();
            }
            let path = uri.path().to_string();
            let calendar = |path: &str, name: &str, kind: &str| {
                thing(
                    path,
                    &format!(
                        r#"<displayname>{name}</displayname><resourcetype><collection/><C:calendar/></resourcetype><C:supported-calendar-component-set><C:comp name="{kind}"/></C:supported-calendar-component-set>"#
                    ),
                )
            };
            let mut files = kept.lock().unwrap();
            match (verb.as_str(), path.as_str()) {
                ("PROPFIND", "/.well-known/caldav") => {
                    (Status::MOVED_PERMANENTLY, [("location", "/dav/")]).into_response()
                }
                ("PROPFIND", "/dav/") => multistatus(&thing(
                    "/dav/",
                    "<resourcetype/><current-user-principal><href>/dav/kim/</href></current-user-principal>",
                )),
                ("PROPFIND", "/dav/kim/") => multistatus(&thing(
                    "/dav/kim/",
                    "<C:calendar-home-set><href>/cal/</href></C:calendar-home-set>",
                )),
                ("PROPFIND", "/cal/") => multistatus(
                    &(thing("/cal/", "<resourcetype><collection/></resourcetype>")
                        + &calendar("/cal/home/", "Home", "VEVENT")
                        + &calendar("/cal/work", "Work", "VEVENT")
                        + &calendar("/cal/todo/", "Todo", "VTODO")),
                ),
                ("REPORT", _) => {
                    let there = files.iter().filter(|(file, _)| file.starts_with(&path));
                    let there = there.map(|(file, text)| {
                        thing(file, &format!("<C:calendar-data>{text}</C:calendar-data>"))
                    });
                    multistatus(&there.collect::<String>())
                }
                // Without a version, and edited elsewhere once it was read.
                ("GET", _) if files.get(&path).is_some_and(|t| t.contains("X-WEAK")) => {
                    let text = files[&path].clone();
                    files.insert(path, text.replace("Bring card", "Bring money"));
                    ([("etag", "W/\"1\"")], text).into_response()
                }
                ("GET", _) => match files.get(&path) {
                    Some(text) => ([("etag", "\"1\"")], text.clone()).into_response(),
                    None => Status::NOT_FOUND.into_response(),
                },
                ("PUT", _) => {
                    if headers.contains_key("if-none-match") == files.contains_key(&path) {
                        return Status::PRECONDITION_FAILED.into_response();
                    }
                    files.insert(path, body);
                    Status::CREATED.into_response()
                }
                ("DELETE", _) => {
                    files.remove(&path);
                    Status::NO_CONTENT.into_response()
                }
                _ => Status::NOT_FOUND.into_response(),
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(answer))
                .await
                .unwrap();
        });
        let settings = json!({ "server": server, "user": "kim", "password": "pass" });
        (CalendarPlugin.check(&settings).unwrap(), files)
    }

    fn with(mut args: Value, more: Value) -> Value {
        let more = more.as_object().unwrap().clone();
        args.as_object_mut().unwrap().extend(more);
        args
    }

    #[tokio::test]
    async fn an_event_is_added_changed_and_deleted() {
        let (settings, files) = fake().await;
        CalendarPlugin.try_out(&settings).await.unwrap();
        let call = async |tool: &str, args: Value| {
            let args = with(args, json!({ "timezone": "Europe/Stockholm" }));
            CalendarPlugin.call(&settings, tool, &args).await
        };
        assert_eq!(
            call("list_calendars", json!({})).await.unwrap(),
            "- Home\n- Work"
        );
        let new = json!({
            "title": "Dentist", "start": "2026-12-28T14:00", "end": "2026-12-28T15:00", "notes": "Bring card",
        });
        let which = call("create_event", new.clone()).await.unwrap_err();
        assert!(which.contains("Home, Work"), "{which}");
        let added = call("create_event", with(new, json!({ "calendar": "work" }))).await;
        let id = added.unwrap().rsplit(' ').next().unwrap().to_string();
        assert!(id.contains("/cal/work/"), "{id}");

        let days = json!({ "from": "2026-12-28", "to": "2026-12-28" });
        let list = call("list_events", days.clone()).await.unwrap();
        assert_eq!(
            list,
            format!("- Mon 2026-12-28 14:00 to 15:00: \"Dentist\" in Work, id {id}\n  Bring card")
        );

        // Only what the user was asked about.
        let this = json!({ "id": id, "title": "Dentist", "start": "2026-12-28T14:00" });
        for wrong in [
            json!({ "title": "Doctor" }),
            json!({ "start": "2026-12-28T13:00" }),
            json!({ "start": "2026-12-28" }),
            json!({ "id": id.replace("/cal/work/", "/cal/todo/") }),
            json!({ "id": id.replace("/cal/work/", "/cal/work/../todo/") }),
            json!({ "id": "https://example.org/cal/work/x.ics" }),
        ] {
            let refused = call("delete_event", with(this.clone(), wrong.clone())).await;
            assert!(refused.is_err(), "{wrong}");
        }
        let change = json!({ "new_start": "2026-12-28T16:00", "new_end": "2026-12-28T16:30" });
        call("change_event", with(this.clone(), change))
            .await
            .unwrap();
        let list = call("list_events", days.clone()).await.unwrap();
        assert!(
            list.contains("16:00 to 16:30: \"Dentist\"") && list.contains("Bring card"),
            "{list}"
        );
        let this = with(this, json!({ "start": "2026-12-28T16:00" }));

        // Guests and repeats are the user's to handle.
        for line in ["ATTENDEE:mailto:a@b.c", "RRULE:FREQ=DAILY"] {
            let plain = files.lock().unwrap().clone();
            for text in files.lock().unwrap().values_mut() {
                *text = text.replace("END:VEVENT", &format!("{line}\r\nEND:VEVENT"));
            }
            assert!(call("delete_event", this.clone()).await.is_err(), "{line}");
            *files.lock().unwrap() = plain;
        }
        // What was changed elsewhere at that very moment is not lost.
        for text in files.lock().unwrap().values_mut() {
            *text = text.replace("END:VEVENT", "X-WEAK:1\r\nEND:VEVENT");
        }
        let gone = call("delete_event", this.clone()).await.unwrap_err();
        assert_eq!(gone, CHANGED);
        let list = call("list_events", days.clone()).await.unwrap();
        assert!(list.contains("Bring money"), "{list}");
        call("delete_event", this).await.unwrap();
        assert_eq!(
            call("list_events", days).await.unwrap(),
            "Nothing in that time."
        );
    }

    #[tokio::test]
    async fn a_bot_keeps_to_its_calendars() {
        let (mut settings, _) = fake().await;
        settings["calendars"] = json!("home");
        let none = json!({});
        let listed = CalendarPlugin.call(&settings, "list_calendars", &none);
        assert_eq!(listed.await.unwrap(), "- Home");
        settings["calendars"] = json!("Home, Hoome");
        let wrong = CalendarPlugin.try_out(&settings).await.unwrap_err();
        assert!(
            wrong.contains("\"Hoome\"") && wrong.contains("Work"),
            "{wrong}"
        );
        settings["password"] = json!("wrong");
        let refused = CalendarPlugin.try_out(&settings).await.unwrap_err();
        assert!(refused.contains("does not accept"), "{refused}");
    }

    #[test]
    fn the_password_stays_with_the_account() {
        let to = |from: &str, href: &str| leads(&Url::parse(from).unwrap(), href);
        assert!(to("https://a.org/x", "/y").is_ok());
        let icloud = "https://caldav.icloud.com/";
        assert!(to(icloud, "https://p12-caldav.icloud.com:443/1/").is_ok());
        for bad in [
            "https://icloud.com.evil.org/",
            "https://evilicloud.com/",
            "http://p12-caldav.icloud.com/",
        ] {
            assert!(to(icloud, bad).is_err(), "{bad}");
        }
        assert!(to("https://example.org/", "https://other.org/").is_err());
        assert!(to("http://cal.lan.home/", "http://x.lan.home/").is_err());
    }

    #[test]
    fn the_user_reads_what_would_happen() {
        let said = |tool: &str, args: Value| {
            let args = with(args, json!({ "timezone": "Europe/Stockholm" }));
            let d = CalendarPlugin.describe(tool, &args).unwrap();
            format!("{}\n{}", d.summary, d.text)
        };
        let new = json!({ "title": "Trip", "start": "2026-12-28", "end": "2026-12-29", "location": "Oslo" });
        assert_eq!(
            said("create_event", new),
            "add \"Trip\" to your calendar: Mon 2026-12-28 to Tue 2026-12-29 all day (Europe/Stockholm)\nPlace: Oslo"
        );
        let change = json!({
            "title": "Trip", "start": "2026-12-28T10:00", "new_title": "Tour",
            "new_start": "2026-12-29T09:00", "new_end": "2026-12-29T10:00",
        });
        assert_eq!(
            said("change_event", change),
            "change \"Trip\" on Mon 2026-12-28 10:00 (Europe/Stockholm)\nTitle: Tour\nTime: Tue 2026-12-29 09:00 to 10:00 (Europe/Stockholm)"
        );
    }

    #[tokio::test]
    async fn a_link_is_read() {
        let answer = async |uri: Uri| match uri.path() {
            "/ok.ics" => {
                "BEGIN:VCALENDAR\r\nX-WR-CALNAME:Kim\r\nBEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Lunch\r\nDTSTART:20261228T110000Z\r\nDTEND:20261228T120000Z\r\nEND:VEVENT\r\nEND:VCALENDAR"
            }
            _ => "<html>Sign in</html>",
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(answer))
                .await
                .unwrap();
        });
        let links = |text: String| CalendarLinkPlugin.check(&json!({ "links": text }));
        let settings = links(format!("{at}/ok.ics")).unwrap();
        CalendarLinkPlugin.try_out(&settings).await.unwrap();
        let args = json!({ "timezone": "Europe/Stockholm", "from": "2026-12-28" });
        let list = CalendarLinkPlugin.call(&settings, "list_events", &args);
        assert_eq!(
            list.await.unwrap(),
            "- Mon 2026-12-28 12:00 to 13:00: \"Lunch\" in Kim"
        );
        let html = links(format!("{at}/ok.ics {at}/other")).unwrap();
        assert!(CalendarLinkPlugin.try_out(&html).await.is_err());
        assert!(links(" ".into()).is_err());
        assert_eq!(
            links("webcal://x.org/a".into()).unwrap()["links"],
            "https://x.org/a"
        );
    }
}
