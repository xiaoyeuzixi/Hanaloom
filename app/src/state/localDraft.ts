// 只迁移应用自己的键。新键已存在或写入失败时，原值仍可恢复。
export function migratePreferences(storage: Storage) {
  const keys = Object.keys(storage).filter((key) =>
    /^hanabi\.(draft\.|last-theme$|last-language$|usage-tour\.seen$|workspace\.width$)/.test(key),
  );
  for (const key of keys) {
    const next = key.replace(/^hanabi\./, "hanaloom.");
    const value = storage.getItem(key);
    if (value === null || storage.getItem(next) !== null) continue;
    storage.setItem(next, value);
    storage.removeItem(key);
  }
}

// 草稿只在本机 WebView 保存，发送或正式保存后清除，不进入模型请求和会话索引。
export function readDraft<T>(key: string): T | null {
  try {
    const raw = localStorage.getItem(`hanaloom.draft.${key}`);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

export function writeDraft(key: string, value: unknown): boolean {
  try {
    if (value == null) localStorage.removeItem(`hanaloom.draft.${key}`);
    else localStorage.setItem(`hanaloom.draft.${key}`, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}
