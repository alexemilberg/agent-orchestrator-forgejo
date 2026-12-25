//! GitHub, through the user's own `gh` login ([`crate::forge::github`]).
//!
//! The user can limit a bot to some repositories. Every call names its
//! repository, which is checked here: what an agent asks for is never trusted.

use serde_json::{Value, json};

use super::{Answer, Described, Field, Plugin, Tool};
use crate::bots::cut;
use crate::forge::ForgeError;
use crate::forge::github::{Api, api, signed_in, valid_repo};

pub struct GitHubPlugin;

/// The most of an answer an agent is given.
const MAX_ANSWER: usize = 40_000;
/// The most of one comment, review or description.
const MAX_BODY: usize = 8_000;
const MAX_REPOS: usize = 50;

const REPO: (&str, &str, bool) = ("repo", "The repository, as owner/name.", true);
const NUMBER: (&str, &str, bool) = ("number", "The issue's or pull request's number.", true);

const TOOLS: &[Tool] = &[
    Tool {
        name: "list_repos",
        description: "The repositories you can use, the most recently changed first.",
        args: &[],
        writes: false,
    },
    Tool {
        name: "search",
        description: "Search issues and pull requests, with GitHub's search words: is:pr is:open \
            review-requested:@me, repo:owner/name label:bug, author:@me updated:>2026-01-01. \
            At most 30, the latest changed first.",
        args: &[("query", "What to search for.", true)],
        writes: false,
    },
    Tool {
        name: "search_code",
        description: "Search code in the default branch of repositories, with GitHub's search words, \
            such as: retry language:rust repo:owner/name. At most 30 files.",
        args: &[("query", "What to search for.", true)],
        writes: false,
    },
    Tool {
        name: "read_issue",
        description: "Read an issue or pull request: its text and comments; of a pull request also \
            its reviews and checks.",
        args: &[REPO, NUMBER],
        writes: false,
    },
    Tool {
        name: "read_diff",
        description: "Read what a pull request changes, as a diff.",
        args: &[REPO, ("number", "The pull request's number.", true)],
        writes: false,
    },
    Tool {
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
    },
    Tool {
        name: "list_runs",
        description: "The latest GitHub Actions runs of a repository and how they went.",
        args: &[REPO, ("branch", "Only runs of this branch.", false)],
        writes: false,
    },
    Tool {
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
    },
    Tool {
        name: "comment",
        description: "Comment on an issue or pull request. The user is asked first.",
        args: &[REPO, NUMBER, ("body", "The comment, in Markdown.", true)],
        writes: true,
    },
    Tool {
        name: "set_state",
        description: "Close or reopen an issue or pull request. The user is asked first.",
        args: &[REPO, NUMBER, ("state", "open or closed.", true)],
        writes: true,
    },
    Tool {
        name: "review_pull_request",
        description: "Leave a review on a pull request. The user is asked first.",
        args: &[
            REPO,
            ("number", "The pull request's number.", true),
            ("verdict", "comment, approve or request_changes.", true),
            ("body", "The review, in Markdown.", true),
        ],
        writes: true,
    },
];

impl Plugin for GitHubPlugin {
    fn id(&self) -> &'static str {
        "github"
    }

    fn name(&self) -> &'static str {
        "GitHub"
    }

    fn about(&self) -> &'static str {
        "Read issues, pull requests, code and checks. Asks before it comments, reviews or opens issues."
    }

    fn fields(&self) -> &'static [Field] {
        &[Field {
            id: "repos",
            label: "Repositories",
            placeholder: "owner/name, owner/other",
            help: "Leave it empty for every repository your GitHub login can see.",
        }]
    }

    fn check(&self, settings: &Value) -> Result<Value, String> {
        let text = settings["repos"].as_str().unwrap_or("");
        let repos: Vec<&str> = text
            .split([',', ' ', '\n', '\t'])
            .map(|r| r.trim().trim_start_matches("https://github.com/"))
            .map(|r| r.trim_end_matches('/'))
            .filter(|r| !r.is_empty())
            .collect();
        if let Some(bad) = repos.iter().find(|r| !valid_repo(r)) {
            return Err(format!("{bad:?} is not a repository such as owner/name."));
        }
        if repos.len() > MAX_REPOS {
            return Err(format!("List {MAX_REPOS} repositories at most."));
        }
        Ok(json!({ "repos": repos.join(", ") }))
    }

    fn tools(&self) -> &'static [Tool] {
        TOOLS
    }

    fn describe(&self, tool: &str, args: &Value) -> Option<Described> {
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

    fn problem(&self) -> Answer<'_, Option<String>> {
        Box::pin(async { signed_in().await.err().map(|e| said(&e)) })
    }

    fn call<'a>(
        &'a self,
        settings: &'a Value,
        tool: &'a str,
        args: &'a Value,
    ) -> Answer<'a, Result<String, String>> {
        Box::pin(async move {
            let allowed = Allowed::from(settings);
            let answer = match tool {
                "read_issue" => read_issue(&allowed.repo(args)?, number(args)?).await?,
                _ => {
                    let request = request(&allowed, tool, args)?;
                    let answer = api(&request).await.map_err(|e| said(&e))?;
                    told(&allowed, tool, args, &answer)?
                }
            };
            Ok(cut(&answer, MAX_ANSWER))
        })
    }
}

/// The repositories a bot may use, in lower case; none listed is all.
struct Allowed(Vec<String>);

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
    fn has(&self, repo: &str) -> bool {
        self.0.is_empty() || self.0.contains(&repo.to_lowercase())
    }

    /// The repository a call names, if the bot may use it.
    fn repo(&self, args: &Value) -> Result<String, String> {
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
    fn query(&self, args: &Value) -> Result<String, String> {
        let mut query = needed(args, "query")?;
        for repo in &self.0 {
            query.push_str(&format!(" repo:{repo}"));
        }
        Ok(query)
    }
}

/// A number, given as one or as text.
fn number(args: &Value) -> Result<u64, String> {
    let given = &args["number"];
    given
        .as_u64()
        .or_else(|| given.as_str()?.trim().trim_start_matches('#').parse().ok())
        .ok_or_else(|| "number must be an issue's or pull request's number.".into())
}

fn needed(args: &Value, key: &str) -> Result<String, String> {
    match args[key].as_str().map(str::trim) {
        Some(text) if !text.is_empty() => Ok(text.to_string()),
        _ => Err(format!("{key} is missing.")),
    }
}

/// `text` as one value in a URL's query, or (`path`) as a path.
fn encoded(text: &str, path: bool) -> String {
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

/// The one request a tool makes.
fn request(allowed: &Allowed, tool: &str, args: &Value) -> Result<Api, String> {
    if tool == "list_repos" {
        return Ok(Api::get("user/repos?sort=pushed&per_page=100"));
    }
    if tool == "search" || tool == "search_code" {
        let query = encoded(&allowed.query(args)?, false);
        return Ok(Api::get(&if tool == "search" {
            format!("search/issues?q={query}&sort=updated&per_page=30")
        } else {
            format!("search/code?q={query}&per_page=30")
        }));
    }
    let repo = allowed.repo(args)?;
    Ok(match tool {
        "read_diff" => {
            let mut diff = Api::get(&format!("repos/{repo}/pulls/{}", number(args)?));
            diff.accept = "application/vnd.github.diff";
            diff
        }
        "read_file" => {
            let path = args["path"].as_str().unwrap_or("").trim().trim_matches('/');
            if path.split('/').any(|part| part == "." || part == "..") {
                return Err("The path must not have . or .. in it.".into());
            }
            let mut url = format!("repos/{repo}/contents/{}", encoded(path, true));
            if let Some(at) = args["ref"]
                .as_str()
                .map(str::trim)
                .filter(|r| !r.is_empty())
            {
                url.push_str(&format!("?ref={}", encoded(at, false)));
            }
            let mut file = Api::get(&url);
            file.accept = "application/vnd.github.raw+json";
            file
        }
        "list_runs" => {
            let mut url = format!("repos/{repo}/actions/runs?per_page=20");
            if let Ok(branch) = needed(args, "branch") {
                url.push_str(&format!("&branch={}", encoded(&branch, false)));
            }
            Api::get(&url)
        }
        "create_issue" => {
            let mut body =
                json!({ "title": needed(args, "title")?, "body": needed(args, "body")? });
            if let Ok(labels) = needed(args, "labels") {
                let labels: Vec<&str> = labels.split(',').map(str::trim).collect();
                body["labels"] = json!(labels);
            }
            Api::send("POST", &format!("repos/{repo}/issues"), body)
        }
        "comment" => Api::send(
            "POST",
            &format!("repos/{repo}/issues/{}/comments", number(args)?),
            json!({ "body": needed(args, "body")? }),
        ),
        "set_state" => {
            let state = needed(args, "state")?;
            if state != "open" && state != "closed" {
                return Err("state is \"open\" or \"closed\".".into());
            }
            Api::send(
                "PATCH",
                &format!("repos/{repo}/issues/{}", number(args)?),
                json!({ "state": state }),
            )
        }
        "review_pull_request" => {
            let event = match needed(args, "verdict")?.as_str() {
                "comment" => "COMMENT",
                "approve" => "APPROVE",
                "request_changes" => "REQUEST_CHANGES",
                _ => return Err("verdict is comment, approve or request_changes.".into()),
            };
            Api::send(
                "POST",
                &format!("repos/{repo}/pulls/{}/reviews", number(args)?),
                json!({ "event": event, "body": needed(args, "body")? }),
            )
        }
        _ => return Err(format!("There is no tool {tool}.")),
    })
}

fn word<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

fn login(value: &Value) -> &str {
    value["user"]["login"].as_str().unwrap_or("someone")
}

/// GitHub's answer as the agent reads it.
fn told(allowed: &Allowed, tool: &str, args: &Value, answer: &[u8]) -> Result<String, String> {
    let raw = String::from_utf8_lossy(answer);
    if tool == "read_diff" {
        return Ok(raw.into_owned());
    }
    let json: Value = match serde_json::from_slice(answer) {
        Ok(json) => json,
        Err(_) if tool == "read_file" => return Ok(raw.into_owned()),
        Err(e) => return Err(format!("Could not read what GitHub answered: {e}")),
    };
    let items = |key: &str| json[key].as_array().cloned().unwrap_or_default();
    let lines: Vec<String> = match tool {
        "read_file" => match folder(&json) {
            Some(listing) => return Ok(listing),
            // A file that happens to be JSON.
            None => return Ok(raw.into_owned()),
        },
        "list_repos" => json
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| allowed.has(word(r, "full_name")))
            .map(|r| {
                let private = if r["private"] == true {
                    ", private"
                } else {
                    ""
                };
                let about = word(r, "description");
                format!(
                    "- {} (changed {}{private}) {about}",
                    word(r, "full_name"),
                    word(r, "pushed_at")
                )
            })
            .collect(),
        "search" => items("items")
            .iter()
            .filter_map(|i| {
                let repo = word(i, "repository_url").rsplit("/repos/").next()?;
                // A search can name other repositories itself.
                allowed.has(repo).then(|| {
                    let kind = if i["pull_request"].is_object() {
                        "pull request"
                    } else {
                        "issue"
                    };
                    format!(
                        "- {repo}#{} {:?} ({} {kind} by {}, {} comments, changed {}) {}",
                        i["number"],
                        word(i, "title"),
                        word(i, "state"),
                        login(i),
                        i["comments"],
                        word(i, "updated_at"),
                        word(i, "html_url"),
                    )
                })
            })
            .collect(),
        "search_code" => items("items")
            .iter()
            .filter(|i| allowed.has(word(&i["repository"], "full_name")))
            .map(|i| {
                format!(
                    "- {} {} {}",
                    word(&i["repository"], "full_name"),
                    word(i, "path"),
                    word(i, "html_url")
                )
            })
            .collect(),
        "list_runs" => items("workflow_runs")
            .iter()
            .map(|r| {
                format!(
                    "- {} on {} ({}): {} {}, {} {}",
                    word(r, "name"),
                    word(r, "head_branch"),
                    word(r, "display_title"),
                    word(r, "status"),
                    word(r, "conclusion"),
                    word(r, "created_at"),
                    word(r, "html_url"),
                )
            })
            .collect(),
        "create_issue" => {
            return Ok(format!(
                "Opened #{}: {}",
                json["number"],
                word(&json, "html_url")
            ));
        }
        "set_state" => {
            return Ok(format!(
                "#{} is now {}.",
                json["number"],
                word(&json, "state")
            ));
        }
        _ => {
            let on = number(args).unwrap_or_default();
            return Ok(format!("Posted on #{on}: {}", word(&json, "html_url")));
        }
    };
    Ok(if lines.is_empty() {
        "Nothing found.".into()
    } else {
        lines.join("\n")
    })
}

/// A folder's listing, if that is what GitHub answered for a path.
fn folder(json: &Value) -> Option<String> {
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

async fn json_of(path: String) -> Result<Value, ForgeError> {
    let answer = api(&Api::get(&path)).await?;
    serde_json::from_slice(&answer)
        .map_err(|e| ForgeError::Failed(format!("Could not read what GitHub answered: {e}")))
}

/// An issue or pull request with what was said on it.
async fn read_issue(repo: &str, number: u64) -> Result<String, String> {
    let at = format!("repos/{repo}/issues/{number}");
    let (issue, comments) = tokio::join!(
        json_of(at.clone()),
        json_of(format!("{at}/comments?per_page=100"))
    );
    let issue = issue.map_err(|e| said(&e))?;
    let mut out = issue_text(repo, &issue);
    if issue["pull_request"].is_object() {
        let pull = format!("repos/{repo}/pulls/{number}");
        let (pr, reviews) = tokio::join!(
            json_of(pull.clone()),
            json_of(format!("{pull}/reviews?per_page=100"))
        );
        if let Ok(pr) = pr {
            let sha = word(&pr["head"], "sha");
            let checks = json_of(format!(
                "repos/{repo}/commits/{sha}/check-runs?per_page=100"
            ))
            .await;
            out.push_str(&pull_text(&pr, checks.ok().as_ref()));
        }
        out.push_str(&said_on("Review", reviews.ok().as_ref()));
    }
    out.push_str(&said_on("Comment", comments.ok().as_ref()));
    Ok(out)
}

fn issue_text(repo: &str, issue: &Value) -> String {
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

fn pull_text(pr: &Value, checks: Option<&Value>) -> String {
    let mut out = format!(
        "\nPull request from {} into {}: {} files, +{} -{}{}{}, merge state {}.\n",
        word(&pr["head"], "label"),
        word(&pr["base"], "ref"),
        pr["changed_files"],
        pr["additions"],
        pr["deletions"],
        if pr["draft"] == true { ", draft" } else { "" },
        if pr["merged"] == true { ", merged" } else { "" },
        word(pr, "mergeable_state"),
    );
    let runs = checks.and_then(|c| c["check_runs"].as_array());
    for run in runs.into_iter().flatten() {
        let how = run["conclusion"].as_str().unwrap_or(word(run, "status"));
        out.push_str(&format!("- check {}: {how}\n", word(run, "name")));
    }
    out
}

/// The comments or reviews in `list`, each under who wrote it.
fn said_on(kind: &str, list: Option<&Value>) -> String {
    let Some(list) = list.and_then(Value::as_array) else {
        return format!("\n({kind}s could not be read.)\n");
    };
    list.iter()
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
        .collect()
}

/// What went wrong, for a bot and for the user.
fn said(error: &ForgeError) -> String {
    match error {
        ForgeError::NotInstalled(_) => {
            "The GitHub CLI (gh) is missing on this computer. Install it, then sign in with `gh auth login`.".into()
        }
        ForgeError::NotSignedIn(_) => {
            "Nobody is signed in to GitHub on this computer. Run `gh auth login`.".into()
        }
        ForgeError::NotFound(_) => {
            "GitHub has no such thing, or the user's login cannot see it.".into()
        }
        ForgeError::Failed(message) => message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(repos: &str, tool: &str, args: Value) -> Result<(String, String), String> {
        let allowed = Allowed::from(&json!({ "repos": repos }));
        request(&allowed, tool, &args).map(|r| (r.method.to_string(), r.path))
    }

    #[test]
    fn settings_are_repositories() {
        let check = |text: &str| GitHubPlugin.check(&json!({ "repos": text }));
        assert_eq!(
            check("acme/app\n https://github.com/acme/web/ ,").unwrap(),
            json!({ "repos": "acme/app, acme/web" })
        );
        assert_eq!(check("").unwrap(), json!({ "repos": "" }));
        for bad in ["acme", "acme/app/x", "../x", "acme/..", "-x/y"] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_bot_keeps_to_its_repositories() {
        let args = json!({ "repo": "Acme/App", "number": "#7", "body": "hi" });
        let comment = asked("acme/app", "comment", args.clone()).unwrap();
        assert_eq!(comment.1, "repos/Acme/App/issues/7/comments");
        let refused = asked("acme/web", "comment", args.clone()).unwrap_err();
        assert!(refused.contains("not given you Acme/App"), "{refused}");
        assert!(asked("", "comment", args).is_ok());
        for bad in ["", "acme", "acme/..", "acme/app/../../user"] {
            assert!(asked("", "read_file", json!({ "repo": bad })).is_err());
        }

        let (_, search) = asked(
            "acme/app, acme/web",
            "search",
            json!({ "query": "is:open a&b" }),
        )
        .unwrap();
        assert!(search.starts_with(
            "search/issues?q=is%3Aopen%20a%26b%20repo%3Aacme%2Fapp%20repo%3Aacme%2Fweb&"
        ));
        // Also when the search itself names another.
        let found = json!({ "items": [
            { "number": 1, "title": "Ours", "repository_url": "https://api.github.com/repos/acme/app" },
            { "number": 2, "title": "Theirs", "repository_url": "https://api.github.com/repos/x/y" },
        ] });
        let allowed = Allowed::from(&json!({ "repos": "acme/app" }));
        let said = told(&allowed, "search", &json!({}), found.to_string().as_bytes()).unwrap();
        assert!(said.contains("Ours") && !said.contains("Theirs"), "{said}");
    }

    #[test]
    fn paths_stay_paths() {
        let file = |path: &str| {
            asked(
                "",
                "read_file",
                json!({ "repo": "a/b", "path": path, "ref": "x y" }),
            )
        };
        assert_eq!(
            file("/src/a b?.rs").unwrap().1,
            "repos/a/b/contents/src/a%20b%3F.rs?ref=x%20y"
        );
        assert!(file("../../user").is_err());
    }

    #[test]
    fn a_file_and_a_folder_read_differently() {
        let read = |text: &str| {
            told(
                &Allowed(Vec::new()),
                "read_file",
                &json!({}),
                text.as_bytes(),
            )
            .unwrap()
        };
        assert_eq!(read("fn main() {}"), "fn main() {}");
        assert_eq!(read("[1, 2]"), "[1, 2]");
        let entries = r#"[{"path":"src","type":"dir","git_url":"u"},{"path":"a.rs","type":"file","git_url":"u"}]"#;
        assert_eq!(read(entries), "- src/\n- a.rs");
    }

    #[test]
    fn the_user_reads_what_would_be_sent() {
        let args =
            json!({ "repo": "a/b", "title": "Crash", "body": "It crashes.", "labels": "bug" });
        let d = GitHubPlugin.describe("create_issue", &args).unwrap();
        assert_eq!(d.summary, "open an issue in a/b: Crash");
        assert_eq!(d.text, "It crashes.\n\nLabels: bug");
        let args = json!({ "repo": "a/b", "number": 3, "verdict": "approve", "body": "Fine" });
        assert_eq!(
            GitHubPlugin
                .describe("review_pull_request", &args)
                .unwrap()
                .summary,
            "approve a/b#3"
        );
    }
}
