import type { PermissionMode, RuntimeEntry } from "../../generated/contracts";

export const permissionLabels = {
  readOnly: "只读",
  workspace: "工作区修改",
  full: "完全权限",
} satisfies Record<PermissionMode, string>;

export const permissionModes = Object.keys(permissionLabels) as PermissionMode[];

export const permissionHelp: Record<PermissionMode, string> = {
  readOnly: "可以读取文件，禁止创建、修改或删除项目内外的文件。",
  workspace: "可以在所选项目中创建、修改和删除文件。",
  full: "可以修改项目内外当前 Windows 账户有权修改的文件。",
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
