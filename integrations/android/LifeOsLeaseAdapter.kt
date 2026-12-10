package com.lifeos.sync

import android.os.SystemClock

/**
 * Isolated LifeOS lease adapter for ArrestMe (M7-06, M7-07, M8-04).
 * Feature-flagged OFF by default (`enabled = false`); cannot interfere with native ArrestMe sessions.
 */
class LifeOsLeaseAdapter(
    private val localOwnerConflictCheck: () -> Boolean,
) {
    @Volatile var featureEnabled: Boolean = false
    @Volatile var armed: Boolean = false

    private var activeSessionId: String? = null
    private var leaseUntilElapsedMs: Long? = null
    private var highestRevision: Long = 0L
    private val closedSessions = mutableSetOf<String>()

    @Synchronized
    fun isEnforcingNow(): Boolean {
        val until = leaseUntilElapsedMs ?: return false
        val now = SystemClock.elapsedRealtime()
        if (now >= until) {
            activeSessionId?.let { closedSessions.add(it) }
            activeSessionId = null
            leaseUntilElapsedMs = null
            return false
        }
        return featureEnabled && armed
    }

    @Synchronized
    fun manualStop(): String {
        armed = false
        activeSessionId?.let { closedSessions.add(it) }
        activeSessionId = null
        leaseUntilElapsedMs = null
        return "manual_stop"
    }

    @Synchronized
    fun applyPollCommand(
        cmd: FocusCommand,
        pollSentElapsedMs: Long,
        remainingMs: Long,
    ): String {
        if (!featureEnabled) return "rejected"
        val now = SystemClock.elapsedRealtime()
        isEnforcingNow()

        if (cmd.action == "focus.release") {
            closedSessions.add(cmd.sessionId)
            if (activeSessionId == cmd.sessionId) {
                activeSessionId = null
                leaseUntilElapsedMs = null
            }
            highestRevision = maxOf(highestRevision, cmd.revision)
            return "released"
        }

        if (!armed || cmd.sessionId in closedSessions || cmd.revision < highestRevision) {
            return "stale"
        }
        if (localOwnerConflictCheck() || (activeSessionId != null && activeSessionId != cmd.sessionId)) {
            return "conflict"
        }
        val rtt = (now - pollSentElapsedMs).coerceAtLeast(0)
        if (rtt > LifeOsSyncContract.MAX_POLL_MS) return "stale"
        val usable = minOf(LifeOsSyncContract.MAX_LEASE_MS, remainingMs) - rtt
        if (usable <= 0) return "expired"

        activeSessionId = cmd.sessionId
        leaseUntilElapsedMs = now + usable
        highestRevision = cmd.revision
        return "applied"
    }
}
