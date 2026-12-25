// Ed25519 by libsodium. Its `crypto_sign_verify_detached` applies the conditions of
// CRUST-1, section 4; the tests check this for the pinned version.
import sodium from "libsodium-wrappers";

await sodium.ready;

export function verify(signature: Uint8Array, message: Uint8Array, publicKey: Uint8Array): boolean {
  return sodium.crypto_sign_verify_detached(signature, message, publicKey);
}

export function publicKeyFromSeed(seed: Uint8Array): Uint8Array {
  return sodium.crypto_sign_seed_keypair(seed).publicKey;
}

export function sign(message: Uint8Array, seed: Uint8Array): Uint8Array {
  return sodium.crypto_sign_detached(message, sodium.crypto_sign_seed_keypair(seed).privateKey);
}
