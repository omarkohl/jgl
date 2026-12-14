#![allow(clippy::unwrap_used)]

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

fn jgl() -> Command {
    Command::cargo_bin("jgl").unwrap()
}

#[test]
fn version_flag() {
    jgl()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::is_match(r"jgl \d+\.\d+\.\d+").unwrap());
}

#[test]
fn help_flag() {
    jgl()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("jj"));
}

#[test]
fn add_nonexistent_path_fails() {
    jgl()
        .args(["add", "/nonexistent/jgl-test-path-xyz"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("does not exist"));
}

#[test]
fn add_path_without_jj_fails() {
    let tmp = TempDir::new().unwrap();
    jgl()
        .args(["add", tmp.path().to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not a jj repository"));
}

#[test]
fn add_valid_repo_updates_config() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join(".jj")).unwrap();

    let config_path = tmp.path().join("config.toml");
    jgl::commands::add::run(
        &config_path,
        repo.to_str().unwrap(),
        &[],
        &mut std::io::sink(),
    )
    .unwrap();

    let config = jgl::config::Config::load(&config_path).unwrap();
    assert_eq!(config.repos.len(), 1);
}

#[test]
fn fetch_with_no_config_succeeds() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");
    jgl::commands::fetch::run(
        &config_path,
        &jgl::commands::fetch::FetchOptions::default(),
        &mut std::io::sink(),
    )
    .unwrap();
}

/// Run the real binary with an isolated config, from inside `dir`.
#[cfg(unix)]
fn jgl_in(dir: &std::path::Path, config_home: &std::path::Path) -> Command {
    let mut cmd = jgl();
    cmd.current_dir(dir).env("XDG_CONFIG_HOME", config_home);
    cmd
}

#[cfg(unix)]
#[test]
fn add_relative_path_is_stored_absolute() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let config_home = root.join("config");
    for name in ["a", "b"] {
        std::fs::create_dir_all(root.join(name).join(".jj")).unwrap();
    }

    for path in [".", "../b"] {
        jgl_in(&root.join("a"), &config_home)
            .args(["add", path])
            .assert()
            .success();
    }

    let config = jgl::config::Config::load(&config_home.join("jgl/config.toml")).unwrap();
    let paths: Vec<_> = config.repos.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            root.join("a").to_str().unwrap(),
            root.join("b").to_str().unwrap()
        ]
    );
}

#[cfg(unix)]
#[test]
fn fetch_accepts_opposing_flags() {
    let tmp = TempDir::new().unwrap();
    for flags in [
        ["--rebase", "--no-rebase"],
        ["--with-conflicts", "--without-conflicts"],
        ["--without-conflicts", "--with-conflicts"],
    ] {
        jgl_in(tmp.path(), tmp.path())
            .arg("fetch")
            .args(flags)
            .assert()
            .success();
    }
}

#[cfg(unix)]
#[test]
fn list_prints_one_path_per_line() {
    let tmp = TempDir::new().unwrap();
    let list = || {
        jgl_in(tmp.path(), tmp.path())
            .arg("list")
            .assert()
            .success()
    };
    list().stdout("");

    std::fs::create_dir_all(tmp.path().join("jgl")).unwrap();
    std::fs::write(
        tmp.path().join("jgl/config.toml"),
        "[[repos]]\npath = \"~/foo\"\n[[repos]]\npath = \"/bar\"\n",
    )
    .unwrap();
    list().stdout("~/foo\n/bar\n");
}

#[cfg(unix)]
#[test]
fn remove_relative_path_updates_config() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join(".jj")).unwrap();
    for cmd in ["add", "remove"] {
        jgl_in(&repo, tmp.path())
            .args([cmd, "."])
            .assert()
            .success();
    }
    jgl_in(&repo, tmp.path())
        .arg("list")
        .assert()
        .success()
        .stdout("");
    assert!(repo.join(".jj").exists());
}

#[cfg(unix)]
#[test]
fn completions_offer_registered_repos() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join("jgl")).unwrap();
    std::fs::write(
        tmp.path().join("jgl/config.toml"),
        "[[repos]]\npath = \"/a/foo\"\n[[repos]]\npath = \"/b/foo\"\n[[repos]]\npath = \"/b/bar\"\n",
    )
    .unwrap();
    for command in ["fetch", "remove"] {
        for (current, expected) in [("", "a/foo\nb/foo\nbar"), ("b", "b/foo\nbar")] {
            jgl_in(tmp.path(), tmp.path())
                .env("COMPLETE", "fish")
                .args(["--", "jgl", command, current])
                .assert()
                .success()
                .stdout(predicate::str::starts_with(expected));
        }
    }
}

#[test]
fn completion_scripts_for_all_shells() {
    for shell in ["bash", "elvish", "fish", "powershell", "zsh"] {
        jgl()
            .args(["completions", shell])
            .assert()
            .success()
            .stdout(predicate::str::contains("COMPLETE"));
    }
}

#[cfg(unix)]
#[test]
fn fetch_unknown_repo_fails() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join("jgl")).unwrap();
    std::fs::write(
        tmp.path().join("jgl/config.toml"),
        "[[repos]]\npath = \"/a/foo\"\n",
    )
    .unwrap();
    jgl_in(tmp.path(), tmp.path())
        .args(["fetch", "nope"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "no registered repository or group matches: nope",
        ));
}

#[cfg(unix)]
#[test]
fn groups_can_be_listed_and_completed() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join("jgl")).unwrap();
    std::fs::write(
        tmp.path().join("jgl/config.toml"),
        "[[repos]]\npath = \"/a/foo\"\ngroups = [\"work\"]\n[[repos]]\npath = \"/a/bar\"\n",
    )
    .unwrap();
    jgl_in(tmp.path(), tmp.path())
        .args(["list", "work"])
        .assert()
        .success()
        .stdout("/a/foo\n");
    jgl_in(tmp.path(), tmp.path())
        .env("COMPLETE", "fish")
        .args(["--", "jgl", "fetch", "w"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("work"));
}
