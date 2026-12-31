/** What proves to Servo that this is the browser it let in. The key was made here, and no script can read its private half. */
export interface Kept {
  /** Who Servo knows this browser as, and which Servo that is. */
  browser: string;
  servo: string;
  key: CryptoKey;
}

const encoder = new TextEncoder();
const RULE = { name: "ECDSA", namedCurve: "P-256" } as const;

export const encoded = (bytes: Uint8Array) =>
  btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
export const decoded = (text: string) => Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/")), (it) => it.charCodeAt(0));

export interface Asked {
  challenge: string;
  servo: string;
}

/** The bytes to sign. Each part has its length before it, as in `plugins/web/src/signed.rs`. */
export function bytesOf(asked: Asked, address: string, signIn?: { code: string; key: Uint8Array }) {
  const parts = [
    encoder.encode("servo web 1"), encoder.encode(signIn ? "sign-in" : "connect"), encoder.encode(asked.servo),
    encoder.encode(address), decoded(asked.challenge), ...(signIn ? [encoder.encode(signIn.code), signIn.key] : []),
  ];
  const bytes = new Uint8Array(parts.reduce((all, it) => all + 8 + it.length, 0));
  const view = new DataView(bytes.buffer);
  let at = 0;
  for (const part of parts) {
    view.setBigUint64(at, BigInt(part.length));
    bytes.set(part, at + 8);
    at += 8 + part.length;
  }
  return bytes;
}

const signed = async (key: CryptoKey, bytes: Uint8Array<ArrayBuffer>) =>
  encoded(new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, key, bytes)));

/** What a new browser answers, with the key that it is known by once Servo takes it. */
export async function signsIn(asked: Asked, address: string, code: string, name: string) {
  const pair = await crypto.subtle.generateKey(RULE, false, ["sign", "verify"]);
  const key = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  const signature = await signed(pair.privateKey, bytesOf(asked, address, { code, key }));
  return { says: { do: "sign-in", code, key: encoded(key), name, signature }, key: pair.privateKey };
}

/** What a browser answers that Servo knows. */
export const connects = async (asked: Asked, address: string, kept: Kept) =>
  ({ do: "connect", browser: kept.browser, signature: await signed(kept.key, bytesOf(asked, address)) });

// A key can only be kept in a database: other storage holds text, and this one can't be written as text.

const ONE = "this";
function store<T>(mode: IDBTransactionMode, use: (all: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  return new Promise((done, fail) => {
    const opening = indexedDB.open("servo", 1);
    opening.onupgradeneeded = () => opening.result.createObjectStore("key");
    opening.onerror = () => fail(opening.error);
    opening.onsuccess = () => {
      const base = opening.result;
      const work = base.transaction("key", mode);
      const asked = use(work.objectStore("key"));
      work.oncomplete = () => {
        base.close();
        done(asked.result);
      };
      work.onerror = work.onabort = () => {
        base.close();
        fail(work.error);
      };
    };
  });
}
export const kept = () => store<Kept | undefined>("readonly", (all) => all.get(ONE));
export const keep = (it: Kept) => store("readwrite", (all) => all.put(it, ONE));
export const forget = () => store("readwrite", (all) => all.delete(ONE));
