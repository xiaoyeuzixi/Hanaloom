import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate } from "node:timers/promises";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { chatChanges, coalesceReads, watchChanges } from "../app/src/state/coalesceReads.ts";

test("慢读取期间的百次变更合并为一次后继读取，原结果仍能交付", async () => {
  const first = Promise.withResolvers();
  const second = Promise.withResolvers();
  let calls = 0;
  const reads = coalesceReads(() => (++calls === 1 ? first : second).promise);
  const initial = reads.refresh();
  await setImmediate();
  const later = Array.from({ length: 100 }, () => reads.refresh());
  await setImmediate();
  assert.equal(calls, 1);
  first.resolve();
  await initial;
  await setImmediate();
  assert.equal(calls, 2);
  second.resolve();
  await Promise.all(later);
  assert.equal(calls, 2);
});

function browser(t) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  globalThis.window = Object.assign(new EventTarget(), { setTimeout, clearTimeout, crypto });
  globalThis.document = Object.assign(new EventTarget(), { hidden: false });
  t.after(() => {
    delete globalThis.window;
    delete globalThis.document;
  });
  return async (ms) => {
    t.mock.timers.tick(ms);
    await setImmediate();
  };
}

test("多面板共用一个事件监听，分别过滤会话，最后一个关闭才释放", async (t) => {
  browser(t);
  mockIPC(assert.fail, { shouldMockEvents: true });
  const received = [];
  const [first, second, all] = await Promise.all(
    ["A", "B", undefined].map((id) => chatChanges(id)(() => received.push(id))),
  );
  assert.equal(window.__TAURI_INTERNALS__.callbacks.size, 1);
  await emit("chat-changed", "A");
  first();
  first();
  await emit("chat-changed", "A");
  all();
  await emit("chat-changed", "B");
  second();
  assert.deepEqual(received, ["A", undefined, undefined, "B"]);
  assert.equal(window.__TAURI_INTERNALS__.callbacks.size, 0);
  const reopen = await chatChanges("B")(() => received.push("重新打开"));
  await emit("chat-changed", "B");
  assert.equal(received.at(-1), "重新打开");
  reopen();
  clearMocks();
});

test("订阅后空闲不轮询，活动时补读，后台积压恢复前台后只读一次", async (t) => {
  const tick = browser(t);
  let calls = 0;
  let active = false;
  let notify;
  const reads = watchChanges({
    subscribe: async (callback) => {
      notify = callback;
      return () => {};
    },
    read: async () => ++calls,
    update: () => active,
    onError: assert.fail,
    delay: 100,
  });
  await tick(0);
  await tick(15000);
  assert.equal(calls, 1);
  active = true;
  for (let i = 0; i < 100; i++) notify();
  await tick(100);
  assert.equal(calls, 2);
  await tick(5000);
  assert.equal(calls, 3);
  document.hidden = true;
  notify();
  await tick(10000);
  assert.equal(calls, 3);
  document.hidden = false;
  document.dispatchEvent(new Event("visibilitychange"));
  window.dispatchEvent(new Event("focus"));
  await tick(100);
  assert.equal(calls, 4);
  reads.dispose();
  notify();
  await tick(15000);
  assert.equal(calls, 4);
});

test("订阅失败仍读取并轮询，切换会话后不再交付旧数据", async (t) => {
  const tick = browser(t);
  const pending = Promise.withResolvers();
  const received = [];
  let calls = 0;
  const reads = watchChanges({
    subscribe: async () => {
      throw new Error("事件不可用");
    },
    read: async () => (++calls === 1 ? "first" : pending.promise),
    update: (value) => {
      received.push(value);
      return false;
    },
    onError: assert.fail,
  });
  await tick(0);
  await tick(5000);
  assert.equal(calls, 2);
  reads.dispose();
  pending.resolve("old");
  await tick(15000);
  assert.deepEqual(received, ["first"]);
});
