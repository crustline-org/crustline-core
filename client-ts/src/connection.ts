// CRUST-5, sections 1 and 2: one connection to a node, and requests on it.
import { once } from "node:events";
import http2 from "node:http2";
import tls from "node:tls";
import { sha256 } from "../../verifier-ts/src/hash.ts";
import { subjectPublicKeyInfo } from "./certificate.ts";

const MAX_ANSWER = 64 * 1024;

/** The node understood the request and says no. */
export class Refused extends Error {}

/** An encrypted connection. Who is at the other end is not known yet. */
export class Connection {
  /** The certificate of the other end, in DER. */
  readonly certificate: Uint8Array;
  /** Identifies the key of that certificate. */
  readonly channel: Uint8Array;
  readonly #session: http2.ClientHttp2Session;

  private constructor(session: http2.ClientHttp2Session, certificate: Uint8Array) {
    this.#session = session;
    this.certificate = certificate;
    this.channel = sha256(subjectPublicKeyInfo(certificate));
  }

  static async open(host: string, port: number, signal?: AbortSignal): Promise<Connection> {
    const socket = tls.connect({
      host,
      port,
      minVersion: "TLSv1.3",
      ALPNProtocols: ["h2"],
      // No authority vouches for the certificate. OpenSSL still checks that the other end has its key.
      rejectUnauthorized: false,
    });
    try {
      await once(socket, "secureConnect", signal ? { signal } : {});
      if (socket.alpnProtocol !== "h2") throw new Error("the server does not offer HTTP/2");
      const certificate = socket.getPeerX509Certificate();
      if (certificate === undefined) throw new Error("the server has no certificate");
      // Every request uses this socket, so the certificate is the one of the requests.
      const session = http2.connect("https://node.invalid", { createConnection: () => socket });
      // Requests under way report the failure themselves.
      session.on("error", () => {});
      return new Connection(session, Uint8Array.from(certificate.raw));
    } catch (error) {
      socket.destroy();
      throw error;
    }
  }

  close(): void {
    this.#session.destroy();
  }

  async post(path: string, body: Uint8Array, signal?: AbortSignal): Promise<Uint8Array> {
    const headers = { ":method": "POST", ":path": path, "content-type": "application/cbor" };
    const stream = this.#session.request(headers, signal ? { signal } : {});
    // Listens before anything is awaited, so that no failure is missed.
    const response = once(stream, "response");
    stream.end(body);
    const [{ ":status": status }] = await response;
    const chunks: Uint8Array[] = [];
    let length = 0;
    for await (const chunk of stream) {
      length += chunk.length;
      if (length > MAX_ANSWER) throw new Error("the answer is too long");
      chunks.push(chunk);
    }
    const answer = Uint8Array.from(Buffer.concat(chunks));
    if (status === 403) throw new Refused(`the server refused: ${printable(answer)}`);
    if (status !== 200) throw new Error(`the server answered with status ${status}`);
    return answer;
  }
}

/** The text comes from the server, so characters that could control a terminal are replaced. */
function printable(text: Uint8Array): string {
  return new TextDecoder().decode(text.subarray(0, 200)).replace(/[^\p{L}\p{N}\p{P}\p{S} ]/gu, "\ufffd");
}
