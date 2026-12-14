import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { Modal } from "../../components/Modal";
import { RecordMenu, RecordMenuContext, type RecordMenuRequest } from "../../components/RecordMenu";
import type { DeletionEntry } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { writeDraft } from "../../state/localDraft";
import { errorMessage, native } from "../../state/useApplication";
import type { ApplyCommand } from "./sessionHistory";

export function LibraryActions({
  apply,
  copySessionId,
  busy,
  error,
  onError,
  children,
}: {
  apply: ApplyCommand;
  copySessionId: (id: string) => void;
  busy: boolean;
  error: string;
  onError: (message: string) => void;
  children: ReactNode;
}) {
  const [menu, setMenu] = useState<RecordMenuRequest | null>(null);
  const [target, setTarget] = useState<RecordMenuRequest["target"] | null>(null);
  useEffect(() => {
    if (!native) return;
    const subscription = listen<DeletionEntry[]>("session-records-removed", ({ payload }) => {
      for (const session of payload) {
        writeDraft(`session.${session.id}`, null);
        writeDraft(`session.${session.id}.files`, null);
      }
    }).catch(() => undefined);
    return () => void subscription.then((stop) => stop?.());
  }, []);
  const closeMenu = useCallback(() => setMenu(null), []);
  function archive() {
    if (!menu) return;
    const { target } = menu;
    closeMenu();
    if (target.parent || target.kind === "project") {
      void apply({
        type: "setProjectArchived",
        projectId: target.parent?.id ?? target.id,
        archived: !(target.parent || target.archived),
      });
    } else {
      void apply({ type: "setSessionArchived", sessionId: target.id, archived: !target.archived });
    }
  }
  return (
    <RecordMenuContext.Provider value={{ open: setMenu, trigger: menu?.trigger }}>
      {children}
      {menu && (
        <RecordMenu
          request={menu}
          close={closeMenu}
          copy={() => {
            copySessionId(menu.target.id);
            closeMenu();
          }}
          openFolder={() => {
            const projectId = menu.target.id;
            closeMenu();
            void invoke("open_project_folder", { projectId }).catch((cause: unknown) =>
              onError(errorMessage(cause)),
            );
          }}
          archive={archive}
          remove={() => {
            setTarget(menu.target);
            closeMenu();
          }}
        />
      )}
      {target && (
        <RecordDialog
          key={target.id}
          target={target}
          apply={apply}
          busy={busy}
          error={error}
          close={() => setTarget(null)}
        />
      )}
    </RecordMenuContext.Provider>
  );
}

function RecordDialog({
  target,
  apply,
  busy,
  error,
  close,
}: {
  target: RecordMenuRequest["target"];
  apply: ApplyCommand;
  busy: boolean;
  error: string;
  close: () => void;
}) {
  const [failed, setFailed] = useState(false);
  const [scope, setScope] = useState<DeletionEntry[] | null>(null);
  const [loadError, setLoadError] = useState("");
  const project = target.kind === "project";
  const noun = project ? tr("项目") : tr("会话");
  useEffect(() => {
    if (project) return;
    let active = true;
    void invoke<DeletionEntry[]>("session_delete_scope", { sessionId: target.id }).then(
      (entries) => {
        if (active) setScope(entries);
      },
      (e) => {
        if (active) setLoadError(errorMessage(e));
      },
    );
    return () => {
      active = false;
    };
  }, [project, target.id]);
  async function remove() {
    if (!project && !scope?.length) return;
    const next = project
      ? await apply({ type: "deleteProject", projectId: target.id, confirmed: true })
      : await apply({
          type: "deleteSession",
          sessionId: target.id,
          confirmedSessions: (scope ?? []).map((s) => s.id),
        });
    if (!next) {
      setFailed(true);
      return;
    }
    close();
  }
  return (
    <Modal
      title={tr("永久删除{0}？", noun)}
      onClose={() => {
        if (!busy) close();
      }}
      className="record-dialog"
    >
      <div className="record-body">
        <strong className="record-name">{target.name}</strong>
        <p>
          <strong>{tr("删除后无法恢复。")}</strong>
          {project
            ? tr("磁盘文件会保留，已有会话移到「未关联项目」。")
            : tr("会话中的消息、续聊和运行记录将一并删除。")}
        </p>
        {scope && scope.length > 1 && (
          <>
            <p>
              {tr("以下")} {scope.length - 1} {tr("条关联会话也将永久删除。")}
            </p>
            <ul className="deletion-scope">
              {scope.slice(1).map((s) => (
                <li key={s.id}>{s.title}</li>
              ))}
            </ul>
          </>
        )}
        {!project && !scope && !loadError && <p role="status">{tr("正在核对关联会话…")}</p>}
        {(loadError || (failed && error)) && <p role="alert">{loadError || error}</p>}
      </div>
      <footer className="modal-actions">
        <button className="secondary" type="button" onClick={close} disabled={busy}>
          {tr("取消")}
        </button>
        <button
          className="primary destructive"
          type="button"
          disabled={busy || (!project && !scope?.length)}
          onClick={() => void remove()}
        >
          {tr("永久删除")}
          {noun}
        </button>
      </footer>
    </Modal>
  );
}
