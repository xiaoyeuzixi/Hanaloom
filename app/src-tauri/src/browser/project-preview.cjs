// 默认在临时上下文映射静态资源。显式联调时只连接已启动、入口匹配的本机项目。
const fs = require("node:fs/promises");
const path = require("node:path");
const [
  runtime,
  directory,
  entry,
  screenshot,
  action,
  width = "1440",
  height = "960",
  steps = "[]",
  localPort = "",
] = process.argv.slice(1);
const origin = localPort ? `http://127.0.0.1:${localPort}` : "https://hanaloom-preview.invalid";
const viewport = { width: Number(width), height: Number(height) };

async function asset(root, name) {
  let file = root;
  for (const part of name.split("/")) {
    if (!part || part.startsWith(".") || /[:\\]|[. ]$/.test(part)) throw new Error("路径无效");
    file = path.join(file, part);
    if ((await fs.lstat(file)).isSymbolicLink()) throw new Error("不能加载链接");
  }
  const relative = path.relative(root, await fs.realpath(file));
  if (relative !== name.split("/").join(path.sep) || !(await fs.stat(file)).isFile()) {
    throw new Error("资源不在项目内");
  }
  return file;
}

// 所有视角在同一页面连续取得，原图单独交付，缩略图只供本轮审查。
async function inspect(page, initial) {
  // 一般预览直接复用小图，省去另开页面、解码、缩放、再压缩的开销。
  if (action !== "orbit" && !screenshot && Math.max(viewport.width, viewport.height) <= 1080) {
    return { contactSheet: initial.toString("base64") };
  }
  const frames = [initial];
  async function sample() {
    await page.waitForTimeout(300);
    frames.push(await page.screenshot({ type: "jpeg", quality: 90 }));
  }
  if (action === "orbit") {
    const box = await page
      .locator("canvas:visible")
      .first()
      .boundingBox({ timeout: 1000 })
      .catch(() => null);
    const x = (box?.x ?? 0) + (box ?? viewport).width / 2;
    const y = (box?.y ?? 0) + (box ?? viewport).height / 2;
    const dx = Math.min(180, (box ?? viewport).width / 5);
    const drag = async (offset, dy, button = "left") => {
      await page.mouse.move(x, y);
      await page.mouse.down({ button });
      await page.mouse.move(x + offset, y + dy, { steps: 7 });
      await page.mouse.up({ button });
      await sample();
    };
    await sample();
    await drag(dx, -32);
    await drag(-2 * dx, 64);
    await drag(dx, -32);
    await page.mouse.move(x, y);
    await page.mouse.wheel(0, -300);
    await sample();
    await drag(-105, 35, "right");
  }
  const meter = await page.context().newPage();
  return meter.evaluate(
    async (images) => {
      const ctx = new OffscreenCanvas(144, 96).getContext("2d", { willReadFrequently: true });
      const sheet = document.createElement("canvas");
      const grid = images.length > 1;
      const first = await createImageBitmap(await (await fetch(images[0])).blob());
      const ratio = Math.min(1, 1080 / Math.max(first.width, first.height));
      sheet.width = grid ? 1440 : Math.max(1, Math.round(first.width * ratio));
      sheet.height = grid ? 640 : Math.max(1, Math.round(first.height * ratio));
      const paint = sheet.getContext("2d");
      const pixels = [];
      for (const [i, image] of images.entries()) {
        const bitmap = i ? await createImageBitmap(await (await fetch(image)).blob()) : first;
        ctx.drawImage(bitmap, 0, 0, 144, 96);
        if (!grid) paint.drawImage(bitmap, 0, 0, sheet.width, sheet.height);
        else if (i !== 1) {
          const tile = i === 0 ? 0 : i - 1;
          const scale = Math.min(480 / bitmap.width, 320 / bitmap.height);
          const w = bitmap.width * scale;
          const h = bitmap.height * scale;
          paint.drawImage(
            bitmap,
            (tile % 3) * 480 + (480 - w) / 2,
            Math.floor(tile / 3) * 320 + (320 - h) / 2,
            w,
            h,
          );
        }
        bitmap.close();
        pixels.push(ctx.getImageData(0, 0, 144, 96).data);
      }
      const contactSheet = sheet.toDataURL("image/jpeg", 0.91).split(",")[1];
      if (!grid) return { contactSheet };
      const delta = (a, b) =>
        Number(
          (
            pixels[a].reduce((n, v, i) => n + Math.abs(v - pixels[b][i]), 0) /
            (144 * 96 * 3)
          ).toFixed(3),
        );
      return {
        contactSheet,
        orbit: {
          views: ["初始", "向右拖动", "反向拖动", "拖回", "滚轮", "右键拖动"],
          idleDelta: delta(0, 1),
          dragDelta: delta(1, 2),
          reverseDelta: delta(2, 3),
          returnDelta: delta(0, 4),
          zoomDelta: delta(4, 5),
          panDelta: delta(5, 6),
        },
      };
    },
    frames.map(
      (frame, i) =>
        `data:image/${i || !screenshot ? "jpeg" : "png"};base64,${frame.toString("base64")}`,
    ),
  );
}

// 步骤仅操作当前临时页面，读数与布局来自实际渲染结果。不暴露脚本执行入口。
async function exercise(page, settle) {
  const sequence = JSON.parse(steps);
  const observations = [];
  const read = () =>
    page.evaluate(() => {
      // biome-ignore lint/performance/useDomNodeTextContent: 验收只读页面实际可见文字，不能把隐藏内容和内联脚本当成结果。
      const text = document.body.innerText.replace(/\s+/g, " ").trim().slice(0, 280);
      const controls = [
        ...document.querySelectorAll('input[type="range"],select,output,[aria-pressed]'),
      ]
        .slice(0, 12)
        .map((el) => [
          el.id || el.tagName,
          String(el.getAttribute("aria-pressed") ?? el.value ?? "").slice(0, 48),
        ]);
      return { text, controls };
    });
  if (sequence.length) observations.push(await read());
  for (const [i, step] of sequence.entries()) {
    // Playwright 默认静默关闭原生对话框。只对当前操作明确允许的首个确认框点确定。
    const dialogs = [];
    const handle = async (dialog) => {
      const accept = step.confirm === true && dialog.type() === "confirm" && !dialogs.length;
      if (dialogs.length < 4) dialogs.push({ type: dialog.type(), accepted: accept });
      await (accept ? dialog.accept() : dialog.dismiss()).catch(() => {});
    };
    page.on("dialog", handle);
    try {
      if (step.action === "wait") await page.waitForTimeout(step.ms);
      else {
        const control = page.locator(`css=${step.selector}`);
        const options = { timeout: 1500 };
        if (step.action === "click") await control.click(options);
        else if (step.action === "press") await control.press(step.key, options);
        else if (step.action === "fill") {
          if (
            await control.evaluate((element) => element.localName === "select", undefined, options)
          ) {
            await control.selectOption({ value: step.value }, options);
          } else {
            await control.fill(step.value, options);
          }
        } else throw new Error("不支持的预览操作");
        await settle();
      }
      const result = await read();
      if (dialogs.length) {
        result.dialogs = dialogs;
        if (dialogs.some((d) => d.type === "confirm" && !d.accepted)) {
          result.hint =
            "原生确认框已取消。要确认该测试操作，请在对应 click 或 press 步骤设置 confirm=true。";
        }
      }
      observations.push(result);
    } catch (error) {
      observations.push({ step: i + 1, error: error.message.split("\n")[0].slice(0, 150) });
      break;
    } finally {
      page.off("dialog", handle);
    }
  }
  const layout = await page.evaluate(() => {
    const root = document.documentElement;
    const boxes = [
      ...document.querySelectorAll(
        'button,input,select,a[href],canvas,svg[role="img"],[role="button"]',
      ),
    ]
      .slice(0, 100)
      .flatMap((el) => {
        const r = el.getBoundingClientRect();
        if (!r.width || !r.height || getComputedStyle(el).visibility === "hidden") return [];
        return [
          [
            (el.id || el.getAttribute("aria-label") || el.textContent.trim() || el.tagName).slice(
              0,
              32,
            ),
            ...[r.x, r.y, r.width, r.height].map(Math.round),
          ],
        ];
      });
    return {
      overflowX: Math.max(0, root.scrollWidth - innerWidth),
      scrollHeight: root.scrollHeight,
      boxes: boxes.slice(0, 16),
      controlsAndCanvases: boxes.length,
      reducedMotion: matchMedia("(prefers-reduced-motion: reduce)").matches,
    };
  });
  return { layout, ...(observations.length ? { observations } : {}) };
}

async function run() {
  if (localPort && (!/^\d{4,5}$/.test(localPort) || +localPort < 1024 || +localPort > 65535)) {
    throw new Error("localPort 仅支持 1024–65535 的本机端口号");
  }
  if (
    !path.isAbsolute(directory) ||
    (screenshot && !/^review\/preview-[0-9a-f]{32}\.png$/.test(screenshot))
  ) {
    throw new Error("项目或截图文件名无效");
  }
  if (Object.values(viewport).some((n) => !Number.isInteger(n) || n < 1 || n > 4096)) {
    throw new Error("预览宽高超出范围");
  }
  const root = await fs.realpath(directory);
  const [pathname] = entry.split(/[?#]/, 1);
  const name = pathname.replaceAll("\\", "/");
  if (!/\.html?$/i.test(name)) throw new Error("请选择 HTML 入口文件");
  let entryFile;
  try {
    entryFile = await asset(root, name);
  } catch (error) {
    if (error.code === "ENOENT")
      throw new Error("入口文件尚未生成，请等集成成员交付，无需创建临时 HTML");
    throw error;
  }
  const { chromium } = require(runtime);
  const browser = await chromium.launch({
    headless: true,
    chromiumSandbox: true,
    timeout: 15000,
  });
  let crashed = false;
  browser.on("disconnected", () => {
    crashed = true;
  });
  try {
    const context = await browser.newContext({
      viewport,
      acceptDownloads: false,
      serviceWorkers: "block",
    });
    const page = await context.newPage();
    // 只回报页面是否触发了下载，不接收文件，也不把“已触发”当作内容校验通过。
    const downloads = [];
    page.on("download", (download) => {
      if (downloads.length < 12) downloads.push(download.suggestedFilename().slice(0, 120));
    });
    page.on("crash", () => {
      crashed = true;
    });
    const errors = new Set();
    const report = (text) => {
      if (errors.size < 12) errors.add(text.slice(0, 300));
    };
    const network = [];
    const pending = new Set();
    const done = (req) => pending.delete(req);
    page.on("request", (req) => {
      if (["fetch", "xhr"].includes(req.resourceType())) pending.add(req);
    });
    page.on("requestfinished", done);
    page.on("requestfailed", done);
    // 服务器响应后页面可能继续刷新列表。等到响应链结束再读控件，慢请求不判成前端故障。
    const settle = async () => {
      const until = Date.now() + 5000;
      do {
        await page.waitForTimeout(70);
        if (!pending.size) return;
      } while (Date.now() < until);
      throw new Error("仍有请求尚未完成，已停止后续操作。先核对服务状态，勿重复提交。");
    };
    const apiHint = "静态预览未连接后端。请启动本项目测试服务并传 localPort，无需另建 HTML。";
    const encoded = name.split("/").map(encodeURIComponent).join("/");
    const url = new URL(
      `${origin}/${localPort && name === "index.html" ? "" : encoded}${entry.slice(pathname.length)}`,
    ).href;
    const expected = localPort ? await fs.readFile(entryFile) : null;
    let verified = false;
    let unavailable = "";
    // 只把通过核对的那一次响应交给页面。禁止重定向、跨源转发和自动重放写请求。
    const serveLocal = async (route, target) => {
      const req = route.request();
      const method = req.method();
      const first = !verified;
      if (target.origin !== origin || target.username || target.password) {
        report("本地联调已拦截跨源请求或含凭据的地址。");
        return route.abort();
      }
      if (
        first &&
        (method !== "GET" || !req.isNavigationRequest() || req.url() !== url.split("#")[0])
      ) {
        return route.abort();
      }
      let reply;
      try {
        reply = await route.fetch({ maxRedirects: 0, maxRetries: 0, timeout: 4500 });
        const status = reply.status();
        if (first) {
          if (
            status !== 200 ||
            !/^text\/html(?:;|$)/i.test(reply.headers()["content-type"] ?? "") ||
            !expected.equals(await reply.body())
          ) {
            unavailable = `本机服务入口与当前项目 HTML 不一致（HTTP ${status}）。未执行页面脚本或提交，请核对端口和入口。`;
            return route.abort();
          }
          verified = true;
        }
        if (
          network.length < 24 &&
          (method !== "GET" || ["fetch", "xhr"].includes(req.resourceType()))
        ) {
          network.push({ method, status });
        }
        if (status >= 300 && status < 400 && reply.headers().location) {
          report(`本地联调已拦截 ${method} 的 HTTP ${status} 重定向。`);
          return route.abort();
        }
        await route.fulfill({ response: reply });
      } catch {
        if (first) unavailable = "未连接到本项目的本机服务，请核对启动命令、端口及服务状态。";
        else report(`${method} 未取得完整响应。请核对服务记录，工具不会自动重发。`);
        await route.abort().catch(() => {});
      } finally {
        await reply?.dispose().catch(() => {});
      }
    };
    page.on("pageerror", (e) => report(e.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") report(msg.text());
    });
    page.on("requestfailed", (req) =>
      report(localPort ? `${req.method()} 请求失败` : `加载失败 ${new URL(req.url()).pathname}`),
    );
    page.on("response", (res) => {
      if (res.status() >= 400)
        report(
          localPort
            ? `${res.request().method()} HTTP ${res.status()}`
            : `${res.status()} ${new URL(res.url()).pathname}`,
        );
    });
    page.on("popup", (popup) => popup.close().catch(() => {}));
    await context.routeWebSocket("**/*", (route) => {
      report("项目预览不连接 WebSocket。");
      return route.close();
    });
    await context.route("**/*", async (route) => {
      const req = route.request();
      const url = new URL(req.url());
      if (localPort) return serveLocal(route, url);
      if (req.method() !== "GET" || url.protocol !== "https:") {
        report(apiHint);
        return route.abort();
      }
      if (url.origin !== origin) {
        return req.isNavigationRequest() ? route.abort() : route.continue();
      }
      try {
        const local = decodeURIComponent(url.pathname.slice(1));
        if (
          !/\.(?:html?|m?js|css|json|wasm|png|jpe?g|webp|svg|gif|avif|ico|woff2?|ttf|otf|glb|gltf|bin|obj|mtl|ktx2?|hdr|exr|glsl|vert|frag|mp3|wav|ogg|mp4|webm)$/i.test(
            local,
          )
        ) {
          if (["fetch", "xhr"].includes(req.resourceType())) report(apiHint);
          return route.abort();
        }
        const file = await asset(root, local);
        return route.fulfill({ path: file, headers: { "referrer-policy": "no-referrer" } });
      } catch {
        return route.fulfill({ status: 404, body: "" });
      }
    });
    const response = await page.goto(url, { timeout: 30000 }).catch((error) => {
      if (localPort) throw new Error(unavailable || "本机项目入口未能加载，请检查服务状态。");
      throw error;
    });
    // 网页常在加载时用 replaceState 保存筛选参数。核对最初的文档响应和当前来源，
    // 不把页面自己更新查询串、锚点或客户端路由误报为加载失败。
    if (!response?.ok() || response.url().split("#")[0] !== url.split("#")[0]) {
      throw new Error(`项目入口未返回预期的 HTML（HTTP ${response?.status() ?? "无响应"}）。`);
    }
    if (new URL(page.url()).origin !== origin) throw new Error("页面已离开项目来源。");
    await page.waitForLoadState("networkidle", { timeout: 4000 }).catch(() => {});
    const measurements = await exercise(page, settle);
    const image =
      action === "measure" && !screenshot
        ? null
        : await page.screenshot(
            screenshot ? { timeout: 10000 } : { type: "jpeg", quality: 92, timeout: 10000 },
          );
    const result = {
      screenshot: screenshot || null,
      renderer: `Chromium Headless Shell ${browser.version()}`,
      ...viewport,
      ...measurements,
      ...(localPort ? { localPort: Number(localPort), network } : {}),
      ...(downloads.length ? { downloads } : {}),
      title: (await page.title()).slice(0, 160),
      canvases: await page.locator("canvas:visible").count(),
    };
    if (action !== "measure") Object.assign(result, await inspect(page, image));
    if (crashed || !browser.isConnected()) throw new Error("项目预览内核意外退出");
    await context.close();
    if (crashed || !browser.isConnected()) throw new Error("项目预览内核意外退出");
    await browser.close();
    if (screenshot) {
      const output = path.join(root, "review");
      await fs.mkdir(output).catch((error) => {
        if (error.code !== "EEXIST") throw error;
      });
      const stat = await fs.lstat(output);
      if (!stat.isDirectory() || stat.isSymbolicLink() || (await fs.realpath(output)) !== output) {
        throw new Error("不能将预览保存到链接目录");
      }
      await fs.writeFile(path.join(root, screenshot), image, { flag: "wx" });
    }
    process.stdout.write(JSON.stringify({ ...result, errors: [...errors] }));
  } finally {
    if (browser.isConnected()) await browser.close();
  }
}
run().catch((error) => {
  console.error(
    error.code === "EEXIST"
      ? "截图已存在，请更换文件名"
      : error.message.split("\n")[0].slice(0, 240),
  );
  process.exitCode = 1;
});
