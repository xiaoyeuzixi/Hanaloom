import assert from "node:assert/strict";
import test from "node:test";
import { insertDictation } from "../app/src/features/chat/dictationText.ts";

test("只替换选区，保留前后草稿与中英标点", () => {
  assert.deepEqual(insertDictation("请检查这里。", 3, 5, " 这份报告 ", 20000), {
    text: "请检查这份报告。",
    cursor: 7,
    clipped: false,
  });
  assert.equal(insertDictation("请使用输入", 3, 3, "English", 20000).text, "请使用English输入");
  assert.equal(insertDictation("one three", 4, 4, "two", 20000).text, "one two three");
  assert.equal(insertDictation("one", 3, 3, "two.", 20000).text, "one two.");
  assert.equal(
    insertDictation("", 0, 0, "你好， 欢迎。 Hello world.", 20000).text,
    "你好，欢迎。 Hello world.",
  );
});

test("空输入不删除选区，长输入不截断后文或半个代理对", () => {
  assert.equal(insertDictation("请保留", 1, 3, "  ", 20000).text, "请保留");
  assert.deepEqual(insertDictation("甲乙", 1, 1, "一🌙二", 4), {
    text: "甲一乙",
    cursor: 2,
    clipped: true,
  });
  assert.equal(insertDictation("已经满了", 2, 2, "不要挤掉", 4).text, "已经满了");
});
