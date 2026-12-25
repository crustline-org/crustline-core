// CRUST-5, section 1: the public key of a certificate, as the exact bytes that the certificate contains.
//
// `X509Certificate.publicKey` is not used, because exporting it encodes the key again.

const SEQUENCE = 0x30;
const INTEGER = 0x02;
const VERSION = 0xa0;

interface Element {
  tag: number;
  /** With the tag and the length. */
  whole: Uint8Array;
  content: Uint8Array;
}

/** Returns the field `subjectPublicKeyInfo` of a certificate in DER, with its tag and length. */
export function subjectPublicKeyInfo(certificate: Uint8Array): Uint8Array {
  const toBeSigned = children(expect(first(certificate), SEQUENCE).content).next().value;
  const fields = [...children(expect(toBeSigned, SEQUENCE).content)];
  if (fields[0]?.tag === VERSION) fields.shift();
  expect(fields[0], INTEGER);
  // After the serial number: signature algorithm, issuer, validity, subject.
  return expect(fields[5], SEQUENCE).whole;
}

function* children(content: Uint8Array): Generator<Element, undefined> {
  for (let rest = content; rest.length > 0; ) {
    const element = first(rest);
    yield element;
    rest = rest.subarray(element.whole.length);
  }
}

function first(input: Uint8Array): Element {
  const [tag, initial] = input;
  if (tag === undefined || initial === undefined) throw malformed();
  let start = 2;
  let length = initial;
  if (initial >= 0x80) {
    start += initial & 0x7f;
    // A length of three bytes already allows 16 MiB. 0x80 is the indefinite form, which DER forbids.
    if (start === 2 || start > 5 || input.length < start) throw malformed();
    length = input.subarray(2, start).reduce((sum, byte) => sum * 256 + byte, 0);
  }
  if (input.length < start + length) throw malformed();
  return { tag, whole: input.subarray(0, start + length), content: input.subarray(start, start + length) };
}

function expect(element: Element | undefined, tag: number): Element {
  if (element?.tag !== tag) throw malformed();
  return element;
}

const malformed = () => new Error("the certificate is malformed");
