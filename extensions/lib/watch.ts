import { spawn } from "node:child_process";
import { createInterface } from "node:readline";

export type Header = { id: string; sender: string; subject: string };
export type Change = { reset: boolean; added: Header[]; removed: string[] };
export type StartWatch = (
  sessionId: string,
  receive: (change: Change) => void,
  disconnected: () => void,
) => () => void | Promise<void>;

function parse(line: string): Change {
  const event = JSON.parse(line);
  if (typeof event?.reset !== "boolean" || !Array.isArray(event.added) ||
      !event.added.every((h: Header) => typeof h?.id === "string" &&
        typeof h.sender === "string" && typeof h.subject === "string") ||
      !Array.isArray(event.removed) ||
      !event.removed.every((id: unknown) => typeof id === "string")) {
    throw new Error("invalid agent-mail watch event");
  }
  return event;
}

export const startWatch: StartWatch = (sessionId, receive, disconnected) => {
  const child = spawn("agent-mail", ["watch", "--to", sessionId], {
    env: { ...process.env, AGENT_MAIL_ID: sessionId },
    stdio: ["ignore", "pipe", "inherit"],
  });
  const lines = createInterface({ input: child.stdout });
  const closed = new Promise<void>((resolve) => child.once("close", () => resolve()));
  let stopped = false;
  function stop() {
    stopped = true;
    lines.close();
    if (child.pid && child.exitCode === null && !child.killed) child.kill();
    return closed;
  }
  function failed(error?: Error) {
    if (stopped) return;
    if (error) console.error("agent-mail: watch failed", error);
    stop();
    disconnected();
  }
  child.once("error", failed);
  child.once("close", () => failed());
  lines.once("error", failed);
  lines.on("line", (line) => {
    if (stopped) return;
    try {
      receive(parse(line));
    } catch (error) {
      failed(error as Error);
    }
  });
  return stop;
};
