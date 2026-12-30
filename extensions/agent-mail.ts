import { startWatch, type Header, type StartWatch } from "./lib/watch.ts";

import {
  createHostAdapter,
  type ExtensionAPI,
  type HostAdapter,
  type SessionContext,
} from "./lib/host.ts";

const READINESS_INTERVAL_MS = 60_000;
const IDLE_THRESHOLD_MS = 5 * 60_000;

type SessionState = {
  sessionId: string;
  context: SessionContext;
  hostKind: HostAdapter["kind"];
  lastActivityAt: number;
  agentRunning: boolean;
  wakeInFlight: boolean;
  pending: Map<string, Header>;
  connected: boolean;
  stopWatch?: ReturnType<StartWatch>;
  stopRetry?: () => void;
  stopTimer?: () => void;
  wokenMessages: Set<string>;
};

function wakeForMessages(
  pi: ExtensionAPI,
  state: SessionState,
  messages: Header[],
): void {
  const fresh = messages.filter((message) => !state.wokenMessages.has(message.id));
  if (fresh.length === 0) return;

  const lines = fresh.map(
    (message) =>
      `- from ${message.sender} · "${message.subject}" · id ${message.id}`,
  );
  try {
    pi.sendMessage(
      {
        customType: "agent-mail",
        content: [
          `agent-mail — ${fresh.length} unread message${fresh.length === 1 ? "" : "s"}:`,
          lines.join("\n"),
          "Read with `agent-mail read <MSGID>`; reply or discard only when useful.",
          "Delivered when the agent became available.",
        ].join("\n"),
        display: true,
      },
      { deliverAs: "followUp", triggerTurn: true },
    );
    for (const message of fresh) {
      state.wokenMessages.add(message.id);
      state.pending.delete(message.id);
    }
    state.wakeInFlight = true;
  } catch {
    state.wakeInFlight = false;
  }
}

function checkForMail(pi: ExtensionAPI, state: SessionState): void {
  if (!state.connected || !state.pending.size) return;
  if (state.agentRunning || state.wakeInFlight) return;
  if (!state.context.isIdle() || state.context.hasPendingMessages()) return;
  if (state.hostKind === "omp" && Date.now() - state.lastActivityAt < IDLE_THRESHOLD_MS) return;
  wakeForMessages(pi, state, [...state.pending.values()]);
}

export default function agentMailExtension(pi: ExtensionAPI): void {
  register(pi, startWatch);
}

export function register(pi: ExtensionAPI, watch: StartWatch): void {
  let host: HostAdapter | undefined;
  let active: SessionState | undefined;

  function stopSession(): void | Promise<void> {
    const previous = active;
    active = undefined;
    previous?.stopTimer?.();
    previous?.stopRetry?.();
    return previous?.stopWatch?.();
  }

  function sessionState(context: SessionContext): SessionState | undefined {
    return active?.sessionId === context.sessionManager.getSessionId() ? active : undefined;
  }

  function refreshSession(context: SessionContext): void {
    if (!host) {
      host = createHostAdapter(context);
      host.onSessionChange(pi, refreshSession);
      host.onAgentSettled(pi, (settledContext) => {
        const state = sessionState(settledContext);
        if (state) checkForMail(pi, state);
      });
    }
    void stopSession();
    const sessionId = context.sessionManager.getSessionId();
    if (!sessionId) return;

    const state: SessionState = {
      sessionId,
      context,
      hostKind: host.kind,
      lastActivityAt: Date.now(),
      agentRunning: false,
      wakeInFlight: false,
      pending: new Map(),
      connected: false,
      wokenMessages: new Set<string>(),
    };
    active = state;
    let delay = 1000;
    function connect() {
      if (active !== state) return;
      const started = Date.now();
      function retry() {
        if (active !== state || state.stopRetry) return;
        state.connected = false;
        if (Date.now() - started >= 60_000) delay = 1000;
        const cancel = host!.startTimer(context, () => {
          cancel();
          if (state.stopRetry !== cancel) return;
          state.stopRetry = undefined;
          connect();
        }, delay);
        state.stopRetry = cancel;
        delay = Math.min(60_000, delay * 2);
      }
      try {
        state.stopWatch = watch(state.sessionId, (change) => {
          if (active !== state || state.stopRetry) return;
          if (change.reset) {
            state.pending.clear();
            state.connected = true;
          }
          for (const id of change.removed) state.pending.delete(id);
          for (const header of change.added) {
            if (!state.wokenMessages.has(header.id)) state.pending.set(header.id, header);
          }
          checkForMail(pi, state);
        }, retry);
      } catch (error) {
        console.error("agent-mail: could not start watch", error);
        retry();
      }
    }
    connect();
    // Only reconsider pending headers when host readiness changes without an event.
    state.stopTimer = host.startTimer(context, () => {
      if (active === state) checkForMail(pi, state);
    }, READINESS_INTERVAL_MS);
  }

  pi.on("session_start", (_event, context) => refreshSession(context));
  pi.on("session_shutdown", () => stopSession());
  pi.on("input", (_event, context) => {
    const state = sessionState(context);
    if (state) state.lastActivityAt = Date.now();
  });
  pi.on("agent_start", (_event, context) => {
    const state = sessionState(context);
    if (!state) return;
    state.agentRunning = true;
    state.wakeInFlight = false;
    state.lastActivityAt = Date.now();
  });
  pi.on("agent_end", (_event, context) => {
    const state = sessionState(context);
    if (!state) return;
    state.agentRunning = false;
    state.lastActivityAt = Date.now();
  });
  pi.on("tool_call", (event, context) => {
    const state = sessionState(context);
    if (state) {
      state.agentRunning = true;
      state.lastActivityAt = Date.now();
    }
    return (host ?? createHostAdapter(context)).injectIdentity(
      event,
      context.sessionManager.getSessionId(),
    );
  });
}
