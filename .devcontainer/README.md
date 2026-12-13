# The dev container

A container for working on zettel-scan, made for letting Claude Code work without asking
(`bypassPermissions`). It has Rust stable with clippy and rust-analyzer, nightly rustfmt (for
the unstable options in `rustfmt.toml`), prek for the pre-commit hooks, cargo-audit for the
dependencies' advisories, cargo-insta to review snapshot tests, Node, and Claude Code; cargo-warloc, to count lines of code, perf, to profile (*Profiling* below), and gh, reading GitHub with a read-only token
(*GitHub CLI* below). What the project comes to need beyond that goes into `Dockerfile`, the hosts
it needs into `proxy/allowed-domains.txt`.

It has nothing yet for the app (PLAN.md, phases 8 to 10): neither dioxus-cli, whose version must
match dioxus's in `Cargo.lock`, nor the libraries of the desktop build, nor the Android SDK. iOS
needs macOS in any case.

## Using it

1. Open the checkout (or a worktree of it) in the container with an editor or tool that supports dev
   containers. The first build takes a while.
2. Sign in once: run `claude` in the container and then `/login`. The sign-in is kept in the volume
   `zettel-scan-claude`, which every checkout of the project shares.

Claude starts in `bypassPermissions` there, set by `/etc/claude-code/managed-settings.json` of the
image, so it applies only inside the container.

After a change to these files, remove the containers (`docker compose -p zettel-scan-<hash> down`,
the name is in `.env`) and open the project again.

## GitHub CLI

`gh` reads issues, pull requests and CI runs with a token from the host, which must not be able to
write: the container must stay unable to change anything on GitHub. Make a *fine-grained* personal
access token (Settings → Developer settings → Personal access tokens → Fine-grained tokens):

- *Repository access*: only the project's repository.
- *Permissions*, all *Read-only*: Actions, Contents, Issues, Pull requests (Metadata comes with
  them). No account permissions.

Put it into `~/.config/zettel-scan/gh-token` on the host (`initialize.sh` creates the file empty, mode
600), then remove the containers and open the project again. `gh` refuses classic tokens
(`ghp_...`), whose `repo` scope cannot be read-only; whether a fine-grained one only reads, it
cannot tell, so give it no write permission. Without a token, `gh` says so and stops.

`git fetch` uses the same token, since the repository is private; so would `git push`, which only
the token's *Contents* being read-only prevents.

## Profiling

`perf` profiles what runs in the container, in user space only. Docker's seccomp profile lets its
system call (`perf_event_open`) through only for a container with the capability `PERFMON`, which
`compose.yaml` adds; the user `dev` holds no capability itself, so the kernel lets it profile only
its own processes, and only while the host's `kernel.perf_event_paranoid` is at most 2 (Arch's
default; Debian and Ubuntu raise it). Check on the host with `sysctl kernel.perf_event_paranoid`.

So `perf record` must ask for user space alone: the event with `:u` (`-e cycles:u`) and, for call
graphs, `--user-callchains`. perf does not demangle Rust's symbols; pipe `perf report` through
`rustfilt`.

## The host's Ollama

For developing the LLM extraction, the container may use an Ollama on the host as
`http://host.docker.internal:11434/v1` (through the proxy). Ollama listens on `127.0.0.1` only by
default, which the containers can't reach; have it listen on the Docker bridge as well, e.g. with
`OLLAMA_HOST=0.0.0.0:11434` (`systemctl edit ollama`: `[Service]` `Environment=...`), and keep port
11434 closed to the LAN in the host's firewall. Then restart the proxy.

## The dummy Firefly III

To develop and test the Firefly backend, the containers include a Firefly III of the version the
user runs, with no data but test data, at `http://firefly:8080` (`$FIREFLY_DEV_URL`). Never the
user's own instance: they test on that by hand.

- `firefly` keeps its SQLite database, OAuth keys and logs in the volume `firefly-storage`, one per
  checkout. It is on the internal network only, so it reaches nothing and nothing outside reaches
  it, not even the host's browser.
- `firefly-init` runs once `firefly` is up (its first start takes a minute or two):
  `firefly/token.php` creates the user (`dev@zettel-scan.invalid`, no password anyone knows) if
  there is none, and a new personal access token on every start, which the container reads from
  `/run/firefly/token` (`$FIREFLY_DEV_TOKEN_FILE`). Without the file, see
  `docker logs zettel-scan-<hash>-firefly-init-1` and `-firefly-1`.
- `scripts/seed-firefly-dev.py` fills it with test data through the API (asset accounts, merchants
  with histories of categories), once per instance.
- To start over, remove the containers and the volume (`docker volume rm
  zettel-scan-<hash>_firefly-storage`), and open the project again.

## What it protects

Claude can do anything the user `dev` can do in the container. What it cannot do:

- **Reach the network freely.** The container sits on an internal Docker network without a route
  out; the only way out is the proxy (squid), which tunnels HTTPS to the hosts in
  `proxy/allowed-domains.txt` and refuses everything else. Neither DNS nor any other protocol gets
  out, and since it is enforced outside the container, even root inside could not bypass it. Every
  request is logged: `docker logs zettel-scan-<hash>-proxy-1`. Claude's WebSearch runs on Anthropic's
  side and still works; WebFetch reaches the allowed hosts only.
- **Become root or change the tools.** No sudo, no capabilities (the container's only one,
  `PERFMON`, is held by no process of `dev`), `no-new-privileges`; the toolchains and Claude Code
  itself are owned by root.
- **Touch the host beyond the checkout.** Mounted are the checkout, the git repository it belongs
  to (for a worktree, the main repository's `.git`), and volumes. No home directory, no SSH keys, no
  git credentials but the read-only token (so no `git push`: push from the host), no Docker socket.
  `git fetch` does work: the image's git config turns GitHub's SSH URLs into HTTPS ones, the only
  way through the proxy, and has git use that token.
- **Plant code the host runs by itself.** Read-only: `.git/hooks` and `.git/config` (it can name
  commands, e.g. `core.fsmonitor`), which any git command on the host runs without asking.
  `target/` is a volume of the container, so the host never runs what was built inside.
- **Reach another project's container.** Each project has its own volumes (`zettel-scan-claude`,
  `-cargo`, `-cache`), so nothing written in one (e.g. a hook in Claude's settings) runs in another.

## What remains

- **Everything in the checkout is Claude's output.** Code you build or run on the host (`build.rs`,
  proc macros, tests, `.pre-commit-config.yaml`, which your hook runs on every commit) can do
  anything you can. Read the diff before running anything on the host, or run it in the container
  only.
- **`.devcontainer` is writable.** Its `initializeCommand` runs on the host and its mounts and
  proxy allowlist take effect whenever the container is reopened, which often happens without a
  deliberate step (an editor restart, "reopen in container"). Review `git status` and
  `git diff -- .devcontainer` (uncommitted changes and commits Claude made) before every reopen.
- **The repository is writable.** Claude can rewrite branches and other worktrees' refs in the
  shared `.git` (the reflog keeps the old commits) and delete files of the checkout. Keep pushed
  backups.
- **The allowed hosts are channels.** Data can leave to them: to the Anthropic API (inherent), or
  to GitHub only with credentials that can write, which the container has none of (`gh`'s token
  only reads, if you made it so). Its own credentials are the sign-in of Claude Code and that
  token, readable in the container; the token reads no more than the project's repository (mind
  that for a private one). Anything Claude reads from the allowed hosts (a repository, a crate,
  docs) may try to instruct it (prompt injection); with no secrets and a closed network, the damage
  is limited to the checkout.
- **The host's Ollama** (port 11434) is reachable, if it listens on an address the containers
  reach: chat and the model list only (`squid.conf`), so Claude can run your models but neither
  pull, create nor delete them. Through chat it can use the CPU/GPU of the host and read nothing
  but the models' answers.
- **claude.ai connectors** (Gmail, Drive, ...) would be a way out the proxy cannot see, since they
  run through Anthropic; the managed settings turn them off, and `mcp-proxy.anthropic.com` is not
  allowed either.
- **The dummy Firefly III** is reachable from the container with full rights (its token), but
  holds nothing but test data and reaches nothing itself.
- **Containers are not VMs.** The kernel is shared; a kernel exploit escapes. `perf_event_open`,
  open for perf (*Profiling*), is a part of the kernel with a history of such exploits; drop
  `cap_add: [PERFMON]` from `compose.yaml` to close it. For a stronger boundary run Docker in a VM,
  or use gVisor (`runtime: runsc` in `compose.yaml`).
