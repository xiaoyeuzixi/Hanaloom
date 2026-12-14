// biome-ignore-all lint/performance/useDomNodeTextContent: 页面观察只读取用户能看见的正文与控件名称。
// biome-ignore lint/correctness/noUnusedVariables: 该函数由 Rust 通过 include_str! 注入页面后调用，文件内无引用。
function performPageAction([action, scope, token, origin]) {
  const slot = Symbol.for("hanaloom.page.controls");
  const visible = (e) =>
    e.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) &&
    e.getClientRects().length > 0;
  const fail = (reason, code) => ({ ok: false, reason, code });
  const controlName = (e) =>
    (
      e.getAttribute("aria-label") ||
      e.labels?.[0]?.innerText ||
      e.innerText ||
      e.getAttribute("title") ||
      ""
    )
      .trim()
      .slice(0, 120);
  const collectionSelector = 'ul, ol, [role="list"], table';
  const headingSelector = 'h2, h3, h4, h5, h6, [role="heading"]';
  function readCollections(position, budget) {
    const root = document.querySelector('main, [role="main"]') || document.body;
    if (!root || budget < 240) return [];
    const groups = [];
    const add = (container, kind, candidates, minimum = 1) => {
      const items = Array.from(candidates).filter(visible);
      if (items.length >= minimum && (position === undefined || position <= items.length)) {
        groups.push({ container, kind, items });
      }
    };
    for (const container of root.querySelectorAll(collectionSelector)) {
      if (container.tagName === "TABLE") {
        add(
          container,
          "table",
          [...container.tBodies].flatMap((body) =>
            [...body.rows].filter((row) => row.querySelector(":scope > td")),
          ),
        );
      } else {
        add(
          container,
          "list",
          [...container.children].filter((item) => item.matches('li, [role="listitem"]')),
        );
      }
    }
    // 同一容器内并列的标题卡片以页面文档顺序编号，包括在视口下方已经加载的条目。
    const cards = new Map();
    for (const heading of root.querySelectorAll(headingSelector)) {
      const item = heading.parentElement;
      const container = item?.parentElement;
      if (
        !container ||
        !item.matches("div, article, section, a") ||
        container.closest(collectionSelector)
      )
        continue;
      if (!cards.has(container)) cards.set(container, new Set());
      cards.get(container).add(item);
    }
    for (const [container, items] of cards) add(container, "cards", items, 3);
    const result = [];
    for (const { container, kind, items } of groups
      .sort((a, b) => b.items.length - a.items.length)
      .slice(0, 4)) {
      const heading = container.previousElementSibling;
      const name = (
        container.getAttribute("aria-label") ||
        container.caption?.innerText ||
        (heading?.matches(headingSelector) && heading.innerText) ||
        container.id
      )
        .trim()
        .slice(0, 80)
        .toWellFormed();
      const group = { kind, name, count: items.length, items: [] };
      budget -= JSON.stringify(group).length + 1;
      for (
        let i = position === undefined ? 0 : position - 1;
        i < (position ?? Math.min(items.length, 32));
        i += 1
      ) {
        const text = (items[i].innerText ?? "").trim().replace(/\s+/g, " ");
        const item = {
          position: i + 1,
          text: text.length > 240 ? `${text.slice(0, 239).toWellFormed()}…` : text,
        };
        const size = JSON.stringify(item).length + 1;
        if (budget < size) break;
        group.items.push(item);
        budget -= size;
      }
      if (group.items.length) result.push(group);
    }
    return result;
  }
  // 动作提交后网页仍可能跳转，执行时再次核对所在页面。
  const url = new URL(location.href);
  const { protocol, hostname, username, password } = url;
  if (
    !["http:", "https:"].includes(protocol) ||
    !hostname ||
    (origin && origin !== url.origin) ||
    username ||
    password ||
    ["tauri.localhost", "ipc.localhost"].includes(hostname.replace(/\.$/, ""))
  ) {
    delete window[slot];
    return fail("网页已离开可操作的地址。");
  }
  if (
    Array.from(
      document.querySelectorAll(
        'input[type="password"],input[autocomplete="one-time-code"],input[autocomplete^="cc-"]',
      ),
    ).some(visible)
  ) {
    delete window[slot];
    return fail("当前页面有需要人工输入的字段，请用户接管。");
  }
  if (action.action === "observe") {
    if (
      action.position !== undefined &&
      (!Number.isInteger(action.position) || action.position < 1)
    )
      return fail("条目位置须为从 1 开始的整数。");
    const controls = Array.from(
      document.querySelectorAll(
        'button, a[href], select, [role="button"], input[type="button"], input[type="submit"]',
      ),
    )
      .filter((e) => visible(e) && !e.matches(':disabled,[aria-disabled="true"]'))
      .slice(0, 80);
    window[slot] = { scope, token, controls };
    const snapshot = {
      ok: true,
      observation: token,
      title: document.title.slice(0, 180),
      text: (document.body?.innerText ?? "").slice(0, action.position === undefined ? 7000 : 800),
      controls: controls.map((e, i) => ({
        element: i + 1,
        role: e.getAttribute("role") || e.tagName.toLowerCase(),
        name: controlName(e),
        options:
          e.tagName === "SELECT"
            ? Array.from(e.options)
                .slice(0, 40)
                .map((o) => ({
                  value: o.value.slice(0, 140),
                  label: o.label.slice(0, 100),
                  selected: o.selected,
                }))
            : undefined,
      })),
    };
    // 预留地址和序列化开销，保证新增的编号不会挤掉原有观察内容。
    const budget = Math.min(
      4200,
      15_900 - JSON.stringify(snapshot).length - JSON.stringify(url.href).length,
    );
    const collections = readCollections(action.position, budget);
    if (collections.length) snapshot.collections = collections;
    return snapshot;
  }
  const seen = window[slot];
  if (!seen || seen.token !== action.observation || seen.scope !== scope)
    return fail("请先重新观察当前页面。", "staleObservation");
  delete window[slot];
  if (action.action === "scroll") {
    window.scrollBy(0, (action.down ? 1 : -1) * innerHeight * 0.8);
    return { ok: true };
  }
  const e = seen.controls[action.element - 1];
  if (!e?.isConnected || !visible(e) || e.matches(':disabled,[aria-disabled="true"]'))
    return fail("控件已变动，请重新观察。", "staleObservation");
  const control = controlName(e);
  e.scrollIntoView({ block: "nearest" });
  if (action.action === "click") e.click();
  else if (
    action.action === "select" &&
    e.tagName === "SELECT" &&
    Array.from(e.options).some((o) => o.value === action.value && !o.disabled)
  ) {
    e.value = action.value;
    e.dispatchEvent(new Event("input", { bubbles: true }));
    e.dispatchEvent(new Event("change", { bubbles: true }));
  } else return fail("所选控件或选项不匹配，请重新观察。");
  return { ok: true, control };
}
