package com.qiphon.autobackup.permissions

import android.content.Context
import android.os.SystemClock
import android.provider.Settings

/** Shared by the TV startup callbacks on the main thread. Merely observing a
 * pending launch must not consume it: Android can reject a background start. */
internal class TvLiveCycle(
    context: Context,
    private val sample: () -> Sample = {
        val count = try {
            Settings.Global.getInt(context.contentResolver, Settings.Global.BOOT_COUNT, -1)
        } catch (_: RuntimeException) { -1 }
        Sample(count, SystemClock.elapsedRealtime(), SystemClock.uptimeMillis())
    }
) {
    internal data class Sample(val boot: Int, val elapsed: Long, val uptime: Long) {
        val suspended: Long get() = elapsed - uptime
    }

    private val prefs = context.getSharedPreferences("tv_live_cycle", Context.MODE_PRIVATE)
    private val armed get() = prefs.contains("elapsed")

    // A vendor can hide BOOT_COUNT. In that case a backwards monotonic clock
    // is evidence of a reboot; a change to the TV's wall clock never is.
    private fun rebooted(now: Sample): Boolean {
        val boot = prefs.getInt("boot", -1)
        if (now.boot >= 0 && boot >= 0) return boot != now.boot
        return now.elapsed < prefs.getLong("elapsed", 0) || now.uptime < prefs.getLong("uptime", 0)
    }

    private fun save(now: Sample, pending: String? = null) {
        // Screen-off may be the last callback before the process is reclaimed.
        prefs.edit().putInt("boot", now.boot).putLong("elapsed", now.elapsed)
            .putLong("uptime", now.uptime).putString("pending", pending).commit()
    }

    fun arm() {
        if (!armed) save(sample())
    }

    fun sleep() {
        if (!armed) return
        val now = sample()
        if (prefs.getString("pending", null) != "wake" || rebooted(now)) save(now, "wake")
    }

    fun noteBoot(allowMissingCounter: Boolean = false) {
        if (!armed) return
        val now = sample()
        val confirmed = allowMissingCounter && now.boot < 0 && !prefs.contains("pending")
        if (rebooted(now) || confirmed) save(now, "boot")
    }

    // A detected reboot has not yet received BOOT_COMPLETED. noteBoot()
    // advances this baseline while leaving the launch pending until confirmed.
    fun awaitingBootBroadcast() = armed && rebooted(sample())

    fun due(): String? {
        if (!armed) return null
        val now = sample()
        if (rebooted(now)) return "boot"
        prefs.getString("pending", null)?.let { return it }
        val baseline = prefs.getLong("elapsed", 0) - prefs.getLong("uptime", 0)
        return if (now.suspended - baseline > 30_000L) "wake" else null
    }

    fun consume() {
        if (armed) save(sample())
    }

    fun clear() {
        prefs.edit().clear().commit()
    }
}
