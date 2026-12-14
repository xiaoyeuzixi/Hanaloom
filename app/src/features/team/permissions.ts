import type { PermissionMode, RuntimeEntry } from "../../generated/contracts";
import { tr } from "../../i18n.ts";

export const permissionLabels = {
  get readOnly() {
    return tr("只读");
  },
  get workspace() {
    return tr("工作区修改");
  },
  get full() {
    return tr("完全权限");
  },
} satisfies Record<PermissionMode, string>;

export const permissionModes = Object.keys(permissionLabels) as PermissionMode[];

export const permissionHelp: Record<PermissionMode, string> = {
  get readOnly() {
    return tr("可以读取文件，禁止创建、修改或删除项目内外的文件。");
  },
  get workspace() {
    return tr("可以在所选项目中创建、修改和删除文件。");
  },
  get full() {
    return tr("可以修改项目内外当前 Windows 账户有权修改的文件。");
  },
};

export function permissionAvailable(
  runtime: RuntimeEntry | undefined,
  permission: PermissionMode,
  hasProject: boolean,
) {
  return (
    !runtime ||
    (permission === "workspace" && !hasProject) ||
    runtime.projectPermissions.includes(permission)
  );
}
