import { Channel, invoke } from "@tauri-apps/api/core";
import { Check, LoaderCircle, Mic, X } from "lucide-react";
import { type RefObject, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { DictationEvent } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { useVoiceReady } from "../../state/voicePack";
import { insertDictation } from "./dictationText";

type Phase = "idle" | "starting" | "listening" | "finishing";

export function useDictation(
  composer: RefObject<HTMLTextAreaElement | null>,
  draftKey: string,
  enabled: boolean,
  setText: (value: string) => void,
  onError: (message: string) => void,
) {
  const ready = useVoiceReady();
  const [phase, setPhase] = useState<Phase>("idle");
  const [preview, setPreview] = useState<string>();
  const current = useRef<string | null>(null);
  const meter = useRef<HTMLSpanElement>(null);
  const active = phase !== "idle";
  const clear = useCallback(() => {
    current.current = null;
    setPreview(undefined);
    setPhase("idle");
  }, []);
  const stop = useCallback(
    (cancel: boolean) => {
      const id = current.current;
      if (!id) return;
      if (cancel) clear();
      else setPhase("finishing");
      void invoke("stop_dictation", { id, cancel }).catch((e) => {
        if (current.current === id) {
          setPhase("listening");
          onError(errorMessage(e));
        }
      });
    },
    [clear, onError],
  );

  const cancel = useCallback(() => stop(true), [stop]);
  // 在切换草稿的同一次提交中作废旧通道，迟到的转写不能写入新会话。
  useLayoutEffect(() => {
    if (!enabled || !ready || !draftKey) return;
    return cancel;
  }, [enabled, ready, draftKey, cancel]);
  useEffect(() => {
    if (!active) return;
    function cancelOnEscape(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      stop(true);
      composer.current?.focus();
    }
    function hide() {
      if (document.hidden) stop(true);
    }
    document.addEventListener("keydown", cancelOnEscape, true);
    document.addEventListener("visibilitychange", hide);
    window.addEventListener("blur", cancel);
    return () => {
      document.removeEventListener("keydown", cancelOnEscape, true);
      document.removeEventListener("visibilitychange", hide);
      window.removeEventListener("blur", cancel);
    };
  }, [active, cancel, composer, stop]);

  function start() {
    const field = composer.current;
    if (!field || !enabled || !ready || current.current) return;
    const { value, selectionStart, selectionEnd, maxLength } = field;
    // 恢复草稿后，未聚焦的文本框会报告默认的 0 位置。用户没放置光标时接在末尾。
    const append = document.activeElement !== field && selectionEnd === 0;
    const id = crypto.randomUUID();
    current.current = id;
    onError("");
    setPhase("starting");
    const insert = (text: string) =>
      insertDictation(
        value,
        append ? value.length : selectionStart,
        append ? value.length : selectionEnd,
        text,
        maxLength,
      );
    const events = new Channel<DictationEvent>((event) => {
      if (id !== current.current) return;
      if (event.type === "listening") {
        setPhase((p) => (p === "starting" ? "listening" : p));
        // 音量只改变这几根线，避免要求整段聊天记录跟随麦克风刷新。
        meter.current?.style.setProperty("--level", String(event.level));
        if (event.text !== null) setPreview(insert(event.text).text);
        return;
      }
      clear();
      if (event.type === "failed") return onError(errorMessage(event.error));
      if (event.text === null) return;
      if (!event.text.trim()) return onError(tr("没有听到清晰的语音，请重试。"));
      const next = insert(event.text);
      setText(next.text);
      if (next.clipped) onError(tr("已达到输入上限，仅保留能放入草稿的听写内容。"));
      requestAnimationFrame(() => {
        if (composer.current !== field || current.current || document.hidden) return;
        field.focus();
        field.setSelectionRange(next.cursor, next.cursor);
      });
    });
    void invoke("start_dictation", { id, events }).catch((e) => {
      if (id !== current.current) return;
      clear();
      onError(errorMessage(e));
    });
  }

  const status =
    phase === "starting"
      ? tr("正在准备…")
      : phase === "finishing"
        ? tr("正在转写…")
        : tr("正在听写…");
  const waiting = phase === "starting" || phase === "finishing";
  const label = waiting ? status : active ? tr("完成听写") : tr("开始听写");
  return {
    active,
    preview,
    cancel,
    button: ready && enabled && (
      <div className="dictation" data-active={active || undefined}>
        {active && (
          <>
            <button
              type="button"
              title={tr("取消听写（Esc）")}
              aria-label={tr("取消听写（Esc）")}
              onClick={() => stop(true)}
            >
              <X size={15} />
            </button>
            <span
              className="dictation-meter"
              ref={meter}
              role="status"
              aria-label={status}
              title={status}
            >
              <i />
              <i />
              <i />
              <i />
              <i />
            </span>
          </>
        )}
        <button
          type="button"
          aria-label={label}
          title={label}
          disabled={waiting}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => (active ? stop(false) : start())}
        >
          {waiting ? (
            <LoaderCircle className="dictation-wait" size={16} />
          ) : active ? (
            <Check size={17} />
          ) : (
            <Mic size={17} strokeWidth={1.7} />
          )}
        </button>
      </div>
    ),
  };
}
