// Simulate host scheduling, but deliver and watch through the built CLI.
import assert from "node:assert/strict";
import { createInterface } from "node:readline";
import { once } from "node:events";
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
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
  test(`${backend} / ${shared ? "shared TOML" : "env"} / ${host} wakes once with headers and leaves mail unread`, { timeout: 5000 }, async (t) => {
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
      // Seed a peer version before the extension subscribes.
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
    const wake = Promise.withResolvers();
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
      sendMessage(message) { messages.push(message.content); wake.resolve(); },
    });
    events.session_start({}, context);
    t.after(() => events.session_shutdown());
    now = 310_000;
    await wake.promise;
    tick();
    tick();
    events.session_shutdown();
    assert.equal(messages.length, 1);
    for (const header of [sent.id, "sender", "handoff"]) assert.ok(messages[0].includes(header));
    assert.ok(!messages[0].includes("private body"));
    assert.equal(JSON.parse(cli("receipt", sent.id, "--json")).state, "unread");
  });
}

test(`${backend} / watch reconciles across processes and reconnects`, { timeout: 10000 }, async (t) => {
  const root = mkdtempSync(join(tmpdir(), "watch-spec-"));
  const file = join(root, "shared.db");
  const env = { ...process.env, AGENT_MAIL_ROOT: join(root, "missing"),
    AGENT_MAIL_BACKEND: backend, AGENT_MAIL_SQLITE_PATH: file, XDG_CONFIG_HOME: root };
  const cli = (...args) => execFileSync("agent-mail", args, { env, encoding: "utf8" }).trim();
  const send = (to) => cli("send", "--to", to, "-m", "private body");
  let child;
  t.after(() => {
    child?.kill();
    rmSync(root, { recursive: true, force: true });
  });
  function subscribe(recipient = "target") {
    child = spawn("agent-mail", ["watch", "--to", recipient], { env, stdio: ["ignore", "pipe", "inherit"] });
    const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    return async () => {
      const { value } = await lines.next();
      assert.ok(value && !value.includes("private body"));
      return JSON.parse(value);
    };
  }
  let next = subscribe();
  assert.deepEqual(await next(), { reset: true, added: [], removed: [] });
  if (backend === "filesystem") {
    const inbox = join(env.AGENT_MAIL_ROOT, "target", "inbox");
    renameSync(inbox, inbox + ".old");
  }
  const first = send("target");
  assert.deepEqual((await next()).added.map(h => h.id), [first]);
  if (backend === "sqlite") {
    const peer = new DatabaseSync(file);
    t.after(() => peer.close());
    peer.exec("CREATE TABLE peer (v INTEGER); INSERT INTO peer VALUES (0)");
    for (let i = 0; i < 10; i++) peer.exec("UPDATE peer SET v=v+1");
  }
  send("other");
  cli("read", first, "--peek");
  const second = send("target");
  assert.deepEqual((await next()).added.map(h => h.id), [second]);
  cli("read", first);
  assert.deepEqual(await next(), { reset: false, added: [], removed: [first] });
  child.kill();
  await once(child, "close");
  const third = send("target");
  // A newly installed identity resolver must reach the standalone session inbox.
  writeFileSync(join(root, "agent-id"), `#!/bin/sh
case "$2" in
  target|target-alias|"Target Name") echo '{"name":"Target Name","session_id":"target","slug":"target-alias"}' ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 });
  env.PATH = root + ":" + env.PATH;
  next = subscribe("target-alias");
  const replay = await next();
  assert.ok(replay.reset);
  assert.deepEqual(replay.added.map(h => h.id).sort(), [second, third].sort());
  const viaName = send("Target Name");
  assert.deepEqual((await next()).added.map(h => h.id), [viaName]);
  cli("discard", third);
  assert.deepEqual((await next()).removed, [third]);
});
