import { api } from './api';
import type { AppInfo, DeviceInfo, HealthInfo, NavTab, ToastItem, WsEnvelope } from './types';

const ACTIVE_DEVICE_STORAGE_KEY = 'rustwa.activeDeviceId';
const THEME_STORAGE_KEY = 'rustwa.theme';
const VALID_TABS: NavTab[] = ['devices', 'chats', 'send', 'groups', 'blast', 'webhooks'];

export type ThemeMode = 'light' | 'dark';

function readInitialTheme(): ThemeMode {
  if (typeof window === 'undefined') return 'light';
  const attr = document.documentElement.dataset.theme;
  if (attr === 'dark' || attr === 'light') return attr;
  const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
  if (saved === 'dark' || saved === 'light') return saved;
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

export type WsConnectionState = 'connected' | 'connecting' | 'disconnected';
type WsListener = (event: WsEnvelope) => void;

function readTabFromHash(): NavTab {
  if (typeof window === 'undefined') return 'devices';
  const raw = window.location.hash.replace(/^#\/?/, '').split('?')[0] as NavTab;
  return VALID_TABS.includes(raw) ? raw : 'devices';
}

function createStore() {
  let activeTab = $state<NavTab>(readTabFromHash());
  let theme = $state<ThemeMode>(readInitialTheme());
  let mobileNavOpen = $state(false);
  let devices = $state<DeviceInfo[]>([]);
  let devicesLoading = $state(false);
  let activeDeviceId = $state<string | null>(
    typeof window !== 'undefined'
      ? window.localStorage.getItem(ACTIVE_DEVICE_STORAGE_KEY)
      : null,
  );
  let appInfo = $state<AppInfo | null>(null);
  let healthInfo = $state<HealthInfo | null>(null);
  let wsState = $state<WsConnectionState>('disconnected');
  let wsEvents = $state<WsEnvelope[]>([]);
  let toasts = $state<ToastItem[]>([]);

  const listeners = new Set<WsListener>();
  let socket: WebSocket | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let reconnectAttempt = 0;
  let manualClose = false;
  let wsGeneration = 0;

  const activeDevice = $derived.by(
    () => devices.find((d) => d.device_id === activeDeviceId) ?? null,
  );

  if (typeof window !== 'undefined') {
    window.addEventListener('hashchange', () => {
      const next = readTabFromHash();
      if (next !== activeTab) {
        activeTab = next;
      }
    });
  }

  function addToast(kind: ToastItem['kind'], title: string, detail?: string) {
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    toasts = [...toasts.slice(-4), { id, kind, title, detail }];
    setTimeout(() => {
      dismissToast(id);
    }, 4800);
  }

  function dismissToast(id: string) {
    toasts = toasts.filter((t) => t.id !== id);
  }

  function setTab(tab: NavTab) {
    activeTab = tab;
    mobileNavOpen = false;
    if (typeof window !== 'undefined') {
      const targetHash = `#/${tab}`;
      if (window.location.hash !== targetHash) {
        window.location.hash = targetHash;
      }
    }
  }

  function setMobileNavOpen(open: boolean) {
    mobileNavOpen = open;
  }

  function setTheme(next: ThemeMode) {
    theme = next;
    if (typeof document !== 'undefined') {
      document.documentElement.dataset.theme = next;
    }
    if (typeof window !== 'undefined') {
      window.localStorage.setItem(THEME_STORAGE_KEY, next);
    }
  }

  function toggleTheme() {
    setTheme(theme === 'dark' ? 'light' : 'dark');
  }

  function clearWsEvents() {
    wsEvents = [];
  }

  function selectDevice(id: string | null) {
    activeDeviceId = id;
    if (typeof window !== 'undefined') {
      if (id) {
        window.localStorage.setItem(ACTIVE_DEVICE_STORAGE_KEY, id);
      } else {
        window.localStorage.removeItem(ACTIVE_DEVICE_STORAGE_KEY);
      }
    }
    reconnectWs();
  }

  async function loadAppInfo() {
    try {
      const [info, health] = await Promise.allSettled([api.getAppInfo(), api.getHealth()]);
      if (info.status === 'fulfilled') appInfo = info.value;
      if (health.status === 'fulfilled') healthInfo = health.value;
    } catch {
      // Non-fatal on boot
    }
  }

  async function loadDevices() {
    devicesLoading = true;
    try {
      const list = await api.listDevices();
      devices = list;
      if (list.length === 0) {
        selectDeviceNoReconnect(null);
      } else if (!activeDeviceId || !list.some((d) => d.device_id === activeDeviceId)) {
        selectDeviceNoReconnect(list[0].device_id);
      }
    } catch (err) {
      addToast(
        'error',
        'Failed to load devices',
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      devicesLoading = false;
    }
  }

  function selectDeviceNoReconnect(id: string | null) {
    activeDeviceId = id;
    if (typeof window !== 'undefined') {
      if (id) {
        window.localStorage.setItem(ACTIVE_DEVICE_STORAGE_KEY, id);
      } else {
        window.localStorage.removeItem(ACTIVE_DEVICE_STORAGE_KEY);
      }
    }
  }

  function onWsEvent(listener: WsListener): () => void {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }

  function handleWsEnvelope(env: WsEnvelope) {
    wsEvents = [env, ...wsEvents].slice(0, 100);

    if (
      env.event === 'device.connected' ||
      env.event === 'device.disconnected' ||
      env.event === 'device.paired' ||
      env.event === 'device.logged_out'
    ) {
      devices = devices.map((d) => {
        if (d.device_id !== env.device_id) return d;
        const payload = env.payload ?? {};
        if (env.event === 'device.connected') {
          return {
            ...d,
            is_connected: true,
            jid: (payload.jid as string) || env.device_jid || d.jid,
          };
        }
        if (env.event === 'device.disconnected') {
          return { ...d, is_connected: false };
        }
        if (env.event === 'device.paired') {
          return {
            ...d,
            is_connected: true,
            is_logged_in: true,
            jid: (payload.jid as string) || env.device_jid || d.jid,
            ad_jid: (payload.ad_jid as string) || d.ad_jid,
            push_name: (payload.push_name as string) || d.push_name,
          };
        }
        if (env.event === 'device.logged_out') {
          return { ...d, is_connected: false, is_logged_in: false, jid: '', ad_jid: '' };
        }
        return d;
      });
    }

    for (const listener of listeners) {
      try {
        listener(env);
      } catch {
        // Isolate subscriber errors
      }
    }
  }

  function clearReconnectTimer() {
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
  }

  function closeWs() {
    wsGeneration += 1;
    manualClose = true;
    clearReconnectTimer();
    if (socket) {
      socket.close();
      socket = null;
    }
    wsState = 'disconnected';
  }

  function scheduleReconnect(gen: number) {
    clearReconnectTimer();
    if (manualClose || gen !== wsGeneration) return;
    const delay = Math.min(15000, 1000 * Math.pow(1.6, reconnectAttempt));
    reconnectAttempt += 1;
    reconnectTimer = setTimeout(() => {
      if (gen !== wsGeneration || manualClose) return;
      void connectWs();
    }, delay);
  }

  async function connectWs() {
    if (typeof window === 'undefined') return;
    const gen = ++wsGeneration;
    const targetDeviceId = activeDeviceId;
    clearReconnectTimer();
    if (socket && (socket.readyState === WebSocket.OPEN || socket.readyState === WebSocket.CONNECTING)) {
      socket.close();
      socket = null;
    }

    manualClose = false;
    wsState = 'connecting';

    let ticket = '';
    try {
      const ticketRes = await api.createWsTicket();
      ticket = ticketRes?.ticket ?? '';
    } catch {
      ticket = '';
    }

    if (gen !== wsGeneration || manualClose) return;

    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const params = new URLSearchParams();
    if (ticket) params.set('ticket', ticket);
    if (targetDeviceId) params.set('device_id', targetDeviceId);
    const query = params.toString();
    const url = `${proto}//${window.location.host}/ws${query ? `?${query}` : ''}`;

    try {
      const ws = new WebSocket(url);
      socket = ws;

      ws.onopen = () => {
        if (socket !== ws || gen !== wsGeneration) return;
        wsState = 'connected';
        reconnectAttempt = 0;
      };

      ws.onmessage = (msg) => {
        if (socket !== ws || gen !== wsGeneration) return;
        try {
          const parsed = JSON.parse(msg.data) as WsEnvelope;
          if (parsed && parsed.event) {
            handleWsEnvelope(parsed);
          }
        } catch {
          // Ignore non-JSON heartbeat frames
        }
      };

      ws.onerror = () => {
        if (socket !== ws || gen !== wsGeneration) return;
        wsState = 'disconnected';
      };

      ws.onclose = () => {
        if (socket !== ws || gen !== wsGeneration) return;
        socket = null;
        wsState = 'disconnected';
        if (!manualClose) {
          scheduleReconnect(gen);
        }
      };
    } catch {
      if (gen !== wsGeneration) return;
      wsState = 'disconnected';
      scheduleReconnect(gen);
    }
  }

  function reconnectWs() {
    closeWs();
    manualClose = false;
    reconnectAttempt = 0;
    void connectWs();
  }

  return {
    get activeTab() {
      return activeTab;
    },
    get theme() {
      return theme;
    },
    get mobileNavOpen() {
      return mobileNavOpen;
    },
    get devices() {
      return devices;
    },
    get devicesLoading() {
      return devicesLoading;
    },
    get activeDeviceId() {
      return activeDeviceId;
    },
    get activeDevice() {
      return activeDevice;
    },
    get appInfo() {
      return appInfo;
    },
    get healthInfo() {
      return healthInfo;
    },
    get wsState() {
      return wsState;
    },
    get wsEvents() {
      return wsEvents;
    },
    get toasts() {
      return toasts;
    },
    setTab,
    setTheme,
    toggleTheme,
    setMobileNavOpen,
    clearWsEvents,
    selectDevice,
    loadAppInfo,
    loadDevices,
    connectWs,
    reconnectWs,
    closeWs,
    onWsEvent,
    notifySuccess: (title: string, detail?: string) => addToast('success', title, detail),
    notifyError: (title: string, detail?: string) => addToast('error', title, detail),
    notifyInfo: (title: string, detail?: string) => addToast('info', title, detail),
    dismissToast,
  };
}

export const appStore = createStore();
