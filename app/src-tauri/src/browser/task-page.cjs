// 每个浏览器承载多个无登录态的上下文，不同浏览器共用按来源的请求调度。
const { createInterface } = require("node:readline");
const { setMaxListeners } = require("node:events");
const { chromium } = require(process.argv[1]);
const targets = new Map();
const browsers = new Map();

function launch(kind) {
  const channel = { edge: "msedge", chrome: "chrome" }[kind];
  if (!channel) throw new Error("launch");
  if (browsers.has(channel)) return browsers.get(channel);
  const browser = chromium
    .launch({ channel, headless: true, chromiumSandbox: true, timeout: 18000 })
    .then((instance) => {
      instance.once("disconnected", () => {
        browsers.delete(channel);
      });
      return instance;
    })
    .catch(() => {
      browsers.delete(channel);
      throw new Error("launch");
    });
  browsers.set(channel, browser);
  return browser;
}

function address(value) {
  const url = new URL(value);
  if (
    !["http:", "https:"].includes(url.protocol) ||
    url.username ||
    url.password ||
    ["tauri.localhost", "ipc.localhost"].includes(url.hostname.replace(/\.$/, ""))
  )
    throw new Error("address");
  return url;
}

async function limitRequest(route, target, recordStatus, trackResult) {
  const request = route.request();
  const { origin, abort } = target;
  const signal = abort.signal;
  const deadline = Date.now() + REQUEST_TIMEOUT;
  let response;
  let feedback;
  try {
    for (let attempt = 0; attempt < 2; attempt += 1) {
      await waitForRequest(origin, deadline, signal);
      signal.throwIfAborted();
      // 由宿主判断响应再交给页面，保留本次授权的站点范围。
      response = await route.fetch({
        maxRedirects: 0,
        timeout: Math.max(1, deadline - Date.now()),
        signal,
      });
      const limited = rateFeedback(origin, response);
      if (!limited) break;
      feedback = limited;
      if (attempt > 0) throw rateError(limited);
      await response.dispose();
      response = undefined;
    }
    const status = response.status();
    recordStatus(request, status);
    if (status >= 300 && status < 400 && response.headers().location) {
      await route.abort();
    } else {
      await route.fulfill({ response });
      // 交付给路由不代表渲染器已收到数据。观察需等导航或数据请求真正结束。
      if (trackResult) await (await request.response())?.finished();
    }
  } catch (error) {
    if (trackResult && !signal.aborted && !target.rateFailure) {
      if (error.message === "rate") target.rateFailure = error;
      else if (feedback) target.rateFailure = rateError(feedback);
    }
    await route.abort().catch(() => {});
  } finally {
    await response?.dispose().catch(() => {});
  }
}

function routePageRequest(route, target, recordStatus) {
  const request = route.request();
  try {
    if (!["GET", "HEAD"].includes(request.method())) {
      const method = ["POST", "DELETE", "PUT", "PATCH", "OPTIONS"].includes(request.method())
        ? request.method()
        : "非 GET/HEAD";
      target.blocked.add(
        `独立采集页已拦截 ${method}，请求未送达服务端。联调本机项目请用 project_preview 并设置 localPort。`,
      );
      return route.abort().catch(() => {});
    }
    if (address(request.url()).origin !== target.origin) {
      if (["fetch", "xhr"].includes(request.resourceType())) {
        target.blocked.add("独立采集页只允许同源请求，已拦截跨源数据请求。");
      }
      return route.abort().catch(() => {});
    }
  } catch {
    return route.abort().catch(() => {});
  }
  const trackResult =
    request.isNavigationRequest() || ["fetch", "xhr"].includes(request.resourceType());
  const operation = limitRequest(route, target, recordStatus, trackResult);
  if (!trackResult) return operation;
  target.requests.add(operation);
  return operation.finally(() => target.requests.delete(operation));
}

async function open(target, raw, kind) {
  const url = address(raw);
  const active = await launch(kind);
  if (target.abort.signal.aborted) throw new Error("stopped");
  const context = await active.newContext({
    acceptDownloads: false,
    serviceWorkers: "block",
    viewport: { width: 960, height: 640 },
  });
  target.context = context;
  if (target.abort.signal.aborted) {
    await context.close();
    throw new Error("stopped");
  }
  try {
    const entry = url.href.split("#", 1)[0];
    let navigationStatus;
    const recordStatus = (request, status) => {
      if (request.isNavigationRequest() && request.url() === entry) navigationStatus = status;
    };
    target.origin = url.origin;
    await context.route("**/*", (route) => routePageRequest(route, target, recordStatus));
    await context.routeWebSocket("**/*", (route) => route.close());
    const page = await context.newPage();
    target.page = page;
    page.on("popup", (popup) => void popup.close().catch(() => {}));
    // 空错误响应也有 HTTP 状态。Chromium 可能直接拒绝导航，由路由保留服务器回执。
    const response = await page
      .goto(raw, { waitUntil: "domcontentloaded", timeout: REQUEST_TIMEOUT + 2000 })
      .catch((error) => {
        if (navigationStatus >= 400) return null;
        throw error;
      });
    const status = response?.status() ?? navigationStatus;
    if (status >= 400) throw Object.assign(new Error("http"), { status });
    if (address(page.url()).origin !== target.origin) throw new Error("navigation");
    return { title: (await page.title()).slice(0, 180) };
  } catch (error) {
    if (target.abort.signal.aborted) throw new Error("stopped");
    throw target.rateFailure ?? error;
  }
}

function close(id) {
  const target = targets.get(id);
  if (!target) return;
  targets.delete(id);
  target.abort.abort();
  return target.context?.close().catch(() => {});
}

function pageTask(page) {
  // 让渲染器处理动作触发的请求和随响应排队的页面更新。
  return page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 0))).catch(() => {});
}

async function capturePreview(target) {
  await target.ready;
  const { page, origin, abort } = target;
  const checkPage = () => {
    if (abort.signal.aborted || page.isClosed()) throw new Error("stopped");
    if (address(page.url()).origin !== origin) throw new Error("address");
  };
  checkPage();
  // 直播预览读取已合成的画面，避免截图准备步骤等待字体或执行页面脚本。
  const cdp = await target.context.newCDPSession(page);
  let detaching = false;
  function detach() {
    if (detaching) return;
    detaching = true;
    void cdp.detach().catch(() => {});
  }
  const timer = setTimeout(detach, 2000);
  try {
    checkPage();
    const { data } = await cdp.send("Page.captureScreenshot", { format: "jpeg", quality: 70 });
    checkPage();
    return data;
  } finally {
    clearTimeout(timer);
    detach();
  }
}

async function execute(request) {
  if (request.op === "restore") {
    for (const feedback of request.limits) rememberCooldown(feedback);
    return null;
  }
  if (request.op === "close") {
    await close(request.target);
    return null;
  }
  if (request.op === "open") {
    if (targets.has(request.target)) throw new Error("address");
    const target = { abort: new AbortController(), requests: new Set(), blocked: new Set() };
    // 一个页面可以同时有多个资源请求，由关闭该页的信号统一中止。
    setMaxListeners(0, target.abort.signal);
    targets.set(request.target, target);
    target.ready = open(target, request.url, request.kind);
    target.queue = target.ready;
    try {
      return await target.ready;
    } catch (error) {
      await close(request.target);
      throw error;
    }
  }
  const target = targets.get(request.target);
  if (!target) throw new Error("stopped");
  if (request.op === "preview") {
    // 预览只读取当前画面。它不等待本页的网络观察，也不排在后续动作前面。
    target.preview ??= capturePreview(target).finally(() => {
      target.preview = undefined;
    });
    return target.preview;
  }
  if (request.op !== "act") throw new Error("action");
  const operation = target.queue.then(async () => {
    const { page, origin, abort } = target;
    if (abort.signal.aborted || page.isClosed()) throw new Error("stopped");
    const afterAction = target.changed && request.action.action === "observe";
    if (afterAction) await pageTask(page);
    // 点击后的数据请求可能正排队。先取回它的回执，再读取筛选结果。
    if (target.requests.size) {
      await Promise.all(target.requests);
      if (afterAction) await pageTask(page);
    }
    if (abort.signal.aborted || page.isClosed()) throw new Error("stopped");
    if (target.rateFailure) throw target.rateFailure;
    if (address(page.url()).origin !== origin) throw new Error("address");
    const result = await page.evaluate(performPageAction, [
      request.action,
      request.target,
      request.token,
      origin,
    ]);
    if (result.ok) {
      target.changed = !result.observation;
      if (result.observation) result.url = page.url();
      else await pageTask(page);
      if (target.blocked.size) {
        result.blocked = [...target.blocked];
        if (result.observation) target.blocked.clear();
      }
    }
    return result;
  });
  target.queue = operation.catch(() => {});
  return operation;
}

function reply(request, value) {
  if (request.request) {
    process.stdout.write(`${JSON.stringify({ request: request.request, ...value })}\n`);
  }
}

async function serve() {
  const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
  for await (const line of input) {
    const request = JSON.parse(line);
    void execute(request).then(
      (result) => reply(request, { result }),
      (error) => {
        const known = ["address", "stopped", "launch", "http", "rate"].includes(error.message);
        reply(request, {
          error: known ? error.message : request.op === "open" ? "navigation" : "action",
          status: error.status,
          retryAt: error.retryAt,
        });
      },
    );
  }
  await Promise.all([...targets.keys()].map(close));
  await Promise.allSettled([...browsers.values()].map(async (browser) => (await browser).close()));
}

serve().catch(() => {
  process.exitCode = 1;
});
