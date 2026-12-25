// Signs a player in to a node. The recovery phrase of the player comes from the standard input.
import { text } from "node:stream/consumers";
import { parseArgs } from "node:util";
import { InvalidPhrase, decodePhrase } from "../../verifier-ts/src/identity.ts";
import { signIn } from "./sign-in.ts";

const USAGE = `Usage: node src/cli.ts --net <16 hex digits> --server <ServerID> --address <host:port> < phrase.txt

Prints "new" or "known" and the key by which the server knows the player.
`;

function fail(message: string, code: 1 | 2): never {
  process.stderr.write(`${message}\n`);
  process.exit(code);
}

const hexadecimal = (value: string | undefined, length: number) =>
  value?.length === 2 * length && /^[0-9a-fA-F]+$/.test(value) ? Uint8Array.from(Buffer.from(value, "hex")) : undefined;

function readOptions() {
  const option = { type: "string" } as const;
  let values: { net?: string; server?: string; address?: string };
  try {
    values = parseArgs({ options: { net: option, server: option, address: option } }).values;
  } catch (error) {
    fail(`${(error as Error).message}\n${USAGE}`, 2);
  }
  const net = hexadecimal(values.net, 8);
  const serverId = hexadecimal(values.server, 32);
  const [, host, digits] = /^(?:\[([^\]]+)\]|[^:]+):(\d{1,5})$/.exec(values.address ?? "") ?? [];
  const port = Number(digits);
  if (net === undefined) fail(`--net is missing or malformed\n${USAGE}`, 2);
  if (serverId === undefined) fail(`--server is missing or malformed\n${USAGE}`, 2);
  if (!(port >= 1 && port <= 65535)) fail(`--address is missing or malformed\n${USAGE}`, 2);
  return { net, serverId, host: host ?? values.address!.slice(0, values.address!.lastIndexOf(":")), port };
}

async function readSecret(): Promise<Uint8Array> {
  try {
    return decodePhrase(await text(process.stdin));
  } catch (error) {
    if (error instanceof InvalidPhrase) fail(`the standard input is not a recovery phrase: ${error.message}`, 2);
    throw error;
  }
}

const { net, serverId, host, port } = readOptions();
const secret = await readSecret();
try {
  const { player, isNew } = await signIn(host, port, { net, serverId, known: [] }, secret);
  process.stdout.write(`${isNew ? "new" : "known"} ${Buffer.from(player).toString("hex")}\n`);
} catch (error) {
  fail((error as Error).message, 1);
}
