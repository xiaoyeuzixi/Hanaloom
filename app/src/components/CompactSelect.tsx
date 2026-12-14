import * as Select from "@radix-ui/react-select";
import { Check, ChevronDown, ChevronUp } from "lucide-react";
import { Children, isValidElement, type ReactNode, useRef, useState } from "react";
import "./compact-select.css";

// 触发器按当前文字排版；菜单由可访问性组件管理焦点和键盘操作。
export function CompactSelect({
  label,
  optionIcon,
  className = "",
  children,
  value,
  onValueChange,
  disabled,
  ...props
}: {
  label: string;
  optionIcon?: (value: string) => ReactNode;
  value: string;
  onValueChange: (value: string) => void;
  children: ReactNode;
  className?: string;
  disabled?: boolean;
  id?: string;
  "aria-label"?: string;
  title?: string;
}) {
  const trigger = useRef<HTMLButtonElement>(null);
  const [container, setContainer] = useState<HTMLElement | undefined>();
  const options = Children.toArray(children).filter(
    isValidElement<{ value: string; children: ReactNode; disabled?: boolean }>,
  );
  return (
    <Select.Root
      value={`value:${value}`}
      onValueChange={(v) => onValueChange(v.slice(6))}
      disabled={disabled}
      onOpenChange={(open) => {
        // 原生 dialog 位于顶层；其内菜单也必须挂在同一 dialog，避免落到遮罩后。
        if (open) setContainer(trigger.current?.closest("dialog") ?? undefined);
      }}
    >
      <Select.Trigger {...props} ref={trigger} className={`compact-select ${className}`}>
        {optionIcon?.(value)}
        <Select.Value>{label}</Select.Value>
        <Select.Icon asChild>
          <ChevronDown size={12} />
        </Select.Icon>
      </Select.Trigger>
      <Select.Portal container={container}>
        <Select.Content
          className="compact-menu"
          position="popper"
          sideOffset={6}
          align="start"
          collisionPadding={12}
        >
          <Select.ScrollUpButton className="compact-menu-scroll">
            <ChevronUp size={14} />
          </Select.ScrollUpButton>
          <Select.Viewport className="compact-menu-viewport">
            {options.map((option) => (
              <Select.Item
                className={
                  optionIcon ? "compact-menu-item compact-menu-item-with-icon" : "compact-menu-item"
                }
                key={option.props.value}
                value={`value:${option.props.value}`}
                disabled={option.props.disabled}
              >
                {optionIcon?.(option.props.value)}
                <Select.ItemText>{option.props.children}</Select.ItemText>
                <Select.ItemIndicator className="compact-menu-check">
                  <Check size={14} />
                </Select.ItemIndicator>
              </Select.Item>
            ))}
          </Select.Viewport>
          <Select.ScrollDownButton className="compact-menu-scroll">
            <ChevronDown size={14} />
          </Select.ScrollDownButton>
        </Select.Content>
      </Select.Portal>
    </Select.Root>
  );
}
