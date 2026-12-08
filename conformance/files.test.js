// #7933: a chip's file with spaces and Hangul in its name reaches 'open' whole (pirep · default app), and
// markdown.js makes that chip from the path alone on its line, in inline code, or a pirep:// link
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync, readFileSync, chmodSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { startServer } from "./harness.js";
import { renderMarkdown } from "../src/markdown.js";

test("a file named with spaces and Hangul opens from its chip (#7933)", async () => {
  const dir = mkdtempSync(join(tmpdir(), "pilo-files-")), bin = join(dir, "bin"), log = join(dir, "open.log");
  mkdirSync(bin);
  writeFileSync(join(bin, "open"), `#!/bin/sh\nprintf '%s\\n' "$@" > '${log}'\n`); chmodSync(join(bin, "open"), 0o755);
  const file = join(dir, "감시 구성.html"); writeFileSync(file, "<p>x</p>");
  const esc = (v) => String(v).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const chip = (t) => [...renderMarkdown(t, esc).matchAll(/data-path="([^"]+)"/g)].map((m) => m[1]);
  const link = "pirep://" + file.split("/").map(encodeURIComponent).join("/");
  assert.deepEqual(chip(`링크 다시:\n${file}\n\n그리고`), [file], "alone on its line");
  assert.deepEqual(chip("`" + file + "` 여기"), [file], "in inline code");
  assert.deepEqual(chip(`열기: [감시 구성](${link})`), [file], "a pirep link");
  assert.deepEqual(chip("/Users/a/b.html 그리고 봐"), ["/Users/a/b.html"], "in a sentence a space still ends it");
  const srv = await startServer({ env: { PATH: `${bin}:${process.env.PATH}` } });
  try {
    const r = await srv.api("POST", "/api/files/act", { act: "pirep", path: file, kind: "file" });
    assert.equal(r.status, 201, r.text);
    assert.deepEqual(readFileSync(log, "utf8").trim().split("\n"), ["-b", "com.garamnoh.pirep", file]);
  } finally { await srv.stop(); }
});
