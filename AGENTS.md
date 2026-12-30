# Agent Mail repository guide

## Documentation boundaries

- `README.md` is for people evaluating, installing, and operating agent-mail. Keep it focused on what the project does and how to use it.
- `AGENTS.md` owns implementation details, contributor commands, and reference material.
- `agent-mail prime` owns instructions that tell coding agents when and how to use AgentMail. Keep those instructions in `src/prime.rs`, not the README.
- Clap help is the source of truth for exact CLI syntax. Do not copy generated help into prose documentation.

## Product boundary

agent-mail is a message transport for coding-agent sessions using local storage or a trusted HTTP service. It owns mailbox creation, message delivery, read state, and soft deletion. It does not allocate identities, authenticate senders, encrypt messages, wake remote hosts, or provide durable storage.

`agent-id` is an optional identity layer. If it is unavailable, agent-mail uses the supplied session ID, name, or slug directly. When it is available, recipient lookup is authoritative: successful resolution routes through the session ID, and lookup failures are surfaced before mailbox creation.

## Code map

| Path | Responsibility |
|---|---|
| `src/cli.rs` | Clap command and argument definitions |
| `src/mail.rs` | Address resolution, MailStore operations, message formatting, and receipts |
| `src/mail/maildir.rs` | Default Maildir storage |
| `src/mail/sqlite.rs` | Opt-in SQLite storage and schema initialization |
| `src/mail/http.rs` | HTTP v1 schemas and validated SQLite operations for agent-tools |
| `src/mail/http/client.rs` | HTTP operations and SSE client |
| `src/mail/watch.rs` | Native subscription, unread reconciliation and JSON Lines output |
| `src/prime.rs` | Agent-facing workflow printed by `agent-mail prime` |
| `src/lib.rs`, `src/main.rs` | CLI dispatch and top-level error reporting |
| `extensions/agent-mail.ts` | Shared session activity, lifecycle state, and inbox wakeups |
| `extensions/lib/host.ts` | OMP/Pi detection, timers, lifecycle differences, and identity injection |
| `tests/cli.rs` | Default, backend selection and store isolation |
| `tests/http.rs` | HTTP client and wire conformance against a loopback fixture |
| `tests/specs/mail.rs` | Shared CLI behavior loaded by the filesystem and SQLite test targets |
| `scripts/generate-homebrew-formula.sh` | Release-time Homebrew formula generation |
| `scripts/generate-release-notes.py` | Conventional-commit GitHub release note generation |

## Storage and state

See README for per-setting precedence and paths. `src/config.rs` loads optional TOML. The default filesystem root is `/tmp/agent-mail`. SQLite defaults to `$XDG_DATA_HOME/agent-mail/mail.sqlite3` and uses the exact configured filename when supplied.

### Shared SQLite file protocol

The shared agent-tools file uses application ID `0x4147544C` and global user version zero. Only initialize new or zero-byte untagged files or compatible agent-tools databases. Recheck ownership and the `agent-mail` row of `agent_tools_schema_versions` under an immediate transaction before migrating. Commit version 1 and the `agent_mail_` objects together. Never depend on peer versions or query peer tables. Verify WAL outside the transaction after validation. Use a 15-second busy timeout and per-connection foreign keys. Resolve parent symlinks and reject a symlink at the filename. Check file size under the initialization lock before claiming an untagged file. Validate ownership and component version in each operation’s snapshot, after acquiring the writer lock for mutations.

### Maildir layout

With the filesystem backend each resolved recipient owns this Maildir:

```text
$AGENT_MAIL_ROOT/<recipient>/
└── inbox/
    ├── tmp/       message is being written
    ├── new/       delivered and unread
    ├── cur/       read and retained
    └── .Trash/
        ├── tmp/
        ├── new/   discarded while unread
        └── cur/   discarded after reading
```

Delivery creates the recipient Maildir when needed. `send` writes a new file with `create_new`, flushes it with `sync_all`, then atomically renames it from `tmp/` to `new/`. Preserve that complete-write-before-rename invariant.

`read` moves an unread message from `new/` to `cur/` unless `--peek` is set. `discard` moves a message into the matching `.Trash/new/` or `.Trash/cur/` directory, preserving its prior read state. The directory is the state; there is no mutable read flag.

Messages are plain text with RFC-822-shaped headers. IDs are uppercase 26-character ULIDs and filenames are `<MSGID>.md`. A receipt searches every inbox and reports `unread`, `read`, or `discarded`; an absent ID is ambiguous between never delivered and removed outside agent-mail.

## Identity and addressing

`AGENT_MAIL_ID` is the optional current session ID. `send` uses it as the default sender; `--from` overrides it.

For each sender or recipient identifier, `src/mail.rs` invokes `agent-id lookup <IDENTIFIER> --json`. A successful recipient lookup supplies the display name used in headers and the session ID used as the mailbox key. If Agent ID is unavailable, standalone recipient routing falls back to the supplied identifier; installed-command lookup failures are errors. Sender and reply display lookups remain best-effort.

Identifiers and resolved session IDs must be one safe path component: non-empty, not `.` or `..`, and without `/` or NUL. Header values reject CR and LF to prevent header injection.

## Mail operation contract

Keep delivery, read (including peek), discard and receipt lookup as individual operations in any future transport. A successful send publishes the complete message atomically. A successful non-peek read returns the body and transitions unread mail to read. SQLite combines lookup and mark-read in one transaction. Maildir moves the file atomically and can report a conflict if a concurrent operation moved it first. Discard preserves prior read state and hides the body. Subsequent receipts observe the committed state or a later transition. A receipt racing a transition may see either state.

Scan orders unread headers by recipient then message ID. This ordering does not guarantee commit order. SQLite scans a single snapshot. Maildir enumerates files and can race concurrent moves. Separate calls provide no shared snapshot. Invalid IDs fail. A valid missing ID fails read and receipt but succeeds on discard. Surface storage and version failures to the caller.

### Command semantics

| Command | Contract |
|---|---|
| `send` | Requires `--to`; accepts an inline body, `--body-file`, or stdin; creates the recipient inbox; prints the message ID by default or a structured receipt with `--json`. |
| `scan` | Requires exactly one of `--to ID` or `--all`; prints unread headers without message bodies or state changes; `--json` emits an array of unread-message objects. |
| `watch` | Streams unread header changes for one recipient until interrupted or the HTTP stream disconnects. |
| `addr` | Resolves and prints a recipient inbox address without creating it; `--json` emits a recipient/mailbox object. |
| `read` | Finds a message globally by ID, prints it, and marks unread mail read unless `--peek` is set. |
| `discard` | Soft-deletes a known message while preserving read state; an absent valid ID is a successful no-op. |
| `receipt` | Finds a message globally and reports its state, recipient, delivery time, and age; `--json` emits an object with `id`, `recipient`, `state`, `delivered_at`, and `age_hours`; an unknown ID exits with an error. |
| `prime` | Prints the agent-facing communication workflow. Exact command options remain in `<command> --help`. |

`send` keeps the bare message ID as its default output for human compatibility. Agent workflows should pass `--json` to receive a stable structured receipt containing `id`, `recipient`, `sender`, `subject`, `timestamp`, `mailbox`, and `state`. `recipient` is the resolved session ID when available, or the standalone recipient identifier when Agent ID is unavailable.

`scan --json` objects contain `mailbox`, `id`, `sender`, and `subject`. `addr --json` contains `recipient` and `mailbox`. `receipt --json` contains `id`, `recipient`, `state`, `delivered_at`, and `age_hours`. Human-readable output remains the default for all three commands.

## Watch protocol

Each stdout line is an object with `reset` (boolean), `added` (scan header objects) and `removed` (message IDs). The first line replaces pending state, including when empty. Subsequent lines carry only differences by ID. Consumers must tolerate replay on reconnect. Reading the stream never acknowledges mail. Diagnostics go to stderr.

Subscribe before the first unread query. Native events are hints. Coalesce bursts, query the recipient again and compare with the last successful result. Keep SQLite open to avoid generating WAL cleanup events on every scan. Watch its parent for database and WAL changes and ignore shared-memory bookkeeping. Rebuild the subscription after overflow, watcher errors or five quiet minutes because some platforms silently detach watches when ancestors move. This recovery belongs inside the watcher.

### HTTP v1

The CLI resolves identities and renders output; the service receives resolved mailbox keys and owns the database path. `agent_mail::http` defines JSON POST operations and the SSE GET watch endpoint under `/v1/agent-mail`. Server scan and watch headers carry a recipient key, not the SQLite path. The CLI derives the same URL-based mailbox address used by `addr` and `send`. Align bundled SQLite with SQ when updating the shared server dependency graph.

SSE uses default message events with JSON data and keepalive comments. Every connection starts with a reset snapshot, then diffs; there is no cursor or replay. The server can reuse the native SQLite watcher via `SqliteStore::watch` and should tie cancellation to the connection. The client exits on stream loss so extensions suppress stale pending state until their next successful reset. Do not substitute periodic scan calls for SSE.

## OMP and Pi extension

The package bundles `skills/agent-mail/SKILL.md` for on-demand workflow guidance. The extension does not inject the workflow into session context.

Keep the CLI host-independent: `AGENT_MAIL_ID` is the integration point. Do not add `PI_*` or `OMP_*` identity fallbacks to the Rust CLI.

Encapsulate host differences in `extensions/lib/host.ts`, not in the shared mail workflow. Detect OMP by the presence of both context-managed timer methods (`setInterval` and `clearTimer`); otherwise use the Pi adapter. Do not detect hosts through process environment markers, which nested agents can inherit.

- OMP keeps its managed timers and uses `session_switch` for new/resume/fork transitions and `session_branch` for branching into a new session file. Both reset the inbox monitor. Tool-call argument changes mutate `event.input` and return it as `{ input }`: OMP passes the same event to every hook and uses the last returned input, so mutation keeps later adapters from overwriting earlier rewrites.
- Pi uses unreferenced Node timers, cleaned up on `session_shutdown`; `session_start` covers session replacement and reload. Tool-call argument changes mutate `event.input` in place.
- Neither host's Bash tool consumes `input.env`. For matching `agent-mail` calls, the adapter wraps the command in a subshell that supplies `AGENT_MAIL_ID` only if unset. Inherited values (including empty values) and inline overrides are preserved. All shell state changes in that matching call are scoped to the subshell; the parent shell and unrelated Bash calls are unchanged.

Each session owns one `agent-mail watch` child. The host timer only rechecks readiness for pending headers. Never scan from a host timer. On disconnect suppress wakeups until the next reset and retry with exponential backoff (1–60 seconds). Retain already announced IDs across reconnects. After five minutes without user or agent activity, fresh unread messages trigger one header-only follow-up turn. Busy hosts and pending input suppress wakeups. Session changes stop the child, cancel both timers and reset wakeup state; shutdown cleanup is idempotent. State belongs to each extension instance, never a module-global session map.

Maintain both host test suites together: `extensions/agent-mail.test.ts` exercises OMP's managed timers and returned arguments under Bun; `extensions/agent-mail.pi.test.ts` exercises Pi's native timers and in-place arguments under Node. Duplicated fixtures are intentional. When changing shared behavior, add matching assertions to both suites; test lifecycle differences with each host's real event names. Keep package manifests explicit so tests and adapter helpers are never loaded as extensions.

## Development

CI runs:

```bash
cargo fmt --all -- --check
cargo test --locked --lib --bins --test cli --test http
cargo test --locked --test filesystem
node tests/specs/wakeup.mjs filesystem
cargo test --locked --test sqlite
node tests/specs/wakeup.mjs sqlite
bun run test:omp
bun run test:pi
```

Run either backend pair independently from the repository root. Cargo builds the CLI and each target selects its backend explicitly with a fresh root per spec. Add shared cases to `tests/specs/mail.rs`. Keep storage assertions and format-specific cases in `tests/filesystem.rs` and `tests/sqlite.rs`. The Node wakeup specs use the debug binary with simulated host timers. Run `cargo test --all --locked` for all Rust targets together.

The standalone extension suites require Bun 1.3.14+ and Node 24+ respectively. They run isolated shell fixtures, not real inboxes. When changing adapter contracts, also smoke-test against the installed host loader/runner; mocked host contexts alone do not establish compatibility.

Exercise the agent guide with:

```bash
cargo run -- prime
```

For local extension development, install the repository as a package so the shared adapter resolves alongside the entry point:

```bash
omp plugin install "$PWD"
pi install "$PWD"
```

Reload the relevant host after installing or changing the extension. If `agent-id` is unavailable, test the direct session-ID fallback rather than requiring it.

## Release reference

`.github/workflows/publish.yml` runs for `v*` tag pushes. It verifies the tag matches the Rust package version, generates release notes from conventional commits since the previous tag, creates or updates the GitHub release, builds macOS artifacts, uploads them, publishes to crates.io, and updates the Homebrew tap for non-prereleases when the tap token is configured. Keep the matching OMP extension version in `package.json` updated for every release.

Required repository secrets:

- `CARGO_REGISTRY_TOKEN`
- `HOMEBREW_TAP_TOKEN` for automatic tap updates
