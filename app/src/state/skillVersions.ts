import type { ExtensionEntry } from "../generated/contracts";

export function skillVersionLabel(
  skill: ExtensionEntry,
  installed: readonly ExtensionEntry[],
): string {
  const sameVersion = installed.some(
    (other) =>
      other.kind === "skill" &&
      other.id !== skill.id &&
      other.name === skill.name &&
      other.version === skill.version,
  );
  // 同名清单可能沿用相同的自报版本。此时附上内容编号便于区分。
  return sameVersion
    ? `${skill.version} · ${skill.id.split(":").at(-1)?.slice(0, 10)}`
    : skill.version;
}
