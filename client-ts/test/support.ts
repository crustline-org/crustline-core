// Runs the node from the Rust workspace, and things that pretend to be a node.
import { type ChildProcess, execFileSync, spawn, spawnSync } from "node:child_process";
import { X509Certificate, createPrivateKey, generateKeyPairSync } from "node:crypto";
import { once } from "node:events";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { type AddressInfo, type Server, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import type { TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { subjectPublicKeyInfo } from "../src/certificate.ts";

export const NET = "0123456789abcdef";

const programs = process.env["CRUSTLINE_BIN"] ?? fileURLToPath(new URL("../../target/debug", import.meta.url));
const BUILD = "cargo build -p crustline-node -p crustline-client -p crustline-hub";

function program(name: string): string {
  const path = join(programs, name);
  if (!existsSync(path)) throw new Error(`${path} is missing. Run: ${BUILD}`);
  return path;
}

/** Runs a program of the workspace to its end and returns what it printed. */
export function run(name: string, folder: string, args: string[], input = ""): string {
  const { stdout, stderr, status } = spawnSync(program(name), args, { cwd: folder, input, encoding: "utf8" });
  if (status !== 0) throw new Error(`${name} failed: ${stderr}`);
  return stdout;
}

/** The recovery phrase in the output of a program that has created one. */
export const phraseIn = (output: string) => /^(?:[a-z]+ ){23}[a-z]+$/m.exec(output)![0];

async function start(t: TestContext, name: string, folder: string, args: string[]): Promise<ChildProcess> {
  const child = spawn(program(name), args, { cwd: folder, stdio: ["ignore", "pipe", "ignore"] });
  t.after(() => stop(child));
  // The node and the Hub print their identifier once they listen.
  const [line] = await Promise.race([once(createInterface({ input: child.stdout! }), "line"), once(child, "exit")]);
  if (typeof line !== "string") throw new Error(`${name} ended with ${line}`);
  return child;
}

/** Starts a Hub and returns its address. */
export async function startHub(t: TestContext): Promise<string> {
  const folder = temporaryFolder(t);
  run("crustline-hub", folder, ["init", "--network", NET]);
  const address = `127.0.0.1:${await freePort()}`;
  await start(t, "crustline-hub", folder, ["--plain-http", "--listen", address]);
  return `http://${address}`;
}

export function temporaryFolder(t: TestContext): string {
  const folder = mkdtempSync(join(tmpdir(), "crustline-"));
  t.after(() => rmSync(folder, { recursive: true, force: true }));
  return folder;
}

/** The files of a server in a folder of its own. */
export class Installation {
  readonly folder: string;
  readonly serverId: string;
  readonly phrase: string;

  /** With a phrase, restores that identity with a new working key. */
  constructor(t: TestContext, phrase?: string) {
    this.folder = temporaryFolder(t);
    const command = phrase === undefined ? "init" : "restore";
    const output = run("crustd", this.folder, [command, "--network", NET], phrase);
    this.serverId = /ServerID: ([0-9a-f]{64})/.exec(output)![1]!;
    this.phrase = phrase ?? phraseIn(output);
  }

  /** By default no Hub is reachable, which does not matter for the sign-in. */
  async start(t: TestContext, hub = "http://127.0.0.1:1"): Promise<RunningNode> {
    const port = await freePort();
    const options = ["--hub", hub, "--name", "Test", "--game", "org.example.test"];
    const addresses = ["--address", "127.0.0.1:27015", "--listen", `127.0.0.1:${port}`];
    const child = await start(t, "crustd", this.folder, ["run", ...options, ...addresses]);
    return { port, stop: () => stop(child) };
  }
}

export interface RunningNode {
  port: number;
  stop(): Promise<void>;
}

async function stop(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return;
  child.kill("SIGKILL");
  await once(child, "exit");
}

async function freePort(): Promise<number> {
  const server = createServer();
  const port = await listen(server);
  server.close();
  return port;
}

export async function listen(server: Server): Promise<number> {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return (server.address() as AddressInfo).port;
}

/** A new self-signed certificate. `algorithm` are the arguments of `openssl req -newkey`. */
export function makeCertificate(...algorithm: string[]): { key: string; cert: string } {
  const [name, ...options] = algorithm.length > 0 ? algorithm : ["ec", "-pkeyopt", "ec_paramgen_curve:P-256"];
  const args = ["req", "-x509", "-newkey", name!, ...options, "-nodes", "-keyout", "-", "-out", "-", "-subj", "/CN=test"];
  const output = execFileSync("openssl", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
  const part = (label: string) => new RegExp(`-----BEGIN ${label}-----[^]*?-----END ${label}-----\n`).exec(output)![0];
  return { key: part("PRIVATE KEY"), cert: part("CERTIFICATE") };
}

/** One element in DER. */
export function der(tag: number, ...parts: Uint8Array[]): Buffer {
  const content = Buffer.concat(parts);
  const { length } = content;
  if (length >= 0x10000) throw new RangeError("too long for this function");
  return Buffer.from([tag, ...(length < 0x80 ? [length] : [0x82, length >> 8, length & 0xff]), ...content]);
}

/**
 * A private key that claims to belong to the elliptic curve certificate of somebody else. OpenSSL compares only the
 * public part before it uses a key, so a server with it starts, but its signatures are wrong.
 */
export function pretendedKey(certificate: Uint8Array): string {
  const { publicKey } = new X509Certificate(certificate);
  const { crv, x, y } = publicKey.export({ format: "jwk" });
  const own = generateKeyPairSync("ec", { namedCurve: crv! }).privateKey;
  const point = Buffer.concat([Uint8Array.of(4), Buffer.from(x!, "base64url"), Buffer.from(y!, "base64url")]);
  // PrivateKeyInfo of RFC 5208 around ECPrivateKey of RFC 5915, with our number and the point of the other key.
  const number = Buffer.from(own.export({ format: "jwk" }).d!, "base64url");
  const info = subjectPublicKeyInfo(certificate);
  // The first element inside, after a header of two bytes.
  const algorithm = info.subarray(2, 4 + info[3]!);
  const inner = der(0x30, der(2, Uint8Array.of(1)), der(4, number), der(0xa1, der(3, Uint8Array.of(0), point)));
  const key = der(0x30, der(2, Uint8Array.of(0)), algorithm, der(4, inner));
  return createPrivateKey({ key, format: "der", type: "pkcs8" }).export({ format: "pem", type: "pkcs8" }).toString();
}
