import { test } from "node:test";
import assert from "node:assert/strict";
import { splitPreviewDir, splitPreviewPath } from "../src/preview-path.ts";

test("splitPreviewPath handles POSIX, Windows drive, UNC and roots", () => {
  assert.deepEqual(splitPreviewPath("/data/docs/a.txt"), { name: "a.txt", dir: "/data/docs" });
  assert.deepEqual(splitPreviewPath("/a.txt"), { name: "a.txt", dir: "/" });
  assert.deepEqual(splitPreviewPath("/"), { name: "", dir: "/" });
  assert.deepEqual(splitPreviewPath("C:\\a.txt"), { name: "a.txt", dir: "C:\\" });
  assert.deepEqual(splitPreviewPath("D:\\资料\\2026\\a.xlsx"), {
    name: "a.xlsx",
    dir: "D:\\资料\\2026",
  });
  assert.deepEqual(splitPreviewPath("C:/资料/a.txt"), { name: "a.txt", dir: "C:/资料" });
  assert.deepEqual(splitPreviewPath("\\\\server\\share\\dir\\a.txt"), {
    name: "a.txt",
    dir: "\\\\server\\share\\dir",
  });
  assert.deepEqual(splitPreviewPath("\\\\server\\share\\a.txt"), {
    name: "a.txt",
    dir: "\\\\server\\share",
  });
  assert.deepEqual(splitPreviewPath("a.txt"), { name: "a.txt", dir: "" });
  assert.deepEqual(splitPreviewPath("docs/a.txt"), { name: "a.txt", dir: "docs" });
  assert.deepEqual(splitPreviewPath("docs\\中文 a.txt"), { name: "中文 a.txt", dir: "docs" });
});

test("splitPreviewDir keeps root/prefix and last directory for middle ellipsis", () => {
  assert.deepEqual(splitPreviewDir("/data/docs"), { prefix: "/data/", tail: "docs" });
  assert.deepEqual(splitPreviewDir("/"), { prefix: "/", tail: "" });
  assert.deepEqual(splitPreviewDir("/a"), { prefix: "/", tail: "a" });
  assert.deepEqual(splitPreviewDir("C:\\"), { prefix: "C:\\", tail: "" });
  assert.deepEqual(splitPreviewDir("D:\\资料\\2026"), { prefix: "D:\\资料\\", tail: "2026" });
  assert.deepEqual(splitPreviewDir("\\\\server\\share\\dir"), {
    prefix: "\\\\server\\share\\",
    tail: "dir",
  });
  assert.deepEqual(splitPreviewDir("\\\\server\\share\\团队\\2026\\资料"), {
    prefix: "\\\\server\\share\\团队\\2026\\",
    tail: "资料",
  });
  assert.deepEqual(splitPreviewDir("\\\\server\\share"), {
    prefix: "\\\\server\\share",
    tail: "",
  });
  assert.deepEqual(splitPreviewDir("docs"), { prefix: "", tail: "docs" });
  assert.deepEqual(splitPreviewDir(""), { prefix: "", tail: "" });
  // Long CJK directory: tail never swallowed into prefix.
  const long = "/data/资料库/2026年度/第一季度/项目归档/终稿";
  const parts = splitPreviewDir(long);
  assert.equal(parts.prefix, "/data/资料库/2026年度/第一季度/项目归档/");
  assert.equal(parts.tail, "终稿");
});
