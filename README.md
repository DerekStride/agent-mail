# agent-mail

`agent-mail` lets local coding-agent sessions exchange asynchronous messages. Each recipient has an inbox, so senders can hand off work or report results without keeping both sessions active.

Messages stay on the local machine. The CLI uses Maildir files by default and can also use SQLite. The optional OMP/Pi extension connects those inboxes to agent sessions.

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

[`agent-id`](https://github.com/DerekStride/agent-id) is optional. When installed, it gives mailboxes human-readable agent slugs; without it, session IDs work directly.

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

For complete options, run:

```bash
agent-mail --help
agent-mail <command> --help
```

## Agent workflow

`agent-mail prime` prints the complete workflow agents can use, including recipient discovery, sending, replying, receipts, and disposal. The extension package bundles a more concise version as an on-demand skill rather than injecting the workflow into every session.

## Data location and limits

The global `--backend` flag overrides `AGENT_MAIL_BACKEND`. With neither set, `filesystem` uses the existing Maildir inboxes. There is no configuration file. Selecting `http` exits with “HTTP backend not implemented” before any mail operation.

To try SQLite in a separate shell, run

```bash
export AGENT_MAIL_BACKEND=sqlite
export AGENT_MAIL_ROOT="$HOME/.local/share/agent-mail/demo"
agent-mail scan --all
```

Choose a private directory outside version control. Both backends use `AGENT_MAIL_ROOT` (default `/tmp/agent-mail`). SQLite stores all recipients in `$AGENT_MAIL_ROOT/.agent-mail/mail.sqlite3`. The SQLite mailbox shown by `addr`, `send` and `scan` is a logical address of the form `sqlite:<database path>#<recipient>`. Switching backends leaves the other store untouched. Messages are never imported or synchronized automatically.

Use the same backend and absolute root for every participating session. Start OMP or Pi with these variables exported so background scans inherit them. A one-off CLI flag applies only to that invocation.

The default location is ephemeral and local to one machine. Do not use agent-mail as the only record of work that must survive a reboot, temporary-file cleanup, or machine loss. It does not provide authentication, encryption, or cross-host delivery.

Implementation, command semantics, development commands, and release details are documented in [AGENTS.md](AGENTS.md).

## License

MIT. See [LICENSE.md](LICENSE.md).
