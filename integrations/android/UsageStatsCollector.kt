package com.lifeos.sync

import android.app.usage.UsageEvents
import android.app.usage.UsageStatsManager
import android.content.Context
import android.os.Build

/**
 * Authorized best-effort UsageStats foreground span reconstructor (M6-06).
 * - Checks AppOps PACKAGE_USAGE_STATS permission first; emits explicit `permission` gap if denied.
 * - Never reads notification content, keystrokes, Accessibility text, or screen contents.
 * - Prefixes package subjects with `pkg:` (ASCII package name only).
 */
class UsageStatsCollector(private val context: Context) {

    fun collectWindow(fromUtcMs: Long, toUtcMs: Long, permissionGranted: Boolean): List<SyncSpan> {
        if (toUtcMs <= fromUtcMs) return emptyList()
        if (!permissionGranted) {
            return listOf(
                SyncSpan(
                    start = 0,
                    end = toUtcMs - fromUtcMs,
                    coverage = "unavailable",
                    subject = null,
                    reason = "permission",
                )
            )
        }

        val usm = context.getSystemService(Context.USAGE_STATS_SERVICE) as? UsageStatsManager
            ?: return listOf(
                SyncSpan(
                    start = 0,
                    end = toUtcMs - fromUtcMs,
                    coverage = "unknown",
                    subject = null,
                    reason = "missing",
                )
            )

        val events = usm.queryEvents(fromUtcMs, toUtcMs)
        val ev = UsageEvents.Event()
        val spans = mutableListOf<SyncSpan>()
        var curStart = fromUtcMs
        var curPkg: String? = null

        while (events.hasNextEvent()) {
            events.getNextEvent(ev)
            val ts = ev.timeStamp.coerceIn(fromUtcMs, toUtcMs)
            val isResumed = ev.eventType == UsageEvents.Event.ACTIVITY_RESUMED
            val isStopped = ev.eventType == UsageEvents.Event.ACTIVITY_PAUSED ||
                (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && ev.eventType == UsageEvents.Event.ACTIVITY_STOPPED)

            if (isResumed && ts > curStart) {
                emitSegment(spans, curStart - fromUtcMs, ts - fromUtcMs, curPkg)
                curStart = ts
                curPkg = ev.packageName
            } else if (isResumed) {
                curPkg = ev.packageName
            } else if (isStopped && curPkg == ev.packageName && ts > curStart) {
                emitSegment(spans, curStart - fromUtcMs, ts - fromUtcMs, curPkg)
                curStart = ts
                curPkg = null
            }
        }
        if (toUtcMs > curStart) {
            emitSegment(spans, curStart - fromUtcMs, toUtcMs - fromUtcMs, curPkg)
        }
        return spans
    }

    private fun emitSegment(out: MutableList<SyncSpan>, a: Long, z: Long, pkg: String?) {
        if (z <= a) return
        if (pkg.isNullOrBlank()) {
            out += SyncSpan(start = a, end = z, coverage = "unknown", subject = null, reason = "missing")
        } else {
            out += SyncSpan(start = a, end = z, coverage = "observed", subject = "pkg:$pkg", reason = null)
        }
    }
}
