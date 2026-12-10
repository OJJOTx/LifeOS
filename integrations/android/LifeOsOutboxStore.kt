package com.lifeos.sync

/**
 * Isolated Room / SQLite durable FIFO outbox contract for ArrestMe LifeOS integration (M6-05, M6-07).
 * Must live in a separate database file from ArrestMe's core session tables.
 */
data class LifeOsOutboxEntry(
    val seq: Long,
    val opId: String,
    val digest: String,
    val canonicalJson: ByteArray,
    val enqueuedAtUtcMs: Long,
)

interface LifeOsOutboxStore {
    /** Enqueues a canonical op atomically with capture cursor advance; fails if >= maxOps or >= maxBytes. */
    suspend fun enqueue(
        kind: String,
        canonicalBodyJson: String,
        maxOps: Int = 2000,
        maxBytes: Long = 32L * 1024L * 1024L,
    ): Long

    /** Peeks the lowest-sequence unacked item without deleting on send. */
    suspend fun peekHead(): LifeOsOutboxEntry?

    /** Deletes only after verifying peer/epoch/revision/seq/op_id/digest against mTLS Core ACK. */
    suspend fun acknowledgeExact(ack: SyncAck): Boolean

    /** Clears pending queue and starts fresh epoch after revoke or tombstoned purge. */
    suspend fun resetEpoch(newPeerId: String, newEpoch: String, newRevision: Long)
}
