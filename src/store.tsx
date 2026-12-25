import type { ShoppingForecast } from "./domain/shopping";
import {
  createContext,
  useCallback,
  useContext,
  useState,
  useEffect,
  useMemo,
  useRef,
  type ReactNode,
} from "react";
import { weekOf, type DemoState, type Recipe } from "./model";
import { demoClock, systemClock, type Clock } from "./domain/clock";
import { demoClient } from "./services/demoClient";
import { preferencesOf, type AppPreferences } from "./domain/preferences";
import {
  kitchenClient,
  nativeMode,
  emptyState,
  errorMessage,
  type KitchenCommand,
  type KitchenClient,
} from "./services/kitchenClient";

const LIGHT_COMMANDS = new Set<KitchenCommand["type"]>([
  "favorite",
  "inspiration",
  "set_seasoning",
  "remove_seasoning",
  "set_stock_level",
  "change_lot",
  "remove_plan",
  "set_week_meal",
  "purchase_level_shopping",
  "save_shopping_memo",
]);

const OPTIMISTIC_COMMANDS = new Set<KitchenCommand["type"]>([
  "favorite",
  "inspiration",
  "set_seasoning",
  "remove_seasoning",
  "set_stock_level",
  "change_lot",
  "remove_plan",
  "set_week_meal",
]);

const INVENTORY_NOTICE_COMMANDS = new Set<KitchenCommand["type"]>([
  "edit_level_lot",
  "set_stock_level",
  "receive_level_lot",
  "purchase_level_shopping",
  "complete_level_cooking",
  "undo",
  "edit_lot",
  "delete_lot",
  "classify_inventory",
  "complete_cooking",
  "undo_cooking",
  "change_lot",
  "undo_inventory",
  "reverse_inventory_event",
  "purchase_shopping",
  "receive_lot",
  "receive_shopping",
]);

interface OptimisticOverlay {
  id: number;
  apply: (s: DemoState) => DemoState;
}

interface Store {
  preferences: AppPreferences;
  savePreferences: (preferences: AppPreferences) => Promise<boolean>;
  recipeHistory: (recipeId: string) => Promise<Recipe[]>;
  forecast?: ShoppingForecast;
  forecastError: string;
  forecastLoading: boolean;
  reloadForecast: () => void;
  state: DemoState;
  today: string;
  persistent: boolean;
  ready: boolean;
  busy: boolean;
  saving: boolean;
  loadError: string;
  reload: () => Promise<boolean>;
  update: (fn: (s: DemoState) => DemoState, message?: string) => void;
  mutate: (
    command: KitchenCommand,
    fn: (s: DemoState) => DemoState,
    message: string,
  ) => Promise<boolean>;
  undo: () => void;
  canUndo: boolean;
  notify: (text: string) => void;
  weekStart: string;
  setWeekStart: (day: string) => void;
}

interface NoticeStore {
  notice: string;
  notify: (text: string) => void;
}

const Context = createContext<Store | null>(null);
const NoticeContext = createContext<NoticeStore | null>(null);

function chainCommandRevision(
  command: KitchenCommand,
  revChain: Map<string, string>,
  lotVersionChain: Map<string, number>,
): KitchenCommand {
  const resolveRevision = (rev: string) => {
    let cur = rev;
    let steps = 0;
    while (revChain.has(cur) && steps < 20) {
      cur = revChain.get(cur)!;
      steps++;
    }
    return cur;
  };
  if (
    command.type === "set_seasoning" ||
    command.type === "remove_seasoning"
  ) {
    const nextRev = resolveRevision(command.expected_revision);
    if (nextRev !== command.expected_revision)
      return { ...command, expected_revision: nextRev };
  }
  if (command.type === "change_lot") {
    const key = `${command.lot_id}:${command.expected_version}`;
    let ver = command.expected_version;
    let steps = 0;
    while (lotVersionChain.has(`${command.lot_id}:${ver}`) && steps < 20) {
      ver = lotVersionChain.get(`${command.lot_id}:${ver}`)!;
      steps++;
    }
    if (ver !== command.expected_version && lotVersionChain.has(key))
      return { ...command, expected_version: ver };
  }
  if (command.type === "set_stock_level") {
    const { lot_id, expected_version } = command.change;
    let ver = expected_version;
    let steps = 0;
    while (lotVersionChain.has(`${lot_id}:${ver}`) && steps < 20) {
      ver = lotVersionChain.get(`${lot_id}:${ver}`)!;
      steps++;
    }
    if (ver !== expected_version)
      return {
        ...command,
        change: { ...command.change, expected_version: ver },
      };
  }
  return command;
}

export function DemoProvider({
  children,
  client = nativeMode ? kitchenClient : undefined,
  clock = client ? systemClock : demoClock,
}: {
  children: ReactNode;
  client?: KitchenClient;
  clock?: Clock;
}) {
  const persistent = !!client;
  const [today, setToday] = useState(() => clock.today());
  const [weekStart, setWeekStart] = useState(() => weekOf(clock.today()));
  const [history, setHistory] = useState<DemoState[]>(() => [
    persistent ? emptyState() : demoClient.load(),
  ]);
  const [optimistics, setOptimistics] = useState<OptimisticOverlay[]>([]);
  const [ready, setReady] = useState(!persistent);
  const [busy, setBusy] = useState(false);
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [notification, setNotification] = useState({ text: "", revision: 0 });
  const inFlight = useRef(false);
  const operationTail = useRef<Promise<void>>(Promise.resolve());
  const queuedWrites = useRef(0);
  const backgroundWrites = useRef(0);
  const savingTimer = useRef<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );
  const nextOptimisticId = useRef(1);
  const localRevChain = useRef(new Map<string, string>());
  const localLotVersionChain = useRef(new Map<string, number>());

  const serverCurrent = history[history.length - 1];
  const serverRef = useRef(serverCurrent);
  serverRef.current = serverCurrent;

  const acquireOperation = useCallback(async () => {
    const previous = operationTail.current;
    let release!: () => void;
    operationTail.current = new Promise<void>((resolve) => {
      release = resolve;
    });
    await previous;
    inFlight.current = true;
    return () => {
      inFlight.current = false;
      release();
    };
  }, []);

  const pending = useRef<{ key: string; id: string } | null>(null);
  const refreshRequired = useRef(false);
  const [forecastState, setForecastState] = useState<{
    key: string;
    value?: ShoppingForecast;
    error: string;
  }>({ key: "", error: "" });
  const [forecastRefresh, setForecastRefresh] = useState(0);

  const current = useMemo(
    () => optimistics.reduce((acc, item) => item.apply(acc), serverCurrent),
    [serverCurrent, optimistics],
  );

  const forecastKey = `${weekStart}|${today}|${serverCurrent.dataRevision}|${forecastRefresh}`;
  useEffect(() => {
    if (!client?.shopping || !ready) return;
    let alive = true;
    client
      .shopping(weekStart)
      .then((value) => {
        if (
          !value ||
          value.weekStart !== weekStart ||
          !Array.isArray(value.items)
        )
          throw new Error("invalid forecast");
        if (alive) setForecastState({ key: forecastKey, value, error: "" });
      })
      .catch((error) => {
        if (alive)
          setForecastState({ key: forecastKey, error: errorMessage(error) });
      });
    return () => {
      alive = false;
    };
  }, [client, ready, weekStart, forecastKey]);

  const forecast =
    forecastState.key === forecastKey
      ? forecastState.value
      : forecastState.value?.weekStart === weekStart
        ? forecastState.value
        : undefined;
  const forecastError =
    forecastState.key === forecastKey ? forecastState.error : "";
  const forecastLoading = persistent && !forecast && !forecastError;

  const state = useMemo(() => ({ ...current, today }), [current, today]);
  const preferences = useMemo(
    () => preferencesOf(state.preferences),
    [state.preferences],
  );

  const notify = useCallback((text: string) => {
    setNotification((n) => ({ text, revision: n.revision + 1 }));
  }, []);

  const reload = useCallback(
    async (clearLocalChains = false) => {
      if (!client) return true;
      try {
        const next = await client.load();
        if (clearLocalChains) {
          localRevChain.current.clear();
          localLotVersionChain.current.clear();
        }
        serverRef.current = next;
        setHistory([next]);
        setReady(true);
        setLoadError("");
        refreshRequired.current = false;
        return true;
      } catch (error) {
        setLoadError(errorMessage(error));
        return false;
      }
    },
    [client],
  );

  useEffect(() => {
    let alive = true;
    if (client)
      client
        .load()
        .then((next) => {
          if (alive) {
            serverRef.current = next;
            setHistory([next]);
            setReady(true);
            setLoadError("");
          }
        })
        .catch((error) => {
          if (alive) setLoadError(errorMessage(error));
        });
    return () => {
      alive = false;
    };
  }, [client]);

  useEffect(() => {
    if (!nativeMode || client !== kitchenClient || !ready) return;
    let alive = true;
    let stop: (() => void) | undefined;
    let stopSteward: (() => void) | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = () => {
      if (!alive) return;
      if (inFlight.current) {
        timer = setTimeout(refresh, 100);
        return;
      }
      void (async () => {
        const release = await acquireOperation();
        try {
          if (!alive) return;
          const next = await client.load();
          if (alive) {
            localRevChain.current.clear();
            localLotVersionChain.current.clear();
            serverRef.current = next;
            setHistory([next]);
            setLoadError("");
          }
        } catch (error) {
          if (alive) setLoadError(errorMessage(error));
        } finally {
          release();
        }
      })();
    };
    window.addEventListener("chefish:sync-data", refresh);
    void import("./services/steward")
      .then(({ startStewardEvents }) => startStewardEvents())
      .then((unlisten) => {
        if (alive) stopSteward = unlisten;
        else unlisten();
      })
      .catch(() => {});
    void import("./services/syncRuntime").then(({ syncRuntime }) => {
      if (alive) stop = syncRuntime.start();
    });
    return () => {
      alive = false;
      stop?.();
      stopSteward?.();
      clearTimeout(timer);
      window.removeEventListener("chefish:sync-data", refresh);
    };
  }, [client, ready, acquireOperation]);

  useEffect(() => {
    const check = () => {
      const next = clock.today();
      if (next !== today) {
        setWeekStart((viewed) =>
          viewed === weekOf(today) ? weekOf(next) : viewed,
        );
        setToday(next);
      }
    };
    const timer = setInterval(check, 30000);
    window.addEventListener("focus", check);
    return () => {
      clearInterval(timer);
      window.removeEventListener("focus", check);
    };
  }, [clock, today]);

  useEffect(() => {
    if (!notification.text) return;
    const timer = setTimeout(
      () => setNotification((n) => ({ ...n, text: "" })),
      5000,
    );
    return () => clearTimeout(timer);
  }, [notification]);

  useEffect(() => () => clearTimeout(savingTimer.current), []);

  const update = useCallback(
    (fn: (s: DemoState) => DemoState, message = "演示数据已更新，可撤销") => {
      if (persistent) {
        notify("此操作尚未接入本地数据库，本次未保存。");
        return;
      }
      setHistory((h) => {
        const next = demoClient.update(h[h.length - 1], fn);
        return next === h[h.length - 1] ? h : [...h.slice(-49), next];
      });
      if (message) notify(message);
    },
    [persistent, notify],
  );

  const mutate = useCallback(
    async (
      command: KitchenCommand,
      fn: (s: DemoState) => DemoState,
      message: string,
    ) => {
      const successMessage = INVENTORY_NOTICE_COMMANDS.has(command.type)
        ? message
        : "";
      if (!client) {
        update(fn, successMessage);
        return true;
      }
      if (!ready) {
        notify("厨房尚未加载完成，请加载后重试。");
        return false;
      }

      const isLight = LIGHT_COMMANDS.has(command.type);
      const isOptimistic = OPTIMISTIC_COMMANDS.has(command.type);
      let optimisticId: number | null = null;
      if (isOptimistic) {
        optimisticId = nextOptimisticId.current++;
        setOptimistics((prev) => [...prev, { id: optimisticId!, apply: fn }]);
      }

      const dropOptimistic = () => {
        if (optimisticId !== null) {
          const id = optimisticId;
          setOptimistics((prev) => prev.filter((item) => item.id !== id));
          optimisticId = null;
        }
      };

      if (isLight) {
        backgroundWrites.current += 1;
        if (backgroundWrites.current === 1) {
          clearTimeout(savingTimer.current);
          savingTimer.current = setTimeout(() => {
            if (backgroundWrites.current > 0) setSaving(true);
          }, 350);
        }
      } else {
        queuedWrites.current += 1;
        setBusy(true);
      }

      const release = await acquireOperation();
      try {
        if (refreshRequired.current && !(await reload(true))) {
          dropOptimistic();
          notify("上次写入已提交，但读取失败；请先重试加载。");
          return false;
        }
        const effectiveCommand = chainCommandRevision(
          command,
          localRevChain.current,
          localLotVersionChain.current,
        );
        const prevRev = serverRef.current.dataRevision;
        const prevLotVersions = new Map(
          serverRef.current.lots.map((l) => [l.id, l.version ?? 1]),
        );

        const key = JSON.stringify(effectiveCommand);
        const request =
          pending.current?.key === key
            ? pending.current
            : { key, id: crypto.randomUUID() };
        pending.current = request;
        const changed = await client.execute(effectiveCommand, request.id);
        window.dispatchEvent(new Event("chefish:sync-wake"));
        pending.current = null;

        if (
          effectiveCommand.type === "change_lot" &&
          changed &&
          changed.baseRevision === prevRev
        ) {
          if (prevRev && changed.dataRevision && prevRev !== changed.dataRevision)
            localRevChain.current.set(prevRev, changed.dataRevision);
          for (const l of changed.lots) {
            const oldVer = prevLotVersions.get(l.id);
            if (oldVer !== undefined && l.version && l.version !== oldVer)
              localLotVersionChain.current.set(`${l.id}:${oldVer}`, l.version);
          }
          const nextState: DemoState = {
            ...serverRef.current,
            lots: changed.lots,
            inventoryEvents: changed.inventoryEvents,
            dataRevision: changed.dataRevision,
            undo: changed.undo,
          };
          serverRef.current = nextState;
          setHistory([nextState]);
          dropOptimistic();
          refreshRequired.current = false;
          return true;
        }

        refreshRequired.current = true;
        if (!(await reload(false))) {
          dropOptimistic();
          notify(
            "已写入本地数据库，但界面读取失败。请重试加载，不要重复提交。",
          );
          // The transaction committed: close its form instead of offering a duplicate submit.
          return true;
        }
        const nextRev = serverRef.current.dataRevision;
        if (prevRev && nextRev && prevRev !== nextRev)
          localRevChain.current.set(prevRev, nextRev);
        for (const l of serverRef.current.lots) {
          const oldVer = prevLotVersions.get(l.id);
          if (oldVer !== undefined && l.version && l.version !== oldVer)
            localLotVersionChain.current.set(`${l.id}:${oldVer}`, l.version);
        }
        dropOptimistic();
        if (successMessage) notify(successMessage);
        return true;
      } catch (error) {
        dropOptimistic();
        if (
          error &&
          typeof error === "object" &&
          "code" in error &&
          error.code === "STALE_REVISION"
        )
          await reload(true);
        notify(errorMessage(error));
        return false;
      } finally {
        release();
        if (isLight) {
          backgroundWrites.current -= 1;
          if (backgroundWrites.current <= 0) {
            backgroundWrites.current = 0;
            clearTimeout(savingTimer.current);
            setSaving(false);
          }
        } else {
          queuedWrites.current -= 1;
          setBusy(queuedWrites.current > 0);
        }
      }
    },
    [client, ready, update, notify, acquireOperation, reload],
  );

  const undo = useCallback(() => {
    if (persistent) {
      if (serverRef.current.undo && !busy)
        void mutate(
          { type: "undo", operation_id: serverRef.current.undo.operationId },
          (s) => s,
          `已撤销${serverRef.current.undo.label}`,
        );
      return;
    }
    setHistory((h) => (h.length > 1 ? h.slice(0, -1) : h));
    notify("已撤销上一步演示变更");
  }, [persistent, busy, mutate, notify]);

  const savePreferences = useCallback(
    async (next: AppPreferences) => {
      next = preferencesOf(next);
      if (!client) {
        update(
          (s) => ({ ...s, preferences: next }),
          "设置已保存到当前演示会话",
        );
        return true;
      }
      if (!ready) return false;
      queuedWrites.current += 1;
      setBusy(true);
      const release = await acquireOperation();
      try {
        if (!client.savePreferences)
          throw new Error("当前客户端不支持保存设置");
        await client.savePreferences(next);
        window.dispatchEvent(new Event("chefish:sync-wake"));
        if (!(await reload(true)))
          notify("设置已保存，但界面读取失败，请重试加载。");
        return true;
      } catch (error) {
        notify(errorMessage(error));
        return false;
      } finally {
        release();
        queuedWrites.current -= 1;
        setBusy(queuedWrites.current > 0);
      }
    },
    [client, ready, update, acquireOperation, reload, notify],
  );

  const recipeHistory = useCallback(
    async (recipeId: string) => {
      if (client) {
        if (!client.recipeHistory)
          throw new Error("无法读取菜谱版本，请重试。");
        return client.recipeHistory(recipeId);
      }
      const s = serverRef.current;
      const rows = [
        ...(s.recipeHistory ?? []),
        ...s.recipes,
        ...(s.archivedRecipes ?? []),
      ].filter((r) => r.id === recipeId);
      return [
        ...new Map(rows.map((r) => [r.revisionId ?? "initial", r])).values(),
      ].sort((a, b) => (b.revisionNumber ?? 1) - (a.revisionNumber ?? 1));
    },
    [client],
  );

  const reloadForecast = useCallback(() => setForecastRefresh((n) => n + 1), []);

  const canUndo = persistent ? !!serverCurrent.undo : history.length > 1;

  const storeValue = useMemo<Store>(
    () => ({
      preferences,
      savePreferences,
      recipeHistory,
      forecast,
      forecastError,
      forecastLoading,
      reloadForecast,
      state,
      today,
      persistent,
      ready,
      busy,
      saving,
      loadError,
      reload: () => reload(true),
      update,
      mutate,
      undo,
      canUndo,
      notify,
      weekStart,
      setWeekStart,
    }),
    [
      preferences,
      savePreferences,
      recipeHistory,
      forecast,
      forecastError,
      forecastLoading,
      reloadForecast,
      state,
      today,
      persistent,
      ready,
      busy,
      saving,
      loadError,
      reload,
      update,
      mutate,
      undo,
      canUndo,
      notify,
      weekStart,
    ],
  );

  const noticeValue = useMemo<NoticeStore>(
    () => ({ notice: notification.text, notify }),
    [notification.text, notify],
  );

  return (
    <Context.Provider value={storeValue}>
      <NoticeContext.Provider value={noticeValue}>
        {children}
      </NoticeContext.Provider>
    </Context.Provider>
  );
}

export function useDemo() {
  const value = useContext(Context);
  if (!value) throw new Error("Kitchen provider required");
  return value;
}

export function useNotice() {
  const value = useContext(NoticeContext);
  if (!value) throw new Error("Kitchen provider required");
  return value;
}
