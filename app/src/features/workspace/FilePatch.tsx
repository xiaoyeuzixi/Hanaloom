import { memo } from "react";

// 每段差异重新读取行号。删除行对应旧文件，新增行与上下文对应新文件。
export const FilePatch = memo(function FilePatch({ text }: { text: string }) {
  let previous = 0;
  let current = 0;
  let inHunk = false;
  const lines = text.split("\n");
  if (lines.at(-1) === "") lines.pop();
  return (
    <pre className="workspace-diff">
      {lines.map((line, index) => {
        const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
        let number: number | undefined;
        let kind = "meta";
        if (hunk) {
          previous = Number(hunk[1]);
          current = Number(hunk[2]);
          inHunk = true;
          kind = "hunk";
        } else if (inHunk) {
          switch (line[0]) {
            case "+":
              number = current++;
              kind = "add";
              break;
            case "-":
              number = previous++;
              kind = "remove";
              break;
            case " ":
              number = current++;
              previous++;
              kind = "context";
              break;
          }
        }
        return (
          // biome-ignore lint/suspicious/noArrayIndexKey: 同一份不可变差异按原始顺序显示，空行及上下文可重复。
          <span key={index} className={`patch-row diff-${kind}`} data-line={number}>
            <code>{line || " "}</code>
            {"\n"}
          </span>
        );
      })}
    </pre>
  );
});
