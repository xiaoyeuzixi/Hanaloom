// 每个工作进程只持有一张绑定的网页。连接已有页时由官方扩展选择目标。
const { join, dirname } = require("node:path");
const { createInterface } = require("node:readline");
const entry = process.argv[1];
const { chromium } = require(entry);
const channel = process.argv[2];
const attached = process.argv[3] === "existing";
let browser;
let page;
let closing = false;
function write(value) {
  process.stdout.write(`${JSON.stringify(value)}\n`);
}
function address(value) {
  try {
    const url = new URL(value);
    return (
      ["https:", "http:"].includes(url.protocol) &&
      !url.username &&
      !url.password &&
      !["tauri.localhost", "ipc.localhost"].includes(url.hostname.replace(/\.$/, ""))
    );
  } catch {
    return false;
  }
}
async function connect() {
  const { tools } = require(join(dirname(entry), "lib/coreBundle.js"));
  const options = { browser: channel, extension: true, tabGroup: false };
  const config = await tools.resolveCLIConfigForMCP(options, {});
  let connection;
  try {
    connection = await tools.createBrowserWithInfo(
      config,
      { clientName: "Hanaloom", cwd: process.cwd() },
      options,
      { title: "Hanaloom", workspaceDir: process.cwd() },
    );
  } catch (error) {
    if (error.message.startsWith("Playwright Extension not found")) throw new Error("extension");
    throw new Error("attach");
  }
  browser = connection.browser;
  // 只保留扩展的本地连接，立即关闭用于 Playwright 客户端发现的服务。
  await browser.unbind();
  const tabs = browser.contexts().flatMap((context) => context.pages());
  if (tabs.length !== 1 || !address(tabs[0].url())) throw new Error("choose");
  page = tabs[0];
}

function watch() {
  const closed = () => {
    if (closing) return;
    closing = true;
    process.stdout.write(`${JSON.stringify({ closed: true })}\n`, () => process.exit(0));
  };
  page.on("close", closed);
  browser.on("disconnected", closed);
}

async function execute(request) {
  if (request.op === "attach" && attached && !page) {
    await connect();
    watch();
    return { title: (await page.title()).slice(0, 180) };
  }
  if (request.op === "open") {
    if (attached || !address(request.url)) throw new Error("address");
    if (!browser) {
      browser = await chromium.launch({
        channel,
        headless: false,
        chromiumSandbox: true,
        timeout: 20000,
      });
      const context = await browser.newContext({ acceptDownloads: false, viewport: null });
      page = await context.newPage();
      watch();
      // Agent 只操作本轮绑定的任务窗口。
      await context.route("**/*", (route) => {
        const req = route.request();
        return req.isNavigationRequest() && !address(req.url()) ? route.abort() : route.continue();
      });
    }
    await page.goto(request.url, { waitUntil: "domcontentloaded", timeout: 18000 });
    return { title: (await page.title()).slice(0, 180) };
  }
  if (!page || page.isClosed()) throw new Error("closed");
  switch (request.op) {
    case "act":
      if (!address(page.url())) throw new Error("address");
      return page.evaluate(performPageAction, [request.action, request.lease, request.token]);
    default:
      throw new Error("command");
  }
}
async function serve() {
  const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
  try {
    for await (const line of input) {
      const request = JSON.parse(line);
      try {
        const result = await execute(request);
        write({ result });
      } catch (e) {
        const code = ["address", "extension", "attach", "choose"].includes(e.message)
          ? e.message
          : page?.isClosed()
            ? "closed"
            : !page
              ? "launch"
              : "action";
        write({ error: code });
      }
      if (closing) break;
    }
  } finally {
    closing = true;
    // 对已连接的浏览器，关闭 Playwright 连接会释放调试器，保留原标签和窗口。
    await browser?.close().catch(() => {});
  }
}
serve().catch(() => {
  process.exitCode = 1;
});
