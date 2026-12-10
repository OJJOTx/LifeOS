import type { SanitizedTabObservation } from "./sanitizer.js";

const DB_NAME = "lifeos_browser_spool";
const STORE_NAME = "events";
const MAX_SPOOL_ITEMS = 500;

export interface SpooledEntry {
  seq?: number;
  payload: SanitizedTabObservation;
}

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, 1);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_NAME)) {
        db.createObjectStore(STORE_NAME, { keyPath: "seq", autoIncrement: true });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

export async function enqueueBounded(payload: SanitizedTabObservation): Promise<void> {
  const db = await openDb();
  try {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, "readwrite");
      const store = tx.objectStore(STORE_NAME);
      const countReq = store.count();
      countReq.onsuccess = () => {
        if (countReq.result >= MAX_SPOOL_ITEMS) {
          const cursorReq = store.openCursor();
          cursorReq.onsuccess = () => {
            const c = cursorReq.result;
            if (c) {
              c.delete();
            }
          };
        }
        store.add({ payload });
      };
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

export async function peekBatch(limit = 32): Promise<SpooledEntry[]> {
  const db = await openDb();
  try {
    return await new Promise<SpooledEntry[]>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, "readonly");
      const store = tx.objectStore(STORE_NAME);
      const out: SpooledEntry[] = [];
      const req = store.openCursor();
      req.onsuccess = () => {
        const cursor = req.result;
        if (!cursor || out.length >= limit) {
          resolve(out);
          return;
        }
        out.push(cursor.value as SpooledEntry);
        cursor.continue();
      };
      req.onerror = () => reject(req.error);
    });
  } finally {
    db.close();
  }
}

export async function deleteSeqs(seqs: number[]): Promise<void> {
  if (seqs.length === 0) return;
  const db = await openDb();
  try {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, "readwrite");
      const store = tx.objectStore(STORE_NAME);
      for (const s of seqs) {
        store.delete(s);
      }
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}
