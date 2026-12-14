import { listen, type UnlistenFn } from "@tauri-apps/api/event";

const observers = new Set<(id: string) => void>();
let subscription: Promise<UnlistenFn> | undefined;

// 多个面板共用一个桌面监听。会话过滤、刷新节流和卸载仍各自独立。
export function chatChanges(session?: string) {
  return async (notify: () => void) => {
    const handler = (id: string) => {
      if (session === undefined || id === session) notify();
    };
    observers.add(handler);
    subscription ??= listen<string>("chat-changed", ({ payload }) => {
      for (const receive of observers) receive(payload);
    });
    try {
      const stop = await subscription;
      return () => {
        if (observers.delete(handler) && !observers.size) {
          subscription = undefined;
          stop();
        }
      };
    } catch (error) {
      observers.delete(handler);
      subscription = undefined;
      throw error;
    }
  };
}

export function coalesceReads(read: () => Promise<void>) {
  let reading: Promise<void> | undefined;
  let scheduled: Promise<void> | undefined;
  let disposed = false;

  function start() {
    scheduled = undefined;
    if (disposed) return;
    reading = Promise.resolve()
      .then(read)
      .finally(() => {
        reading = undefined;
      });
    return reading;
  }

  return {
    refresh() {
      if (disposed) return Promise.resolve();
      // 读完本次请求对应的快照即可交还控制，后续通知共用下一次读取。
      scheduled ??= (reading ?? Promise.resolve()).then(start, start);
      return scheduled;
    },
    dispose() {
      disposed = true;
    },
  };
}

// 先订阅再首读，避免两者之间丢失变更。仅在任务活跃、读取失败或订阅失败时轮询。
export function watchChanges<T>({
  subscribe,
  read,
  update,
  onError,
  delay = 0,
  pollDelay = 5000,
}: {
  subscribe: (notify: () => void) => Promise<() => void>;
  read: () => Promise<T>;
  update: (result: T) => boolean;
  onError: (error: unknown) => void;
  delay?: number;
  pollDelay?: number;
}) {
  let disposed = false;
  let stop: (() => void) | undefined;
  let scheduled: number | undefined;
  let poll: number | undefined;
  const reads = coalesceReads(async () => {
    window.clearTimeout(poll);
    let active = true;
    try {
      const result = await read();
      if (!disposed) active = update(result);
    } catch (error) {
      if (!disposed) onError(error);
    }
    if (!disposed && (active || !stop)) {
      poll = window.setTimeout(() => {
        if (!document.hidden) void refresh();
      }, pollDelay);
    }
  });
  function refresh() {
    window.clearTimeout(scheduled);
    scheduled = undefined;
    return reads.refresh();
  }
  function notify() {
    if (disposed || document.hidden || scheduled !== undefined) return;
    scheduled = window.setTimeout(refresh, delay);
  }
  void subscribe(notify).then(
    (unlisten) => {
      if (disposed) return unlisten();
      stop = unlisten;
      void refresh();
    },
    () => void refresh(),
  );
  window.addEventListener("focus", notify);
  document.addEventListener("visibilitychange", notify);
  return {
    refresh,
    notify,
    dispose() {
      disposed = true;
      reads.dispose();
      stop?.();
      window.clearTimeout(scheduled);
      window.clearTimeout(poll);
      window.removeEventListener("focus", notify);
      document.removeEventListener("visibilitychange", notify);
    },
  };
}
