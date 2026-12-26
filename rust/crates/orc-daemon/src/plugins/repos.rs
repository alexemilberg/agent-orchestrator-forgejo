//! What the plugins for places that host repositories have in common: their
//! tools, the repositories a bot is kept to, and issues as an agent reads them
//! (Forgejo and Gitea answer in GitHub's shapes).

use std::cmp::Reverse;

use chrono::DateTime;
use futures_util::{StreamExt, stream};
use serde_json::Value;

use super::{Described, Tool};
use crate::bots::cut;
use crate::forge::github::valid_repo;

/// The most of an answer an agent is given.
pub const MAX_ANSWER: usize = 40_000;
/// The most of one comment, review or description.
pub const MAX_BODY: usize = 8_000;
pub const MAX_REPOS: usize = 50;

pub const REPO: (&str, &str, bool) = ("repo", "The repository, as owner/name.", true);
pub const NUMBER: (&str, &str, bool) = ("number", "The issue's or pull request's number.", true);

pub const READ_ISSUE: Tool = Tool {
    name: "read_issue",
    description: "Read an issue or pull request: its text and comments; of a pull request also \
        its reviews and checks.",
    args: &[REPO, NUMBER],
    writes: false,
};

pub const READ_DIFF: Tool = Tool {
    name: "read_diff",
    description: "Read what a pull request changes, as a diff.",
    args: &[REPO, ("number", "The pull request's number.", true)],
    writes: false,
};

pub const READ_FILE: Tool = Tool {
    name: "read_file",
    description: "Read a file in a repository, or list a folder.",
    args: &[
        REPO,
        (
            "path",
            "The file's or folder's path; empty for the top folder.",
            false,
        ),
        (
            "ref",
            "A branch, tag or commit; the default branch if left out.",
            false,
        ),
    ],
    writes: false,
};

pub const CREATE_ISSUE: Tool = Tool {
    name: "create_issue",
    description: "Open an issue. The user is asked first.",
    args: &[
        REPO,
        ("title", "Its title.", true),
        ("body", "Its text, in Markdown.", true),
        (
            "labels",
            "Labels the repository has, with commas between.",
            false,
        ),
    ],
    writes: true,
};

pub const COMMENT: Tool = Tool {
    name: "comment",
    description: "Comment on an issue or pull request. The user is asked first.",
    args: &[REPO, NUMBER, ("body", "The comment, in Markdown.", true)],
    writes: true,
};

pub const SET_STATE: Tool = Tool {
    name: "set_state",
    description: "Close or reopen an issue or pull request. The user is asked first.",
    args: &[REPO, NUMBER, ("state", "open or closed.", true)],
    writes: true,
};

pub const REVIEW_PULL_REQUEST: Tool = Tool {
    name: "review_pull_request",
    description: "Leave a review on a pull request. The user is asked first.",
    args: &[
        REPO,
        ("number", "The pull request's number.", true),
        ("verdict", "comment, approve or request_changes.", true),
        ("body", "The review, in Markdown.", true),
    ],
    writes: true,
};

/// The setting `repos` as it is stored, from names or addresses under `site`.
pub fn checked(settings: &Value, site: &str) -> Result<String, String> {
    let text = settings["repos"].as_str().unwrap_or("");
    let repos: Vec<&str> = text
        .split([',', ' ', '\n', '\t'])
        .map(|r| r.trim().trim_start_matches(site))
        .map(|r| r.trim_end_matches('/'))
        .filter(|r| !r.is_empty())
        .collect();
    if let Some(bad) = repos.iter().find(|r| !valid_repo(r)) {
        return Err(format!("{bad:?} is not a repository such as owner/name."));
    }
    if repos.len() > MAX_REPOS {
        return Err(format!("List {MAX_REPOS} repositories at most."));
    }
    Ok(repos.join(", "))
}

/// What a tool that writes is about to do.
pub fn describe(tool: &str, args: &Value) -> Option<Described> {
    let text = |key: &str| args[key].as_str().unwrap_or("").trim();
    let repo = text("repo");
    let at = format!("{repo}#{}", number(args).unwrap_or_default());
    let (summary, text) = match tool {
        "create_issue" => {
            let labels = match text("labels") {
                "" => String::new(),
                labels => format!("\n\nLabels: {labels}"),
            };
            (
                format!("open an issue in {repo}: {}", text("title")),
                format!("{}{labels}", text("body")),
            )
        }
        "comment" => (format!("comment on {at}"), text("body").into()),
        "set_state" => {
            let does = match text("state") {
                "open" => "reopen",
                _ => "close",
            };
            (format!("{does} {at}"), String::new())
        }
        "review_pull_request" => {
            let does = match text("verdict") {
                "approve" => "approve",
                "request_changes" => "request changes to",
                _ => "review",
            };
            (format!("{does} {at}"), text("body").into())
        }
        _ => return None,
    };
    Some(Described { summary, text })
}

/// The repositories a bot may use, in lower case; none listed is all.
pub struct Allowed(Vec<String>);

impl From<&Value> for Allowed {
    fn from(settings: &Value) -> Self {
        let repos = settings["repos"].as_str().unwrap_or("").split(',');
        Self(
            repos
                .map(|r| r.trim().to_lowercase())
                .filter(|r| !r.is_empty())
                .collect(),
        )
    }
}

impl Allowed {
    /// Those the user named; none is all.
    pub fn named(&self) -> &[String] {
        &self.0
    }

    pub fn has(&self, repo: &str) -> bool {
        self.0.is_empty() || self.0.contains(&repo.to_lowercase())
    }

    /// The repository a call names, if the bot may use it.
    pub fn repo(&self, args: &Value) -> Result<String, String> {
        let repo = args["repo"].as_str().unwrap_or("").trim();
        if !valid_repo(repo) {
            return Err(format!("{repo:?} is not a repository such as owner/name."));
        }
        if !self.has(repo) {
            return Err(format!(
                "The user has not given you {repo}. You can use: {}.",
                self.0.join(", ")
            ));
        }
        Ok(repo.to_string())
    }

    /// A search kept to the repositories.
    pub fn query(&self, args: &Value) -> Result<String, String> {
        let mut query = needed(args, "query")?;
        for repo in &self.0 {
            query.push_str(&format!(" repo:{repo}"));
        }
        Ok(query)
    }
}

/// What `ask` finds for each repository, a few at a time. Those that could not
/// be asked are told in the second part, a line each; when that is all of
/// them, the first one's error is the answer.
pub async fn of_each<T, F: Future<Output = Result<T, String>>>(
    repos: &[String],
    ask: impl Fn(String) -> F,
) -> Result<(Vec<T>, String), String> {
    let asking: Vec<F> = repos.iter().map(|r| ask(r.clone())).collect();
    let answers: Vec<_> = stream::iter(asking).buffered(8).collect().await;
    let (mut found, mut failed) = (Vec::new(), Vec::new());
    for (repo, answer) in repos.iter().zip(answers) {
        match answer {
            Ok(answer) => found.push(answer),
            Err(why) => failed.push((repo, why)),
        }
    }
    if let (true, Some((_, why))) = (found.is_empty(), failed.first()) {
        return Err(why.clone());
    }
    let failed = failed.iter().map(|(repo, why)| format!("\n{repo}: {why}"));
    Ok((found, failed.collect()))
}

/// Puts what changed last, by the time in `key`, first.
pub fn latest_first(list: &mut [Value], key: &str) {
    list.sort_by_key(|item| Reverse(DateTime::parse_from_rfc3339(word(item, key)).ok()));
}

/// A number, given as one or as text.
pub fn number(args: &Value) -> Result<u64, String> {
    let given = &args["number"];
    given
        .as_u64()
        .or_else(|| given.as_str()?.trim().trim_start_matches('#').parse().ok())
        .ok_or_else(|| "number must be an issue's or pull request's number.".into())
}

pub fn needed(args: &Value, key: &str) -> Result<String, String> {
    match args[key].as_str().map(str::trim) {
        Some(text) if !text.is_empty() => Ok(text.to_string()),
        _ => Err(format!("{key} is missing.")),
    }
}

/// `text` as one value in a URL's query, or (`path`) as a path.
pub fn encoded(text: &str, path: bool) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (path && b == b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The path a call names, ready for an address.
pub fn file_path(args: &Value) -> Result<String, String> {
    let path = args["path"].as_str().unwrap_or("").trim().trim_matches('/');
    if path.split('/').any(|part| part == "." || part == "..") {
        return Err("The path must not have . or .. in it.".into());
    }
    Ok(encoded(path, true))
}

pub fn word<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

pub fn login(value: &Value) -> &str {
    value["user"]["login"].as_str().unwrap_or("someone")
}

pub fn issue_text(repo: &str, issue: &Value) -> String {
    let labels: Vec<&str> = issue["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| word(l, "name"))
        .collect();
    let labels = if labels.is_empty() {
        String::new()
    } else {
        format!(", labels {}", labels.join(", "))
    };
    format!(
        "{repo}#{} {:?}\n{}, by {} on {}{labels}\n{}\n\n{}\n",
        issue["number"],
        word(issue, "title"),
        word(issue, "state"),
        login(issue),
        word(issue, "created_at"),
        word(issue, "html_url"),
        cut(word(issue, "body"), MAX_BODY),
    )
}

/// The comments or reviews in `list`, each under who wrote it.
/// The latest of them, as many as fit in `room` characters; `total` is how many
/// there are, when `list` can be only the last ones.
pub fn said_on(kind: &str, list: Option<&Value>, total: usize, room: usize) -> String {
    let Some(list) = list.and_then(Value::as_array) else {
        return format!("\n({kind}s could not be read.)\n");
    };
    let all: Vec<String> = list
        .iter()
        .filter(|c| !word(c, "body").is_empty() || !word(c, "state").is_empty())
        .map(|c| {
            let at = c["submitted_at"].as_str().unwrap_or(word(c, "created_at"));
            let state = match word(c, "state") {
                "" => String::new(),
                state => format!(" ({})", state.to_lowercase().replace('_', " ")),
            };
            let body = cut(word(c, "body"), MAX_BODY);
            format!("\n{kind} by {} on {at}{state}:\n{body}\n", login(c))
        })
        .collect();
    let mut used = 0;
    let fit = all.iter().rev().enumerate().take_while(|(i, text)| {
        used += text.chars().count();
        *i == 0 || used <= room
    });
    let shown = &all[all.len() - fit.count()..];
    let left_out = total.saturating_sub(list.len()) + all.len() - shown.len();
    let mut out = String::new();
    if left_out > 0 {
        let kind = kind.to_lowercase();
        out = format!("\n({left_out} earlier {kind}s are left out; these are the latest.)\n");
    }
    out + &shown.concat()
}

/// The room for the reviews in an answer; comments get what is left.
pub const REVIEWS_ROOM: usize = 12_000;

/// How much still fits in an answer after `out`.
pub fn room_after(out: &str) -> usize {
    (MAX_ANSWER - 200).saturating_sub(out.chars().count())
}

/// A folder's listing, if that is what a forge answered for a path.
pub fn folder(json: &Value) -> Option<String> {
    let entries = json.as_array().filter(|e| !e.is_empty())?;
    let lines: Option<Vec<String>> = entries
        .iter()
        .map(|entry| {
            entry["git_url"].as_str()?;
            let slash = if entry["type"].as_str()? == "dir" {
                "/"
            } else {
                ""
            };
            Some(format!("- {}{slash}", entry["path"].as_str()?))
        })
        .collect();
    Some(lines?.join("\n"))
}
