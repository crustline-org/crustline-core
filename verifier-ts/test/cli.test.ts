import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { NET, NOW, delegation, inception, record } from "./support.ts";

const cli = fileURLToPath(new URL("../src/cli.ts", import.meta.url));
const hex = (bytes: Uint8Array) => Buffer.from(bytes).toString("hex");
const run = (input: string, ...args: string[]) => spawnSync(process.execPath, [cli, ...args], { input, encoding: "utf8" });
const options = ["--net", hex(NET), "--now", `${NOW}`];

test("prints one result per line and remembers identities", () => {
  const lines = [record(), inception(), delegation(), record()].map(hex);
  const { stdout, stderr, status } = run([...lines, "", "00"].join("\n") + "\n", ...options);
  assert.equal(stdout, "bad_chain\nok\nok\nok\nbad_format\nbad_format\n");
  assert.equal(stderr, "");
  assert.equal(status, 0);
});

test("without --now it uses the system clock", () => {
  const { stdout } = run([inception(), delegation({ 0: 0n, 3: 0n, 4: 0n }, { 5: 0n })].map(hex).join("\n"), "--net", hex(NET));
  assert.equal(stdout, "ok\nexpired\n");
});

test("a line that is not hexadecimal stops the program", () => {
  for (const line of ["0", "0g", " 00"]) {
    const { stdout, stderr, status } = run(`00\n${line}\n00\n`, ...options);
    assert.equal(stdout, "bad_format\n");
    assert.match(stderr, /line 2/);
    assert.equal(status, 2);
  }
});

test("wrong arguments are reported", () => {
  for (const args of [[], ["--net", "00"], ["--net", hex(NET), "--now", "x"], ["--net", hex(NET), "--other"]]) {
    const { stdout, stderr, status } = run("00\n", ...args);
    assert.equal(stdout, "");
    assert.match(stderr, /Usage/);
    assert.equal(status, 2);
  }
});
