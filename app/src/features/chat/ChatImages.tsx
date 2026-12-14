import { invoke, isTauri } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import type { ChatImage } from "../../generated/contracts";
import { tr } from "../../i18n.ts";

export const imageName = /\.(png|jpe?g|webp)$/i;
export const imageLimit = 8 * 1024 * 1024;
let cleanup: Promise<void> | undefined;

export function restoreImageDrafts() {
  // 所有新增图片等到这次清点完成，避免把正在添加、尚未写入草稿的图片当成遗留文件。
  cleanup ??= (async () => {
    if (!isTauri()) return;
    const keep: string[] = [];
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (!key?.startsWith("hanabi.draft.") || !key.endsWith(".files")) continue;
      const saved = JSON.parse(localStorage.getItem(key) ?? "[]") as { imageId?: string }[];
      for (const item of saved) if (item.imageId) keep.push(item.imageId);
    }
    await invoke("clean_draft_images", { keep });
  })().catch(() => {
    /* 无法完整读取草稿时，保留其图片。 */
  });
  return cleanup;
}

export function fileDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error(tr("无法读取图片，请重新选择。")));
    reader.readAsDataURL(file);
  });
}

export async function stageImage(name: string, url: string) {
  await restoreImageDrafts();
  const encoded = url.slice(url.indexOf(",") + 1);
  const image = await invoke<ChatImage>("stage_chat_image", { name, encoded });
  return {
    imageId: image.id,
    imageBytes: (encoded.length / 4) * 3 - (encoded.match(/=*$/)?.[0].length ?? 0),
  };
}

export function discardImage(id: string) {
  return invoke("discard_chat_image", { id });
}

export function SentImages({ runId, images }: { runId: string; images: ChatImage[] }) {
  if (!images.length) return null;
  return (
    <div className="sent-images">
      {images.map((image) => (
        <SentImage key={image.id} runId={runId} image={image} />
      ))}
    </div>
  );
}

function SentImage({ runId, image }: { runId: string; image: ChatImage }) {
  const element = useRef<HTMLElement>(null);
  const [src, setSrc] = useState("");
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const target = element.current;
    if (!target) return;
    let active = true;
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (!entry?.isIntersecting) return;
        observer.disconnect();
        void invoke<string>("read_chat_image", { runId, id: image.id })
          .then((url) => {
            if (active) setSrc(url);
          })
          .catch(() => {
            if (active) setFailed(true);
          });
      },
      { rootMargin: "160px" },
    );
    observer.observe(target);
    return () => {
      active = false;
      observer.disconnect();
    };
  }, [runId, image.id]);
  return (
    <figure className="sent-image" ref={element}>
      {src && <img src={src} alt={image.name} />}
      <figcaption>
        {image.name}
        {failed && tr(" · 读取失败")}
      </figcaption>
    </figure>
  );
}
