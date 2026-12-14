// 草稿只在本机 WebView 保存，发送或正式保存后清除，不进入模型请求和会话索引。
export function readDraft<T>(key: string): T | null {
  try {
    const raw = localStorage.getItem(`hanabi.draft.${key}`);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

export function writeDraft(key: string, value: unknown): boolean {
  try {
    if (value == null) localStorage.removeItem(`hanabi.draft.${key}`);
    else localStorage.setItem(`hanabi.draft.${key}`, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}
