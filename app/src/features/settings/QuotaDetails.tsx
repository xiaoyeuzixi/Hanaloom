import type { AccountQuota, QuotaState } from "../../generated/contracts";
import { currentLocale, tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";

export const quotaStates: Record<QuotaState, string> = {
  get available() {
    return tr("可用");
  },
  get exhausted() {
    return tr("不可用 · 额度已用尽");
  },
  get signedOut() {
    return tr("需要登录");
  },
  get unknown() {
    return tr("额度待确认");
  },
  get unsupported() {
    return tr("未提供额度");
  },
};

export const quotaTime = (value: number) =>
  new Date(value * 1000).toLocaleString(currentLocale(), {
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
            <div
              key={`${nativeText(amount.label)}-${nativeText(amount.unit)}-${amount.resetsAt}-${amount.expiresAt}`}
            >
              <dt>{nativeText(amount.label)}</dt>
              <dd>
                <strong>
                  {amount.remaining} {nativeText(amount.unit)}
                </strong>
                {amount.resetsAt && (
                  <small>
                    {quotaTime(amount.resetsAt)} {tr("重置")}
                  </small>
                )}
                {amount.expiresAt && (
                  <small>
                    {quotaTime(amount.expiresAt)} {tr("到期")}
                  </small>
                )}
              </dd>
            </div>
          ))}
        </dl>
      )}
      {quota.detail && <p>{nativeText(quota.detail)}</p>}
      <small>
        {tr("最近检查")} {quotaTime(quota.checkedAt)}
        {quota.observedAt != null &&
          (quota.state === "unknown" || quota.observedAt !== quota.checkedAt) &&
          tr(" · 上次读数 {0}", quotaTime(quota.observedAt))}
      </small>
    </div>
  );
}
