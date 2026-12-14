import { invoke } from "@tauri-apps/api/core";
import { PhysicalPosition } from "@tauri-apps/api/dpi";
import { listen } from "@tauri-apps/api/event";
import { type DragDropEvent, getCurrentWebview } from "@tauri-apps/api/webview";
import { FileText, Folder, Paperclip, X } from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import type { DroppedAttachment } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { readDraft, writeDraft } from "../../state/localDraft";
import { errorMessage, native } from "../../state/useApplication";
import { discardImage, fileDataUrl, imageLimit, imageName, stageImage } from "./ChatImages";

export type Attachment = {
  id: string;
  name: string;
  body: string;
  directory?: boolean;
  reference?: boolean;
  preview?: string;
  imageId?: string;
  imageBytes?: number;
};

export const messageLimit = 20_000;

function attachmentText(file: Attachment) {
  if (file.imageId) return "";
  return `【附件：${file.name}】\n${file.body}\n【附件结束】`;
}

// 输入框只保存小尺寸预览。原图由本机数据库保管，发送时按附件标识取回。
async function thumbnail(url: string | null) {
  if (!url) return;
  try {
    const img = new Image();
    img.src = url;
    await img.decode();
    const ratio = Math.min(1, 200 / Math.max(img.naturalWidth, img.naturalHeight));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(img.naturalWidth * ratio));
    canvas.height = Math.max(1, Math.round(img.naturalHeight * ratio));
    const context = canvas.getContext("2d");
    if (!context) return;
    context.drawImage(img, 0, 0, canvas.width, canvas.height);
    return canvas.toDataURL("image/webp", 0.8);
  } catch {
    return;
  }
}

export function useAttachments(key: string, nativeImages = false) {
  const [items, setItems] = useState<Attachment[]>(() => readDraft<Attachment[]>(key) ?? []);
  const [reading, setReading] = useState(false);
  const previousKey = useRef(key);
  useEffect(() => {
    if (previousKey.current === key) return;
    if (writeDraft(key, items.length ? items : null)) {
      writeDraft(previousKey.current, null);
      previousKey.current = key;
    }
  }, [key, items]);
  function update(next: Attachment[]) {
    if (!writeDraft(key, next.length ? next : null) && next.length)
      throw Error(tr("本机草稿空间不足，请移除部分附件。"));
    setItems(next);
    for (const item of items)
      if (item.imageId && !next.some((v) => v.id === item.id))
        void discardImage(item.imageId).catch(() => {});
  }
  return {
    items,
    nativeImages,
    imageIds: items.flatMap((item) => (item.imageId ? [item.imageId] : [])),
    update,
    reading,
    setReading,
    body: (text: string) =>
      [text.trim(), ...items.map(attachmentText)].filter(Boolean).join("\n\n"),
  };
}
export function MessageAttachments({
  files,
  disabled,
  onError,
}: {
  files: Pick<
    ReturnType<typeof useAttachments>,
    "items" | "nativeImages" | "reading" | "update"
  > & { setReading: (value: boolean) => void };
  disabled: boolean;
  onError: (message: string) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  const working = useRef(false);
  const alive = useRef(false);
  const pasteFallback = useRef<number>(undefined);
  const [over, setOver] = useState(false);
  async function add(load: (items: Attachment[]) => Promise<void>) {
    if (disabled || working.current || files.reading) return;
    working.current = true;
    files.setReading(true);
    const additions: Attachment[] = [];
    let saved = false;
    try {
      await load(additions);
      if (!alive.current || additions.length === 0) return;
      const next = [...files.items, ...additions];
      if (next.filter((v) => v.imageId).length > 4) throw Error(tr("每条消息最多添加 4 张图片。"));
      if (next.reduce((sum, v) => sum + (v.imageBytes ?? 0), 0) > imageLimit * 2)
        throw Error(tr("本条消息的图片合计超过 16 MiB，请分次发送。"));
      if ([...next.map(attachmentText).filter(Boolean).join("\n\n")].length > messageLimit)
        throw Error(tr("附件合计超过 20,000 字，请分次添加。"));
      files.update(next);
      saved = true;
      onError("");
    } catch (e) {
      if (alive.current) onError(errorMessage(e));
    } finally {
      if (!saved)
        for (const item of additions) {
          if (item.imageId) void discardImage(item.imageId).catch(() => {});
        }
      working.current = false;
      if (alive.current) files.setReading(false);
    }
  }
  async function imageAttachment(name: string, url: string | null): Promise<Attachment> {
    if (!url) throw Error(tr("无法读取 {0}，请确认图片可访问且小于等于 8 MiB。", name));
    const preview = await thumbnail(url);
    if (!preview) throw Error(tr("{0} 无法解码，请选择有效的图片。", name));
    const image = await stageImage(name, url);
    return { ...image, id: image.imageId, name, body: "", preview };
  }

  function readOptions() {
    const existing = files.items.map(attachmentText).filter(Boolean).join("\n\n");
    return {
      nativeImages: files.nativeImages,
      budget: Math.max(0, messageLimit - [...existing].length),
    };
  }

  async function appendPaths(picked: DroppedAttachment[], additions: Attachment[]) {
    for (const item of picked) {
      const image = !item.directory && imageName.test(item.name);
      additions.push(
        files.nativeImages && image
          ? await imageAttachment(item.name, item.preview)
          : { ...item, id: crypto.randomUUID(), preview: await thumbnail(item.preview) },
      );
    }
  }

  async function appendFiles(picked: File[], additions: Attachment[]) {
    for (const file of picked) {
      const image = imageName.test(file.name) || /^image\/(png|jpeg|webp)$/.test(file.type);
      if (files.nativeImages && image) {
        if (file.size > imageLimit) throw Error(tr("{0} 超过单张图片 8 MiB 的限制。", file.name));
        additions.push(await imageAttachment(file.name, await fileDataUrl(file)));
        continue;
      }
      if (file.size > messageLimit * 4) throw Error(tr("{0} 超过单条消息的文本容量。", file.name));
      let body: string;
      try {
        body = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
      } catch {
        throw Error(tr("{0} 需要 UTF-8 文本格式。", file.name));
      }
      if (body.includes("\0")) throw Error(tr("{0} 是二进制文件，当前支持文本附件。", file.name));
      additions.push({ id: crypto.randomUUID(), name: file.name, body });
    }
  }

  const drop = useEffectEvent(async (event: DragDropEvent) => {
    if (!alive.current) return;
    const form = input.current?.closest("form");
    if (event.type === "leave" || disabled || working.current || !form) {
      setOver(false);
      return;
    }
    const { x, y } = event.position.toLogical(window.devicePixelRatio);
    const inside = form.contains(document.elementFromPoint(x, y));
    setOver(inside && event.type !== "drop");
    if (!inside || event.type !== "drop" || files.reading) return;
    await add(async (additions) => {
      const picked = await invoke<DroppedAttachment[]>("prepare_drop", {
        paths: event.paths,
        ...readOptions(),
      });
      await appendPaths(picked, additions);
    });
  });
  const paste = useEffectEvent((event: ClipboardEvent) => {
    window.clearTimeout(pasteFallback.current);
    if (disabled || working.current || files.reading || event.defaultPrevented) return;
    const data = event.clipboardData;
    const picked = Array.from(data?.files ?? []);
    const system = native && event.isTrusted;
    // 资源管理器复制的文件夹可能没有网页可见的 File。普通文字交给输入框处理。
    if (!picked.length && (!system || data?.types.includes("text/plain"))) return;
    event.preventDefault();
    void add(async (additions) => {
      const paths = system
        ? await invoke<DroppedAttachment[]>("prepare_clipboard", readOptions())
        : [];
      if (paths.length) await appendPaths(paths, additions);
      else await appendFiles(picked, additions);
    });
  });
  const pasteShortcut = useEffectEvent((event: KeyboardEvent) => {
    const target = event.target;
    if (
      !native ||
      !event.isTrusted ||
      event.repeat ||
      event.altKey ||
      !(target instanceof HTMLTextAreaElement) ||
      !(
        (event.ctrlKey && !event.shiftKey && event.key.toLowerCase() === "v") ||
        (event.shiftKey && !event.ctrlKey && event.key === "Insert")
      )
    )
      return;
    window.clearTimeout(pasteFallback.current);
    // 系统文件格式可能不会触发 paste 事件。让普通文字或图片先走 WebView 的粘贴事件。
    pasteFallback.current = window.setTimeout(() => {
      if (document.activeElement !== target) return;
      void add(async (additions) => {
        const paths = await invoke<DroppedAttachment[]>("prepare_clipboard", readOptions());
        await appendPaths(paths, additions);
      });
    }, 32);
  });
  useEffect(() => {
    alive.current = true;
    let listening = true;
    const composer = input.current?.closest("form");
    const onPaste = (event: Event) => paste(event as ClipboardEvent);
    const onKeyDown = (event: Event) => pasteShortcut(event as KeyboardEvent);
    composer?.addEventListener("paste", onPaste);
    composer?.addEventListener("keydown", onKeyDown);
    const hover = native
      ? getCurrentWebview().onDragDropEvent(({ payload }) => {
          if (listening && payload.type !== "drop") void drop(payload);
        })
      : null;
    const dropped = native
      ? listen<[string[], { x: number; y: number }]>(
          "composer-files-dropped",
          ({ payload: [paths, position] }) => {
            if (listening)
              void drop({ type: "drop", paths, position: new PhysicalPosition(position) });
          },
        )
      : null;
    return () => {
      alive.current = false;
      listening = false;
      window.clearTimeout(pasteFallback.current);
      composer?.removeEventListener("paste", onPaste);
      composer?.removeEventListener("keydown", onKeyDown);
      for (const stop of [hover, dropped]) void stop?.then((off) => off()).catch(() => {});
    };
  }, []);
  return (
    <div className="attachment-tools" data-drop-over={over || undefined}>
      {over && (
        <span className="attachment-drop-hint" role="status">
          <Folder size={18} />
          {tr("松开以添加文件或文件夹")}
        </span>
      )}
      <button
        type="button"
        className="icon-button"
        aria-label={files.nativeImages ? tr("添加文件或图片") : tr("添加文本附件")}
        title={tr("选择文件，也可拖入或粘贴文件、文件夹和图片")}
        disabled={disabled || files.reading}
        onClick={() => input.current?.click()}
      >
        <Paperclip size={17} />
      </button>
      {native && (
        <button
          type="button"
          className="icon-button"
          aria-label={tr("添加文件夹")}
          title={tr("添加文件夹及其中的图片")}
          disabled={disabled || files.reading}
          onClick={() =>
            void add(async (additions) => {
              const picked = await invoke<DroppedAttachment[]>(
                "pick_attachment_folder",
                readOptions(),
              );
              await appendPaths(picked, additions);
            })
          }
        >
          <Folder size={17} />
        </button>
      )}
      <input
        ref={input}
        type="file"
        multiple
        hidden
        onChange={(e) => {
          const picked = Array.from(e.target.files ?? []);
          e.target.value = "";
          if (picked.length) void add((additions) => appendFiles(picked, additions));
        }}
      />
    </div>
  );
}

export function AttachmentTray({
  files,
  disabled,
  imageLabel = tr("图片"),
}: {
  files: ReturnType<typeof useAttachments>;
  disabled: boolean;
  imageLabel?: string;
}) {
  if (!files.items.length) return null;
  return (
    <ul className="attachment-tray" aria-label={tr("待发送附件")}>
      {files.items.map((file) => (
        <li key={file.id} className="attachment-card" title={file.name}>
          <span className="attachment-art">
            {file.preview ? (
              <img alt={tr("{0} 缩略图", file.name)} src={file.preview} />
            ) : file.directory ? (
              <Folder size={21} />
            ) : (
              <FileText size={21} />
            )}
          </span>
          <span className="attachment-caption">
            <strong>{file.name}</strong>
            <small>
              {file.imageId
                ? imageLabel
                : file.directory
                  ? tr("文件夹")
                  : file.preview
                    ? tr("图片")
                    : tr("文件")}
              {file.reference && tr(" · 本机路径")}
            </small>
          </span>
          <button
            type="button"
            className="attachment-remove"
            disabled={disabled || files.reading}
            aria-label={tr("移除附件 {0}", file.name)}
            title={tr("移除 {0}", file.name)}
            onClick={() => files.update(files.items.filter((v) => v.id !== file.id))}
          >
            <X size={12} />
          </button>
        </li>
      ))}
    </ul>
  );
}
