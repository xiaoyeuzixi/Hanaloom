// 使用 Hanaloom 已装好的浏览器内核。测试页面和服务均在本机，项目内不写验收文件。
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { apply, inject } from "../crates/hanaloom-integrations/src/chat/harness_tools.mjs";

const source = await readFile(
  new URL("../app/src-tauri/src/browser/project-preview.cjs", import.meta.url),
  "utf8",
);
const driver = process.env.HANALOOM_PLAYWRIGHT_DRIVER;
const run = promisify(execFile);

test("Harness 的项目预览先接收图片，再向工具记录提交附件引用", async (t) => {
  assert.ok(inject.includes("attachments"));
  const saved = process.env.HANALOOM_TOOLS_TOKEN;
  t.after(() => {
    if (saved === undefined) delete process.env.HANALOOM_TOOLS_TOKEN;
    else process.env.HANALOOM_TOOLS_TOKEN = saved;
  });
  process.env.HANALOOM_TOOLS_TOKEN = "test";
  const text = { type: "text", text: "预览已生成" };
  const image = { type: "image", mimeType: "image/png", data: "AQID" };
  const attachment = { attachmentId: "test-image", mediaType: image.mimeType };
  let content = [text, image];
  t.mock.method(globalThis, "fetch", async (_url, init) => {
    const { method } = JSON.parse(init.body);
    const result = method === "tools/list" ? { tools: [{ name: "project_preview" }] } : { content };
    return Response.json({ result });
  });
  let tool;
  let admissions = 0;
  await apply(
    {
      tools: {
        register: (item) => {
          tool = item;
        },
      },
      attachments: {
        async admitPromptContent(parts) {
          admissions++;
          assert.deepEqual(parts, [
            text,
            { type: "image", mediaType: image.mimeType, data: image.data },
          ]);
          return [text, { type: "image", attachment }];
        },
      },
      provide() {},
    },
    { url: "http://127.0.0.1/" },
  );
  const render = async () => tool.output.render({}, await tool.execute({}, {}));
  assert.deepEqual(await render(), [text, { type: "image", attachment }]);
  content = [text];
  assert.deepEqual(await render(), [text]);
  assert.equal(admissions, 1);
});

test("项目预览识别客户端路由，联调只访问匹配的本地入口且不重放提交", {
  skip: !driver,
}, async (t) => {
  const root = await mkdtemp(join(tmpdir(), "hanaloom-preview-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  async function listen(handle) {
    const server = createServer(handle);
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    t.after(() => server.close());
    return server.address().port;
  }
  let other = 0;
  const remote = await listen((_req, res) => {
    other++;
    res.end();
  });
  const html = `<!doctype html><meta charset="utf-8"><input id="name"><button id="save">提交</button>
    <button id="cancel">撤销</button><button id="retry">繁忙</button><button id="jump">跳转</button>
    <button id="foreign">跨源</button><output></output><script>
    history.replaceState(null,'','?filter=today#app');
    const result = document.querySelector('output');
    save.onclick = async () => {
      const res = await fetch('/api?private=do-not-echo',{method:'POST',body:document.querySelector('#name').value});
      result.textContent = await (await fetch('/api')).text();
    };
    cancel.onclick = async () => {
      if (confirm('确认取消吗？')) result.textContent = String((await fetch('/api',{method:'DELETE'})).status);
    };
    retry.onclick = () => fetch('/busy',{method:'POST'});
    jump.onclick = () => fetch('/redirect',{method:'POST'}).catch(()=>{});
    foreign.onclick = () => fetch('http://127.0.0.1:${remote}/',{method:'POST'}).catch(()=>{});
    </script>`;
  await writeFile(join(root, "index.html"), html);
  const calls = [];
  let home = html;
  const port = await listen(async (req, res) => {
    const path = req.url.split("?")[0];
    if (path === "/") {
      res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      return res.end(home);
    }
    calls.push(`${req.method} ${path}`);
    if (path === "/busy") return res.writeHead(503).end();
    if (path === "/redirect")
      return res.writeHead(307, { Location: `http://127.0.0.1:${remote}/` }).end();
    if (req.method === "DELETE") return res.writeHead(204).end();
    if (req.method === "POST") {
      let body = "";
      for await (const chunk of req) body += chunk;
      return res.writeHead(body === "Test" ? 201 : 400).end();
    }
    setTimeout(() => res.end("saved"), 300);
  });
  const click = (selector) => ({ action: "click", selector });
  const preview = async (steps, localPort = "") => {
    const { stdout } = await run(
      process.execPath,
      [
        "-e",
        source,
        driver,
        root,
        "index.html#start",
        "",
        "measure",
        "390",
        "844",
        JSON.stringify(steps),
        String(localPort),
      ],
      { timeout: 25000, windowsHide: true },
    );
    return JSON.parse(stdout);
  };
  const staticPage = await preview([click("#save")]);
  assert.match(staticPage.errors.join(" "), /静态预览.*localPort/);
  assert.deepEqual(calls, []);
  const live = await preview(
    [
      { action: "fill", selector: "#name", value: "Test" },
      click("#save"),
      click("#cancel"),
      { ...click("#cancel"), confirm: true },
      click("#cancel"),
      click("#retry"),
      click("#jump"),
      click("#foreign"),
    ],
    port,
  );
  assert.equal(live.observations[2].controls.at(-1)[1], "saved");
  assert.equal(live.observations[3].dialogs[0].accepted, false);
  assert.match(live.observations[3].hint, /confirm=true/);
  assert.equal(live.observations[4].dialogs[0].accepted, true);
  assert.equal(live.observations[4].controls.at(-1)[1], "204");
  assert.equal(live.observations[5].dialogs[0].accepted, false);
  assert.deepEqual(
    live.network.map((r) => r.status),
    [201, 200, 204, 503, 307],
  );
  assert.deepEqual(calls, ["POST /api", "GET /api", "DELETE /api", "POST /busy", "POST /redirect"]);
  assert.match(live.errors.join(" "), /跨源/);
  assert.match(live.errors.join(" "), /重定向/);
  assert.doesNotMatch(JSON.stringify(live), /do-not-echo/);
  home = "<script>fetch('/forbidden',{method:'POST'})</script>";
  await assert.rejects(preview([click("#save")], port), (e) =>
    /入口与当前项目 HTML 不一致/.test(e.stderr),
  );
  assert.equal(calls.length, 5);
  assert.equal(other, 0);
  assert.deepEqual(await readdir(root), ["index.html"]);
});
