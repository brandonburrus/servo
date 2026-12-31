import { Problem } from "../model/server";
import { decoded, encoded } from "./key";

/**
 * A passkey, which the owner uses when they come back after a while. It belongs to the name `localhost`,
 * whatever the port, so each browser has one of its own, and is asked for that one only.
 */

/** What is told about it when it was made. */
export interface Made {
  id: string;
  key: string;
  client: string;
  data: string;
}
export interface Used {
  client: string;
  data: string;
  signature: string;
}

/** P-256, the one kind that Servo reads. */
const ES256 = -7;
const written = (it: ArrayBuffer) => encoded(new Uint8Array(it));

export const canHave = () => "PublicKeyCredential" in window;
/** Whether this computer can make one by itself, such as with a fingerprint. Otherwise it takes a security key or a phone. */
export const hasOwn = async () => canHave() && (await PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable().catch(() => false));

/** Have the owner make one. A second one for the same browser takes the place of the first. */
export async function makes(asked: { browser: string; challenge: string }, name: string): Promise<Made> {
  const it = await navigator.credentials.create({
    publicKey: {
      challenge: decoded(asked.challenge), rp: { id: location.hostname, name: "Servo" },
      user: { id: new TextEncoder().encode(asked.browser), name: `Servo, ${name}`, displayName: `Servo, ${name}` },
      pubKeyCredParams: [{ type: "public-key", alg: ES256 }],
      authenticatorSelection: { residentKey: "preferred", userVerification: "required" },
    },
  }).catch((error: unknown) => {
    const isOther = error instanceof DOMException && error.name === "NotSupportedError";
    throw new Problem(isOther ? "Servo can’t use the kind of passkey that this device makes" : "No passkey was added");
  }) as PublicKeyCredential;
  const answer = it.response as AuthenticatorAttestationResponse;
  const key = answer.getPublicKey();
  if (!key) throw new Problem("Servo can’t use the kind of passkey that this device makes");
  return { id: written(it.rawId), key: written(key), client: written(answer.clientDataJSON), data: written(answer.getAuthenticatorData()) };
}

/** Have the owner use the one that is asked for. */
export async function uses(asked: { passkey: string; challenge: string }): Promise<Used> {
  const it = await navigator.credentials.get({
    publicKey: {
      challenge: decoded(asked.challenge), rpId: location.hostname, userVerification: "required",
      allowCredentials: [{ type: "public-key", id: decoded(asked.passkey) }],
    },
  }) as PublicKeyCredential;
  const answer = it.response as AuthenticatorAssertionResponse;
  return { client: written(answer.clientDataJSON), data: written(answer.authenticatorData), signature: written(answer.signature) };
}

// Whether the owner was asked for one here. It is only about the offer: Servo itself knows who has one.
const OFFERED = "servo.passkey";
export const wasOffered = () => localStorage.getItem(OFFERED) !== null;
export const offered = (was: boolean) => (was ? localStorage.setItem(OFFERED, "1") : localStorage.removeItem(OFFERED));
