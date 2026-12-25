import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { Installation, NET } from "./support.ts";

const cli = fileURLToPath(new URL("../src/cli.ts", import.meta.url));
const PHRASE = `${"abandon ".repeat(23)}art`;
const run = (input: string, ...args: string[]) => spawnSync(process.execPath, [cli, ...args], { input, encoding: "utf8" });

test("signs in and shows how the server knows the player", async (t) => {
  const server = new Installation(t);
  const { port } = await server.start(t);
  const args = ["--net", NET, "--server", server.serverId, "--address", `127.0.0.1:${port}`];
  const first = run(`${PHRASE}\n`, ...args);
  assert.equal(first.stderr, "");
  assert.match(first.stdout, /^new [0-9a-f]{64}\n$/);
  assert.equal(run(PHRASE, ...args).stdout, first.stdout.replace("new", "known"));
});

test("a failed sign-in ends with code 1", async (t) => {
  const [wanted, other] = [new Installation(t), new Installation(t)];
  const { port } = await other.start(t);
  const result = run(PHRASE, "--net", NET, "--server", wanted.serverId, "--address", `127.0.0.1:${port}`);
  assert.deepEqual([result.status, result.stdout], [1, ""]);
  assert.match(result.stderr, /^this is not the expected server: bad_chain\n$/);
});

test("wrong input ends with code 2", () => {
  const good = { "--net": NET, "--server": "0".repeat(64), "--address": "[::1]:7443" };
  const wrong = [{ "--net": "00" }, { "--server": "x" }, { "--address": "example" }, { "--address": "example:0" }, { "--address": "a:65536" }];
  for (const change of wrong) {
    const result = run(PHRASE, ...Object.entries({ ...good, ...change }).flat());
    assert.equal(result.status, 2);
    assert.match(result.stderr, /Usage/);
  }
  const noPhrase = run("abandon", ...Object.entries(good).flat());
  assert.equal(noPhrase.status, 2);
  assert.match(noPhrase.stderr, /24 words/);
});
