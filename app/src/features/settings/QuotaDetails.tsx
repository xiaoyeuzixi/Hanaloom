import type { AccountQuota, QuotaState } from "../../generated/contracts";

export const quotaStates: Record<QuotaState, string> = {
  available: "可用",
  exhausted: "不可用 · 额度已用尽",
  signedOut: "需要登录",
  unknown: "额度待确认",
  unsupported: "未提供额度",
};

export const quotaTime = (value: number) =>
  new Date(value * 1000).toLocaleString(undefined, {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });

export function QuotaDetails({ quota }: { quota: AccountQuota }) {
  return (
    <div className="quota-details">
      {quota.amounts.length > 0 && (
        <dl className="quota-metrics">
          {quota.amounts.map((amount) => (
            <div key={`${amount.label}-${amount.unit}-${amount.resetsAt}-${amount.expiresAt}`}>
              <dt>{amount.label}</dt>
              <dd>
                <strong>
                  {amount.remaining} {amount.unit}
                </strong>
                {amount.resetsAt && <small>{quotaTime(amount.resetsAt)} 重置</small>}
                {amount.expiresAt && <small>{quotaTime(amount.expiresAt)} 到期</small>}
              </dd>
            </div>
          ))}
        </dl>
      )}
      {quota.detail && <p>{quota.detail}</p>}
      <small>
        最近检查 {quotaTime(quota.checkedAt)}
        {quota.observedAt != null &&
          (quota.state === "unknown" || quota.observedAt !== quota.checkedAt) &&
          ` · 上次读数 ${quotaTime(quota.observedAt)}`}
      </small>
    </div>
  );
}
