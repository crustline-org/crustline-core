// Reads one hexadecimal wire record per line and prints `ok` or the result code for each.
import { once } from "node:events";
import { createInterface } from "node:readline";
import { parseArgs } from "node:util";
import { Verifier } from "./verifier.ts";

const USAGE = `Usage: node src/cli.ts --net <16 hex digits> [--now <Unix milliseconds>] < records.txt

  --net  the network the verifier belongs to
  --now  a fixed time; without it the system clock is used
`;

function fail(message: string): never {
  process.stderr.write(`${message}\n`);
  process.exit(2);
}

function readOptions(): { net: Uint8Array; now: bigint | undefined } {
  let values: { net?: string; now?: string };
  try {
    values = parseArgs({ options: { net: { type: "string" }, now: { type: "string" } } }).values;
  } catch (error) {
    fail(`${(error as Error).message}\n${USAGE}`);
  }
  if (!/^[0-9a-fA-F]{16}$/.test(values.net ?? "")) fail(`--net is missing or malformed\n${USAGE}`);
  if (values.now !== undefined && !/^\d+$/.test(values.now)) fail(`--now is malformed\n${USAGE}`);
  return { net: Buffer.from(values.net!, "hex"), now: values.now === undefined ? undefined : BigInt(values.now) };
}

const { net, now: fixed } = readOptions();
const verifier = new Verifier(net);
let now = fixed ?? 0n;
let lineNumber = 0;

for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
  lineNumber++;
  if (!/^(?:[0-9a-fA-F]{2})*$/.test(line)) {
    // Lets the lines already written reach a pipe before the program ends.
    process.exitCode = 2;
    process.stderr.write(`line ${lineNumber} is not hexadecimal\n`);
    break;
  }
  if (fixed === undefined) {
    const clock = BigInt(Date.now());
    if (clock > now) now = clock;
  }
  if (!process.stdout.write(`${verifier.process(Buffer.from(line, "hex"), now)}\n`)) await once(process.stdout, "drain");
}
