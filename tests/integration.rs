#![allow(clippy::unwrap_used, clippy::expect_used)]

mod harness;

use harness::TestRepo;
use tempfile::TempDir;

// --- jgl add ---

#[test]
fn add_real_jj_repo_registers_in_config() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_commit("initial", &[("README.md", "# Hello")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    let config = jgl::config::Config::load(&config_path).unwrap();
    assert_eq!(config.repos.len(), 1);
    assert_eq!(config.repos[0].path, repo.path().to_str().unwrap());
}

#[test]
fn add_repo_with_remote_registers_correctly() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_commit("initial", &[("README.md", "# Hello")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    let config = jgl::config::Config::load(&config_path).unwrap();
    assert_eq!(config.repos.len(), 1);
    // The remote path should exist and be a bare repo
    assert!(repo.remote_path("origin").join("HEAD").exists());
}

// --- jgl fetch ---

#[test]
fn fetch_pulls_commits_pushed_by_clone() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_commit("initial", &[("README.md", "# Hello")])
        .build();

    // Register repo in config
    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    // A second client clones, commits, and pushes
    let clone = repo.clone_as(tmp.path().join("clone"));
    clone.commit("feat: add feature", &[("src/lib.rs", "pub fn foo() {}")]);
    clone.push("origin");

    // Before fetch: repo does not see the new commit
    assert!(!repo
        .log_messages()
        .contains(&"feat: add feature".to_owned()));

    // Run jgl fetch
    jgl::commands::fetch::run(
        &config_path,
        &jgl::commands::fetch::FetchOptions::default(),
        &mut std::io::sink(),
    )
    .unwrap();

    // After fetch: repo sees the new commit
    assert!(repo
        .log_messages()
        .contains(&"feat: add feature".to_owned()));
}

#[test]
fn fetch_multiple_repos_all_updated() {
    let tmp = TempDir::new().unwrap();

    let repo_a = TestRepo::new(tmp.path().join("repo_a"))
        .with_remote("origin")
        .with_commit("repo-a initial", &[("a.txt", "a")])
        .build();

    let repo_b = TestRepo::new(tmp.path().join("repo_b"))
        .with_remote("origin")
        .with_commit("repo-b initial", &[("b.txt", "b")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo_a.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();
    jgl::commands::add::run(
        &config_path,
        repo_b.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    // Push new commits from clones
    let clone_a = repo_a.clone_as(tmp.path().join("clone_a"));
    clone_a.commit("feat: from clone a", &[("new_a.txt", "x")]);
    clone_a.push("origin");

    let clone_b = repo_b.clone_as(tmp.path().join("clone_b"));
    clone_b.commit("feat: from clone b", &[("new_b.txt", "y")]);
    clone_b.push("origin");

    jgl::commands::fetch::run(
        &config_path,
        &jgl::commands::fetch::FetchOptions::default(),
        &mut std::io::sink(),
    )
    .unwrap();

    assert!(repo_a
        .log_messages()
        .contains(&"feat: from clone a".to_owned()));
    assert!(repo_b
        .log_messages()
        .contains(&"feat: from clone b".to_owned()));
}

#[test]
fn fetch_fails_when_repo_is_deleted() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_commit("initial", &[("README.md", "# Hello")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    std::fs::remove_dir_all(repo.path()).unwrap();

    let err = jgl::commands::fetch::run(
        &config_path,
        &jgl::commands::fetch::FetchOptions::default(),
        &mut std::io::sink(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("failed"));
}

#[test]
fn fetch_fails_when_remote_is_deleted() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_commit("initial", &[("README.md", "# Hello")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    // Remove the bare remote so fetch has nowhere to pull from
    std::fs::remove_dir_all(repo.remote_path("origin")).unwrap();

    let err = jgl::commands::fetch::run(
        &config_path,
        &jgl::commands::fetch::FetchOptions::default(),
        &mut std::io::sink(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("failed"));
}

// --- new behaviour tests ---

#[test]
fn fetch_continues_after_partial_failure() {
    let tmp = TempDir::new().unwrap();

    let repo_a = TestRepo::new(tmp.path().join("repo_a"))
        .with_remote("origin")
        .with_commit("initial a", &[("a.txt", "a")])
        .build();

    let repo_b = TestRepo::new(tmp.path().join("repo_b"))
        .with_remote("origin")
        .with_commit("initial b", &[("b.txt", "b")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo_a.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();
    jgl::commands::add::run(
        &config_path,
        repo_b.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    // Push a new commit to repo_b's remote
    let clone_b = repo_b.clone_as(tmp.path().join("clone_b"));
    clone_b.commit("feat: new in b", &[("new.txt", "x")]);
    clone_b.push("origin");

    // Delete repo_a so its fetch fails
    std::fs::remove_dir_all(repo_a.path()).unwrap();

    // run() should report failure (repo_a errored)
    let err = jgl::commands::fetch::run(
        &config_path,
        &jgl::commands::fetch::FetchOptions::default(),
        &mut std::io::sink(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("failed"));

    // repo_b must still have been fetched despite repo_a failing
    assert!(
        repo_b.log_messages().contains(&"feat: new in b".to_owned()),
        "repo_b should have been fetched even though repo_a failed"
    );
}

#[test]
fn fetch_result_shows_changed_and_unchanged() {
    let tmp = TempDir::new().unwrap();

    let repo_a = TestRepo::new(tmp.path().join("repo_a"))
        .with_remote("origin")
        .with_commit("initial a", &[("a.txt", "a")])
        .build();

    let repo_b = TestRepo::new(tmp.path().join("repo_b"))
        .with_remote("origin")
        .with_commit("initial b", &[("b.txt", "b")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo_a.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();
    jgl::commands::add::run(
        &config_path,
        repo_b.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    // Push a new commit only to repo_a's remote
    let clone_a = repo_a.clone_as(tmp.path().join("clone_a"));
    clone_a.commit("feat: new in a", &[("new.txt", "x")]);
    clone_a.push("origin");

    let results = jgl::commands::fetch::run_with_results(
        &config_path,
        &jgl::commands::fetch::ProcessRunner {
            idle_timeout: std::time::Duration::from_secs(
                jgl::commands::fetch::DEFAULT_IDLE_TIMEOUT_SECS,
            ),
        },
        &jgl::commands::fetch::FetchOptions::default(),
        None,
    )
    .unwrap();

    let result_a = results.iter().find(|r| r.path == *repo_a.path()).unwrap();
    let result_b = results.iter().find(|r| r.path == *repo_b.path()).unwrap();

    assert!(
        matches!(result_a.status, jgl::commands::fetch::FetchStatus::Changed),
        "repo_a should be Changed"
    );
    assert!(
        matches!(
            result_b.status,
            jgl::commands::fetch::FetchStatus::Unchanged
        ),
        "repo_b should be Unchanged"
    );
}

#[test]
fn fetch_labels_repos_by_dirname() {
    let tmp = TempDir::new().unwrap();

    let repo_a = TestRepo::new(tmp.path().join("my_project"))
        .with_remote("origin")
        .with_commit("initial", &[("a.txt", "a")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo_a.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    let results = jgl::commands::fetch::run_with_results(
        &config_path,
        &jgl::commands::fetch::ProcessRunner {
            idle_timeout: std::time::Duration::from_secs(
                jgl::commands::fetch::DEFAULT_IDLE_TIMEOUT_SECS,
            ),
        },
        &jgl::commands::fetch::FetchOptions::default(),
        None,
    )
    .unwrap();

    assert_eq!(results[0].label, "my_project");
}

#[test]
fn fetch_rebase_fails_when_working_change_on_immutable_not_in_main() {
    // Scenario:
    //   - origin/main is advanced by a clone (so fetch sees changes)
    //   - local repo has a "feature" commit pushed to origin/feature
    //     (making it immutable via untracked_remote_bookmarks())
    //   - @ (working change) sits on top of that immutable feature commit
    //   - jgl fetch --rebase calls `jj rebase -o trunk()` which must
    //     traverse the immutable feature commit → jj refuses → Failed
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_commit("initial", &[("README.md", "# Hello")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    // Advance origin/main via a clone so trunk() will move after fetch
    let clone = repo.clone_as(tmp.path().join("clone"));
    clone.commit("feat: remote progress", &[("remote.txt", "x")]);
    clone.push("origin");

    // In the local repo: create a commit, push it as "feature" bookmark, then
    // untrack it so feature@origin becomes an untracked remote bookmark and the
    // commit falls into immutable_heads() via untracked_remote_bookmarks().
    std::fs::write(repo.path().join("feature.txt"), "feature work").unwrap();
    repo.run_jj(&["commit", "-m", "feat: local feature"]);
    repo.run_jj(&["bookmark", "create", "feature", "-r", "@-"]);
    repo.run_jj(&["git", "push", "--remote", "origin", "-b", "feature"]);
    repo.run_jj(&["bookmark", "untrack", "feature", "--remote=origin"]);

    // Add a working change on top of the now-immutable feature commit
    std::fs::write(repo.path().join("wip.txt"), "wip").unwrap();

    // fetch --rebase: fetch succeeds (origin/main advanced), then
    // `jj rebase -b @ -o trunk()` fails because @- is immutable and not in main
    let results = jgl::commands::fetch::run_with_results(
        &config_path,
        &jgl::commands::fetch::ProcessRunner {
            idle_timeout: std::time::Duration::from_secs(
                jgl::commands::fetch::DEFAULT_IDLE_TIMEOUT_SECS,
            ),
        },
        &jgl::commands::fetch::FetchOptions {
            rebase: Some(true),
            ..Default::default()
        },
        None,
    )
    .unwrap();

    assert_eq!(results.len(), 1);
    assert!(
        matches!(
            results[0].rebase_status,
            jgl::commands::fetch::RebaseStatus::Failed(_)
        ),
        "expected rebase to fail when @ is on top of immutable commit not in main, got {:?}",
        results[0].rebase_status
    );

    let mut out = Vec::<u8>::new();
    jgl::commands::fetch::display_results(&results, true, false, &mut out).unwrap();
    let stdout = String::from_utf8(out).unwrap();

    assert!(
        stdout.contains("rebase error"),
        "stdout should contain 'rebase error': {stdout:?}"
    );
}

#[test]
fn fetch_disambiguates_same_dirname() {
    let tmp = TempDir::new().unwrap();

    // Two repos with the same directory name but under different parents
    let dir_a = tmp.path().join("team_a").join("myrepo");
    let dir_b = tmp.path().join("team_b").join("myrepo");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();

    let repo_a = TestRepo::new(dir_a)
        .with_remote("origin")
        .with_commit("initial a", &[("a.txt", "a")])
        .build();

    let repo_b = TestRepo::new(dir_b)
        .with_remote("origin")
        .with_commit("initial b", &[("b.txt", "b")])
        .build();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo_a.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();
    jgl::commands::add::run(
        &config_path,
        repo_b.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    let results = jgl::commands::fetch::run_with_results(
        &config_path,
        &jgl::commands::fetch::ProcessRunner {
            idle_timeout: std::time::Duration::from_secs(
                jgl::commands::fetch::DEFAULT_IDLE_TIMEOUT_SECS,
            ),
        },
        &jgl::commands::fetch::FetchOptions::default(),
        None,
    )
    .unwrap();

    let labels: Vec<&str> = results.iter().map(|r| r.label.as_str()).collect();
    assert!(
        labels.contains(&"team_a/myrepo"),
        "expected team_a/myrepo in {labels:?}"
    );
    assert!(
        labels.contains(&"team_b/myrepo"),
        "expected team_b/myrepo in {labels:?}"
    );
}

#[test]
fn fetch_reports_changes_in_non_colocated_repo() {
    let tmp = TempDir::new().unwrap();
    let origin = TestRepo::new(tmp.path().join("origin_repo"))
        .with_remote("origin")
        .with_commit("initial", &[("a.txt", "a")])
        .build();

    let repo = tmp.path().join("plain");
    let output = origin.run_jj(&[
        "git",
        "clone",
        "--no-colocate",
        origin.remote_path("origin").to_str().unwrap(),
        repo.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "clone failed: {output:?}");
    assert!(!repo.join(".git").exists());

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    let clone = origin.clone_as(tmp.path().join("clone"));
    clone.commit("feat: new", &[("new.txt", "x")]);
    clone.push("origin");

    let idle_timeout =
        std::time::Duration::from_secs(jgl::commands::fetch::DEFAULT_IDLE_TIMEOUT_SECS);
    let fetch = || {
        jgl::commands::fetch::run_with_results(
            &config_path,
            &jgl::commands::fetch::ProcessRunner { idle_timeout },
            &jgl::commands::fetch::FetchOptions {
                idle_timeout,
                ..Default::default()
            },
            None,
        )
        .unwrap()
        .remove(0)
        .status
    };

    let first = fetch();
    assert!(
        matches!(first, jgl::commands::fetch::FetchStatus::Changed),
        "got {first:?}"
    );
    let second = fetch();
    assert!(
        matches!(second, jgl::commands::fetch::FetchStatus::Unchanged),
        "got {second:?}"
    );
}

#[test]
fn rebase_of_trunk_ancestor_is_a_no_op() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_commit("initial", &[("a.txt", "a")])
        .build();
    let edit = repo.run_jj(&["edit", "--ignore-immutable", "main@origin"]);
    assert!(edit.status.success(), "edit failed: {edit:?}");

    let runner = jgl::commands::fetch::ProcessRunner {
        idle_timeout: std::time::Duration::ZERO,
    };
    assert!(
        !jgl::commands::fetch::CommandRunner::run_jj_rebase(&runner, repo.path(), "trunk()")
            .unwrap()
    );
}

#[test]
fn fetch_rebases_onto_configured_branch() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_commit("initial", &[("a.txt", "a")])
        .build();
    repo.run_jj(&["new", "main", "-m", "on develop"]);
    repo.run_jj(&["bookmark", "create", "develop", "-r", "@"]);
    repo.run_jj(&["new", "main", "-m", "wip"]);

    let config_path = tmp.path().join("config.toml");
    let config = jgl::config::Config {
        repos: vec![jgl::config::Repo {
            path: repo.path().to_str().unwrap().to_owned(),
            rebase: Some(true),
            rebase_onto: Some("develop".to_owned()),
            ..Default::default()
        }],
        ..Default::default()
    };
    config.save(&config_path).unwrap();
    jgl::commands::fetch::run(
        &config_path,
        &jgl::commands::fetch::FetchOptions::default(),
        &mut std::io::sink(),
    )
    .unwrap();

    let parent = repo.run_jj(&["log", "--no-graph", "-r", "@-", "-T", "description"]);
    assert_eq!(
        String::from_utf8(parent.stdout).unwrap().trim(),
        "on develop"
    );
}

#[test]
fn fetch_uses_all_configured_remotes() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_remote("upstream")
        .with_commit("initial", &[("a.txt", "a")])
        .build();
    // Put a commit on "upstream" that "repo" does not know
    let other = TestRepo::new(tmp.path().join("other"))
        .with_commit("from upstream", &[("b.txt", "b")])
        .build();
    let upstream = repo.remote_path("upstream").to_str().unwrap();
    other.run_jj(&["git", "remote", "add", "upstream", upstream]);
    other.run_jj(&["bookmark", "create", "topic", "-r", "@-"]);
    let push = other.run_jj(&["git", "push", "--remote", "upstream", "-b", "topic"]);
    assert!(push.status.success(), "push failed: {push:?}");

    let config_path = tmp.path().join("config.toml");
    let fetch_with = |remotes: Option<Vec<String>>| {
        let config = jgl::config::Config {
            repos: vec![jgl::config::Repo {
                path: repo.path().to_str().unwrap().to_owned(),
                remotes,
                ..Default::default()
            }],
            ..Default::default()
        };
        config.save(&config_path).unwrap();
        jgl::commands::fetch::run(
            &config_path,
            &jgl::commands::fetch::FetchOptions::default(),
            &mut std::io::sink(),
        )
        .unwrap();
        repo.log_messages().contains(&"from upstream".to_owned())
    };

    assert!(!fetch_with(None), "jj fetches only origin by default");
    assert!(fetch_with(Some(vec![
        "origin".to_owned(),
        "upstream".to_owned()
    ])));
}

#[test]
fn fetch_shows_bookmarks_moved_by_fetch_and_rebase() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("repo"))
        .with_remote("origin")
        .with_commit("initial", &[("a.txt", "a")])
        .build();
    repo.run_jj(&["bookmark", "track", "main", "--remote=origin"]);
    repo.run_jj(&["new", "main", "-m", "wip"]);
    repo.run_jj(&["bookmark", "create", "wip", "-r", "@"]);
    let clone = repo.clone_as(tmp.path().join("clone"));
    clone.commit("feat: new", &[("new.txt", "x")]);
    clone.push("origin");

    let config_path = tmp.path().join("config.toml");
    let path = repo.path().to_str().unwrap();
    jgl::commands::add::run(&config_path, path, &[], &mut std::io::sink()).unwrap();
    let fetch = || {
        let opts = jgl::commands::fetch::FetchOptions {
            rebase: Some(true),
            ..Default::default()
        };
        let mut out = Vec::new();
        jgl::commands::fetch::run(&config_path, &opts, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };

    let first = fetch();
    let moved: Vec<&str> = first
        .lines()
        .filter(|line| line.contains('→'))
        .filter_map(|line| line.trim().split(':').next())
        .collect();
    assert_eq!(moved, ["main@origin", "wip"], "output: {first}");
    let second = fetch();
    assert!(!second.contains('→'), "output: {second}");
}

#[test]
fn fetch_without_remote_is_not_an_error() {
    let tmp = TempDir::new().unwrap();
    let repo = TestRepo::new(tmp.path().join("local"))
        .with_commit("initial", &[("README.md", "# Hello")])
        .build();
    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.path().to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    let mut out = Vec::new();
    jgl::commands::fetch::run(
        &config_path,
        &jgl::commands::fetch::FetchOptions {
            remotes: Some(vec!["origin".to_owned()]),
            rebase: Some(true),
            // Would fail, but without a fetch there is no rebase
            rebase_onto: Some("missing".to_owned()),
            ..Default::default()
        },
        &mut out,
    )
    .unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("-=no remote"), "{out}");
    assert!(out.contains("1 repo: 1 without remote"), "{out}");
}
