import { Check, ChevronDown, RefreshCw, Search } from "lucide-react";
import { type KeyboardEvent, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { Member } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { currentToolProfile } from "../../state/modelPresets";
import { type ModelGroup, modelGroups } from "./modelChoices";

export type ModelChoice = Pick<Member, "model" | "nativeModel">;

export function ModelPicker({
  member,
  onSelect,
  label,
  compact = false,
  disabled,
}: {
  member: Member;
  onSelect: (choice: ModelChoice) => void;
  label: string;
  compact?: boolean;
  disabled?: boolean;
}) {
  const { runtimeName } = useIntegrations();
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLElement>(null);
  const [open, setOpen] = useState(false);
  const close = () => {
    panel.current?.hidePopover();
    trigger.current?.focus({ preventScroll: true });
  };
  useLayoutEffect(() => {
    const button = trigger.current;
    const popup = panel.current;
    if (!open || !button || !popup) return;
    if (disabled) {
      popup.hidePopover();
      return;
    }
    // 菜单进入浏览器顶层，定位始终跟随字段，避开表单滚动区的裁剪。
    const place = () => {
      const r = button.getBoundingClientRect();
      const gap = 5,
        edge = 8;
      const above = r.top - gap - edge,
        below = window.innerHeight - r.bottom - gap - edge;
      const up = below < 360 && above > below;
      popup.style.maxHeight = `${Math.max(0, Math.min(360, up ? above : below))}px`;
      popup.style.left = `${Math.max(edge, Math.min(r.left, window.innerWidth - popup.offsetWidth - edge))}px`;
      popup.style.top = up ? "auto" : `${r.bottom + gap}px`;
      popup.style.bottom = up ? `${window.innerHeight - r.top + gap}px` : "auto";
    };
    const onScroll = (e: Event) => {
      if (!(e.target instanceof Node && popup.contains(e.target))) place();
    };
    const resize = new ResizeObserver(place);
    resize.observe(button);
    place();
    popup.querySelector("input")?.focus({ preventScroll: true });
    window.addEventListener("resize", place);
    document.addEventListener("scroll", onScroll, true);
    return () => {
      resize.disconnect();
      window.removeEventListener("resize", place);
      document.removeEventListener("scroll", onScroll, true);
    };
  }, [open, disabled]);
  function navigate(event: KeyboardEvent<HTMLElement>) {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    const editing = event.target instanceof HTMLInputElement;
    const options = Array.from(
      event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="option"]:enabled'),
    );
    if (editing && event.key === "Enter") {
      event.preventDefault();
      options[0]?.click();
      return;
    }
    const index = options.indexOf(document.activeElement as HTMLButtonElement);
    let next: number;
    if (event.key === "ArrowDown") next = Math.min(index + 1, options.length - 1);
    else if (event.key === "ArrowUp")
      next = index < 0 ? options.length - 1 : Math.max(0, index - 1);
    else if (!editing && event.key === "Home") next = 0;
    else if (!editing && event.key === "End") next = options.length - 1;
    else return;
    event.preventDefault();
    options[next]?.focus();
  }
  return (
    <>
      <button
        type="button"
        ref={trigger}
        className={compact ? "model-select-button" : "model-trigger"}
        aria-label={tr("选择模型：{0}", label)}
        title={label}
        aria-haspopup="listbox"
        aria-controls={open ? `${id}-list` : undefined}
        aria-expanded={open}
        popoverTarget={id}
        disabled={disabled}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") {
            e.preventDefault();
            panel.current?.showPopover();
          }
        }}
      >
        <span className={compact ? "chat-model-label" : undefined}>{label}</span>
        <ChevronDown size={12} aria-hidden="true" />
      </button>
      <section
        id={id}
        ref={panel}
        popover="auto"
        aria-label={tr("{0} 的模型", runtimeName(member.runtime))}
        className="model-popover"
        onToggle={(e) => setOpen(e.currentTarget.matches(":popover-open"))}
        onBlur={(e) => {
          if (
            e.relatedTarget instanceof Node &&
            !e.currentTarget.contains(e.relatedTarget) &&
            e.relatedTarget !== trigger.current
          )
            e.currentTarget.hidePopover();
        }}
        onKeyDown={navigate}
      >
        {open && (
          <ModelList
            key={member.runtime}
            member={member}
            listId={`${id}-list`}
            onSelect={(choice) => {
              onSelect(choice);
              close();
            }}
          />
        )}
      </section>
    </>
  );
}

function ModelList({
  member,
  listId,
  onSelect,
}: {
  member: Member;
  listId: string;
  onSelect: (choice: ModelChoice) => void;
}) {
  const {
    providers,
    toolModels,
    runtimeName,
    accountRows,
    accountSettings,
    inventory,
    scan,
    working,
    write,
    feedback,
    setFeedback,
  } = useIntegrations();
  useEffect(() => setFeedback(""), [setFeedback]);
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(40);
  const [refreshRequested, setRefreshRequested] = useState(false);
  const attempted = useRef(new Set<string>());
  const groups = modelGroups(member.runtime, inventory.profiles, providers, toolModels);
  const current = currentToolProfile(member.runtime, inventory.profiles);
  const catalogProfile = inventory.profiles.find(
    (p) =>
      p.runtimeId === "codex" &&
      p.importable &&
      !attempted.current.has(p.id) &&
      (refreshRequested ||
        !providers.some(
          (provider) =>
            provider.credential.kind === "native" &&
            provider.credential.id === p.id &&
            provider.toolCatalogLoaded,
        )),
  );
  useEffect(() => {
    if (working || member.runtime !== "codex" || !catalogProfile) return;
    attempted.current.add(catalogProfile.id);
    void write(
      "refresh_tool_models",
      { nativeId: catalogProfile.id },
      tr("正在读取 Codex 的模型目录…"),
    );
  });
  const matches = (text: string) => text.toLowerCase().includes(query.trim().toLowerCase());
  const choose = async (group: ModelGroup, modelId: string) => {
    if (
      group.provider?.models.some(
        (m) => m.id === modelId && (!group.profile || m.source === "native"),
      )
    ) {
      onSelect({ model: { providerId: group.provider.id, modelId }, nativeModel: null });
    } else if (group.profile) {
      if (!group.profile.importable) {
        onSelect({
          model: null,
          nativeModel: { runtimeId: member.runtime, profileId: group.profile.id, modelId },
        });
        return;
      }
      const next = await write(
        "import_native",
        { nativeId: group.profile.id },
        tr("正在连接工具模型…"),
      );
      if (!active.current) return;
      const provider = next?.providers.find(
        (p) => p.credential.kind === "native" && p.credential.id === group.profile?.id,
      );
      if (provider?.models.some((m) => m.id === modelId && m.source === "native"))
        onSelect({ model: { providerId: provider.id, modelId }, nativeModel: null });
      else if (provider && group.profile.models.some((m) => m.id === modelId))
        onSelect({
          model: null,
          nativeModel: { runtimeId: member.runtime, profileId: group.profile.id, modelId },
        });
    }
  };
  const visible = groups.map((group) => {
    const accountId = group.provider?.id ?? group.id;
    const quota = accountRows.find((row) => row.id === accountId)?.quota;
    const disabled = accountSettings?.disabled.includes(accountId);
    const status = disabled
      ? tr("账号已停用")
      : quota?.state === "exhausted"
        ? tr("额度已用尽")
        : quota?.state === "signedOut"
          ? tr("需要登录")
          : "";
    return {
      ...group,
      status,
      quota,
      models: group.models.filter((m) => matches(`${group.name} ${m.name} ${m.id}`)),
    };
  });
  const total = visible.reduce((n, group) => n + group.models.length, 0);
  const toolPrefix = `${runtimeName(member.runtime)} · `;
  return (
    <div className="model-picker">
      <div className="picker-tools">
        <label className="picker-search">
          <Search size={16} aria-hidden="true" />
          <input
            role="combobox"
            aria-expanded="true"
            aria-controls={listId}
            aria-autocomplete="list"
            aria-label={tr("搜索可用模型")}
            placeholder={tr("搜索此 Agent 的模型")}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setLimit(40);
            }}
          />
        </label>
        <button
          type="button"
          aria-label={tr("刷新模型")}
          title={tr("刷新模型")}
          className="icon-button"
          disabled={!!working}
          onClick={() => {
            attempted.current.clear();
            setRefreshRequested(true);
            void scan();
          }}
        >
          <RefreshCw size={16} aria-hidden="true" />
        </button>
      </div>
      {working && (
        <p className="field-hint" role="status">
          {working}
        </p>
      )}
      {!working && feedback && (
        <p className="field-hint" role="status">
          {feedback}
        </p>
      )}
      <div className="model-picker-list" id={listId} role="listbox" aria-label={tr("可用模型")}>
        {visible.map(
          (group) =>
            group.models.length > 0 && (
              <fieldset key={group.id} aria-label={group.name}>
                <div className="model-group-heading">
                  <h3 title={group.name}>
                    {group.profile && group.name.startsWith(toolPrefix)
                      ? group.name.slice(toolPrefix.length)
                      : group.name}
                  </h3>
                  <span>{group.status || (group.profile ? tr("工具原有") : tr("设置中分配"))}</span>
                </div>
                {group.models.slice(0, limit).map((model) => {
                  const isCurrent =
                    group.profile?.id === current?.id && model.id === current?.model;
                  const exhausted = group.quota?.unavailableModels.includes(model.id);
                  return (
                    <button
                      type="button"
                      className="model-option"
                      key={model.id}
                      title={exhausted ? tr("{0}\n此型号额度已用尽", model.id) : model.id}
                      role="option"
                      tabIndex={-1}
                      aria-selected={
                        (member.model?.providerId === group.provider?.id &&
                          member.model?.modelId === model.id) ||
                        (member.nativeModel?.profileId === group.profile?.id &&
                          member.nativeModel?.modelId === model.id)
                      }
                      disabled={
                        !!group.status ||
                        exhausted ||
                        (!isCurrent &&
                          !!working &&
                          !!group.profile?.importable &&
                          !group.provider?.models.some(
                            (m) => m.id === model.id && m.source === "native",
                          ))
                      }
                      onClick={() => void choose(group, model.id)}
                    >
                      <span className="model-option-label">{model.id}</span>
                      <Check className="model-check" size={15} aria-hidden="true" />
                    </button>
                  );
                })}
              </fieldset>
            ),
        )}
      </div>
      {!total && (
        <p className="field-hint">
          {query
            ? tr("没有匹配的模型。")
            : tr("未检测到具体型号。在设置 → 模型服务中添加服务，并勾选用于此 Agent。")}
        </p>
      )}
      {visible.some((group) => group.models.length > limit) && (
        <button type="button" className="text-button" onClick={() => setLimit(limit + 40)}>
          {tr("显示更多模型")}
        </button>
      )}
    </div>
  );
}
