//! The GitHub projects where the user is active, through the program `gh`, which has the login.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A program that starts at login does not know the folders of the shell.
const PLACES: [&str; 2] = ["/opt/homebrew/bin/gh", "/usr/local/bin/gh"];
const QUERY: &str = "query($q: String!, $endCursor: String) {
  search(query: $q, type: ISSUE, first: 100, after: $endCursor) {
    pageInfo { hasNextPage endCursor }
    nodes { ... on PullRequest { repository {
      nameWithOwner isArchived pullRequests(states: OPEN) { totalCount }
    } } }
  }
}";
const FILTER: &str = ".data.search.nodes[].repository | select(.isArchived | not) | [.nameWithOwner, .pullRequests.totalCount] | @tsv";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    /// As `owner/name`.
    pub name: String,
    /// The pull requests that are open now.
    pub open: u32,
}

/// The projects with pull requests of the user that changed in the last days, the most active
/// one first. It takes some seconds.
pub fn active(days: u64) -> Result<Vec<Repo>, String> {
    let gh = PLACES
        .iter()
        .find(|p| std::path::Path::new(p).exists())
        .ok_or("the program gh is not installed")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    let since = date(now.as_secs() / 86_400 - days);
    let out = Command::new(gh)
        .args(["api", "graphql", "--paginate"])
        .args(["-f", &format!("query={QUERY}")])
        .args(["-f", &format!("q=is:pr involves:@me updated:>={since}")])
        .args(["--jq", FILTER])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(text.trim().chars().take(200).collect());
    }
    Ok(rank(&String::from_utf8_lossy(&out.stdout)))
}

/// Each line is one pull request: the project, and the number that is open there.
fn rank(lines: &str) -> Vec<Repo> {
    let mut found: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
    for (name, open) in lines.lines().filter_map(|l| l.split_once('\t')) {
        let entry = found.entry(name).or_default();
        *entry = (entry.0 + 1, open.trim().parse().unwrap_or(0));
    }
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    let repo = |(name, (_, open)): (&str, (u32, u32))| Repo {
        name: name.into(),
        open,
    };
    found.into_iter().map(repo).collect()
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
    fn the_project_with_the_most_changes_is_first() {
        let repos = rank("me/a\t3\nme/b\t0\nme/b\t0\nwrong line\n");
        let names: Vec<_> = repos.iter().map(|r| (&*r.name, r.open)).collect();
        assert_eq!(names, [("me/b", 0), ("me/a", 3)]);
    }

    #[test]
    fn days_become_dates() {
        let days = [0, 59, 11_016, 20_811];
        let expected = ["1970-01-01", "1970-03-01", "2000-02-29", "2026-12-24"];
        assert_eq!(days.map(date), expected);
    }
}
