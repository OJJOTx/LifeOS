package com.lifeos.sync

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/**
 * Canonical LifeOS V2 Android sync & focus contract.
 * Reference integration only — external ArrestMe-Project repo is NOT modified here.
 */
object LifeOsSyncContract {
    const val PROTOCOL_VERSION = 1
    const val MAX_FRAME_BYTES = 256 * 1024
    const val MAX_BATCH_SPANS = 512
    const val MAX_FUTURE_MS = 120_000L
    const val MAX_HISTORY_MS = 7L * 24L * 3600L * 1000L
    const val MAX_LEASE_MS = 120_000L
    const val MAX_POLL_MS = 15_000L

    val PAIRING_SCOPES = listOf(
        "usage:write",
        "snapshot:read",
        "focus:receive",
        "focus:status",
    )
}

@Serializable
data class SyncSpan(
    val start: Long,
    val end: Long,
    val coverage: String,
    val subject: String? = null,
    val reason: String? = null,
)

@Serializable
data class SyncOpEnvelope<T>(
    val version: Int = LifeOsSyncContract.PROTOCOL_VERSION,
    val peer: String,
    val epoch: String,
    val revision: Long,
    val seq: Long,
    @SerialName("op_id") val opId: String,
    val kind: String,
    val body: T,
)

@Serializable
data class OpenGenerationBody(
    @SerialName("generation_id") val generationId: String,
    @SerialName("anchor_utc_ms") val anchorUtcMs: Long,
    @SerialName("clock_basis") val clockBasis: String = "reported_utc",
    @SerialName("boot_key") val bootKey: String,
    @SerialName("session_key") val sessionKey: String,
)

@Serializable
data class BatchBody(
    @SerialName("generation_id") val generationId: String,
    val sequence: Long,
    @SerialName("batch_id") val batchId: String,
    val spans: List<SyncSpan>,
)

@Serializable
data class CloseGenerationBody(
    @SerialName("generation_id") val generationId: String,
    val reason: String,
    @SerialName("final_offset_ms") val finalOffsetMs: Long,
)

@Serializable
data class SyncAck(
    val peer: String,
    val epoch: String,
    val revision: Long,
    val seq: Long,
    @SerialName("op_id") val opId: String,
    val digest: String,
    val result: String,
    val origin: String,
)

@Serializable
data class FocusPollRequest(
    val nonce: String,
    @SerialName("phone_actual") val phoneActual: String,
)

@Serializable
data class FocusCommand(
    val id: String,
    @SerialName("event_id") val eventId: String,
    val action: String,
    @SerialName("session_id") val sessionId: String,
    val revision: Long,
    val generation: Long,
    val expires: Long,
    @SerialName("lease_seconds") val leaseSeconds: Long,
)

@Serializable
data class FocusPollResponse(
    val command: FocusCommand? = null,
    @SerialName("feature_enabled") val featureEnabled: Boolean = false,
)

@Serializable
data class FocusAckRequest(
    val id: String,
    val result: String,
    @SerialName("phone_actual") val phoneActual: String,
)
