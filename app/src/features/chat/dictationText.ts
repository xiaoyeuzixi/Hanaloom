// textarea 的光标、选区和 maxLength 都以 UTF-16 码元计数。
export function insertDictation(
  draft: string,
  start: number,
  end: number,
  speech: string,
  limit: number,
) {
  const left = draft.slice(0, start);
  const right = draft.slice(end);
  const trimmed = speech.trim().replace(/([，。！？；：、]) +(?=\p{Script=Han})/gu, "$1");
  const space = (a: string, b: string) =>
    /[a-z0-9.,!?]$/i.test(a) && /^[a-z0-9]/i.test(b) ? " " : "";
  const requested = space(left, trimmed) + trimmed + space(trimmed, right);
  const available = Math.max(0, limit - left.length - right.length);
  const added = requested.slice(0, available).replace(/[\uD800-\uDBFF]$/, "");
  if (!added.trim()) return { text: draft, cursor: end, clipped: !!trimmed };
  return {
    text: left + added + right,
    cursor: start + added.length,
    clipped: added.length < requested.length,
  };
}
