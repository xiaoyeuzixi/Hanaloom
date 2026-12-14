import { ChevronRight } from "lucide-react";
import type { ReactNode } from "react";

export function MemberSection({
  label,
  count,
  children,
}: {
  label: string;
  count?: number;
  children: ReactNode;
}) {
  return (
    <details className="member-section">
      <summary>
        <ChevronRight size={14} strokeWidth={1.75} aria-hidden="true" />
        <span>{label}</span>
        {!!count && <small>已选 {count}</small>}
      </summary>
      {children}
    </details>
  );
}
