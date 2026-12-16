/**
 * Multi-tab terminal workspace — factory store. See stores.svelte.ts for the
 * rationale behind using factories rather than classes with $state fields.
 *
 * Each tab owns a PTY stream. Tabs survive modal close/reopen because the
 * workspace component stays mounted. Closing a tab kills its PTY.
 */

import { api, openStream, onTermOut, onTermExit } from "./api";
import { b64ToBytes } from "./b64";
import { rawError } from "./errors";
import type { TerminalTarget } from "./types";
import type { UnlistenFn } from "@tauri-apps/api/event";

export interface TerminalTab {
  id: string;
  streamId: string | null;
  label: string;
  subtitle: string;
  target: TerminalTarget;
  hostKey: string;
  replayScrollback: boolean;
  status: "connecting" | "open" | "closed" | "error";
  errorMsg?: string;
  createdAt: number;
  /// Bumped to ask the mounted TerminalTab to (re)start the session.
  reconnectKey: number;
  onOut: ((bytes: Uint8Array) => void) | null;
  onExit: ((code: number) => void) | null;
  unlistenOut: UnlistenFn | null;
  unlistenExit: UnlistenFn | null;
}

export function hostKeyFor(target: TerminalTarget): string {
  if (target.local) return `local:${target.initial_cwd ?? "~"}`;
  if (target.alias) return `alias:${target.alias}`;
  const user = target.user ?? "";
  const host = target.host ?? "";
  const port = target.port ?? 22;
  return `${user}@${host}:${port}`;
}

/// Scrollback is stored per tab (not per host) so two tabs to the same host
/// don't overwrite each other's history.
export function scrollbackKeyFor(tab: { hostKey: string; id: string }): string {
  return `${tab.hostKey}#${tab.id}`;
}

export type PanelLayout = "single" | "rows" | "cols" | "grid";

const TABS_STORAGE_KEY = "bishop-terminal-tabs";
const FONT_SIZE_KEY = "bishop-terminal-font-size";
const DEFAULT_FONT_SIZE = 13;
const MIN_FONT_SIZE = 8;
const MAX_FONT_SIZE = 28;

/// Subset of TerminalTab that's safe to persist across restarts. Runtime-only
/// fields (streamId, listeners, callbacks) are re-created on rehydrate.
interface PersistedTab {
  id: string;
  label: string;
  subtitle: string;
  target: TerminalTarget;
  hostKey: string;
}

function createTerminals() {
  const state = $state({
    tabs: [] as TerminalTab[],
    activeId: null as string | null,
    open: false,
    panelHeight: 360,
    maximized: false,
    layout: "single" as PanelLayout,
    fontSize: DEFAULT_FONT_SIZE,
  });

  // Non-reactive auxiliary state.
  let preMaxHeight = 360;
  let seq = 0;
  /// tab id -> stream id of a PTY that's being started. Lets closeTab kill a
  /// PTY whose start() hasn't resolved yet.
  const connecting = new Map<string, string>();
  /// Ids of tabs that were closed. Deliberately NOT reactive: a pane's
  /// teardown sees $state as it was before the change that removed it (so
  /// `tabs` still lists the closed tab there), but it can read this.
  const closedIds = new Set<string>();

  try {
    const v = Number(localStorage.getItem("bishop-terminal-height"));
    if (v >= 160 && v <= 2000) state.panelHeight = v;
  } catch {}

  try {
    const v = Number(localStorage.getItem(FONT_SIZE_KEY));
    if (v >= MIN_FONT_SIZE && v <= MAX_FONT_SIZE) state.fontSize = v;
  } catch {}

  /// Rehydrate persisted tabs. PTYs are backend-only and don't survive a
  /// restart, so each tab starts with streamId=null and status=connecting —
  /// TerminalTab.init() will spin up a fresh PTY when it mounts. replayScrollback
  /// is true so the previous session's saved bytes get replayed into the pane.
  try {
    const raw = localStorage.getItem(TABS_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as { tabs: PersistedTab[]; activeId: string | null; open: boolean; layout?: PanelLayout };
      if (Array.isArray(parsed.tabs) && parsed.tabs.length > 0) {
        for (const p of parsed.tabs) {
          const numId = Number(p.id.replace(/^tab-/, ""));
          if (Number.isFinite(numId) && numId > seq) seq = numId;
          state.tabs.push({
            id: p.id,
            streamId: null,
            label: p.label,
            subtitle: p.subtitle,
            target: p.target,
            hostKey: p.hostKey,
            replayScrollback: true,
            status: "connecting",
            createdAt: Date.now(),
            reconnectKey: 0,
            onOut: null, onExit: null,
            unlistenOut: null, unlistenExit: null,
          });
        }
        state.activeId = parsed.activeId && state.tabs.some(t => t.id === parsed.activeId)
          ? parsed.activeId
          : state.tabs[0].id;
        state.open = !!parsed.open;
        if (parsed.layout === "single" || parsed.layout === "rows" || parsed.layout === "cols" || parsed.layout === "grid") {
          state.layout = parsed.layout;
        }
      }
    }
  } catch {}

  function persistTabs() {
    try {
      const payload = {
        tabs: state.tabs.map<PersistedTab>(t => ({
          id: t.id, label: t.label, subtitle: t.subtitle, target: t.target, hostKey: t.hostKey,
        })),
        activeId: state.activeId,
        open: state.open,
        layout: state.layout,
      };
      localStorage.setItem(TABS_STORAGE_KEY, JSON.stringify(payload));
    } catch {}
  }

  function sameTarget(a: TerminalTarget, b: TerminalTarget): boolean {
    return hostKeyFor(a) === hostKeyFor(b);
  }

  const self = {
    // ---- reactive accessors ----
    get tabs() { return state.tabs; },
    get activeId() { return state.activeId; },
    get open() { return state.open; },
    get panelHeight() { return state.panelHeight; },
    get maximized() { return state.maximized; },
    get layout() { return state.layout; },
    get fontSize() { return state.fontSize; },

    setFontSize(px: number) {
      const clamped = Math.max(MIN_FONT_SIZE, Math.min(MAX_FONT_SIZE, Math.round(px)));
      state.fontSize = clamped;
      try { localStorage.setItem(FONT_SIZE_KEY, String(clamped)); } catch {}
    },
    bumpFontSize(delta: number) { self.setFontSize(state.fontSize + delta); },
    resetFontSize() { self.setFontSize(DEFAULT_FONT_SIZE); },

    get active(): TerminalTab | null {
      return state.tabs.find(t => t.id === state.activeId) ?? null;
    },

    byId(id: string): TerminalTab | undefined {
      return state.tabs.find(t => t.id === id);
    },

    // ---- visibility ----
    show() { state.open = true; persistTabs(); },
    /// Hiding also un-maximizes — a maximized panel hides the dashboard, so
    /// hiding it while maximized would leave a blank window.
    hide() { state.open = false; state.maximized = false; persistTabs(); },
    toggle() { if (state.open) self.hide(); else self.show(); },

    // ---- resize / maximize ----
    setPanelHeight(px: number) {
      const ceiling = Math.max(160, (typeof window !== "undefined" ? window.innerHeight : 1000) - 140);
      state.panelHeight = Math.max(160, Math.min(ceiling, px));
      try { localStorage.setItem("bishop-terminal-height", String(state.panelHeight)); } catch {}
    },

    maximize() {
      if (state.maximized) return;
      preMaxHeight = state.panelHeight;
      state.maximized = true;
      state.open = true;
    },
    restore() {
      if (!state.maximized) return;
      state.maximized = false;
    },
    toggleMaximize() { state.maximized ? self.restore() : self.maximize(); },

    setLayout(l: PanelLayout) { state.layout = l; persistTabs(); },

    // ---- tab lifecycle ----
    setActive(id: string) {
      if (state.tabs.some(t => t.id === id)) { state.activeId = id; persistTabs(); }
    },

    /// Rename a tab's display label. Empty/whitespace-only names are rejected.
    renameTab(id: string, label: string) {
      const clean = label.trim();
      if (!clean) return;
      state.tabs = state.tabs.map(t => t.id === id ? { ...t, label: clean } : t);
      persistTabs();
    },


    addOrFocusTab(target: TerminalTarget, label: string, subtitle: string): TerminalTab {
      const same = state.tabs.filter(t => sameTarget(t.target, target));
      const live = same.find(t => t.status !== "closed" && t.status !== "error");
      if (live) {
        state.activeId = live.id;
        state.open = true;
        persistTabs();
        return live;
      }
      // A dead tab to the same place is reused (reconnected) instead of
      // piling up another one next to it.
      const dead = same[0];
      if (dead) {
        state.activeId = dead.id;
        state.open = true;
        persistTabs();
        self.reconnect(dead.id);
        return self.byId(dead.id) ?? dead;
      }
      return self.addTab(target, label, subtitle);
    },

    addTab(target: TerminalTarget, label: string, subtitle: string): TerminalTab {
      const id = `tab-${++seq}`;
      const hostKey = hostKeyFor(target);
      const tab: TerminalTab = {
        id,
        streamId: null,
        label,
        subtitle,
        target,
        hostKey,
        // Only tabs restored from a previous launch replay saved output.
        replayScrollback: false,
        status: "connecting",
        createdAt: Date.now(),
        reconnectKey: 0,
        onOut: null, onExit: null,
        unlistenOut: null, unlistenExit: null,
      };
      state.tabs = [...state.tabs, tab];
      state.activeId = id;
      state.open = true;
      persistTabs();
      return tab;
    },

    updateTab(id: string, patch: Partial<TerminalTab>) {
      state.tabs = state.tabs.map(t => t.id === id ? { ...t, ...patch } : t);
      // Persist only when a user-visible field changed — skip churn from
      // streamId/listener updates on every PTY event.
      if ("label" in patch || "subtitle" in patch || "target" in patch) persistTabs();
    },

    closeTab(id: string) {
      const tab = state.tabs.find(t => t.id === id);
      if (!tab) return;
      closedIds.add(id);

      state.tabs = state.tabs.filter(t => t.id !== id);
      if (state.activeId === id) {
        state.activeId = state.tabs[state.tabs.length - 1]?.id ?? null;
      }
      if (state.tabs.length === 0) { state.open = false; state.maximized = false; }
      persistTabs();

      try { tab.unlistenOut?.(); } catch {}
      try { tab.unlistenExit?.(); } catch {}
      if (tab.streamId) { api.termClose(tab.streamId).catch(() => {}); }
      // Closed while still connecting: kill the PTY that's being started
      // (connect() also checks for this once the start call resolves).
      const pending = connecting.get(id);
      if (pending) {
        connecting.delete(id);
        api.termClose(pending).catch(() => {});
      }
      api.clearScrollback(scrollbackKeyFor(tab)).catch(() => {});
    },

    /// True once closeTab has run for this tab. Safe to call from a pane's
    /// teardown, unlike reading `tabs` there (see closedIds).
    wasClosed(id: string): boolean {
      return closedIds.has(id);
    },

    /// Move a tab to `toIndex` (its position after the move). Panes follow
    /// the tab order in split layouts.
    moveTab(id: string, toIndex: number) {
      const from = state.tabs.findIndex(t => t.id === id);
      if (from < 0) return;
      const to = Math.max(0, Math.min(state.tabs.length - 1, toIndex));
      if (to === from) return;
      const next = [...state.tabs];
      const [moved] = next.splice(from, 1);
      next.splice(to, 0, moved);
      state.tabs = next;
      persistTabs();
    },

    /// Ask the mounted TerminalTab to start a fresh session for a tab whose
    /// session ended or failed.
    reconnect(id: string) {
      const tab = self.byId(id);
      if (!tab) return;
      try { tab.unlistenOut?.(); } catch {}
      try { tab.unlistenExit?.(); } catch {}
      if (tab.streamId) api.termClose(tab.streamId).catch(() => {});
      self.updateTab(id, {
        streamId: null,
        status: "connecting",
        errorMsg: undefined,
        reconnectKey: tab.reconnectKey + 1,
        unlistenOut: null, unlistenExit: null,
      });
    },

    // ---- PTY session bridging ----
    /// Start a PTY for the tab. The stream id is chosen here and the output +
    /// exit listeners are registered BEFORE the backend is asked to start, so
    /// an early failure (bad host, host-key prompt, instant exit) is seen.
    async connect(
      id: string,
      cols: number,
      rows: number,
      onOut: (bytes: Uint8Array) => void,
      onExit: (code: number) => void,
    ): Promise<string> {
      const tab = self.byId(id);
      if (!tab) throw new Error("Tab was closed.");
      try { tab.unlistenOut?.(); } catch {}
      try { tab.unlistenExit?.(); } catch {}

      const streamId = crypto.randomUUID();
      connecting.set(id, streamId);
      self.updateTab(id, { status: "connecting", errorMsg: undefined, streamId: null });

      let exitedWith: number | null = null;
      let opened;
      try {
        opened = await openStream(
          (sid) => [
            onTermOut(sid, (b64) => onOut(b64ToBytes(b64))),
            onTermExit(sid, (code) => { exitedWith = code ?? 0; onExit(exitedWith); }),
          ],
          (sid) => api.startTerminal(tab.target, cols, rows, sid),
          streamId,
        );
      } catch (e) {
        if (connecting.get(id) === streamId) connecting.delete(id);
        if (self.byId(id)) self.updateTab(id, { status: "error", errorMsg: rawError(e) });
        throw e;
      }

      const stillWanted = connecting.get(id) === streamId && !!self.byId(id);
      if (connecting.get(id) === streamId) connecting.delete(id);
      if (!stillWanted) {
        // Tab was closed (or reconnected) while the PTY was starting.
        opened.unlisten();
        api.termClose(streamId).catch(() => {});
        throw new Error("Tab was closed.");
      }
      self.updateTab(id, {
        streamId,
        status: exitedWith !== null ? "closed" : "open",
        unlistenOut: opened.unlisten,
        unlistenExit: null,
        onOut, onExit,
      });
      return streamId;
    },
  };

  return self;
}

export const terminals = createTerminals();
export type TerminalsStore = ReturnType<typeof createTerminals>;
