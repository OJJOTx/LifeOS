const DB_NAME = "lifeos_browser_spool_v2";
const STORE_EVENTS = "events";
const STORE_META = "meta";
export const MAX_SPOOL_ITEMS = 500;
export const MAX_SPOOL_AGE_MS = 7 * 24 * 60 * 60 * 1000;
export function matchesExactAck(op, ack) {
    if (!ack)
        return false;
    return (ack.source_id === op.source_id &&
        ack.epoch === op.epoch &&
        ack.seq === op.seq &&
        ack.op_id === op.op_id &&
        ack.canonical_digest.toLowerCase() === op.canonical_digest.toLowerCase());
}
export function makeSpoolKey(epoch, seq) {
    return `${epoch}:${String(seq).padStart(12, "0")}`;
}
function openDb() {
    return new Promise((resolve, reject) => {
        const req = indexedDB.open(DB_NAME, 1);
        req.onupgradeneeded = () => {
            const db = req.result;
            if (!db.objectStoreNames.contains(STORE_EVENTS)) {
                db.createObjectStore(STORE_EVENTS, { keyPath: "key" });
            }
            if (!db.objectStoreNames.contains(STORE_META)) {
                db.createObjectStore(STORE_META, { keyPath: "id" });
            }
        };
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => reject(req.error);
    });
}
export async function getOrInitSpoolMeta() {
    const db = await openDb();
    try {
        return await new Promise((resolve, reject) => {
            const tx = db.transaction(STORE_META, "readwrite");
            const store = tx.objectStore(STORE_META);
            const getReq = store.get("state");
            getReq.onsuccess = () => {
                const existing = getReq.result;
                if (existing && existing.profile_id && existing.epoch) {
                    resolve(existing);
                    return;
                }
                const fresh = {
                    id: "state",
                    profile_id: crypto.randomUUID(),
                    epoch: crypto.randomUUID(),
                    next_seq: 1,
                    retired_gaps: 0,
                };
                store.put(fresh);
                tx.oncomplete = () => resolve(fresh);
            };
            tx.onerror = () => reject(tx.error);
        });
    }
    finally {
        db.close();
    }
}
export async function allocateSeqAndEnqueue(buildOp, nowMs) {
    let meta = await getOrInitSpoolMeta();
    const db = await openDb();
    try {
        // Check spool capacity and age horizon before enqueuing.
        // Never silently overwrite oldest unsent items; rotate epoch explicitly on overflow/expiry.
        const existing = await new Promise((resolve, reject) => {
            const tx = db.transaction(STORE_EVENTS, "readonly");
            const req = tx.objectStore(STORE_EVENTS).getAll();
            req.onsuccess = () => resolve(req.result ?? []);
            req.onerror = () => reject(req.error);
        });
        const hasExpired = existing.some((e) => nowMs - e.enqueued_at_ms > MAX_SPOOL_AGE_MS);
        let rotatedGap = false;
        if (existing.length >= MAX_SPOOL_ITEMS || hasExpired) {
            rotatedGap = true;
            meta = {
                ...meta,
                epoch: crypto.randomUUID(),
                next_seq: 1,
                retired_gaps: meta.retired_gaps + 1,
            };
        }
        const op = await buildOp(meta);
        const entry = {
            key: makeSpoolKey(op.epoch, op.seq),
            enqueued_at_ms: nowMs,
            op,
        };
        const nextMeta = {
            ...meta,
            next_seq: op.seq + 1,
        };
        await new Promise((resolve, reject) => {
            const tx = db.transaction([STORE_EVENTS, STORE_META], "readwrite");
            const evStore = tx.objectStore(STORE_EVENTS);
            if (rotatedGap) {
                evStore.clear();
            }
            evStore.put(entry);
            tx.objectStore(STORE_META).put(nextMeta);
            tx.oncomplete = () => resolve();
            tx.onerror = () => reject(tx.error);
        });
        return { entry, rotatedGap };
    }
    finally {
        db.close();
    }
}
export async function peekBatch(limit = 32) {
    const db = await openDb();
    try {
        return await new Promise((resolve, reject) => {
            const tx = db.transaction(STORE_EVENTS, "readonly");
            const store = tx.objectStore(STORE_EVENTS);
            const out = [];
            const req = store.openCursor();
            req.onsuccess = () => {
                const cursor = req.result;
                if (!cursor || out.length >= limit) {
                    resolve(out);
                    return;
                }
                out.push(cursor.value);
                cursor.continue();
            };
            req.onerror = () => reject(req.error);
        });
    }
    finally {
        db.close();
    }
}
export async function deleteAckedEntry(entry, ack) {
    if (!matchesExactAck(entry.op, ack)) {
        return false;
    }
    const db = await openDb();
    try {
        await new Promise((resolve, reject) => {
            const tx = db.transaction(STORE_EVENTS, "readwrite");
            tx.objectStore(STORE_EVENTS).delete(entry.key);
            tx.oncomplete = () => resolve();
            tx.onerror = () => reject(tx.error);
        });
        return true;
    }
    finally {
        db.close();
    }
}
