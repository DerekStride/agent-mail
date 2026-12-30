# agent-mail

`agent-mail` lets local coding-agent sessions exchange asynchronous messages. Each recipient has an inbox, so senders can hand off work or report results without keeping both sessions active.

The CLI uses local Maildir files by default and can also use local SQLite or a shared [agent-tools](https://github.com/DerekStride/agent-tools) HTTP service. The optional OMP/Pi extension connects those inboxes to agent sessions.

## Install

### Homebrew

```bash
brew install derekstride/tap/agent-mail
```

### Cargo

```bash
cargo install agent-mail
```

### Release binary

Download the archive matching your OS and CPU architecture from [GitHub Releases](https://github.com/DerekStride/agent-mail/releases/latest). Linux builds are available for `aarch64-unknown-linux-gnu` (64-bit ARM) and `x86_64-unknown-linux-gnu` (64-bit Intel/AMD); macOS builds are available for Apple Silicon and Intel Macs. Extract the archive and place `agent-mail` on `PATH`.

## Connect agent-mail to OMP or Pi

Install the binary first, then install the extension for your host:

```bash
# OMP
omp plugin install https://github.com/DerekStride/agent-mail

# Pi
pi install git:github.com/DerekStride/agent-mail
```

For a local checkout, use `pi install /path/to/agent-mail`. Pi loads the directory in place without copying it or creating a symlink.

The extension identifies the current session when it invokes `agent-mail`, bundles an on-demand workflow skill, and notifies idle sessions about unread mail. Reload your agent after installation.

[`agent-id`](https://github.com/DerekStride/agent-id) is optional. The harness session ID is the mailbox key. When installed, Agent ID resolves names, slugs and registered IDs to that key. A failed lookup stops delivery. Without Agent ID, use the session ID directly.

**Upgrading from slug mailboxes** — Existing messages stay under the old key and won’t appear in the session watch. Use `agent-mail scan --all` on the original backend and read outstanding messages by ID. Resend any needed handoffs to the session ID. No messages are moved or deleted automatically.

## Use it from the shell

Send a message to a session ID, agent name, or agent slug:

```bash
agent-mail send --to smoke-session \
  --subject "Need evidence" \
  --body "Please inspect the parser boundary."
```

`send` prints a message ID. Replace `MSGID` below with that value to check whether the recipient has read the message:

```bash
agent-mail receipt MSGID
```

List unread messages, then read one by its ID:

```bash
agent-mail scan --to smoke-session
agent-mail read MSGID
```

Reading marks an unread message as read. Add `--peek` to leave it unread. Message bodies can also come from `--body-file` or standard input.

For live updates, run `agent-mail watch --to smoke-session`. It prints a JSON line with the current unread headers, then additions and removals. Watching can create the inbox or initialize the selected database. It leaves messages unread. Pi and OMP run one watcher per active session. Pi delivers mail when idle, after steering and queued follow-up work; OMP notifies after five minutes of inactivity. With HTTP, the watcher listens for server-sent events. If the stream disconnects, the CLI exits; the extensions retry and receive a fresh snapshot.

For complete options, run:

```bash
agent-mail --help
agent-mail <command> --help
```

## Agent workflow

`agent-mail prime` prints the complete workflow agents can use, including recipient discovery, sending, replying, receipts, and disposal. The extension package bundles a more concise version as an on-demand skill rather than injecting the workflow into every session.

## Data location and limits

Maildir (`filesystem`) remains the default. The mail root is `AGENT_MAIL_ROOT` or `/tmp/agent-mail`. To opt into SQLite for a single command, use `agent-mail --backend sqlite scan --all`. The private database defaults to `$XDG_DATA_HOME/agent-mail/mail.sqlite3` (fallback `$HOME/.local/share/agent-mail/mail.sqlite3`). `AGENT_MAIL_ROOT` only affects Maildir. To continue using an earlier compatible database, set its filename explicitly.

For persistent settings, create `$XDG_CONFIG_HOME/agent-mail/config.toml` (fallback `$HOME/.config/agent-mail/config.toml`). For example, to use a local database shared with SQ, Agent ID or Agent Question, point each participating tool at the same file.

```toml
backend = "sqlite"
[sqlite]
path = "/absolute/path/agent-tools.sqlite3"
```

| Setting | CLI flag | Environment | TOML |
|---|---|---|---|
| Backend | `--backend` | `AGENT_MAIL_BACKEND` | `backend` |
| Database filename | `--sqlite-path` | `AGENT_MAIL_SQLITE_PATH` | `sqlite.path` |
| HTTP service URL | `--http-url` | `AGENT_MAIL_HTTP_URL` | `http.url` |

Empty or relative XDG base directories are ignored. The fallbacks require an absolute `HOME`. Each setting uses the first value available from the flag, environment, config, then default. Relative filenames in TOML resolve beside the config file. Flags and environment variables resolve from the working directory. Setting a filename or URL alone does not select a backend.

Use a private directory on one machine’s local filesystem. SQLite uses WAL and allows one writer at a time. Avoid network mounts. Parent directories can be symlinks. The database filename itself must not be a symlink. For a new shared file, use a nonexistent path or a zero-byte file. Each tool manages its own tables independently. Agent Mail never imports or synchronizes messages automatically. For experimental databases with older identifiers, select a fresh filename and keep the old file for deliberate export and import. SQLite addresses in `addr`, `send` and `scan` have the form `sqlite:<database path>#<recipient>`.

### HTTP service

Enable AgentMail on an [agent-tools](https://github.com/DerekStride/agent-tools) server, then point each client at its base URL:

```toml
backend = "http"
[http]
url = "http://127.0.0.1:3000"
```

The server owns the SQLite file. Clients do not need access to it. HTTP addresses display as `http://host:port#<recipient>`; the fragment identifies the inbox and is not an API path. There is no application authentication or encryption. Use loopback or a trusted private tunnel; do not expose the HTTP service publicly.

Participating sessions must reach the same inbox store. OMP and Pi watchers use the host environment and config file. A one-off CLI flag applies only to that invocation.

The default Maildir location is ephemeral and local to one machine. Do not use agent-mail as the only record of work that must survive a reboot, temporary-file cleanup, or machine loss.

Implementation, command semantics, development commands, and release details are documented in [AGENTS.md](AGENTS.md).

## License

MIT. See [LICENSE.md](LICENSE.md).
