//! Reads commit history by running `git log` and turns it into the numbers the screen shows.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
};

use chrono::{Datelike, Days, Local, NaiveDate};

/// How far back history is loaded. Every period the UI offers fits inside this.
pub const MAX_DAYS: u64 = 365;
/// Columns in the activity heatmap (one per week).
pub const HEAT_WEEKS: usize = 26;
const TOP: usize = 10;

/// Generated or vendored files that change by thousands of lines and would bury the files people actually edit.
// ponytail: guessed from names, so hand-written code inside a folder called build/ is skipped too;
// read .gitattributes linguist-generated/-vendored if someone needs it exact
fn is_noise(path: &str) -> bool {
    const DIRS: [&str; 4] = ["build", "dist", "node_modules", "vendor"];
    let lower = path.to_ascii_lowercase();
    let mut parts = lower.rsplit('/');
    let name = parts.next().unwrap_or_default();
    name.ends_with(".lock")
        || name.ends_with("-lock.json")
        || name.ends_with("-lock.yaml")
        || name.contains(".min.")
        || name.ends_with(".pdf")
        || parts.any(|dir| DIRS.contains(&dir))
}

pub struct FileChange {
    pub path: String,
    pub added: u64,
    pub deleted: u64,
}

pub struct Commit {
    pub date: NaiveDate,
    pub author: String,
    pub repo: usize, // index into Data::repos
    pub files: Vec<FileChange>,
}

pub struct Data {
    pub root: PathBuf,
    pub repos: Vec<String>, // more than one = folder-of-repos mode
    pub commits: Vec<Commit>,
    pub today: NaiveDate,
    pub skipped: Vec<String>, // repos git could not read
}

/// What one screen shows for a chosen period.
pub struct View {
    pub days: u64,
    pub weekly: bool,                 // buckets are weeks instead of days
    pub buckets: Vec<(NaiveDate, u64)>, // (first day, commits)
    pub total: u64,
    pub added: u64,
    pub deleted: u64,
    pub active_days: usize,
    pub top_keys: Vec<(String, u64)>, // repos in multi mode, authors otherwise
    pub top_files: Vec<(String, u64, u64)>,
    pub heat: Vec<[u64; 7]>, // HEAT_WEEKS weeks, each Mon..Sun
}

/// `root` itself if it is a repo, otherwise every direct child that is one.
pub fn find_repos(root: &Path) -> Vec<PathBuf> {
    // `.git` is a directory in a normal clone and a file in a worktree or submodule
    if root.join(".git").exists() {
        return vec![root.to_path_buf()];
    }
    let mut repos: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join(".git").exists())
        .collect();
    repos.sort();
    repos
}

/// Parses `git log --numstat --format=%x01%H%x09%ad%x09%aN` output into (hash, commit) pairs.
fn parse_log(text: &str, repo: usize) -> Vec<(String, Commit)> {
    let mut out: Vec<(String, Commit)> = Vec::new();
    for line in text.lines() {
        if let Some(header) = line.strip_prefix('\x01') {
            let mut parts = header.splitn(3, '\t');
            let (Some(hash), Some(date), Some(author)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let Ok(date) = date.parse() else { continue };
            out.push((hash.to_string(), Commit { date, author: author.to_string(), repo, files: Vec::new() }));
        } else if let Some((_, commit)) = out.last_mut() {
            let mut parts = line.splitn(3, '\t');
            let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
            if is_noise(path) {
                continue;
            }
            // binary files report "-" for both counts: keep the file, count no lines
            commit.files.push(FileChange {
                path: path.to_string(),
                added: added.parse().unwrap_or(0),
                deleted: deleted.parse().unwrap_or(0),
            });
        }
    }
    out
}

/// The folder of the repository a worktree belongs to; a normal clone is its own.
fn main_worktree(path: &Path) -> PathBuf {
    if path.join(".git").is_dir() {
        return path.to_path_buf();
    }
    let out = Command::new("git").arg("-C").arg(path).args(["rev-parse", "--path-format=absolute", "--git-common-dir"]).output();
    let common = out.map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())).unwrap_or_default();
    // a worktree's common dir is <main>/.git; a submodule's is not, so it stays its own repo
    match (common.file_name(), common.parent()) {
        (Some(name), Some(parent)) if name == ".git" => parent.to_path_buf(),
        _ => path.to_path_buf(),
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

pub fn load(root: &Path) -> Result<Data, String> {
    // absolute() rather than canonicalize(): the latter returns \\?\C:\... paths on Windows
    let root = std::path::absolute(root).map_err(|e| format!("{}: {e}", root.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let paths = find_repos(&root);
    if paths.is_empty() {
        return Err(format!("{} is not a git repository and has no repositories directly inside it", root.display()));
    }
    let today = Local::now().date_naive();
    let since = format!("--since={} 00:00:00", today - Days::new(MAX_DAYS - 1));

    // one git process per repo, all at once: git is the slow part and the repos are independent
    let outputs: Vec<_> = std::thread::scope(|s| {
        let jobs: Vec<_> = paths
            .iter()
            .map(|path| {
                let since = &since;
                s.spawn(move || {
                    Command::new("git")
                        .arg("-C")
                        .arg(path)
                        .args(["-c", "core.quotepath=off", "log", since, "--date=short-local", "--numstat", "--no-renames"])
                        .arg("--format=%x01%H%x09%ad%x09%aN")
                        .output()
                })
            })
            .collect();
        jobs.into_iter().map(|j| j.join().expect("git thread panicked")).collect()
    });

    let mut data = Data { root, repos: Vec::new(), commits: Vec::new(), today, skipped: Vec::new() };
    // worktree folders are shown as one row under their main repository's name
    let owners: Vec<String> = paths.iter().map(|p| folder_name(&main_worktree(p))).collect();
    for owner in &owners {
        if !data.repos.contains(owner) {
            data.repos.push(owner.clone());
        }
    }
    let mut seen = HashSet::new();
    for ((path, out), owner) in paths.iter().zip(outputs).zip(&owners) {
        let name = folder_name(path);
        let i = data.repos.iter().position(|r| r == owner).expect("owner was added above");
        let out = out.map_err(|e| format!("could not run git (is it installed and on PATH?): {e}"))?;
        if !out.status.success() {
            // a repo with no commits yet is not an error, anything else is worth telling the user
            if !String::from_utf8_lossy(&out.stderr).contains("does not have any commits") {
                data.skipped.push(name);
            }
            continue;
        }
        for (hash, commit) in parse_log(&String::from_utf8_lossy(&out.stdout), i) {
            // worktrees share most of their history: count each commit once
            if seen.insert(hash) {
                data.commits.push(commit);
            }
        }
    }
    Ok(data)
}

fn top<V: Copy>(map: HashMap<String, V>, weight: impl Fn(V) -> u64) -> Vec<(String, V)> {
    let mut v: Vec<_> = map.into_iter().collect();
    // ties broken by name so the order does not change between refreshes
    v.sort_by(|a, b| weight(b.1).cmp(&weight(a.1)).then_with(|| a.0.cmp(&b.0)));
    v.truncate(TOP);
    v
}

impl Data {
    pub fn multi(&self) -> bool {
        self.repos.len() > 1
    }

    pub fn view(&self, days: u64) -> View {
        let start = self.today - Days::new(days - 1);
        let weekly = days > 31;
        let step = if weekly { 7 } else { 1 };
        let mut buckets: Vec<(NaiveDate, u64)> = (0..days).step_by(step).map(|d| (start + Days::new(d), 0)).collect();

        let monday = self.today - Days::new(self.today.weekday().num_days_from_monday() as u64);
        let heat_start = monday - Days::new(7 * (HEAT_WEEKS as u64 - 1));
        let mut heat = vec![[0u64; 7]; HEAT_WEEKS];

        let (mut added, mut deleted, mut total) = (0, 0, 0);
        let mut keys: HashMap<String, u64> = HashMap::new();
        let mut files: HashMap<String, (u64, u64)> = HashMap::new();
        let mut active = HashSet::new();

        for c in &self.commits {
            if c.date > self.today {
                continue; // a clock set in the future on some machine
            }
            if c.date >= heat_start {
                let d = (c.date - heat_start).num_days() as usize;
                heat[d / 7][d % 7] += 1;
            }
            if c.date < start {
                continue;
            }
            total += 1;
            active.insert(c.date);
            buckets[(c.date - start).num_days() as usize / step].1 += 1;
            let key = if self.multi() { &self.repos[c.repo] } else { &c.author };
            *keys.entry(key.clone()).or_default() += 1;
            for f in &c.files {
                added += f.added;
                deleted += f.deleted;
                let path = if self.multi() { format!("{}/{}", self.repos[c.repo], f.path) } else { f.path.clone() };
                let e = files.entry(path).or_default();
                e.0 += f.added;
                e.1 += f.deleted;
            }
        }

        View {
            days,
            weekly,
            buckets,
            total,
            added,
            deleted,
            active_days: active.len(),
            top_keys: top(keys, |n| n),
            top_files: top(files, |(a, d)| a + d).into_iter().map(|(p, (a, d))| (p, a, d)).collect(),
            heat,
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const LOG: &str = "\x01aaa\t2026-12-10\tAlice\n\n10\t2\tsrc/main.rs\n-\t-\tlogo.png\n9000\t9000\tweb/package-lock.json\n400\t0\tCargo.lock\n76718\t0\tsims/cone/build/three.cjs\n109270\t0\tdocs/Report.PDF\n1\t0\tnode_modules/x/index.js\n\x01bbb\t2026-12-10\tBob\n\n5\t0\tsrc/main.rs\n\x01ccc\t2026-11-01\tAlice\n\n1\t1\tREADME.md\n";

    pub fn sample(repos: &[&str]) -> Data {
        let mut commits: Vec<Commit> = parse_log(LOG, 0).into_iter().map(|(_, c)| c).collect();
        if repos.len() > 1 {
            commits.extend(parse_log("\x01ddd\t2026-12-09\tAlice\n\n7\t7\tsrc/main.rs\n", 1).into_iter().map(|(_, c)| c));
        }
        Data {
            root: PathBuf::from("C:/work"),
            repos: repos.iter().map(|s| s.to_string()).collect(),
            commits,
            today: "2026-12-11".parse().unwrap(), // a Friday
            skipped: Vec::new(),
        }
    }

    #[test]
    fn parses_headers_numstat_and_binary_files() {
        let commits = parse_log(LOG, 0);
        assert_eq!(commits.len(), 3);
        let (hash, first) = &commits[0];
        assert_eq!((hash.as_str(), first.author.as_str(), first.date.to_string().as_str()), ("aaa", "Alice", "2026-12-10"));
        assert_eq!(first.files.len(), 2, "lock files, build output, vendored code and PDFs are skipped");
        assert_eq!((first.files[0].added, first.files[0].deleted), (10, 2));
        assert_eq!((first.files[1].path.as_str(), first.files[1].added), ("logo.png", 0));
    }

    #[test]
    fn view_counts_only_the_chosen_period() {
        let data = sample(&["app"]);
        let week = data.view(7);
        assert_eq!((week.total, week.added, week.deleted, week.active_days), (2, 15, 2, 1));
        assert!(!week.weekly && week.buckets.len() == 7);
        assert_eq!(week.buckets[5], ("2026-12-10".parse().unwrap(), 2)); // 7 days end today, so yesterday is slot 5
        assert_eq!(week.top_keys, [("Alice".to_string(), 1), ("Bob".to_string(), 1)]);
        assert_eq!(week.top_files[0], ("src/main.rs".to_string(), 15, 2));

        let quarter = data.view(90);
        assert_eq!((quarter.total, quarter.weekly, quarter.buckets.len()), (3, true, 13));
        assert_eq!(quarter.buckets.iter().map(|b| b.1).sum::<u64>(), 3);
        assert_eq!(quarter.top_keys[0], ("Alice".to_string(), 2));
    }

    #[test]
    fn heatmap_puts_days_in_the_right_week_and_weekday() {
        let v = sample(&["app"]).view(7);
        assert_eq!(v.heat.len(), HEAT_WEEKS);
        assert_eq!(v.heat[HEAT_WEEKS - 1][3], 2); // Thursday of the current week
        assert_eq!(v.heat.iter().flatten().sum::<u64>(), 3); // independent of the 7-day period
    }

    #[test]
    fn multi_repo_mode_ranks_repos_and_prefixes_files() {
        let v = sample(&["app", "site"]).view(30);
        assert_eq!(v.top_keys, [("app".to_string(), 2), ("site".to_string(), 1)]);
        assert!(v.top_files.iter().any(|f| f.0 == "site/src/main.rs"));
        assert!(v.top_files.iter().any(|f| f.0 == "app/src/main.rs"));
    }
}
