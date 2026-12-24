import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useSyncExternalStore } from "react";
import type { VoicePackAction, VoicePackSnapshot } from "../generated/contracts";
import { native } from "./useApplication";

let pack: VoicePackSnapshot | null = null;
const listeners = new Set<() => void>();
let subscription: Promise<() => void> | undefined;

function accept(next: VoicePackSnapshot) {
  if (pack && next.revision <= pack.revision) return;
  pack = next;
  for (const listener of listeners) listener();
}

export async function voicePack(action: VoicePackAction) {
  accept(await invoke<VoicePackSnapshot>("voice_pack", { action }));
}

function subscribe(listener: () => void) {
  if (!native || __MACOS__) return () => {};
  listeners.add(listener);
  if (!subscription) {
    subscription = listen<VoicePackSnapshot>("voice-pack-changed", ({ payload }) =>
      accept(payload),
    );
    void subscription.then(() => voicePack("inspect")).catch(() => undefined);
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      void subscription?.then((off) => off()).catch(() => undefined);
      subscription = undefined;
      pack = null;
    }
  };
}

export function useVoicePack() {
  return useSyncExternalStore(subscribe, () => pack);
}

// 进度更新只刷新设置，聊天记录只关心麦克风何时可用。
export function useVoiceReady() {
  return useSyncExternalStore(subscribe, () => pack?.status === "ready");
}
