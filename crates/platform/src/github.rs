//! The GitHub projects where the user works, through the program `gh` when it has a login, or
//! else with the login of keydeck.
//!
//! One question gives the list of projects. Only a project with something new gets a second
//! question, because GitHub refuses many large questions.

use std::collections::BTreeSet;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::github_login::Login;
use crate::web::{other, short, Error};

/// A program that starts at login does not know the folders of the shell.
const PLACES: [&str; 2] = ["/opt/homebrew/bin/gh", "/usr/local/bin/gh"];
/// The user, as an owner in the settings.
const ME: &str = "@me";
const LIST: &str = "query { viewer { id login repositories(
  first: 100, orderBy: {field: PUSHED_AT, direction: DESC}
  affiliations: [OWNER, ORGANIZATION_MEMBER, COLLABORATOR]
  ownerAffiliations: [OWNER, ORGANIZATION_MEMBER, COLLABORATOR]
) { nodes { nameWithOwner isArchived pushedAt pullRequests(states: OPEN) { totalCount } } } } }";
/// The commits on the main branch, and the last commit of each pull request: a project can have
/// its work on another branch.
const WORK: &str = "query($owner: String!, $name: String!, $me: ID!, $since: GitTimestamp!) {
  repository(owner: $owner, name: $name) {
    defaultBranchRef { target { ... on Commit {
      history(first: 100, since: $since, author: {id: $me}) { nodes { committedDate } }
    } } }
    pullRequests(first: 50, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes {
      author { login } commits(last: 1) { nodes { commit { committedDate } } }
    } }
  }
}";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    /// As `owner/name`.
    pub name: String,
    /// The pull requests that are open now.
    pub open: u32,
    /// The last push of anyone. With the same time there is nothing new.
    pushed: String,
    /// The days with a commit of the user, as `2026-12-24`.
    pub days: BTreeSet<String>,
    /// The time of the last commit of the user, as `2026-12-24T13:00:00Z`.
    pub last: String,
}

/// The projects with a push after the day `since`. `owners` are names of users and organisations,
/// and `@me`; none means all. `known` is the last answer. It takes some seconds.
pub fn projects(
    way: Way,
    owners: &[String],
    since: &str,
    known: &[Repo],
) -> Result<Vec<Repo>, Error> {
    let ask = asker(way);
    let answer = ask(LIST, &[])?;
    let viewer = &answer["data"]["viewer"];
    let (Some(id), Some(login)) = (viewer["id"].as_str(), viewer["login"].as_str()) else {
        return Err(other(format!(
            "GitHub gave no user: {}",
            short(&answer["errors"].to_string())
        )));
    };
    let mut repos = Vec::new();
    for node in items(&viewer["repositories"]) {
        let (name, pushed) = (text(&node["nameWithOwner"]), text(&node["pushedAt"]));
        if node["isArchived"] == true || pushed < since || !is_wanted(name, owners, login) {
            continue;
        }
        let open = node["pullRequests"]["totalCount"].as_u64().unwrap_or(0) as u32;
        let old = known.iter().find(|r| r.name == name);
        let mut repo = old.cloned().unwrap_or_else(|| Repo {
            name: name.into(),
            open,
            pushed: String::new(),
            days: BTreeSet::new(),
            last: String::new(),
        });
        repo.open = open;
        if repo.pushed != pushed {
            match work(&ask, name, id, login, since) {
                Ok(times) => {
                    repo.pushed = pushed.into();
                    repo.add(times);
                }
                // The next time it is asked again.
                Err(e) => log::warn!("the commits of a project on GitHub: {e:?}"),
            }
        }
        repos.push(repo);
    }
    Ok(repos)
}

impl Repo {
    fn add(&mut self, times: Vec<String>) {
        for time in times {
            if let Some(day) = time.get(..10) {
                self.days.insert(day.into());
            }
            // Times in this form have the order of the alphabet.
            self.last = std::mem::take(&mut self.last).max(time);
        }
    }

    /// On how many days since `since` the user worked on it.
    pub fn days_since(&self, since: &str) -> usize {
        self.days.iter().filter(|d| d.as_str() >= since).count()
    }
}

fn is_wanted(repo: &str, owners: &[String], login: &str) -> bool {
    let owner = repo.split('/').next().unwrap_or_default();
    let is = |o: &String| owner.eq_ignore_ascii_case(if o == ME { login } else { o });
    owners.is_empty() || owners.iter().any(is)
}

/// The times of the commits of the user.
fn work(ask: &Ask, repo: &str, id: &str, login: &str, since: &str) -> Result<Vec<String>, Error> {
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| other("a project without an owner"))?;
    let since_time = format!("{since}T00:00:00Z");
    let answer = ask(
        WORK,
        &[
            ("owner", owner),
            ("name", name),
            ("me", id),
            ("since", &since_time),
        ],
    )?;
    let repo = &answer["data"]["repository"];
    if repo.is_null() {
        return Err(other(short(&answer["errors"].to_string())));
    }
    Ok(times(repo, login, since))
}

fn times(repo: &Value, login: &str, since: &str) -> Vec<String> {
    let commits = items(&repo["defaultBranchRef"]["target"]["history"]);
    let own = |p: &&Value| p["author"]["login"] == login;
    let pulls = items(&repo["pullRequests"]).iter().filter(own);
    let last = pulls
        .flat_map(|p| items(&p["commits"]))
        .map(|c| &c["commit"]);
    commits
        .iter()
        .chain(last)
        .map(|c| text(&c["committedDate"]))
        .filter(|t| *t >= since)
        .map(String::from)
        .collect()
}

fn items(list: &Value) -> &[Value] {
    list["nodes"].as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// Which login is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// `gh`, or else the one of keydeck.
    Any,
    /// The one of keydeck.
    Own,
}

type Ask = Box<dyn Fn(&str, &[(&str, &str)]) -> Result<Value, Error>>;

fn asker(way: Way) -> Ask {
    if let Some(gh) = (way == Way::Any).then(gh_with_login).flatten() {
        return Box::new(move |query, values| ask_gh(gh, query, values));
    }
    let login = Login::new();
    Box::new(move |query, values| login.graphql(query, values))
}

fn gh_with_login() -> Option<&'static str> {
    let gh = PLACES.iter().find(|p| std::path::Path::new(p).exists())?;
    let login = Command::new(gh)
        .args(["auth", "token"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    login.is_ok_and(|s| s.success()).then_some(*gh)
}

fn ask_gh(gh: &str, query: &str, values: &[(&str, &str)]) -> Result<Value, Error> {
    let mut command = Command::new(gh);
    command.args(["api", "graphql", "-f", &format!("query={query}")]);
    for (name, value) in values {
        command.args(["-f", &format!("{name}={value}")]);
    }
    let out = command.stdin(Stdio::null()).output().map_err(other)?;
    if !out.status.success() {
        return Err(other(short(&String::from_utf8_lossy(&out.stderr))));
    }
    serde_json::from_slice(&out.stdout).map_err(other)
}

/// The date of so many days ago, as `2026-12-24`.
pub fn days_ago(days: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    date(now.as_secs() / 86_400 - days)
}

/// The date of a day, counted from 1970-01-01.
fn date(day: u64) -> String {
    // The years start in March here, so that the extra day is at the end.
    let day = day + 719_468;
    let (era, rest) = (day / 146_097, day % 146_097);
    let year = (rest - rest / 1460 + rest / 36_524 - rest / 146_096) / 365;
    let rest = rest - (365 * year + year / 4 - year / 100);
    let month = (5 * rest + 2) / 153;
    let day = rest - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + u64::from(month <= 2);
    format!("{year}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_chosen_owners_count() {
        let owners = ["@me".to_string(), "Team".to_string()];
        assert!(is_wanted("me/a", &owners, "me"));
        assert!(is_wanted("team/a", &owners, "me"));
        assert!(!is_wanted("other/a", &owners, "me"));
        assert!(is_wanted("other/a", &[], "me"));
    }

    #[test]
    fn a_day_counts_once_and_only_for_own_commits() {
        let commit = |t: &str| serde_json::json!({ "committedDate": t });
        let pull = |login: &str, t: &str| serde_json::json!({ "author": { "login": login }, "commits": { "nodes": [{ "commit": commit(t) }] } });
        let answer = serde_json::json!({
            "defaultBranchRef": { "target": { "history": { "nodes": [
                commit("2026-12-20T09:00:00Z"), commit("2026-12-20T08:00:00Z"),
            ] } } },
            "pullRequests": { "nodes": [
                pull("me", "2026-12-22T10:00:00Z"),
                pull("you", "2026-12-23T10:00:00Z"),
                pull("me", "2026-11-01T10:00:00Z"),
            ] },
        });
        let mut repo = Repo {
            name: "me/a".into(),
            open: 0,
            pushed: String::new(),
            days: BTreeSet::new(),
            last: String::new(),
        };
        repo.add(times(&answer, "me", "2026-12-10"));
        assert_eq!(repo.days_since("2026-12-10"), 2);
        assert_eq!(repo.days_since("2026-12-21"), 1);
        assert_eq!(repo.last, "2026-12-22T10:00:00Z");
    }

    #[test]
    fn days_become_dates() {
        let days = [0, 59, 11_016, 20_811];
        let expected = ["1970-01-01", "1970-03-01", "2000-02-29", "2026-12-24"];
        assert_eq!(days.map(date), expected);
    }
}
