import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { test } from "node:test";
import { subjectPublicKeyInfo } from "../src/certificate.ts";
import { der, makeCertificate } from "./support.ts";

const SEQUENCE = 0x30;
const INTEGER = 0x02;
const VERSION = der(0xa0, der(INTEGER, Uint8Array.of(2)));
const serial = der(INTEGER, Uint8Array.of(1));
const empty = der(SEQUENCE);

const certificate = (...fields: Uint8Array[]) => der(SEQUENCE, der(SEQUENCE, ...fields), empty, der(0x03));

test("agrees with OpenSSL on ordinary certificates", () => {
  for (const algorithm of [["ec", "-pkeyopt", "ec_paramgen_curve:P-256"], ["ed25519"], ["rsa:2048"]]) {
    const { cert } = makeCertificate(...algorithm);
    const pem = execFileSync("openssl", ["x509", "-noout", "-pubkey"], { input: cert, encoding: "utf8" });
    const expected = Buffer.from(pem.replace(/-----.*-----|\n/g, ""), "base64");
    assert.deepEqual(Buffer.from(subjectPublicKeyInfo(new X509Certificate(cert).raw)), expected);
  }
});

test("returns the exact bytes, with and without a version field", () => {
  for (const size of [1, 200, 5000]) {
    const key = der(SEQUENCE, Buffer.alloc(size, 7));
    for (const start of [[VERSION, serial], [serial]]) {
      const found = subjectPublicKeyInfo(certificate(...start, empty, empty, empty, empty, key, der(0xa3)));
      assert.deepEqual(Buffer.from(found), key);
    }
  }
});

test("refuses what is not a certificate", () => {
  const whole = certificate(VERSION, serial, empty, empty, empty, empty, der(SEQUENCE, Buffer.alloc(200)));
  const wrongTag = certificate(VERSION, serial, empty, empty, empty, empty, serial);
  const tooShort = certificate(VERSION, serial, empty, empty);
  const indefinite = Buffer.from([0x30, 0x80, 0, 0]);
  for (const input of [Buffer.alloc(0), whole.subarray(0, -10), whole.subarray(0, 50), wrongTag, tooShort, indefinite]) {
    assert.throws(() => subjectPublicKeyInfo(input), /certificate/);
  }
});
