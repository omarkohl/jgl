# jgl

> it's a jj-ungle out there

— [Randy Newman](https://en.wikipedia.org/wiki/It%27s_a_Jungle_Out_There_(song)), *almost*

Pronounced *jungle* /ˈdʒʌŋɡəl/. A multi-repo manager for [jujutsu (jj)](https://github.com/jj-vcs/jj). Register repos once and run jj commands across all of them. The name comes from the image of many repositories — each a tree of commits — growing wild and unmanaged on disk: a jungle. It also happens to sound like *jj*.

## Install

Download the latest binary from the [releases page](https://github.com/omarkohl/jgl/releases) and place it on your `PATH`.

Or install via cargo:

```sh
cargo install jgl
```

Or build from source:

```sh
cargo build --release
# binary at target/release/jgl
```

## Usage

```sh
jgl add <path>     # register a jj repository
jgl discover [dir] # find repositories in a directory recursively and add them after confirmation
jgl remove <repo>  # unregister a repository (keeps its files)
jgl list           # list registered repositories
jgl fetch          # run `jj git fetch` in all registered repos
jgl fetch <repo>…  # the same, but only in these repos or groups
```

Use `jgl add <path> -g <group>` or `jgl discover [dir] -g <group>` to put repositories
into a group. This also works if they are already registered. `jgl remove <repo> -g <group>`
removes a repository only from the group.

`<repo>` is a path or a name: the directory name, with parent directories if needed
(`foo`, `parent/foo`). `jgl fetch` and `jgl list` also accept the name of a group
or an unambiguous prefix of a repo name. If a group and a repo have the same name,
the group is used.

Config is stored at `~/.config/jgl/config.toml` (Linux/XDG) or the platform equivalent:

```toml
[[repos]]
path = "~/projects/foo"
groups = ["work"]      # for example for `jgl fetch work`

[[repos]]
path = "~/projects/bar"
rebase = false         # overrides the [fetch] setting for this repo

[[repos]]
path = "~/projects/baz"
remotes = ["origin", "upstream"] # overrides the [fetch] setting for this repo
rebase_onto = "develop"          # overrides the [fetch] setting for this repo

[[repos]]
path = "~/projects/old"
ignore = true          # all commands skip this repo

[fetch]
remotes = ["*"]        # remotes to fetch from; "*" means all (default: jj decides, usually "origin")
rebase = true          # rebase after each fetch (default: false)
rebase_onto = "main"   # branch or other revset to rebase onto (default: "trunk()")
with_conflicts = false # allow rebase even if it introduces conflicts (default: false)
idle_timeout = 10      # kill fetch if silent for this many seconds; 0 disables (default: 10)
```

CLI flags override all config, including per-repo settings: `--remote <remote>` (can be repeated), `--rebase`/`--no-rebase`, `--rebase-onto <revset>` (implies `--rebase`), `--with-conflicts`/`--without-conflicts`, and `--idle-timeout <seconds>`.

After the results table, `jgl fetch` lists the bookmarks that the fetch and the
rebase moved, at most 10 per repo. Use `--verbose` to see all of them and the full
jj output.

Repos without a remote are shown as `no remote`. They are not fetched or rebased,
and this is not an error.

### SSH authentication

For SSH remotes, use an SSH agent (`ssh-agent` / `ssh-add`) so the passphrase is
unlocked once and reused across all repos. Without an agent, each fetch spawns a
fresh SSH process and may prompt for the passphrase repeatedly.

### Discovering repositories

`jgl discover` searches 3 directory levels deep by default. Use `--depth <n>` to
change this and `--yes` to skip the confirmation. Additional workspaces
(`jj workspace add`) are ignored.

### Ignoring repositories

Use `jgl add --ignore <path>` to ignore a repository: it stays in the config with
`ignore = true`, but all commands skip it and `jgl discover` does not offer it again.
This also works if it is already registered. Use `jgl add <path>` to stop ignoring it.

## Shell completions

The completions include the names of the registered repos and groups.

```sh
# bash
source <(jgl completions bash)

# zsh
source <(jgl completions zsh)

# fish
jgl completions fish | source
```

To persist, add the `source` line to your shell's rc file (e.g. `~/.bashrc`, `~/.zshrc`).

## Tech stack

Rust, single binary, no runtime deps.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT, see [LICENSE](LICENSE).
