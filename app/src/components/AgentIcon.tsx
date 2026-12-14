import "./agent-icon.css";

const files = import.meta.glob<string>("../assets/agents/*.{svg,png}", {
  eager: true,
  import: "default",
  query: "?url&no-inline",
});
const icons = new Map(
  Object.entries(files).map(([path, url]) => [path.split("/").pop()?.split(".")[0], url]),
);

export function AgentIcon({ runtime, size = 16 }: { runtime: string; size?: number }) {
  const src = icons.get(runtime);
  if (!src) {
    const initials =
      runtime
        .replace(/^acp:/, "")
        .replace(/[^\p{L}\p{N}]+/gu, "")
        .slice(0, 2)
        .toUpperCase() || "A";
    return (
      <span aria-hidden="true" className="agent-monogram" style={{ width: size, height: size }}>
        {initials}
      </span>
    );
  }
  return (
    <img
      alt=""
      aria-hidden="true"
      draggable={false}
      width={size}
      height={size}
      className={src.endsWith(".png") ? "agent-icon agent-icon-tile" : "agent-icon"}
      src={src}
      data-runtime={runtime}
    />
  );
}
