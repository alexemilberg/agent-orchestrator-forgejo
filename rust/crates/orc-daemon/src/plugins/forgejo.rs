//! A Forgejo server (or Gitea, whose API it shares), such as codeberg.org or
//! one of the user's own, with an access token the user makes there.
//!
//! As with GitHub the user can limit a bot to some repositories, checked here
//! on every call.

use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::{Value, json};

use super::repos::{
    self, Allowed, MAX_ANSWER, REPO, REVIEWS_ROOM, checked, encoded, file_path, folder, issue_text,
    needed, number, room_after, said_on, word,
};
use super::{Answer, Described, Field, Kind, Plugin, Tool, web};
use crate::bots::cut;

pub struct ForgejoPlugin;

/// What a token must be allowed, as Forgejo's token page names it.
const PERMISSIONS: &str = "user: read, repository and issue: read and write";

const TOOLS: &[Tool] = &[
    Tool {
        name: "list_repos",
        description: "The repositories you can use, the most recently changed first.",
        args: &[],
        writes: false,
    },
    Tool {
        name: "search",
        description: "Find issues and pull requests, the latest changed first. Without repo it \
            looks through every repository you can use.",
        args: &[
            ("query", "Words to look for; left out, any.", false),
            ("repo", "Only in this repository, as owner/name.", false),
            ("kind", "issues or pulls; left out, both.", false),
            ("state", "open, closed or all; open if left out.", false),
            (
                "mine",
                "Only the user's, not together with repo: assigned, created, mentioned or \
                 review_requested.",
                false,
            ),
        ],
        writes: false,
    },
    repos::READ_ISSUE,
    repos::READ_DIFF,
    repos::READ_FILE,
    Tool {
        name: "list_runs",
        description: "The latest Actions jobs of a repository and how they went.",
        args: &[REPO],
        writes: false,
    },
    repos::CREATE_ISSUE,
    repos::COMMENT,
    repos::SET_STATE,
    repos::REVIEW_PULL_REQUEST,
];

impl Plugin for ForgejoPlugin {
    fn id(&self) -> &'static str {
        "forgejo"
    }

    fn name(&self) -> &'static str {
        "Forgejo"
    }

    fn about(&self) -> &'static str {
        "Read issues, pull requests, code and checks on a Forgejo or Gitea server. Asks before it comments, reviews or opens issues."
    }

    fn fields(&self) -> &'static [Field] {
        &[
            Field {
                id: "server",
                label: "Server",
                kind: Kind::Address,
                placeholder: "https://codeberg.org",
                help: "Use https, unless it is on your own network.",
            },
            Field {
                id: "token",
                label: "Access token",
                kind: Kind::Secret,
                placeholder: "",
                help: "Make one on the server under Settings, Applications. It needs user: read, repository and issue: read and write. orc keeps it on the daemon's computer.",
            },
            Field {
                id: "repos",
                label: "Repositories",
                kind: Kind::Text,
                placeholder: "owner/name, owner/other",
                help: "Leave it empty for every repository the token can see.",
            },
        ]
    }

    fn check(&self, settings: &Value) -> Result<Value, String> {
        let url = web::address(word(settings, "server"))?;
        if url.query().is_some() || url.fragment().is_some() {
            return Err("Give the server's address only, such as https://codeberg.org.".into());
        }
        let server = url.as_str().trim_end_matches('/');
        let server = server.trim_end_matches("/api/v1").trim_end_matches('/');
        let token = word(settings, "token").trim();
        if token.is_empty() {
            return Err("The access token is missing.".into());
        }
        if !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("That is not an access token.".into());
        }
        let repos = checked(settings, &format!("{server}/"))?;
        Ok(json!({ "server": server, "token": token, "repos": repos }))
    }

    fn try_out<'a>(&'a self, settings: &'a Value) -> Answer<'a, Result<(), String>> {
        Box::pin(async move {
            let repos: Value = Server(settings).json("user/repos?limit=1").await?;
            match repos.is_array() {
                true => Ok(()),
                false => Err("That server does not answer as Forgejo does.".into()),
            }
        })
    }

    fn tools(&self) -> &'static [Tool] {
        TOOLS
    }

    fn describe(&self, tool: &str, args: &Value) -> Option<Described> {
        repos::describe(tool, args)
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
            let answer = run(&Server(settings), &Allowed::from(settings), tool, args).await?;
            Ok(cut(&answer, MAX_ANSWER))
        })
    }
}

/// The server in a bot's settings, asked with the token there.
struct Server<'a>(&'a Value);

/// Why the server did not do as asked.
enum Refused {
    Missing,
    Other(String),
}

impl From<Refused> for String {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Missing => {
                "The server has no such thing, or the user's token cannot see it.".into()
            }
            Refused::Other(why) => why,
        }
    }
}

impl Server<'_> {
    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, Refused> {
        let url = format!("{}/api/v1/{path}", word(self.0, "server"));
        let client = web::client().map_err(Refused::Other)?;
        Ok(client
            .request(method, url)
            .header("Authorization", format!("token {}", word(self.0, "token"))))
    }

    async fn send(&self, request: RequestBuilder) -> Result<Vec<u8>, Refused> {
        let answer = web::send(request).await.map_err(Refused::Other)?;
        let status = answer.status;
        if status.is_success() {
            return Ok(answer.body);
        }
        // Forgejo says what is wrong, also with a permission the token lacks.
        let told: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
        let told = cut(word(&told, "message"), 500);
        Err(match status {
            StatusCode::NOT_FOUND => Refused::Missing,
            StatusCode::UNAUTHORIZED => Refused::Other(
                "The server does not accept the access token. The user can set a new one in the bot's plugins.".into(),
            ),
            StatusCode::FORBIDDEN => Refused::Other(format!(
                "The access token may not do that. It needs {PERMISSIONS}. {told}"
            )),
            _ if status.is_redirection() => Refused::Other(
                "That has moved to another address, which orc does not follow with the user's token.".into(),
            ),
            _ => Refused::Other(format!("The server answered {status}. {told}")),
        })
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>, Refused> {
        self.send(self.request(Method::GET, path)?).await
    }

    async fn json(&self, path: &str) -> Result<Value, Refused> {
        read(&self.get(path).await?)
    }

    async fn post(&self, method: Method, path: &str, body: &Value) -> Result<Value, Refused> {
        read(&self.send(self.request(method, path)?.json(body)).await?)
    }
}

fn read(body: &[u8]) -> Result<Value, Refused> {
    serde_json::from_slice(body)
        .map_err(|_| Refused::Other("That server does not answer as Forgejo does.".into()))
}

async fn run(
    server: &Server<'_>,
    allowed: &Allowed,
    tool: &str,
    args: &Value,
) -> Result<String, String> {
    match tool {
        "list_repos" => {
            let (repos, failed) = if allowed.named().is_empty() {
                let path = "user/repos?limit=50&order_by=recentupdate";
                (server.json(path).await?, String::new())
            } else {
                // Each is asked for: among all of the user's they could be
                // too far down, or missing when they are someone else's.
                let ask = async |repo| Ok(server.json(&format!("repos/{repo}")).await?);
                let (mut repos, failed) = repos::of_each(allowed.named(), ask).await?;
                repos::latest_first(&mut repos, "updated_at");
                (json!(repos), failed)
            };
            let listed = lines(&repos, |r| {
                let private = if r["private"] == true {
                    ", private"
                } else {
                    ""
                };
                allowed.has(word(r, "full_name")).then(|| {
                    format!(
                        "- {} (changed {}{private}) {}",
                        word(r, "full_name"),
                        word(r, "updated_at"),
                        word(r, "description")
                    )
                })
            });
            return Ok(listed + &failed);
        }
        "search" => return search(server, allowed, args).await,
        _ => {}
    }
    let repo = allowed.repo(args)?;
    let at = format!("repos/{repo}");
    match tool {
        "read_issue" => return read_issue(server, &repo, number(args)?).await,
        "read_diff" => {
            let diff = server
                .get(&format!("{at}/pulls/{}.diff", number(args)?))
                .await?;
            return Ok(String::from_utf8_lossy(&diff).into_owned());
        }
        "read_file" => return read_file(server, &repo, args).await,
        "list_runs" => {
            let runs = server.json(&format!("{at}/actions/tasks?limit=20")).await?;
            return Ok(lines(&runs["workflow_runs"], |r| {
                Some(format!(
                    "- {} on {} ({}): {}, {} {}",
                    word(r, "name"),
                    word(r, "head_branch"),
                    word(r, "display_title"),
                    word(r, "status"),
                    word(r, "created_at"),
                    word(r, "url"),
                ))
            }));
        }
        _ => {}
    }
    let (method, path, body) = change(&repo, tool, args)?;
    let mut body = body;
    if let ("create_issue", Ok(names)) = (tool, needed(args, "labels")) {
        let known = server.json(&format!("{at}/labels?limit=50")).await?;
        body["labels"] = json!(label_ids(&known, &names)?);
    }
    let done = server.post(method, &path, &body).await?;
    Ok(match tool {
        "create_issue" => format!("Opened #{}: {}", done["number"], word(&done, "html_url")),
        "set_state" => format!("#{} is now {}.", done["number"], word(&done, "state")),
        _ => format!("Posted on #{}: {}", number(args)?, word(&done, "html_url")),
    })
}

/// The most issues and pull requests a search tells of, and asks for at once.
const MAX_FOUND: usize = 50;
/// The most pages of them that are looked through for a bot's repositories.
const MAX_PAGES: usize = 10;

async fn search(server: &Server<'_>, allowed: &Allowed, args: &Value) -> Result<String, String> {
    let one_of = |key: &str, all: &[&str]| match needed(args, key) {
        Ok(given) if all.contains(&given.as_str()) => Ok(Some(given)),
        Ok(_) => Err(format!("{key} is one of: {}.", all.join(", "))),
        Err(_) => Ok(None),
    };
    let state = one_of("state", &["open", "closed", "all"])?.unwrap_or_else(|| "open".into());
    let mut rest = format!("state={state}&limit={MAX_FOUND}&sort=recentupdate");
    if let Some(kind) = one_of("kind", &["issues", "pulls"])? {
        rest.push_str(&format!("&type={kind}"));
    }
    if let Ok(query) = needed(args, "query") {
        rest.push_str(&format!("&q={}", encoded(&query, false)));
    }
    let mine = one_of(
        "mine",
        &["assigned", "created", "mentioned", "review_requested"],
    )?;
    if needed(args, "repo").is_ok() {
        if mine.is_some() {
            return Err("Give either repo or mine.".into());
        }
        let repo = allowed.repo(args)?;
        let found = server.json(&format!("repos/{repo}/issues?{rest}")).await?;
        return Ok(lines(&found, |i| found_line(allowed, &repo, i)));
    }
    let Some(mine) = mine else {
        if allowed.named().is_empty() {
            let found = server.json(&format!("repos/issues/search?{rest}")).await?;
            return Ok(lines(&found, |i| found_line(allowed, "", i)));
        }
        // The search over all repositories cannot be kept to some, and theirs
        // could be too far down in it.
        let ask = async |repo: String| {
            let mut found = server.json(&format!("repos/{repo}/issues?{rest}")).await?;
            for issue in found.as_array_mut().into_iter().flatten() {
                issue["repository"] = json!({ "full_name": repo });
            }
            Ok(found.as_array().cloned().unwrap_or_default())
        };
        let (found, failed) = repos::of_each(allowed.named(), ask).await?;
        let mut found = found.concat();
        repos::latest_first(&mut found, "updated_at");
        found.truncate(MAX_FOUND);
        return Ok(lines(&json!(found), |i| found_line(allowed, "", i)) + &failed);
    };
    // Whose they are can only be asked of all repositories at once.
    rest.push_str(&format!("&{mine}=true"));
    let mut found = Vec::new();
    let mut cut_off = true;
    for page in 1..=MAX_PAGES {
        let path = format!("repos/issues/search?{rest}&page={page}");
        let answer = server.json(&path).await?;
        let Some(all) = answer.as_array().filter(|all| !all.is_empty()) else {
            cut_off = false;
            break;
        };
        let ours = all
            .iter()
            .filter(|i| allowed.has(word(&i["repository"], "full_name")));
        found.extend(ours.cloned());
        if found.len() >= MAX_FOUND {
            found.truncate(MAX_FOUND);
            break;
        }
    }
    let mut said = lines(&json!(found), |i| found_line(allowed, "", i));
    if cut_off {
        said.push_str("\nThere can be more: only the latest were looked through.");
    }
    Ok(said)
}

/// `within`: the repository, when the answer does not say it.
fn found_line(allowed: &Allowed, within: &str, issue: &Value) -> Option<String> {
    let repo = match word(&issue["repository"], "full_name") {
        "" => within,
        repo => repo,
    };
    let kind = if issue["pull_request"].is_object() {
        "pull request"
    } else {
        "issue"
    };
    allowed.has(repo).then(|| {
        format!(
            "- {repo}#{} {:?} ({} {kind} by {}, {} comments, changed {}) {}",
            issue["number"],
            word(issue, "title"),
            word(issue, "state"),
            repos::login(issue),
            issue["comments"],
            word(issue, "updated_at"),
            word(issue, "html_url"),
        )
    })
}

fn lines(list: &Value, line: impl Fn(&Value) -> Option<String>) -> String {
    let lines: Vec<String> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(line)
        .collect();
    if lines.is_empty() {
        "Nothing found.".into()
    } else {
        lines.join("\n")
    }
}

/// The request of a tool that changes something.
fn change(repo: &str, tool: &str, args: &Value) -> Result<(Method, String, Value), String> {
    let at = format!("repos/{repo}");
    Ok(match tool {
        "create_issue" => (
            Method::POST,
            format!("{at}/issues"),
            json!({ "title": needed(args, "title")?, "body": needed(args, "body")? }),
        ),
        "comment" => (
            Method::POST,
            format!("{at}/issues/{}/comments", number(args)?),
            json!({ "body": needed(args, "body")? }),
        ),
        "set_state" => {
            let state = needed(args, "state")?;
            if state != "open" && state != "closed" {
                return Err("state is \"open\" or \"closed\".".into());
            }
            (
                Method::PATCH,
                format!("{at}/issues/{}", number(args)?),
                json!({ "state": state }),
            )
        }
        "review_pull_request" => {
            let event = match needed(args, "verdict")?.as_str() {
                "comment" => "COMMENT",
                "approve" => "APPROVED",
                "request_changes" => "REQUEST_CHANGES",
                _ => return Err("verdict is comment, approve or request_changes.".into()),
            };
            (
                Method::POST,
                format!("{at}/pulls/{}/reviews", number(args)?),
                json!({ "event": event, "body": needed(args, "body")? }),
            )
        }
        _ => return Err(format!("There is no tool {tool}.")),
    })
}

/// The ids Forgejo wants for labels' names.
fn label_ids(known: &Value, names: &str) -> Result<Vec<u64>, String> {
    let known: Vec<(&str, u64)> = known
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| Some((l["name"].as_str()?, l["id"].as_u64()?)))
        .collect();
    let names = names.split(',').map(str::trim).filter(|n| !n.is_empty());
    names
        .map(|name| {
            let found = known.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
            found.map(|(_, id)| *id).ok_or_else(|| {
                let have: Vec<&str> = known.iter().map(|(n, _)| *n).collect();
                format!(
                    "The repository has no label {name:?}. It has: {}.",
                    have.join(", ")
                )
            })
        })
        .collect()
}

async fn read_file(server: &Server<'_>, repo: &str, args: &Value) -> Result<String, String> {
    let path = file_path(args)?;
    let at = match needed(args, "ref") {
        Ok(at) => format!("?ref={}", encoded(&at, false)),
        Err(_) => String::new(),
    };
    if !path.is_empty() {
        match server.get(&format!("repos/{repo}/raw/{path}{at}")).await {
            Ok(file) => return Ok(String::from_utf8_lossy(&file).into_owned()),
            // A folder is no file, nor is what does not exist.
            Err(Refused::Missing) => {}
            Err(other) => return Err(other.into()),
        }
    }
    let slash = if path.is_empty() { "" } else { "/" };
    let list = server
        .json(&format!("repos/{repo}/contents{slash}{path}{at}"))
        .await?;
    Ok(folder(&list).unwrap_or_else(|| "The folder is empty.".into()))
}

/// An issue or pull request with what was said on it.
async fn read_issue(server: &Server<'_>, repo: &str, number: u64) -> Result<String, String> {
    let at = format!("repos/{repo}/issues/{number}");
    let comments = format!("{at}/comments");
    let (issue, comments) = tokio::join!(server.json(&at), server.json(&comments));
    let issue = issue?;
    let mut out = issue_text(repo, &issue);
    if issue["pull_request"].is_object() {
        let pull = format!("repos/{repo}/pulls/{number}");
        let (pr, reviews) = tokio::join!(server.json(&pull), reviews(server, &pull));
        if let Ok(pr) = pr {
            let sha = word(&pr["head"], "sha");
            let checks = server
                .json(&format!("repos/{repo}/commits/{sha}/status?limit=50"))
                .await;
            out.push_str(&pull_text(&pr, checks.ok().as_ref()));
        }
        let reviews = reviews.ok();
        out.push_str(&said_on("Review", reviews.as_ref(), 0, REVIEWS_ROOM));
    }
    // All of them: Forgejo has no pages here.
    let (comments, room) = (comments.ok(), room_after(&out));
    out.push_str(&said_on("Comment", comments.as_ref(), 0, room));
    Ok(out)
}

async fn reviews(server: &Server<'_>, pull: &str) -> Result<Value, Refused> {
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        let path = format!("{pull}/reviews?limit={MAX_FOUND}&page={page}");
        let found = server.json(&path).await?;
        let found = found.as_array().cloned().unwrap_or_default();
        let last = found.len() < MAX_FOUND;
        all.extend(found);
        if last {
            break;
        }
    }
    Ok(all.into())
}

fn pull_text(pr: &Value, checks: Option<&Value>) -> String {
    let mut out = format!(
        "\nPull request from {} into {}: {} files, +{} -{}{}{}.\n",
        word(&pr["head"], "label"),
        word(&pr["base"], "ref"),
        pr["changed_files"],
        pr["additions"],
        pr["deletions"],
        if pr["draft"] == true { ", draft" } else { "" },
        if pr["merged"] == true {
            ", merged"
        } else if pr["mergeable"] == true {
            ", can be merged"
        } else {
            ", cannot be merged as it is"
        },
    );
    let checks = checks.and_then(|c| c["statuses"].as_array());
    for check in checks.into_iter().flatten() {
        out.push_str(&format!(
            "- check {}: {} {}\n",
            word(check, "context"),
            word(check, "status"),
            word(check, "description")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::{HeaderMap, Method as Verb, Uri};
    use std::sync::{Arc, Mutex};

    use super::*;

    type Asked = Arc<Mutex<Vec<String>>>;

    /// A server that answers a few things as Forgejo does, and what it was asked.
    async fn fake() -> (Value, Asked) {
        let asked = Asked::default();
        let log = asked.clone();
        let answer = async move |verb: Verb, uri: Uri, headers: HeaderMap, body: String| {
            log.lock().unwrap().push(format!("{verb} {uri} {body}"));
            if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some("token right") {
                return (axum::http::StatusCode::UNAUTHORIZED, "{}".to_string());
            }
            let user = json!({ "login": "kim" });
            let entry =
                |path: &str, kind: &str| json!({ "path": path, "type": kind, "git_url": "u" });
            let said = match uri.path() {
                "/git/api/v1/user/repos" => json!([{ "full_name": "acme/other" }]),
                "/git/api/v1/repos/acme/app" => {
                    json!({ "full_name": "acme/app", "updated_at": "2026-12-01T10:00:00Z" })
                }
                "/git/api/v1/repos/acme/web" => {
                    json!({ "full_name": "acme/web", "updated_at": "2026-12-01T10:30:00+02:00" })
                }
                "/git/api/v1/repos/acme/app/issues" if verb == Verb::GET => json!([
                    { "number": 3, "title": "Older", "user": user, "updated_at": "2026-12-01T10:00:00Z" },
                ]),
                "/git/api/v1/repos/acme/web/issues" => json!([
                    { "number": 4, "title": "Newer", "user": user, "updated_at": "2026-12-02T10:00:00Z" },
                ]),
                // Theirs fill the first page.
                "/git/api/v1/repos/issues/search" if uri.query().unwrap().ends_with("&page=1") => {
                    json!([
                        { "number": 2, "title": "Theirs", "user": user, "repository": { "full_name": "x/y" } },
                    ])
                }
                "/git/api/v1/repos/issues/search" if uri.query().unwrap().ends_with("&page=3") => {
                    json!([])
                }
                "/git/api/v1/repos/issues/search" => json!([
                    { "number": 1, "title": "Ours", "user": user, "repository": { "full_name": "acme/app" } },
                    { "number": 2, "title": "Theirs", "user": user, "repository": { "full_name": "x/y" } },
                ]),
                "/git/api/v1/repos/acme/app/raw/src/a.rs" => {
                    return (axum::http::StatusCode::OK, "fn main() {}".into());
                }
                "/git/api/v1/repos/acme/app/contents/src" => {
                    json!([entry("src/a.rs", "file"), entry("src/b", "dir")])
                }
                "/git/api/v1/repos/acme/app/issues/7" => json!({
                    "number": 7, "title": "Fix", "state": "open", "user": user, "body": "Fixes it.",
                    "pull_request": { "merged": false }, "labels": [],
                }),
                "/git/api/v1/repos/acme/app/pulls/7" => json!({
                    "head": { "label": "fix", "sha": "abc" }, "base": { "ref": "main" }, "mergeable": true,
                    "changed_files": 1, "additions": 2, "deletions": 3,
                }),
                "/git/api/v1/repos/acme/app/commits/abc/status" => json!({
                    "statuses": [{ "context": "ci / test", "status": "success", "description": "Passed" }]
                }),
                "/git/api/v1/repos/acme/app/pulls/7/reviews" => json!([
                    { "user": user, "state": "APPROVED", "body": "Good", "submitted_at": "today" }
                ]),
                "/git/api/v1/repos/acme/app/issues/7/comments" => json!([]),
                "/git/api/v1/repos/acme/app/labels" => json!([{ "id": 4, "name": "bug" }]),
                "/git/api/v1/repos/acme/app/issues" => json!({ "number": 8, "html_url": "there" }),
                "/git/api/v1/repos/acme/app/pulls/9.diff" => {
                    return (axum::http::StatusCode::FOUND, String::new());
                }
                _ => return (axum::http::StatusCode::NOT_FOUND, "{}".into()),
            };
            (axum::http::StatusCode::OK, said.to_string())
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}/git/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(answer))
                .await
                .unwrap();
        });
        let settings = json!({ "server": server, "token": " right ", "repos": "acme/app" });
        (ForgejoPlugin.check(&settings).unwrap(), asked)
    }

    #[test]
    fn settings_name_a_server_and_a_token() {
        let check = |server: &str, token: &str| {
            ForgejoPlugin.check(
                &json!({ "server": server, "token": token, "repos": "https://codeberg.org/a/b" }),
            )
        };
        assert_eq!(
            check("codeberg.org/api/v1/", "t").unwrap(),
            json!({ "server": "https://codeberg.org", "token": "t", "repos": "a/b" })
        );
        assert!(check("codeberg.org", "").is_err());
        assert!(check("codeberg.org", "a\nb").is_err());
        assert!(check("https://me:pw@codeberg.org", "t").is_err());
        assert!(check("https://codeberg.org?x=1", "t").is_err());
    }

    #[tokio::test]
    async fn it_reads_and_changes_a_server() {
        let (settings, asked) = fake().await;
        ForgejoPlugin.try_out(&settings).await.unwrap();
        let call = async |tool: &str, args: Value| ForgejoPlugin.call(&settings, tool, &args).await;

        let repos = call("list_repos", json!({})).await.unwrap();
        assert_eq!(repos, "- acme/app (changed 2026-12-01T10:00:00Z) ");
        let found = call("search", json!({ "query": "a&b", "mine": "assigned" })).await;
        let found = found.unwrap();
        assert!(
            found.contains("Ours") && !found.contains("Theirs"),
            "{found}"
        );
        assert!(
            asked
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("&q=a%26b&assigned=true")
        );
        assert!(!found.contains("There can be more"), "{found}");
        // Without a repository, each of the bot's is looked in.
        let mut more = settings.clone();
        more["repos"] = json!("acme/app, acme/web, acme/gone");
        let words = json!({ "query": "x" });
        let found = ForgejoPlugin.call(&more, "search", &words).await.unwrap();
        let at = |part: &str| found.find(part).expect(part);
        assert!(at("acme/web#4") < at("acme/app#3"), "{found}");
        assert!(at("acme/app#3") < at("\nacme/gone: "), "{found}");
        let repos = ForgejoPlugin.call(&more, "list_repos", &json!({})).await;
        let repos = repos.unwrap();
        assert!(repos.starts_with("- acme/app") && repos.contains("\n- acme/web"));
        let file = json!({ "repo": "acme/app", "path": "src/a.rs" });
        assert_eq!(call("read_file", file).await.unwrap(), "fn main() {}");
        let folder = json!({ "repo": "acme/app", "path": "src" });
        assert_eq!(
            call("read_file", folder).await.unwrap(),
            "- src/a.rs\n- src/b/"
        );
        let pull = call("read_issue", json!({ "repo": "acme/app", "number": 7 }))
            .await
            .unwrap();
        for part in [
            "Fixes it.",
            "can be merged",
            "ci / test: success",
            "Review by kim on today (approved)",
        ] {
            assert!(pull.contains(part), "{part}: {pull}");
        }

        let issue = |labels: &str| json!({ "repo": "acme/app", "title": "T", "body": "B", "labels": labels });
        assert_eq!(
            call("create_issue", issue("Bug")).await.unwrap(),
            "Opened #8: there"
        );
        let sent = asked.lock().unwrap().last().unwrap().clone();
        assert!(sent.contains(r#""labels":[4]"#), "{sent}");
        let refused = call("create_issue", issue("nope")).await.unwrap_err();
        assert!(refused.contains("It has: bug"), "{refused}");
    }

    #[tokio::test]
    async fn it_keeps_the_token_and_the_limits() {
        let (mut settings, asked) = fake().await;
        let other = json!({ "repo": "acme/other", "number": 1, "body": "hi" });
        assert!(
            ForgejoPlugin
                .call(&settings, "comment", &other)
                .await
                .is_err()
        );
        assert!(asked.lock().unwrap().is_empty());
        let moved = json!({ "repo": "acme/app", "number": 9 });
        let moved = ForgejoPlugin.call(&settings, "read_diff", &moved).await;
        assert!(moved.unwrap_err().contains("another address"));
        assert_eq!(asked.lock().unwrap().len(), 1);
        settings["token"] = json!("wrong");
        let refused = ForgejoPlugin.try_out(&settings).await.unwrap_err();
        assert!(refused.contains("does not accept"), "{refused}");
        settings["server"] = json!("http://127.0.0.1:1");
        let gone = ForgejoPlugin.try_out(&settings).await.unwrap_err();
        assert!(
            gone.contains("127.0.0.1") && !gone.contains("wrong"),
            "{gone}"
        );
    }
}
