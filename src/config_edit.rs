//! Write config changes into the existing file text, so that comments,
//! formatting and unknown keys of the user stay.

use anyhow::{Context, Result};
use serde::Serialize;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike, Value};

use crate::config::Config;

/// Return `text` changed so that it contains the settings of `after`.
///
/// # Errors
/// Returns an error if `text` is not a valid config.
pub fn update(text: &str, after: &Config) -> Result<String> {
    let before: Config = toml::from_str(text)?;
    let mut doc: DocumentMut = text.parse()?;

    if before.fetch != after.fetch {
        let fetch = doc
            .entry("fetch")
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_like_mut()
            .context("`fetch` is not a table")?;
        patch(fetch, &fields(&before.fetch)?, &fields(&after.fetch)?);
    }
    if before.repos != after.repos {
        update_repos(&mut doc, &before, after)?;
    }

    // The first table may be gone, and with it the reason for an empty first line
    Ok(doc.to_string().trim_start_matches(['\r', '\n']).to_owned())
}

fn update_repos(doc: &mut DocumentMut, before: &Config, after: &Config) -> Result<()> {
    let mut tables = match doc.remove("repos") {
        // `repos = []` cannot be converted
        Some(item) if !before.repos.is_empty() => item
            .into_array_of_tables()
            .map_err(|_| anyhow::anyhow!("`repos` is not an array of tables"))?,
        _ => ArrayOfTables::new(),
    };

    // Entries keep their order, so an entry that does not match was removed
    let mut wanted = after.repos.iter().peekable();
    let mut index = 0;
    for old in &before.repos {
        if let Some(new) = wanted.next_if(|new| new.path == old.path) {
            if let Some(table) = tables.get_mut(index) {
                patch(table, &fields(old)?, &fields(new)?);
            }
            index += 1;
        } else {
            remove_repo(doc, &mut tables, index);
        }
    }

    for new in wanted {
        let mut table = Table::new();
        let below = take_comment_below(doc, &tables);
        if !below.is_empty() {
            table.decor_mut().set_prefix(below + "\n");
        }
        for (key, item) in fields(new)? {
            table.insert(&key, item);
        }
        tables.push(table);
    }
    doc.insert("repos", Item::ArrayOfTables(tables));
    Ok(())
}

/// Take the comment directly below the last repo, such as a disabled setting. TOML
/// assigns it to whatever comes next, but it must stay below that repo.
fn take_comment_below(doc: &mut DocumentMut, tables: &ArrayOfTables) -> String {
    let Some(last) = tables.iter().last() else {
        return String::new();
    };
    let position = last.position();
    let split = |text: &str| {
        let mut end = 0;
        for line in text.split_inclusive('\n') {
            if line.trim().is_empty() {
                break;
            }
            end += line.len();
        }
        (text[..end].to_owned(), text[end..].to_owned())
    };

    let next = doc
        .get_mut("fetch")
        .and_then(Item::as_table_mut)
        .filter(|fetch| fetch.position() > position);
    if let Some(next) = next {
        let (below, rest) = split(&prefix(next));
        if rest.is_empty() {
            // No empty line in between, so the comment describes the next table
            return String::new();
        }
        next.decor_mut().set_prefix(rest);
        return below;
    }
    let (below, rest) = split(doc.trailing().as_str().unwrap_or_default());
    doc.set_trailing(rest);
    below
}

/// Remove a repo and the comment directly above it. Comments that are separated
/// by an empty line, such as a file header, move to the next table.
fn remove_repo(doc: &mut DocumentMut, tables: &mut ArrayOfTables, index: usize) {
    let Some(table) = tables.get(index) else {
        return;
    };
    let prefix = prefix(table);
    let position = table.position();
    let kept = detached(&prefix).to_owned();
    tables.remove(index);
    if kept.trim().is_empty() {
        return;
    }

    let next = if index < tables.len() {
        tables.get_mut(index)
    } else {
        doc.get_mut("fetch")
            .and_then(Item::as_table_mut)
            .filter(|fetch| fetch.position() > position)
    };
    if let Some(next) = next {
        let own = self::prefix(next);
        next.decor_mut()
            .set_prefix(kept + own.trim_start_matches(['\r', '\n']));
    } else {
        let trailing = kept + doc.trailing().as_str().unwrap_or_default();
        doc.set_trailing(trailing);
    }
}

/// Whitespace and comments above the table header.
fn prefix(table: &Table) -> String {
    let prefix = table.decor().prefix().and_then(|p| p.as_str());
    prefix.unwrap_or_default().to_owned()
}

/// The part of `prefix` up to the last empty line.
fn detached(prefix: &str) -> &str {
    let mut end = 0;
    let mut position = 0;
    for line in prefix.split_inclusive('\n') {
        position += line.len();
        if line.trim().is_empty() {
            end = position;
        }
    }
    &prefix[..end]
}

/// Serialize `value` to a list of keys and values.
fn fields(value: &impl Serialize) -> Result<Table> {
    let doc: DocumentMut = toml::to_string(value)
        .context("failed to serialize config")?
        .parse()?;
    Ok(doc.as_table().clone())
}

/// Apply the difference between `before` and `after` to `table`.
fn patch(table: &mut dyn TableLike, before: &Table, after: &Table) {
    for (key, _) in before {
        if !after.contains_key(key) {
            table.remove(key);
        }
    }
    for (key, new) in after {
        let old = before.get(key).map(ToString::to_string);
        if old == Some(new.to_string()) {
            continue;
        }
        match (table.get_mut(key), new.as_value()) {
            (Some(Item::Value(current)), Some(new)) => replace_value(current, new),
            _ => {
                table.insert(key, new.clone());
            }
        }
    }
}

/// Replace `current` but keep the comment behind it and, in lists, the comments
/// of the elements that stay.
fn replace_value(current: &mut Value, new: &Value) {
    if let (Some(list), Some(new)) = (current.as_array_mut(), new.as_array()) {
        if list.to_string().contains('#') {
            let contains = |values: &toml_edit::Array, value: &Value| {
                values.iter().any(|v| v.as_str() == value.as_str())
            };
            list.retain(|value| contains(new, value));
            for value in new {
                if !contains(list, value) {
                    list.push(value.as_str().unwrap_or_default());
                }
            }
            return;
        }
    }
    let decor = current.decor().clone();
    *current = new.clone();
    *current.decor_mut() = decor;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::config::Repo;

    const TEXT: &str = r#"# My config

# the first
[[repos]]
path = "/a" # why a
groups = ["work"] # why work
unknown = 1

# the second
[[repos]]
path   =   "/b"
# rebase = true

# how to fetch
[fetch]
rebase = true # always
"#;

    fn edit(text: &str, change: impl Fn(&mut Config)) -> String {
        let mut config: Config = toml::from_str(text).unwrap();
        change(&mut config);
        let updated = update(text, &config).unwrap();
        // Whatever the formatting, the settings must be correct
        assert_eq!(toml::from_str::<Config>(&updated).unwrap(), config);
        updated
    }

    fn repo(path: &str) -> Repo {
        Repo {
            path: path.into(),
            ..Default::default()
        }
    }

    #[test]
    fn unchanged_config_keeps_text() {
        assert_eq!(edit(TEXT, |_| {}), TEXT);
    }

    #[test]
    fn added_repo_comes_after_the_others() {
        assert_eq!(
            edit(TEXT, |c| c.repos.push(repo("/c"))),
            TEXT.replace(
                "# rebase = true\n",
                "# rebase = true\n\n[[repos]]\npath = \"/c\"\n"
            )
        );

        let text = "[[repos]]\npath = \"/a\"\n# rebase = true\n\n# end\n";
        assert_eq!(
            edit(text, |c| c.repos.extend([repo("/b"), repo("/c")])),
            "[[repos]]\npath = \"/a\"\n# rebase = true\n\n[[repos]]\npath = \"/b\"\n\n[[repos]]\npath = \"/c\"\n\n# end\n"
        );

        let compact = "[[repos]]\npath = \"/a\"\n# how to fetch\n[fetch]\nrebase = true\n";
        let updated = edit(compact, |c| c.repos.push(repo("/b")));
        assert!(updated.contains("# how to fetch\n[fetch]"), "{updated}");
    }

    #[test]
    fn removed_repo_takes_only_its_own_comment() {
        let first = edit(TEXT, |c| {
            c.repos.remove(0);
        });
        assert!(
            first.starts_with("# My config\n\n# the second\n[[repos]]"),
            "{first}"
        );

        let all = edit(TEXT, |c| c.repos.clear());
        assert_eq!(
            all,
            "# My config\n\n# rebase = true\n\n# how to fetch\n[fetch]\nrebase = true # always\n"
        );
    }

    #[test]
    fn header_stays_if_no_table_is_left() {
        let text = "# header\n\n[[repos]]\npath = \"/a\"\n# end\n";
        assert_eq!(edit(text, |c| c.repos.clear()), "# header\n\n# end\n");
    }

    #[test]
    fn changed_values_keep_their_comments() {
        assert_eq!(
            edit(TEXT, |c| {
                c.repos[0].groups.push("oss".into());
                c.fetch.rebase = Some(false);
            }),
            TEXT.replace(r#"["work"]"#, r#"["work", "oss"]"#)
                .replace("rebase = true # always", "rebase = false # always")
        );

        let removed = edit(TEXT, |c| c.repos[0].groups.clear());
        assert!(!removed.contains("groups"), "{removed}");
        assert!(removed.contains("unknown = 1"), "{removed}");
    }

    #[test]
    fn comments_in_lists_stay() {
        let text = "[[repos]]\npath = \"/a\"\ngroups = [\n  \"work\", # job\n  \"oss\", # fun\n]\n";
        let updated = edit(text, |c| c.repos[0].groups.push("new".into()));
        assert!(updated.contains("\"work\", # job"), "{updated}");
        assert!(updated.contains("# fun"), "{updated}");
    }

    #[test]
    fn other_notations_of_repos_are_supported() {
        for text in [
            "",
            "repos = []\n\n[fetch]\nrebase = true\n",
            "repos = [{ path = \"/a\" }]\n",
        ] {
            let updated = edit(text, |c| c.repos.push(repo("/b")));
            assert!(updated.contains("[[repos]]\npath = \"/b\"\n"), "{updated}");
        }
    }
}
