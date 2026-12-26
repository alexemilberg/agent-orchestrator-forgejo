//! GitHub, through the user's own `gh` login ([`crate::forge::github`]).
//!
//! The user can limit a bot to some repositories. Every call names its
//! repository, which is checked here: what an agent asks for is never trusted.

use serde_json::{Value, json};

use super::repos::{
    self, Allowed, MAX_ANSWER, REPO, REVIEWS_ROOM, checked, encoded, file_path, folder, issue_text,
    login, needed, number, room_after, said_on, word,
};
use super::{Answer, Described, Field, Kind, Plugin, Tool};
use crate::bots::cut;
use crate::forge::ForgeError;
use crate::forge::github::{Api, api, signed_in};

pub struct GitHubPlugin;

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
    repos::READ_ISSUE,
    repos::READ_DIFF,
    repos::READ_FILE,
    Tool {
        name: "list_runs",
        description: "The latest GitHub Actions runs of a repository and how they went.",
        args: &[REPO, ("branch", "Only runs of this branch.", false)],
        writes: false,
    },
    repos::CREATE_ISSUE,
    repos::COMMENT,
    repos::SET_STATE,
    repos::REVIEW_PULL_REQUEST,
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
            kind: Kind::Text,
            placeholder: "owner/name, owner/other",
            help: "Leave it empty for every repository your GitHub login can see.",
        }]
    }

    fn check(&self, settings: &Value) -> Result<Value, String> {
        Ok(json!({ "repos": checked(settings, "https://github.com/")? }))
    }

    fn tools(&self) -> &'static [Tool] {
        TOOLS
    }

    fn describe(&self, tool: &str, args: &Value) -> Option<Described> {
        repos::describe(tool, args)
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
                "list_repos" if !allowed.named().is_empty() => list_named(&allowed).await?,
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

/// The repositories the user named. Each is asked for: among all of the user's
/// they could be too far down, or missing when they are someone else's.
async fn list_named(allowed: &Allowed) -> Result<String, String> {
    let ask = async |repo: String| json_of(format!("repos/{repo}")).await.map_err(|e| said(&e));
    let (mut repos, failed) = repos::of_each(allowed.named(), ask).await?;
    repos::latest_first(&mut repos, "pushed_at");
    let list = json!(repos).to_string();
    Ok(told(allowed, "list_repos", &json!({}), list.as_bytes())? + &failed)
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
            let mut url = format!("repos/{repo}/contents/{}", file_path(args)?);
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

async fn json_of(path: String) -> Result<Value, ForgeError> {
    let answer = api(&Api::get(&path)).await?;
    serde_json::from_slice(&answer)
        .map_err(|e| ForgeError::Failed(format!("Could not read what GitHub answered: {e}")))
}

/// An issue or pull request with what was said on it.
async fn read_issue(repo: &str, number: u64) -> Result<String, String> {
    let at = format!("repos/{repo}/issues/{number}");
    let issue = json_of(at.clone()).await.map_err(|e| said(&e))?;
    let total = issue["comments"].as_u64().unwrap_or(0);
    let mut comments = Ok(Vec::new());
    for page in last_pages(total) {
        let page = json_of(format!("{at}/comments?per_page={PAGE}&page={page}")).await;
        comments = joined(comments, page);
    }
    let mut out = issue_text(repo, &issue);
    if issue["pull_request"].is_object() {
        let pull = format!("repos/{repo}/pulls/{number}");
        let (pr, reviews) = tokio::join!(json_of(pull.clone()), reviews(&pull));
        if let Ok(pr) = pr {
            let sha = word(&pr["head"], "sha");
            let checks = json_of(format!(
                "repos/{repo}/commits/{sha}/check-runs?per_page=100"
            ))
            .await;
            out.push_str(&pull_text(&pr, checks.ok().as_ref()));
        }
        let reviews = reviews.ok();
        out.push_str(&said_on("Review", reviews.as_ref(), 0, REVIEWS_ROOM));
    }
    let (comments, room) = (comments.ok().map(Value::from), room_after(&out));
    out.push_str(&said_on("Comment", comments.as_ref(), total as usize, room));
    Ok(out)
}

/// The most GitHub answers at once.
const PAGE: u64 = 100;
/// The most pages of reviews that are read.
const MAX_PAGES: u64 = 10;

/// The pages with the latest of `total` comments, a full one at least: GitHub
/// starts with the oldest.
fn last_pages(total: u64) -> std::ops::RangeInclusive<u64> {
    let last = total.div_ceil(PAGE);
    last.saturating_sub(1).max(1)..=last
}

fn joined(
    all: Result<Vec<Value>, ForgeError>,
    page: Result<Value, ForgeError>,
) -> Result<Vec<Value>, ForgeError> {
    let mut all = all?;
    all.extend(page?.as_array().into_iter().flatten().cloned());
    Ok(all)
}

/// Every review; how many there are is not told beforehand.
async fn reviews(pull: &str) -> Result<Value, ForgeError> {
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        let before = all.len();
        let page = json_of(format!("{pull}/reviews?per_page={PAGE}&page={page}")).await;
        all = joined(Ok(all), page)?;
        if ((all.len() - before) as u64) < PAGE {
            break;
        }
    }
    Ok(all.into())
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
    fn the_latest_comments_are_read() {
        let pages = |total| last_pages(total).collect::<Vec<_>>();
        assert!(pages(0).is_empty());
        assert_eq!(pages(100), [1]);
        assert_eq!(pages(140), [1, 2]);
        assert_eq!(pages(1000), [9, 10]);

        let comments: Vec<Value> = (100..200)
            .map(|n| json!({ "body": format!("No {n} {}", "x".repeat(1000)) }))
            .collect();
        let said = said_on("Comment", Some(&json!(comments)), 200, 10_000);
        assert!(said.contains("No 199 ") && !said.contains("No 180 "));
        assert!(said.find("No 198 ") < said.find("No 199 "));
        let shown = said.matches("Comment by").count();
        assert!(said.contains(&format!("({} earlier comments", 200 - shown)));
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
                &Allowed::from(&json!({})),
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
