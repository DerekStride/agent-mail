// Simulate host scheduling, but deliver and scan through the built CLI.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";
import extension from "../../extensions/agent-mail.ts";

const backend = process.argv[2];
assert.ok(["filesystem", "sqlite"].includes(backend));

process.env.PATH = resolve("target/debug") + ":/usr/bin:/bin";

for (const host of ["OMP", "Pi"]) {
  wakeup(host, false);
  if (backend === "sqlite") wakeup(host, true);
}

function wakeup(host, shared) {
  test(`${backend} / ${shared ? "shared TOML" : "env"} / ${host} wakes once with headers and leaves mail unread`, (t) => {
    const root = mkdtempSync(join(tmpdir(), "mail-spec-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    process.env.AGENT_MAIL_ROOT = root;
    process.env.XDG_CONFIG_HOME = join(root, "config");
    process.env.XDG_DATA_HOME = join(root, "data");
    delete process.env.AGENT_MAIL_SQLITE_PATH;
    const file = join(root, "agent-tools.sqlite3");
    if (shared) {
      delete process.env.AGENT_MAIL_BACKEND;
      const dir = join(process.env.XDG_CONFIG_HOME, "agent-mail");
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, "config.toml"),
        `backend = "sqlite"\n[sqlite]\npath = ${JSON.stringify(file)}\n`);
      // Seed a peer version before the extension starts polling.
      const peer = new DatabaseSync(file);
      peer.exec(`PRAGMA application_id = 0x4147544C;
        CREATE TABLE agent_tools_schema_versions (
          tool TEXT PRIMARY KEY NOT NULL, version INTEGER NOT NULL CHECK (version >= 1));
        INSERT INTO agent_tools_schema_versions VALUES ('sq', 1);`);
      peer.close();
    } else {
      process.env.AGENT_MAIL_BACKEND = backend;
    }
    const cli = (...args) => execFileSync("agent-mail", args, { encoding: "utf8" });
    const sent = JSON.parse(cli("send", "--to", host, "--subject", "handoff",
      "--from", "sender", "-m", "private body", "--json"));
    assert.equal(sent.mailbox.startsWith("sqlite:"), backend === "sqlite");

    if (shared) assert.equal(sent.mailbox, `sqlite:${file}#${host}`);

    const events = {};
    const messages = [];
    let tick;
    const schedule = (fn) => {
      tick = fn;
      return { unref() {} };
    };
    const context = {
      sessionManager: { getSessionId: () => host },
      isIdle: () => true,
      hasPendingMessages: () => false,
    };
    if (host === "OMP") Object.assign(context, { setInterval: schedule, clearTimer() {} });
    else t.mock.method(globalThis, "setInterval", schedule);
    let now = 0;
    t.mock.method(Date, "now", () => now);
    extension({
      on(name, callback) { events[name] = callback; },
      sendMessage(message) { messages.push(message.content); },
    });
    events.session_start({}, context);
    now = 310_000;
    tick();
    tick();
    events.session_shutdown();
    assert.equal(messages.length, 1);
    for (const header of [sent.id, "sender", "handoff"]) assert.ok(messages[0].includes(header));
    assert.ok(!messages[0].includes("private body"));
    assert.equal(JSON.parse(cli("receipt", sent.id, "--json")).state, "unread");
  });
}
