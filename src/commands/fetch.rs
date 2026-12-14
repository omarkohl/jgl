use std::collections::{BTreeMap, BTreeSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::config::{Config, FetchConfig, Repo};

const PARALLEL_LIMIT: usize = 4;

/// Default idle timeout for fetch operations (in seconds).
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 10;

/// Default revset to rebase onto.
pub const DEFAULT_REBASE_ONTO: &str = "trunk()";

/// How many bookmark changes to show per repo unless `--verbose` is given.
const MAX_BOOKMARK_CHANGES: usize = 10;

/// One line per bookmark: name, remote (empty if local) and targets. `git` is
/// jj's pseudo-remote for the local git repo, so it says nothing about a fetch.
const BOOKMARK_TEMPLATE: &str = r#"if(remote != "git", name ++ "\t" ++ remote ++ "\t" ++ added_targets.map(|c| c.commit_id()).join(",") ++ "\n")"#;

/// Sentinel error returned when a process is killed due to idle timeout.
#[derive(Debug)]
pub struct IdleTimeoutError;

impl std::fmt::Display for IdleTimeoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("idle timeout exceeded")
    }
}

impl std::error::Error for IdleTimeoutError {}

pub enum ProgressMsg {
    Started { index: usize, label: String },
    Finished { index: usize },
}

#[allow(clippy::needless_pass_by_value)]
fn progress_display_loop(rx: mpsc::Receiver<ProgressMsg>) {
    let mut active: BTreeMap<usize, (String, Instant)> = BTreeMap::new();
    let mut prev_lines: usize = 0;
    let mut out = std::io::stdout();

    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(ProgressMsg::Started { index, label }) => {
                active.insert(index, (label, Instant::now()));
            }
            Ok(ProgressMsg::Finished { index }) => {
                active.remove(&index);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if prev_lines > 0 {
            write!(out, "\x1B[{prev_lines}A\x1B[J").ok();
        }
        for (label, start) in active.values() {
            let elapsed = start.elapsed().as_secs();
            writeln!(out, "  fetching   {label}... {elapsed}s").ok();
        }
        out.flush().ok();
        prev_lines = active.len();
    }

    if prev_lines > 0 {
        write!(out, "\x1B[{prev_lines}A\x1B[J").ok();
        out.flush().ok();
    }
}

/// Read from `reader` in a loop, appending to a buffer and updating the
/// shared `last_activity` timestamp on every successful read.
fn drain_with_activity(mut reader: impl std::io::Read, last_activity: &Mutex<Instant>) -> Vec<u8> {
    let mut buf = [0u8; 4096];
    let mut data = Vec::new();
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                data.extend_from_slice(&buf[..n]);
                if let Ok(mut ts) = last_activity.lock() {
                    *ts = Instant::now();
                }
            }
        }
    }
    data
}

/// Spawn `cmd` and kill it if no stdout/stderr output arrives within
/// `idle_timeout`.  Returns the collected `Output` on success, or an
/// `IdleTimeoutError` if the process stalls.
fn spawn_with_idle_timeout(
    cmd: &mut std::process::Command,
    idle_timeout: Duration,
) -> Result<Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("failed to spawn process: {e}"))?;

    // Safety: stdout/stderr are guaranteed to be Some after piped() + spawn()
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stderr"))?;

    let last_activity = Arc::new(Mutex::new(Instant::now()));

    let la_out = Arc::clone(&last_activity);
    let stdout_handle = thread::spawn(move || drain_with_activity(stdout_pipe, &la_out));

    let la_err = Arc::clone(&last_activity);
    let stderr_handle = thread::spawn(move || drain_with_activity(stderr_pipe, &la_err));

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = stdout_handle.join().unwrap_or_default();
                let stderr = stderr_handle.join().unwrap_or_default();
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            Ok(None) => {
                let idle = last_activity
                    .lock()
                    .map_or(Duration::ZERO, |ts| ts.elapsed());
                if idle >= idle_timeout {
                    // Kill and reap
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(IdleTimeoutError.into());
                }
                thread::sleep(Duration::from_millis(250));
            }
            Err(e) => return Err(anyhow::anyhow!("failed to wait on child: {e}")),
        }
    }
}

/// Target commits by bookmark name and remote. The remote is empty for local bookmarks.
pub type Bookmarks = BTreeMap<(String, String), String>;

#[derive(Debug, PartialEq, Eq)]
pub struct BookmarkChange {
    pub name: String,
    /// Empty for local bookmarks.
    pub remote: String,
    /// `None` if the bookmark is new.
    pub old: Option<String>,
    /// `None` if the bookmark was deleted.
    pub new: Option<String>,
}

impl std::fmt::Display for BookmarkChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let short = |targets: &str| {
            targets
                .split(',')
                .map(|id| id.get(..8).unwrap_or(id))
                .collect::<Vec<_>>()
                .join(",")
        };
        f.write_str(&self.name)?;
        if !self.remote.is_empty() {
            write!(f, "@{}", self.remote)?;
        }
        match (&self.old, &self.new) {
            (Some(old), Some(new)) => write!(f, ": {} → {}", short(old), short(new)),
            (None, Some(new)) => write!(f, ": new at {}", short(new)),
            (Some(old), None) => write!(f, ": deleted (was {})", short(old)),
            (None, None) => Ok(()),
        }
    }
}

fn bookmark_changes(before: &Bookmarks, after: &Bookmarks) -> Vec<BookmarkChange> {
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let changes: Vec<BookmarkChange> = keys
        .into_iter()
        .filter(|key| before.get(*key) != after.get(*key))
        .map(|key| BookmarkChange {
            name: key.0.clone(),
            remote: key.1.clone(),
            old: before.get(key).cloned(),
            new: after.get(key).cloned(),
        })
        .collect();

    // A local bookmark that just follows its remote is not worth a second line
    let follows_remote = |local: &BookmarkChange| {
        local.remote.is_empty()
            && changes
                .iter()
                .any(|c| !c.remote.is_empty() && c.name == local.name && c.new == local.new)
    };
    let redundant: Vec<bool> = changes.iter().map(follows_remote).collect();
    changes
        .into_iter()
        .zip(redundant)
        .filter_map(|(change, redundant)| (!redundant).then_some(change))
        .collect()
}

/// Abstraction over process spawning so tests can inject a fake runner.
pub trait CommandRunner: Sync {
    /// Whether the repo has at least one Git remote.
    /// # Errors
    /// Returns an error if the jj command fails.
    fn has_remotes(&self, dir: &Path) -> Result<bool>;
    /// Fetch from `remotes`, or from the default remotes of jj if it is empty.
    /// Returns the output of jj.
    ///
    /// # Errors
    /// Returns an error if the command fails or cannot be spawned.
    fn run_jj_fetch(&self, dir: &Path, remotes: &[String]) -> Result<String>;
    /// Rebase the working-copy branch onto the revset `onto`.
    ///
    /// Returns `true` if the rebase moved at least one commit, `false` if it
    /// was a no-op.
    /// # Errors
    /// Returns an error if the rebase command fails.
    fn run_jj_rebase(&self, dir: &Path, onto: &str) -> Result<bool>;
    /// Returns the change IDs of all conflicted commits.
    /// # Errors
    /// Returns an error if the jj command fails.
    fn run_jj_conflicts(&self, dir: &Path) -> Result<Vec<String>>;
    /// # Errors
    /// Returns an error if the undo command fails.
    fn run_jj_undo(&self, dir: &Path) -> Result<()>;
    /// Snapshot the local and remote bookmarks and their targets.
    /// # Errors
    /// Returns an error if the jj command fails.
    fn run_jj_bookmarks(&self, dir: &Path) -> Result<Bookmarks>;
}

pub struct ProcessRunner {
    pub idle_timeout: Duration,
}

impl CommandRunner for ProcessRunner {
    fn has_remotes(&self, dir: &Path) -> Result<bool> {
        let output = std::process::Command::new("jj")
            .args(["git", "remote", "list", "--ignore-working-copy"])
            .current_dir(dir)
            .output()
            .map_err(|e| anyhow::anyhow!("failed to spawn jj: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            anyhow::bail!("jj git remote list failed in {}: {stderr}", dir.display());
        }
        Ok(!output.stdout.trim_ascii().is_empty())
    }

    fn run_jj_fetch(&self, dir: &Path, remotes: &[String]) -> Result<String> {
        let mut cmd = std::process::Command::new("jj");
        cmd.args(["git", "fetch"])
            .args(remotes.iter().map(|remote| format!("--remote={remote}")))
            .current_dir(dir)
            // Prevent git from opening /dev/tty for credential prompts. Without
            // this, a killed process (e.g. idle timeout) leaves the terminal in
            // no-echo mode because SIGKILL bypasses any cleanup handlers.
            .env("GIT_TERMINAL_PROMPT", "0");

        let output = if self.idle_timeout.is_zero() {
            cmd.output()
                .map_err(|e| anyhow::anyhow!("failed to spawn jj: {e}"))?
        } else {
            spawn_with_idle_timeout(&mut cmd, self.idle_timeout)?
        };

        if output.status.success() {
            Ok(format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            ))
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            anyhow::bail!("jj git fetch failed in {}: {stderr}", dir.display())
        }
    }

    fn run_jj_rebase(&self, dir: &Path, onto: &str) -> Result<bool> {
        let output = std::process::Command::new("jj")
            .args(["rebase", "-b", "@"])
            // One argument, so that jj cannot mistake the revset for an option
            .arg(format!("--onto={onto}"))
            .current_dir(dir)
            .output()
            .map_err(|e| anyhow::anyhow!("failed to spawn jj: {e}"))?;
        if output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // The second message appears if @ is an ancestor of the destination
            let no_op = ["Nothing changed.", "No revisions to rebase."]
                .iter()
                .any(|message| stderr.contains(message));
            Ok(!no_op)
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            anyhow::bail!("jj rebase failed in {}: {stderr}", dir.display())
        }
    }

    fn run_jj_conflicts(&self, dir: &Path) -> Result<Vec<String>> {
        let output = std::process::Command::new("jj")
            .args([
                "log",
                "--no-graph",
                "-r",
                "conflicts()",
                "-T",
                "change_id ++ \"\\n\"",
            ])
            .current_dir(dir)
            .output()
            .map_err(|e| anyhow::anyhow!("failed to spawn jj: {e}"))?;
        if output.status.success() {
            let ids = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty())
                .collect();
            Ok(ids)
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            anyhow::bail!("jj log conflicts() failed in {}: {stderr}", dir.display())
        }
    }

    fn run_jj_undo(&self, dir: &Path) -> Result<()> {
        let output = std::process::Command::new("jj")
            .args(["undo"])
            .current_dir(dir)
            .output()
            .map_err(|e| anyhow::anyhow!("failed to spawn jj: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            anyhow::bail!("jj undo failed in {}: {stderr}", dir.display())
        }
    }
    /// This asks jj instead of git because jj writes `refs/remotes/` only in
    /// colocated repos.
    fn run_jj_bookmarks(&self, dir: &Path) -> Result<Bookmarks> {
        let output = std::process::Command::new("jj")
            .args([
                "bookmark",
                "list",
                "--all-remotes",
                "--ignore-working-copy",
                "-T",
                BOOKMARK_TEMPLATE,
            ])
            .current_dir(dir)
            .output()
            .map_err(|e| anyhow::anyhow!("failed to spawn jj: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            anyhow::bail!("jj bookmark list failed in {}: {stderr}", dir.display());
        }
        Ok(parse_bookmarks(&String::from_utf8_lossy(&output.stdout)))
    }
}

/// Parse the output of `BOOKMARK_TEMPLATE`. Bookmarks without a target are
/// deleted ones that jj still lists, so they are left out.
fn parse_bookmarks(output: &str) -> Bookmarks {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (name, remote, targets) = (fields.next()?, fields.next()?, fields.next()?);
            (!targets.is_empty())
                .then(|| ((name.to_owned(), remote.to_owned()), targets.to_owned()))
        })
        .collect()
}

#[derive(Debug)]
pub enum FetchStatus {
    Changed,
    Unchanged,
    /// The repo has no remotes, so there is nothing to fetch.
    NoRemote,
    TimedOut,
    Failed(String),
}

#[derive(Debug)]
pub enum RebaseStatus {
    Skipped,
    Unchanged,
    Rebased,
    RebasedWithConflicts,
    ConflictsUndone,
    Failed(String),
}

pub struct FetchOptions {
    /// Groups, paths or names of the repos to fetch; empty for all.
    pub targets: Vec<String>,
    pub verbose: bool,
    /// Remotes to fetch from. Overrides the config of all repos if set.
    pub remotes: Option<Vec<String>>,
    /// Overrides the config of all repos if set.
    pub rebase: Option<bool>,
    /// Revset to rebase onto. Overrides the config of all repos if set.
    pub rebase_onto: Option<String>,
    pub with_conflicts: bool,
    pub idle_timeout: Duration,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            targets: vec![],
            verbose: false,
            remotes: None,
            rebase: None,
            rebase_onto: None,
            with_conflicts: false,
            idle_timeout: Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS),
        }
    }
}

/// A registered repo with the settings that apply to it.
struct Job {
    path: PathBuf,
    label: String,
    rebase: bool,
    rebase_onto: String,
    remotes: Vec<String>,
}

impl Job {
    /// The command line overrides the repo config, which overrides the global config.
    fn new(
        repo: &Repo,
        path: PathBuf,
        label: String,
        opts: &FetchOptions,
        global: &FetchConfig,
    ) -> Self {
        Self {
            path,
            label,
            rebase: opts
                .rebase
                .or(repo.rebase)
                .or(global.rebase)
                .unwrap_or(false),
            rebase_onto: opts
                .rebase_onto
                .as_deref()
                .or(repo.rebase_onto.as_deref())
                .or(global.rebase_onto.as_deref())
                .unwrap_or(DEFAULT_REBASE_ONTO)
                .to_owned(),
            remotes: opts
                .remotes
                .as_ref()
                .or(repo.remotes.as_ref())
                .or(global.remotes.as_ref())
                .cloned()
                .unwrap_or_default(),
        }
    }
}

#[derive(Debug)]
pub struct FetchResult {
    pub path: PathBuf,
    pub label: String,
    pub status: FetchStatus,
    /// Output of a successful `jj git fetch`; shown in verbose mode.
    pub raw_output: String,
    /// How fetch and rebase together moved the bookmarks.
    pub bookmark_changes: Vec<BookmarkChange>,
    pub rebase_status: RebaseStatus,
}

/// Fetch all repos and return per-repo results. Never returns `Err` from individual
/// fetch failures — those are captured in `FetchResult::status`.
///
/// # Errors
/// Returns `Err` only if the config cannot be loaded or a target does not select a repo.
pub fn run_with_results(
    config_path: &Path,
    runner: &impl CommandRunner,
    opts: &FetchOptions,
    progress: Option<&mpsc::SyncSender<ProgressMsg>>,
) -> Result<Vec<FetchResult>> {
    let config = Config::load_or_default(config_path)?;

    if config.repos.is_empty() {
        return Ok(vec![]);
    }

    let (config, selected) = config.select_active(&opts.targets)?;

    // Resolve all paths up front (cheap; avoids per-thread config access)
    // Labels do not depend on the selection, so that they always stay the same
    let labels = config.labels()?;
    let jobs: Vec<Job> = selected
        .into_iter()
        .map(|i| {
            let repo = &config.repos[i];
            let path = Config::resolve_path(&repo.path)?;
            Ok(Job::new(repo, path, labels[i].clone(), opts, &config.fetch))
        })
        .collect::<Result<_>>()?;

    // Each worker takes the next repo as soon as it is free, so one slow repo
    // does not delay the others.
    let next = AtomicUsize::new(0);
    let worker = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(job) = jobs.get(i) else {
                return done;
            };
            done.push((i, process_repo(i, job, runner, opts, progress)));
        }
    };

    let mut results: Vec<(usize, FetchResult)> = thread::scope(|s| {
        // Without collect() each thread would be joined before the next one starts
        #[allow(clippy::needless_collect)]
        let handles: Vec<_> = (0..PARALLEL_LIMIT.min(jobs.len()))
            .map(|_| s.spawn(worker))
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| {
                // join() only fails if the thread panicked
                handle
                    .join()
                    .unwrap_or_else(|_| unreachable!("fetch thread panicked"))
            })
            .collect()
    });

    // Restore config order
    results.sort_by_key(|(i, _)| *i);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

/// Fetch, and optionally rebase, a single repo.
fn process_repo(
    index: usize,
    job: &Job,
    runner: &impl CommandRunner,
    opts: &FetchOptions,
    progress: Option<&mpsc::SyncSender<ProgressMsg>>,
) -> FetchResult {
    if let Some(tx) = progress {
        let label = job.label.clone();
        tx.send(ProgressMsg::Started { index, label }).ok();
    }
    let (status, raw_output, snapshots) = do_fetch(runner, job);
    if let Some(tx) = progress {
        tx.send(ProgressMsg::Finished { index }).ok();
    }

    // Without a fetch there is nothing new to rebase onto
    let rebase_status = if job.rebase && !matches!(status, FetchStatus::NoRemote) {
        do_rebase(runner, job, opts.with_conflicts)
    } else {
        RebaseStatus::Skipped
    };

    let bookmark_changes = snapshots.map_or_else(Vec::new, |(before, mut after)| {
        if matches!(
            rebase_status,
            RebaseStatus::Rebased | RebaseStatus::RebasedWithConflicts
        ) {
            // Without a new snapshot, still show what the fetch changed
            after = runner.run_jj_bookmarks(&job.path).unwrap_or(after);
        }
        bookmark_changes(&before, &after)
    });

    FetchResult {
        path: job.path.clone(),
        label: job.label.clone(),
        status,
        raw_output,
        bookmark_changes,
        rebase_status,
    }
}

/// Fetch and return the status, the jj output and the bookmarks before and
/// after. The bookmarks are missing if nothing was fetched or jj cannot list them.
fn do_fetch(
    runner: &impl CommandRunner,
    job: &Job,
) -> (FetchStatus, String, Option<(Bookmarks, Bookmarks)>) {
    let failed = |e: &anyhow::Error| FetchStatus::Failed(e.to_string());

    let before = match runner.run_jj_bookmarks(&job.path) {
        Ok(bookmarks) => bookmarks,
        Err(e) => return (failed(&e), String::new(), None),
    };
    match runner.has_remotes(&job.path) {
        Ok(true) => {}
        Ok(false) => return (FetchStatus::NoRemote, String::new(), None),
        Err(e) => return (failed(&e), String::new(), None),
    }
    let fetched = runner.run_jj_fetch(&job.path, &job.remotes);
    // Also after a failure, because some remotes may have been fetched
    let after = runner.run_jj_bookmarks(&job.path);

    match (fetched, after) {
        (Ok(output), Ok(after)) => {
            let remote = |bookmarks: &Bookmarks| -> Bookmarks {
                bookmarks
                    .iter()
                    .filter(|((_, remote), _)| !remote.is_empty())
                    .map(|(key, targets)| (key.clone(), targets.clone()))
                    .collect()
            };
            let status = if remote(&before) == remote(&after) {
                FetchStatus::Unchanged
            } else {
                FetchStatus::Changed
            };
            (status, output, Some((before, after)))
        }
        (Ok(output), Err(e)) => (failed(&e), output, None),
        (Err(e), after) => {
            let status = if e.is::<IdleTimeoutError>() {
                FetchStatus::TimedOut
            } else {
                failed(&e)
            };
            (
                status,
                String::new(),
                after.ok().map(|after| (before, after)),
            )
        }
    }
}

fn do_rebase(runner: &impl CommandRunner, job: &Job, with_conflicts: bool) -> RebaseStatus {
    let dir = &job.path;
    let conflicts_before = match runner.run_jj_conflicts(dir) {
        Ok(ids) => ids,
        Err(e) => return RebaseStatus::Failed(e.to_string()),
    };

    let changed = match runner.run_jj_rebase(dir, &job.rebase_onto) {
        Ok(c) => c,
        Err(e) => return RebaseStatus::Failed(e.to_string()),
    };

    if !changed {
        return RebaseStatus::Unchanged;
    }

    let conflicts_after = match runner.run_jj_conflicts(dir) {
        Ok(ids) => ids,
        Err(e) => return RebaseStatus::Failed(e.to_string()),
    };

    // New conflicts = conflicts_after - conflicts_before
    let has_new_conflicts = conflicts_after
        .iter()
        .any(|id| !conflicts_before.contains(id));

    if !has_new_conflicts {
        RebaseStatus::Rebased
    } else if with_conflicts {
        RebaseStatus::RebasedWithConflicts
    } else {
        if let Err(e) = runner.run_jj_undo(dir) {
            return RebaseStatus::Failed(format!("undo failed after conflicts: {e}"));
        }
        RebaseStatus::ConflictsUndone
    }
}

const fn fetch_priority(s: &FetchStatus) -> u8 {
    match s {
        FetchStatus::Failed(_) => 4,
        FetchStatus::TimedOut => 3,
        FetchStatus::Changed => 2,
        FetchStatus::Unchanged => 1,
        FetchStatus::NoRemote => 0,
    }
}

const fn rebase_priority(s: &RebaseStatus) -> u8 {
    match s {
        RebaseStatus::Failed(_) => 5,
        RebaseStatus::RebasedWithConflicts => 4,
        RebaseStatus::ConflictsUndone => 3,
        RebaseStatus::Rebased => 2,
        RebaseStatus::Unchanged => 1,
        RebaseStatus::Skipped => 0,
    }
}

fn row_priority(r: &FetchResult) -> u8 {
    fetch_priority(&r.status).max(rebase_priority(&r.rebase_status))
}

const fn fetch_symbol(s: &FetchStatus) -> (char, &'static str) {
    match s {
        FetchStatus::Failed(_) => ('E', "red"),
        FetchStatus::TimedOut => ('T', "red"),
        FetchStatus::Changed => ('+', "green"),
        FetchStatus::Unchanged => ('·', "dim"),
        FetchStatus::NoRemote => ('-', "dim"),
    }
}

const fn rebase_symbol(s: &RebaseStatus) -> (char, &'static str) {
    match s {
        RebaseStatus::Failed(_) => ('E', "red"),
        RebaseStatus::RebasedWithConflicts => ('!', "yellow"),
        RebaseStatus::ConflictsUndone => ('U', "yellow"),
        RebaseStatus::Rebased => ('+', "green"),
        RebaseStatus::Unchanged => ('·', "dim"),
        RebaseStatus::Skipped => (' ', ""),
    }
}

fn apply_color(s: &str, color: &str, use_color: bool) -> String {
    if !use_color || color.is_empty() {
        return s.to_owned();
    }
    let code = match color {
        "red" => "\x1B[31m",
        "green" => "\x1B[32m",
        "yellow" => "\x1B[33m",
        "dim" => "\x1B[2m",
        _ => return s.to_owned(),
    };
    format!("{code}{s}\x1B[0m")
}

/// Returns the char colored and padded to `width` visible characters.
fn pad_colored(c: char, color: &str, width: usize, use_color: bool) -> String {
    let s = apply_color(&c.to_string(), color, use_color);
    format!("{s}{}", " ".repeat(width.saturating_sub(1)))
}

const fn fetch_legend_text(c: char) -> &'static str {
    match c {
        'E' => "error",
        'T' => "timed out",
        '+' => "changed",
        '·' => "unchanged",
        '-' => "no remote",
        _ => "?",
    }
}

const fn fetch_char_color(c: char) -> &'static str {
    match c {
        'E' | 'T' => "red",
        '+' => "green",
        '·' | '-' => "dim",
        _ => "",
    }
}

const fn rebase_legend_text(c: char) -> &'static str {
    match c {
        'E' => "error",
        '!' => "conflicts kept",
        'U' => "undone due to conflicts",
        '+' => "rebased",
        '·' => "no-op",
        _ => "?",
    }
}

const fn rebase_char_color(c: char) -> &'static str {
    match c {
        'E' => "red",
        '!' | 'U' => "yellow",
        '+' => "green",
        '·' => "dim",
        _ => "",
    }
}

/// # Errors
/// Returns an error if writing to `out` fails.
#[allow(clippy::too_many_lines)]
pub fn display_results(
    results: &[FetchResult],
    show_rebase: bool,
    use_color: bool,
    out: &mut impl Write,
) -> std::io::Result<()> {
    if results.is_empty() {
        return Ok(());
    }

    let mut sorted: Vec<&FetchResult> = results.iter().collect();
    sorted.sort_by(|a, b| {
        row_priority(b)
            .cmp(&row_priority(a))
            .then(a.label.to_lowercase().cmp(&b.label.to_lowercase()))
    });

    let label_width = sorted
        .iter()
        .map(|r| r.label.chars().count())
        .max()
        .unwrap_or(4)
        .max(4);

    // Collect seen symbols in priority order
    let fetch_order = ['E', 'T', '+', '·', '-'];
    let rebase_order = ['E', '!', 'U', '+', '·'];

    let seen_fetch: Vec<char> = {
        let mut chars: Vec<char> = Vec::new();
        for r in &sorted {
            let (c, _) = fetch_symbol(&r.status);
            if !chars.contains(&c) {
                chars.push(c);
            }
        }
        chars.sort_by_key(|c| fetch_order.iter().position(|x| x == c).unwrap_or(99));
        chars
    };

    let seen_rebase: Vec<char> = if show_rebase {
        let mut chars: Vec<char> = Vec::new();
        for r in &sorted {
            let (c, _) = rebase_symbol(&r.rebase_status);
            if c != ' ' && !chars.contains(&c) {
                chars.push(c);
            }
        }
        chars.sort_by_key(|c| rebase_order.iter().position(|x| x == c).unwrap_or(99));
        chars
    } else {
        Vec::new()
    };

    // Header
    if show_rebase {
        writeln!(
            out,
            "  {:<5}  {:<6}  {:<lw$}  detail",
            "fetch",
            "rebase",
            "repo",
            lw = label_width
        )?;
        writeln!(
            out,
            "  {:<5}  {:<6}  {:-<lw$}  ------",
            "-----",
            "------",
            "",
            lw = label_width
        )?;
    } else {
        writeln!(
            out,
            "  {:<5}  {:<lw$}  detail",
            "fetch",
            "repo",
            lw = label_width
        )?;
        writeln!(
            out,
            "  {:<5}  {:-<lw$}  ------",
            "-----",
            "",
            lw = label_width
        )?;
    }

    // Rows
    for result in &sorted {
        let (fc, fc_color) = fetch_symbol(&result.status);
        let fc_col = pad_colored(fc, fc_color, 5, use_color);

        let detail = match &result.status {
            FetchStatus::Failed(e) => Some(e.as_str()),
            _ => None,
        };

        if show_rebase {
            let (rc, rc_color) = rebase_symbol(&result.rebase_status);
            let rc_col = pad_colored(rc, rc_color, 6, use_color);
            if let Some(d) = detail {
                writeln!(
                    out,
                    "  {fc_col}  {rc_col}  {:<lw$}  {d}",
                    result.label,
                    lw = label_width
                )?;
            } else {
                writeln!(out, "  {fc_col}  {rc_col}  {}", result.label)?;
            }
        } else if let Some(d) = detail {
            writeln!(
                out,
                "  {fc_col}  {:<lw$}  {d}",
                result.label,
                lw = label_width
            )?;
        } else {
            writeln!(out, "  {fc_col}  {}", result.label)?;
        }
    }

    // Legend
    writeln!(out)?;
    let fetch_legend: String = seen_fetch
        .iter()
        .map(|&c| {
            let colored = apply_color(&c.to_string(), fetch_char_color(c), use_color);
            format!("{colored}={}", fetch_legend_text(c))
        })
        .collect::<Vec<_>>()
        .join("  ");
    writeln!(out, "fetch: {fetch_legend}")?;

    if show_rebase && !seen_rebase.is_empty() {
        let rebase_legend: String = seen_rebase
            .iter()
            .map(|&c| {
                let colored = apply_color(&c.to_string(), rebase_char_color(c), use_color);
                format!("{colored}={}", rebase_legend_text(c))
            })
            .collect::<Vec<_>>()
            .join("  ");
        writeln!(out, "rebase: {rebase_legend}")?;
    }

    // Summary
    let total = results.len();
    let fetch_errors = results
        .iter()
        .filter(|r| matches!(r.status, FetchStatus::Failed(_)))
        .count();
    let fetch_timeouts = results
        .iter()
        .filter(|r| matches!(r.status, FetchStatus::TimedOut))
        .count();
    let fetch_changed = results
        .iter()
        .filter(|r| matches!(r.status, FetchStatus::Changed))
        .count();
    let fetch_unchanged = results
        .iter()
        .filter(|r| matches!(r.status, FetchStatus::Unchanged))
        .count();
    let fetch_no_remote = results
        .iter()
        .filter(|r| matches!(r.status, FetchStatus::NoRemote))
        .count();
    let rebase_unchanged = results
        .iter()
        .filter(|r| matches!(r.rebase_status, RebaseStatus::Unchanged))
        .count();
    let rebase_rebased = results
        .iter()
        .filter(|r| matches!(r.rebase_status, RebaseStatus::Rebased))
        .count();
    let rebase_conflicts = results
        .iter()
        .filter(|r| matches!(r.rebase_status, RebaseStatus::RebasedWithConflicts))
        .count();
    let rebase_undone = results
        .iter()
        .filter(|r| matches!(r.rebase_status, RebaseStatus::ConflictsUndone))
        .count();
    let rebase_errors = results
        .iter()
        .filter(|r| matches!(r.rebase_status, RebaseStatus::Failed(_)))
        .count();

    let mut summary_parts: Vec<String> = Vec::new();
    if fetch_errors > 0 {
        summary_parts.push(format!("{fetch_errors} fetch error"));
    }
    if fetch_timeouts > 0 {
        summary_parts.push(format!("{fetch_timeouts} timed out"));
    }
    if fetch_changed > 0 {
        summary_parts.push(format!("{fetch_changed} fetch changed"));
    }
    if fetch_unchanged > 0 {
        summary_parts.push(format!("{fetch_unchanged} unchanged"));
    }
    if fetch_no_remote > 0 {
        summary_parts.push(format!("{fetch_no_remote} without remote"));
    }
    if rebase_unchanged > 0 {
        summary_parts.push(format!("{rebase_unchanged} rebase no-op"));
    }
    if rebase_rebased > 0 {
        summary_parts.push(format!("{rebase_rebased} rebased"));
    }
    if rebase_conflicts > 0 {
        summary_parts.push(format!("{rebase_conflicts} rebase conflicts"));
    }
    if rebase_undone > 0 {
        summary_parts.push(format!("{rebase_undone} rebase undone"));
    }
    if rebase_errors > 0 {
        summary_parts.push(format!("{rebase_errors} rebase error"));
    }

    let suffix = if summary_parts.is_empty() {
        String::new()
    } else {
        format!(": {}", summary_parts.join(", "))
    };
    writeln!(
        out,
        "\n{total} repo{}{suffix}",
        if total == 1 { "" } else { "s" }
    )?;

    Ok(())
}

/// Print how the bookmarks of each repo moved and, if `verbose`, the jj output.
/// Fetch errors are left out because the results table already shows them in full.
///
/// # Errors
/// Returns an error if writing to `out` fails.
pub fn display_details(
    results: &[FetchResult],
    verbose: bool,
    out: &mut impl Write,
) -> std::io::Result<()> {
    for result in results {
        let changes = &result.bookmark_changes;
        let shown = if verbose {
            changes.len()
        } else {
            changes.len().min(MAX_BOOKMARK_CHANGES)
        };
        let mut lines: Vec<String> = changes
            .iter()
            .take(shown)
            .map(ToString::to_string)
            .collect();
        if shown < changes.len() {
            let hidden = changes.len() - shown;
            lines.push(format!("… and {hidden} more (use --verbose to show all)"));
        }
        if verbose {
            lines.extend(result.raw_output.trim().lines().map(str::to_owned));
            if let RebaseStatus::Failed(e) = &result.rebase_status {
                lines.extend(e.trim().lines().map(str::to_owned));
            }
        }

        if lines.is_empty() {
            continue;
        }
        writeln!(out, "\n{}:", result.label)?;
        for line in lines {
            writeln!(out, "  {line}")?;
        }
    }
    Ok(())
}

/// # Errors
/// Returns an error if the config cannot be loaded, a target does not select a
/// repo, or any fetch or rebase fails.
pub fn run(config_path: &Path, opts: &FetchOptions, out: &mut impl Write) -> Result<()> {
    let config = Config::load_or_default(config_path)?;

    if config.repos.is_empty() {
        writeln!(
            out,
            "No repositories registered. Use `jgl add <path>` or `jgl discover <dir>` to add some."
        )?;
        return Ok(());
    }
    if opts.targets.is_empty() && config.repos.iter().all(|r| r.ignore) {
        writeln!(out, "All registered repositories are ignored.")?;
        return Ok(());
    }

    let runner = ProcessRunner {
        idle_timeout: opts.idle_timeout,
    };

    let is_tty = std::io::stdout().is_terminal();
    let use_color = is_tty && std::env::var("NO_COLOR").is_err();
    let (progress_tx, display_handle) = if is_tty {
        let (tx, rx) = mpsc::sync_channel(PARALLEL_LIMIT * 2);
        let handle = thread::spawn(|| progress_display_loop(rx));
        (Some(tx), Some(handle))
    } else {
        (None, None)
    };

    let results = run_with_results(config_path, &runner, opts, progress_tx.as_ref())?;

    drop(progress_tx);
    if let Some(handle) = display_handle {
        handle.join().unwrap_or(());
    }

    let show_rebase = results
        .iter()
        .any(|r| !matches!(r.rebase_status, RebaseStatus::Skipped));
    display_results(&results, show_rebase, use_color, out)?;
    display_details(&results, opts.verbose, out)?;

    check_failures(&results)
}

/// Conflicts are not failures: they are handled the way the options ask for.
fn check_failures(results: &[FetchResult]) -> Result<()> {
    let fetches = results
        .iter()
        .filter(|r| matches!(r.status, FetchStatus::Failed(_) | FetchStatus::TimedOut))
        .count();
    let rebases = results
        .iter()
        .filter(|r| matches!(r.rebase_status, RebaseStatus::Failed(_)))
        .count();

    let mut failures = Vec::new();
    if fetches > 0 {
        failures.push(format!("{fetches} fetch(es) failed"));
    }
    if rebases > 0 {
        failures.push(format!(
            "{rebases} rebase(s) failed (use --verbose for details)"
        ));
    }
    anyhow::ensure!(failures.is_empty(), failures.join(", "));
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    #[derive(Debug, Clone, PartialEq)]
    enum Call {
        Fetch(PathBuf, Vec<String>),
        Rebase(PathBuf, String),
        Conflicts(PathBuf),
        Undo(PathBuf),
    }

    struct FakeRunner {
        fail_paths: Vec<PathBuf>,
        changed_paths: Vec<PathBuf>,
        timeout_paths: Vec<PathBuf>,
        rebase_fail_paths: Vec<PathBuf>,
        // Queue of responses for successive run_jj_conflicts calls
        conflict_responses: Arc<Mutex<Vec<Vec<String>>>>,
        calls: Arc<Mutex<Vec<Call>>>,
    }

    impl FakeRunner {
        fn new() -> Self {
            Self {
                fail_paths: vec![],
                changed_paths: vec![],
                timeout_paths: vec![],
                rebase_fail_paths: vec![],
                conflict_responses: Arc::new(Mutex::new(vec![])),
                calls: Arc::new(Mutex::new(vec![])),
            }
        }

        fn with_fail(mut self, path: PathBuf) -> Self {
            self.fail_paths.push(path);
            self
        }

        fn with_changed(mut self, path: PathBuf) -> Self {
            self.changed_paths.push(path);
            self
        }

        fn with_timeout(mut self, path: PathBuf) -> Self {
            self.timeout_paths.push(path);
            self
        }

        fn with_rebase_fail(mut self, path: PathBuf) -> Self {
            self.rebase_fail_paths.push(path);
            self
        }

        fn with_conflict_responses(self, responses: Vec<Vec<String>>) -> Self {
            *self.conflict_responses.lock().unwrap() = responses;
            self
        }

        fn was_called(&self, call: &Call) -> bool {
            self.calls.lock().unwrap().contains(call)
        }
    }

    impl CommandRunner for FakeRunner {
        fn has_remotes(&self, _dir: &Path) -> Result<bool> {
            Ok(true)
        }

        fn run_jj_fetch(&self, dir: &Path, remotes: &[String]) -> Result<String> {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Fetch(dir.to_path_buf(), remotes.to_vec()));
            if self.timeout_paths.iter().any(|p| p == dir) {
                return Err(IdleTimeoutError.into());
            }
            if self.fail_paths.iter().any(|p| p == dir) {
                anyhow::bail!("simulated failure");
            }
            Ok(String::new())
        }

        fn run_jj_bookmarks(&self, dir: &Path) -> Result<Bookmarks> {
            let fetched = self
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|call| matches!(call, Call::Fetch(path, _) if path == dir));
            let moved = fetched && self.changed_paths.iter().any(|p| p == dir);
            let target = if moved { "new" } else { "old" };
            Ok(bookmarks(&[("main", "origin", target)]))
        }

        fn run_jj_rebase(&self, dir: &Path, onto: &str) -> Result<bool> {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Rebase(dir.to_path_buf(), onto.to_owned()));
            if self.rebase_fail_paths.iter().any(|p| p == dir) {
                anyhow::bail!("simulated rebase failure");
            }
            let changed = self.changed_paths.iter().any(|p| p == dir);
            Ok(changed)
        }

        fn run_jj_conflicts(&self, dir: &Path) -> Result<Vec<String>> {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Conflicts(dir.to_path_buf()));
            let mut responses = self.conflict_responses.lock().unwrap();
            if responses.is_empty() {
                Ok(vec![])
            } else {
                Ok(responses.remove(0))
            }
        }

        fn run_jj_undo(&self, dir: &Path) -> Result<()> {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Undo(dir.to_path_buf()));
            Ok(())
        }
    }

    fn bookmarks(entries: &[(&str, &str, &str)]) -> Bookmarks {
        entries
            .iter()
            .map(|(name, remote, target)| {
                (
                    ((*name).to_owned(), (*remote).to_owned()),
                    (*target).to_owned(),
                )
            })
            .collect()
    }

    fn write_config(path: &Path, repos: &[&str]) {
        let config = Config {
            repos: repos
                .iter()
                .map(|p| Repo {
                    path: (*p).to_owned(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        config.save(path).unwrap();
    }

    fn no_rebase() -> FetchOptions {
        FetchOptions::default()
    }

    #[test]
    fn empty_config_prints_hint() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let mut out = Vec::new();
        run(&config_path, &no_rebase(), &mut out).unwrap();
        assert!(String::from_utf8(out)
            .unwrap()
            .contains("No repositories registered"));
    }

    #[test]
    fn ignored_repos_are_not_fetched() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let ignored = "[[repos]]\npath = \"/old\"\nignore = true\n";
        std::fs::write(&config_path, ignored).unwrap();
        let mut out = Vec::new();
        run(&config_path, &no_rebase(), &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "All registered repositories are ignored.\n"
        );

        let text = format!("{ignored}\n[[repos]]\npath = \"/new\"\n");
        std::fs::write(&config_path, text).unwrap();
        let runner = FakeRunner::new();
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].label, "new");
    }

    #[test]
    fn fetch_calls_runner_per_repo() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        let repo_b = tmp.path().join("repo_b");
        std::fs::create_dir_all(&repo_a).unwrap();
        std::fs::create_dir_all(&repo_b).unwrap();

        write_config(
            &config_path,
            &[repo_a.to_str().unwrap(), repo_b.to_str().unwrap()],
        );

        let runner = FakeRunner::new();
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn fetch_all_results_returned_including_failures() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        let repo_b = tmp.path().join("repo_b");
        std::fs::create_dir_all(&repo_a).unwrap();
        std::fs::create_dir_all(&repo_b).unwrap();

        write_config(
            &config_path,
            &[repo_a.to_str().unwrap(), repo_b.to_str().unwrap()],
        );

        let runner = FakeRunner::new().with_fail(repo_a.clone());
        // run_with_results does NOT return Err for individual failures
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();
        assert_eq!(results.len(), 2);
        let a = results.iter().find(|r| r.path == repo_a).unwrap();
        let b = results.iter().find(|r| r.path == repo_b).unwrap();
        assert!(matches!(a.status, FetchStatus::Failed(_)));
        assert!(matches!(b.status, FetchStatus::Unchanged));
    }

    #[test]
    fn fetch_changed_status_when_runner_reports_changes() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new().with_changed(repo_a);
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();
        assert_eq!(results.len(), 1);
        assert!(matches!(results[0].status, FetchStatus::Changed));
    }

    #[test]
    fn run_returns_err_when_any_fetch_fails() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();

        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new().with_fail(repo_a);
        // run() wraps run_with_results and bails on failures
        // We can't use run() with a fake runner via the public API, so test via run_with_results
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();
        let failures = results
            .iter()
            .filter(|r| matches!(r.status, FetchStatus::Failed(_)))
            .count();
        assert_eq!(failures, 1);
    }

    // --- rebase tests ---

    #[test]
    fn rebase_after_successful_fetch() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        // No changes → rebase is a no-op
        let runner = FakeRunner::new();
        let opts = FetchOptions {
            rebase: Some(true),
            ..Default::default()
        };
        let results = run_with_results(&config_path, &runner, &opts, None).unwrap();
        assert_eq!(results.len(), 1);
        assert!(
            matches!(results[0].rebase_status, RebaseStatus::Unchanged),
            "expected Unchanged, got {:?}",
            results[0].rebase_status
        );
    }

    #[test]
    fn rebase_after_fetch_with_changes() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        // Fetch changed → rebase should report Rebased
        let runner = FakeRunner::new().with_changed(repo_a);
        let opts = FetchOptions {
            rebase: Some(true),
            ..Default::default()
        };
        let results = run_with_results(&config_path, &runner, &opts, None).unwrap();
        assert_eq!(results.len(), 1);
        assert!(
            matches!(results[0].rebase_status, RebaseStatus::Rebased),
            "expected Rebased, got {:?}",
            results[0].rebase_status
        );
    }

    #[test]
    fn rebase_with_new_conflicts_triggers_undo() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new()
            .with_changed(repo_a.clone())
            .with_conflict_responses(vec![
                vec![],                       // before: no conflicts
                vec!["change123".to_owned()], // after: new conflict
            ]);
        let opts = FetchOptions {
            rebase: Some(true),
            ..Default::default()
        };
        let results = run_with_results(&config_path, &runner, &opts, None).unwrap();
        assert!(
            matches!(results[0].rebase_status, RebaseStatus::ConflictsUndone),
            "expected ConflictsUndone, got {:?}",
            results[0].rebase_status
        );
        assert!(
            runner.was_called(&Call::Undo(repo_a)),
            "expected undo to be called"
        );
    }

    #[test]
    fn with_conflicts_keeps_conflicted_rebase() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new()
            .with_changed(repo_a.clone())
            .with_conflict_responses(vec![vec![], vec!["change123".to_owned()]]);
        let opts = FetchOptions {
            rebase: Some(true),
            with_conflicts: true,
            ..Default::default()
        };
        let results = run_with_results(&config_path, &runner, &opts, None).unwrap();
        assert!(
            matches!(results[0].rebase_status, RebaseStatus::RebasedWithConflicts),
            "expected RebasedWithConflicts, got {:?}",
            results[0].rebase_status
        );
        assert!(
            !runner.was_called(&Call::Undo(repo_a)),
            "expected undo NOT to be called"
        );
    }

    #[test]
    fn pre_existing_conflicts_not_treated_as_new() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new()
            .with_changed(repo_a.clone())
            .with_conflict_responses(vec![
                vec!["preexisting".to_owned()],
                vec!["preexisting".to_owned()],
            ]);
        let opts = FetchOptions {
            rebase: Some(true),
            ..Default::default()
        };
        let results = run_with_results(&config_path, &runner, &opts, None).unwrap();
        assert!(
            matches!(results[0].rebase_status, RebaseStatus::Rebased),
            "expected Rebased, got {:?}",
            results[0].rebase_status
        );
        assert!(
            !runner.was_called(&Call::Undo(repo_a)),
            "expected undo NOT to be called"
        );
    }

    #[test]
    fn rebase_runs_despite_fetch_failure() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new().with_fail(repo_a.clone());
        let opts = FetchOptions {
            rebase: Some(true),
            ..Default::default()
        };
        let results = run_with_results(&config_path, &runner, &opts, None).unwrap();
        assert!(
            matches!(
                results[0].rebase_status,
                RebaseStatus::Rebased | RebaseStatus::Unchanged
            ),
            "expected rebase to run despite fetch failure, got {:?}",
            results[0].rebase_status
        );
        assert!(
            runner.was_called(&Call::Rebase(repo_a, DEFAULT_REBASE_ONTO.to_owned())),
            "expected rebase to be called even after fetch failure"
        );
    }

    #[test]
    fn rebase_failure_captured() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new().with_rebase_fail(repo_a);
        let opts = FetchOptions {
            rebase: Some(true),
            ..Default::default()
        };
        let results = run_with_results(&config_path, &runner, &opts, None).unwrap();
        assert!(
            matches!(results[0].rebase_status, RebaseStatus::Failed(_)),
            "expected Failed, got {:?}",
            results[0].rebase_status
        );
    }

    #[test]
    fn no_rebase_when_flag_not_set() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new();
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();
        assert!(
            matches!(results[0].rebase_status, RebaseStatus::Skipped),
            "expected Skipped, got {:?}",
            results[0].rebase_status
        );
        assert!(
            !runner.was_called(&Call::Rebase(repo_a, DEFAULT_REBASE_ONTO.to_owned())),
            "expected rebase NOT to be called"
        );
    }

    #[test]
    fn rebase_setting_precedence() {
        let resolve = |cli, repo, global| {
            let repo = Repo {
                rebase: repo,
                ..Default::default()
            };
            let opts = FetchOptions {
                rebase: cli,
                ..Default::default()
            };
            let global = FetchConfig {
                rebase: global,
                ..Default::default()
            };
            Job::new(&repo, PathBuf::new(), String::new(), &opts, &global).rebase
        };
        assert!(!resolve(None, None, None));
        assert!(resolve(None, None, Some(true)));
        assert!(!resolve(None, Some(false), Some(true)));
        assert!(resolve(None, Some(true), Some(false)));
        assert!(resolve(Some(true), Some(false), Some(false)));
        assert!(!resolve(Some(false), Some(true), Some(true)));
    }

    #[test]
    fn rebase_onto_precedence() {
        let rebased_onto = |cli: Option<&str>, repo: Option<&str>, global: Option<&str>| {
            let tmp = TempDir::new().unwrap();
            let config_path = tmp.path().join("config.toml");
            let config = Config {
                repos: vec![Repo {
                    path: "/repo".into(),
                    rebase_onto: repo.map(Into::into),
                    ..Default::default()
                }],
                fetch: FetchConfig {
                    rebase: Some(true),
                    rebase_onto: global.map(Into::into),
                    ..Default::default()
                },
            };
            config.save(&config_path).unwrap();
            let opts = FetchOptions {
                rebase_onto: cli.map(Into::into),
                ..Default::default()
            };
            let runner = FakeRunner::new();
            run_with_results(&config_path, &runner, &opts, None).unwrap();
            let calls = runner.calls.lock().unwrap().clone();
            calls
                .into_iter()
                .find_map(|call| match call {
                    Call::Rebase(_, onto) => Some(onto),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(rebased_onto(None, None, None), "trunk()");
        assert_eq!(rebased_onto(None, None, Some("global")), "global");
        assert_eq!(rebased_onto(None, Some("repo"), Some("global")), "repo");
        assert_eq!(
            rebased_onto(Some("cli"), Some("repo"), Some("global")),
            "cli"
        );
    }

    #[test]
    fn remotes_precedence() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        std::fs::write(
            &config_path,
            r#"
[[repos]]
path = "/global"
[[repos]]
path = "/own"
remotes = ["upstream"]
[[repos]]
path = "/jj-default"
remotes = []
[fetch]
remotes = ["*"]
"#,
        )
        .unwrap();
        let runner = FakeRunner::new();
        run_with_results(&config_path, &runner, &FetchOptions::default(), None).unwrap();
        for (path, remotes) in [
            ("/global", vec!["*".to_owned()]),
            ("/own", vec!["upstream".to_owned()]),
            ("/jj-default", vec![]),
        ] {
            assert!(
                runner.was_called(&Call::Fetch(path.into(), remotes)),
                "unexpected remotes for {path}"
            );
        }

        let runner = FakeRunner::new();
        let opts = FetchOptions {
            remotes: Some(vec!["cli".to_owned()]),
            ..Default::default()
        };
        run_with_results(&config_path, &runner, &opts, None).unwrap();
        for path in ["/global", "/own", "/jj-default"] {
            assert!(runner.was_called(&Call::Fetch(path.into(), vec!["cli".to_owned()])));
        }
    }

    // --- idle timeout tests ---

    #[test]
    fn timeout_captured_as_timed_out_status() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new().with_timeout(repo_a);
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();
        assert_eq!(results.len(), 1);
        assert!(
            matches!(results[0].status, FetchStatus::TimedOut),
            "expected TimedOut, got {:?}",
            results[0].status
        );
    }

    #[test]
    fn rebase_runs_despite_timeout() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        std::fs::create_dir_all(&repo_a).unwrap();
        write_config(&config_path, &[repo_a.to_str().unwrap()]);

        let runner = FakeRunner::new().with_timeout(repo_a.clone());
        let opts = FetchOptions {
            rebase: Some(true),
            ..Default::default()
        };
        let results = run_with_results(&config_path, &runner, &opts, None).unwrap();
        assert!(
            matches!(
                results[0].rebase_status,
                RebaseStatus::Rebased | RebaseStatus::Unchanged
            ),
            "expected rebase to run despite timeout, got {:?}",
            results[0].rebase_status
        );
        assert!(
            runner.was_called(&Call::Rebase(repo_a, DEFAULT_REBASE_ONTO.to_owned())),
            "expected rebase to be called even after timeout"
        );
    }

    #[test]
    fn display_results_shows_timed_out() {
        let results = vec![FetchResult {
            path: PathBuf::from("/repo"),
            label: "repo".to_owned(),
            status: FetchStatus::TimedOut,
            raw_output: String::new(),
            bookmark_changes: vec![],
            rebase_status: RebaseStatus::Skipped,
        }];
        let mut out = Vec::new();
        display_results(&results, false, false, &mut out).unwrap();
        let out_str = String::from_utf8(out).unwrap();
        assert!(
            out_str.contains("timed out"),
            "expected 'timed out' in output, got: {out_str}"
        );
        assert!(
            out_str.contains("repo"),
            "expected label in output, got: {out_str}"
        );
    }

    #[test]
    fn timeout_mixed_with_success() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let repo_a = tmp.path().join("repo_a");
        let repo_b = tmp.path().join("repo_b");
        std::fs::create_dir_all(&repo_a).unwrap();
        std::fs::create_dir_all(&repo_b).unwrap();
        write_config(
            &config_path,
            &[repo_a.to_str().unwrap(), repo_b.to_str().unwrap()],
        );

        let runner = FakeRunner::new()
            .with_timeout(repo_a.clone())
            .with_changed(repo_b.clone());
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();
        let a = results.iter().find(|r| r.path == repo_a).unwrap();
        let b = results.iter().find(|r| r.path == repo_b).unwrap();
        assert!(matches!(a.status, FetchStatus::TimedOut));
        assert!(matches!(b.status, FetchStatus::Changed));
    }

    // --- spawn_with_idle_timeout integration tests ---

    #[test]
    fn idle_timeout_kills_stalled_process() {
        let mut cmd = std::process::Command::new("sleep");
        cmd.arg("60");
        let start = Instant::now();
        let result = spawn_with_idle_timeout(&mut cmd, Duration::from_secs(1));
        let elapsed = start.elapsed();
        assert!(result.is_err(), "expected error from timed-out process");
        assert!(
            result
                .unwrap_err()
                .downcast_ref::<IdleTimeoutError>()
                .is_some(),
            "expected IdleTimeoutError"
        );
        // Should complete in roughly 1-2 seconds, not 60
        assert!(
            elapsed < Duration::from_secs(5),
            "took too long: {elapsed:?}"
        );
    }

    #[test]
    fn idle_timeout_allows_active_process() {
        // Process outputs every 0.3s for ~0.9s total; idle timeout is 2s
        let mut cmd = std::process::Command::new("bash");
        cmd.args(["-c", "for i in 1 2 3; do echo progress; sleep 0.3; done"]);
        let result = spawn_with_idle_timeout(&mut cmd, Duration::from_secs(2));
        assert!(
            result.is_ok(),
            "active process should not time out: {result:?}"
        );
        let output = result.unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("progress"),
            "expected progress output, got: {stdout}"
        );
    }

    #[test]
    fn idle_timeout_resets_on_output() {
        // Process is silent for 0.5s, then outputs, then silent for 0.5s, then outputs.
        // Total ~2s, but idle timeout is 1s. Since output arrives before each 1s window,
        // the process should complete.
        let mut cmd = std::process::Command::new("bash");
        cmd.args([
            "-c",
            "sleep 0.5; echo a; sleep 0.5; echo b; sleep 0.5; echo c",
        ]);
        let result = spawn_with_idle_timeout(&mut cmd, Duration::from_secs(1));
        assert!(
            result.is_ok(),
            "process with periodic output should not time out: {result:?}"
        );
    }

    // --- scheduling tests ---

    /// Blocks the fetch of `slow` until all other repos are fetched.
    struct SlowRepoRunner {
        slow: PathBuf,
        others: usize,
        fetched: Mutex<usize>,
        wake: std::sync::Condvar,
    }

    impl CommandRunner for SlowRepoRunner {
        fn has_remotes(&self, _dir: &Path) -> Result<bool> {
            Ok(true)
        }

        fn run_jj_fetch(&self, dir: &Path, _: &[String]) -> Result<String> {
            let mut fetched = self.fetched.lock().unwrap();
            if dir == self.slow {
                let (_guard, wait) = self
                    .wake
                    .wait_timeout_while(fetched, Duration::from_secs(5), |n| *n < self.others)
                    .unwrap();
                anyhow::ensure!(!wait.timed_out(), "other repos waited for the slow repo");
            } else {
                *fetched += 1;
                drop(fetched);
                self.wake.notify_all();
            }
            Ok(String::new())
        }
        fn run_jj_bookmarks(&self, _: &Path) -> Result<Bookmarks> {
            Ok(Bookmarks::new())
        }
        fn run_jj_rebase(&self, _: &Path, _: &str) -> Result<bool> {
            Ok(false)
        }
        fn run_jj_conflicts(&self, _: &Path) -> Result<Vec<String>> {
            Ok(vec![])
        }
        fn run_jj_undo(&self, _: &Path) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn slow_repo_does_not_block_others_and_order_is_kept() {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        let paths: Vec<String> = (0..PARALLEL_LIMIT * 3).map(|i| format!("/r/{i}")).collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        write_config(&config_path, &refs);

        let runner = SlowRepoRunner {
            slow: PathBuf::from(&paths[0]),
            others: paths.len() - 1,
            fetched: Mutex::new(0),
            wake: std::sync::Condvar::new(),
        };
        let results = run_with_results(&config_path, &runner, &no_rebase(), None).unwrap();

        assert!(
            matches!(results[0].status, FetchStatus::Unchanged),
            "got {:?}",
            results[0].status
        );
        let order: Vec<_> = results.iter().map(|r| r.path.to_str().unwrap()).collect();
        assert_eq!(order, refs);
    }

    // --- verbose tests ---

    #[test]
    fn details_show_fetch_output_and_rebase_error() {
        let result = |label: &str, raw_output: &str, rebase_status| FetchResult {
            path: PathBuf::from(label),
            label: label.to_owned(),
            status: FetchStatus::Unchanged,
            raw_output: raw_output.to_owned(),
            bookmark_changes: vec![],
            rebase_status,
        };
        let results = vec![
            result(
                "loud",
                "bookmark: main\n",
                RebaseStatus::Failed("immutable".into()),
            ),
            result("quiet", "", RebaseStatus::Skipped),
        ];
        let mut out = Vec::new();
        display_details(&results, true, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\nloud:\n  bookmark: main\n  immutable\n"
        );

        let mut out = Vec::new();
        display_details(&results, false, &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "");
    }

    // --- bookmark change tests ---

    #[test]
    fn bookmark_changes_are_described() {
        let before = bookmarks(&[
            ("gone", "origin", "1111111111"),
            ("main", "", "1111111111"),
            ("main", "origin", "1111111111"),
            ("mine", "", "1111111111"),
            ("same", "origin", "1111111111"),
        ]);
        let after = bookmarks(&[
            ("main", "", "2222222222"),
            ("main", "origin", "2222222222"),
            ("mine", "", "3333333333,4444444444"),
            ("same", "origin", "1111111111"),
            ("topic", "origin", "2222222222"),
        ]);
        let lines: Vec<String> = bookmark_changes(&before, &after)
            .iter()
            .map(ToString::to_string)
            .collect();
        // Local "main" is missing because it only follows main@origin
        assert_eq!(
            lines,
            [
                "gone@origin: deleted (was 11111111)",
                "main@origin: 11111111 → 22222222",
                "mine: 11111111 → 33333333,44444444",
                "topic@origin: new at 22222222",
            ]
        );
    }

    #[test]
    fn long_list_of_bookmark_changes_is_cut_unless_verbose() {
        let names: Vec<String> = (0..MAX_BOOKMARK_CHANGES + 2)
            .map(|i| format!("b{i}"))
            .collect();
        let entries: Vec<_> = names.iter().map(|n| (n.as_str(), "origin", "1")).collect();
        let results = [FetchResult {
            path: PathBuf::from("/repo"),
            label: "repo".to_owned(),
            status: FetchStatus::Changed,
            raw_output: String::new(),
            bookmark_changes: bookmark_changes(&Bookmarks::new(), &bookmarks(&entries)),
            rebase_status: RebaseStatus::Skipped,
        }];
        let render = |verbose| {
            let mut out = Vec::new();
            display_details(&results, verbose, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert!(render(false).contains("… and 2 more"));
        assert_eq!(render(false).matches("new at").count(), 10);
        assert_eq!(render(true).matches("new at").count(), 12);
    }

    // --- exit status tests ---

    #[test]
    fn failed_fetches_and_rebases_are_errors_but_conflicts_are_not() {
        let check = |status, rebase_status| {
            check_failures(&[FetchResult {
                path: PathBuf::from("/repo"),
                label: "repo".to_owned(),
                status,
                raw_output: String::new(),
                bookmark_changes: vec![],
                rebase_status,
            }])
            .map_err(|e| e.to_string())
        };
        let rebase_failed = || RebaseStatus::Failed("immutable".into());

        for ok in [
            RebaseStatus::Skipped,
            RebaseStatus::Unchanged,
            RebaseStatus::Rebased,
            RebaseStatus::RebasedWithConflicts,
            RebaseStatus::ConflictsUndone,
        ] {
            assert_eq!(check(FetchStatus::Changed, ok), Ok(()));
        }
        assert_eq!(
            check(FetchStatus::Unchanged, rebase_failed()).unwrap_err(),
            "1 rebase(s) failed (use --verbose for details)"
        );
        assert_eq!(
            check(FetchStatus::TimedOut, rebase_failed()).unwrap_err(),
            "1 fetch(es) failed, 1 rebase(s) failed (use --verbose for details)"
        );
    }
}
