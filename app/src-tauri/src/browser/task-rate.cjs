// biome-ignore-all lint/correctness/noUnusedVariables: 此脚本与 task-page.cjs 一起注入采集进程。
const REQUEST_TIMEOUT = 18_000;
const PACE_INTERVAL = 200;
const PACE_WINDOW = 10_000;
const cooldowns = new Map();

function rateError({ status, until }) {
  return Object.assign(new Error("rate"), { status, retryAt: until });
}

function releaseRequests(rate) {
  clearTimeout(rate.timer);
  rate.timer = undefined;
  if (!rate.waiting.size) return;

  const now = Date.now();
  if (Math.max(rate.feedback.until, rate.next) <= now) {
    for (const waiter of rate.waiting) {
      if (waiter.deadline <= now) waiter.finish(rateError(rate.feedback));
      else {
        rate.next = now + PACE_INTERVAL;
        waiter.finish();
        break;
      }
    }
  }
  if (rate.waiting.size) {
    const delay = Math.max(rate.feedback.until, rate.next) - now;
    rate.timer = setTimeout(() => releaseRequests(rate), delay);
  }
}

function rememberCooldown(feedback) {
  const now = Date.now();
  for (const [origin, rate] of cooldowns) {
    if (rate.feedback.until + PACE_WINDOW <= now && !rate.waiting.size) cooldowns.delete(origin);
  }
  const rate = cooldowns.get(feedback.origin);
  if (!rate) cooldowns.set(feedback.origin, { feedback, next: 0, waiting: new Set() });
  else {
    if (feedback.until <= rate.feedback.until) return false;
    rate.feedback = feedback;
    for (const waiter of rate.waiting) {
      if (waiter.deadline <= feedback.until) waiter.finish(rateError(feedback));
    }
    releaseRequests(rate);
  }
  return true;
}

function rateFeedback(origin, response) {
  const status = response.status();
  if (status !== 429 && status !== 503) return;

  const now = Date.now();
  const header = response.headers()["retry-after"]?.trim() || "";
  // 旧式 asctime 不带时区，HTTP 仍按 GMT 解释，避免使用本机时区。
  const date = / \d{4}$/.test(header) ? `${header} GMT` : header;
  const retryAt = /^\d+$/.test(header)
    ? Math.min(now + Number(header) * 1000, Number.MAX_SAFE_INTEGER)
    : /\d{2}:\d{2}:\d{2}(?: GMT| \d{4})$/.test(header)
      ? Date.parse(date)
      : Number.NaN;
  if (!Number.isFinite(retryAt) && status === 503) return;

  const feedback = {
    origin,
    status,
    until: Math.max(now + PACE_INTERVAL, Number.isFinite(retryAt) ? retryAt : now + 1000),
  };
  if (rememberCooldown(feedback)) {
    process.stdout.write(`${JSON.stringify({ cooldown: feedback })}\n`);
  }
  return { ...feedback, until: cooldowns.get(origin).feedback.until };
}

async function waitForRequest(origin, deadline, signal) {
  signal.throwIfAborted();
  const rate = cooldowns.get(origin);
  if (!rate) return;
  const now = Date.now();
  if (rate.feedback.until + PACE_WINDOW <= now && !rate.waiting.size) {
    cooldowns.delete(origin);
    return;
  }
  const next = Math.max(rate.feedback.until, rate.next);
  if (next >= deadline) throw rateError(rate.feedback);
  if (next <= now && !rate.waiting.size) {
    rate.next = now + PACE_INTERVAL;
    return;
  }
  // 同源等待者共用一个放行计时器，每次只恢复一条请求。
  await new Promise((resolve, reject) => {
    const stop = () => waiter.finish(signal.reason);
    const timeout = setTimeout(() => waiter.finish(rateError(rate.feedback)), deadline - now);
    const waiter = {
      deadline,
      finish(error) {
        rate.waiting.delete(waiter);
        clearTimeout(timeout);
        signal.removeEventListener("abort", stop);
        if (!rate.waiting.size) {
          clearTimeout(rate.timer);
          rate.timer = undefined;
        }
        if (error) reject(error);
        else resolve();
      },
    };
    rate.waiting.add(waiter);
    signal.addEventListener("abort", stop, { once: true });
    if (rate.timer === undefined) releaseRequests(rate);
  });
}
