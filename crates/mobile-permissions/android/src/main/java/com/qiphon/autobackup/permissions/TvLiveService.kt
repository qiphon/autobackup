package com.qiphon.autobackup.permissions

import android.accessibilityservice.AccessibilityService
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.view.accessibility.AccessibilityEvent
import androidx.core.content.ContextCompat

/** The component is disabled in the manifest. Making it available is separate
 * from the user's grant in system settings and Android actually binding it. */
internal object TvLive {
    private fun component(context: Context) = ComponentName(context, TvLiveService::class.java)

    fun enabled(context: Context) =
        context.packageManager.getComponentEnabledSetting(component(context)) ==
            PackageManager.COMPONENT_ENABLED_STATE_ENABLED

    fun registered(context: Context): Boolean = runCatching {
        val ours = component(context)
        Settings.Secure.getString(context.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES)
            .orEmpty().split(':').any { ComponentName.unflattenFromString(it) == ours }
    }.getOrDefault(false)

    fun accessibilityOn(context: Context) = runCatching {
        Settings.Secure.getInt(context.contentResolver, Settings.Secure.ACCESSIBILITY_ENABLED, 0) == 1
    }.getOrDefault(false)

    fun setEnabled(context: Context, enable: Boolean) {
        if (enabled(context) == enable) return
        val cycle = TvLiveCycle(context)
        if (enable) cycle.arm() else {
            service?.stopRecovery()
            cycle.clear()
        }
        val state = if (enable) PackageManager.COMPONENT_ENABLED_STATE_ENABLED
            else PackageManager.COMPONENT_ENABLED_STATE_DISABLED
        context.packageManager.setComponentEnabledSetting(component(context), state, PackageManager.DONT_KILL_APP)
        TvDiagnostics.record(context, if (enable) "已启用央视频增强恢复，等待系统连接" else "已关闭央视频增强恢复")
    }

    // The app, broadcast and system-bound service share a process and main looper.
    // Only a foreground activity can accept a warm playback request.
    var service: TvLiveService? = null
    val bound get() = service != null
    var foreground: TvRecovery? = null

    fun allowed(context: Context, reason: String): Boolean = enabled(context) && TvStartup.isTv(context) &&
        when (reason) {
            "boot" -> TvStartup.bootEnabled(context)
            "wake" -> TvStartup.wakeEnabled(context)
            else -> false
        }

    fun arrived(context: Context, target: TvRecovery, cold: Boolean) {
        foreground = target
        if (!enabled(context)) return
        if (cold) {
            // The initial Vue navigation already opens the selected startup page.
            service?.cancel()
            TvLiveCycle(context).consume()
        } else service?.schedule()
    }

    fun left(target: TvRecovery, userLeft: Boolean) {
        if (foreground !== target) return
        foreground = null
        if (userLeft) service?.cancelForUser()
    }
}

/** Optional hands-free TV playback. Android owns this binding. Never enable
 * accessibility, read screen contents, capture keys or modify system settings. */
class TvLiveService : AccessibilityService() {
    private val handler = Handler(Looper.getMainLooper())
    private val cycle by lazy { TvLiveCycle(this) }
    private val interactive get() = getSystemService(PowerManager::class.java)?.isInteractive == true
    private val unlocked get() = getSystemService(KeyguardManager::class.java)?.isKeyguardLocked == false
    private var scheduled = false
    private var requested = false
    private var observing = false
    private var waitingForBoot = false
    private val screen = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                Intent.ACTION_SCREEN_OFF -> sleeping()
                Intent.ACTION_SCREEN_ON, Intent.ACTION_USER_PRESENT -> schedule()
            }
        }
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit
    override fun onInterrupt() = Unit

    public override fun onServiceConnected() {
        if (observing || !TvLive.enabled(this) || !TvStartup.isTv(this)) return
        val filter = IntentFilter(Intent.ACTION_SCREEN_OFF).apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_USER_PRESENT)
        }
        try {
            ContextCompat.registerReceiver(this, screen, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        } catch (_: RuntimeException) {
            TvDiagnostics.record(this, "直播恢复无法监听电视唤醒")
            return
        }
        observing = true
        TvLive.service = this
        TvDiagnostics.record(this, "系统已连接电视直播恢复服务")
        // Rebinding may happen during sleep, or after both broadcasts were lost.
        if (!interactive && cycle.due() != "boot") sleeping() else schedule()
    }

    internal fun sleeping() {
        cancel()
        if (TvLive.allowed(this, "wake")) {
            cycle.sleep()
            TvDiagnostics.record(this, "已保存待机记录，等待唤醒")
        }
    }

    internal fun schedule() {
        if (!observing || !interactive || !unlocked) return
        val reason = cycle.due() ?: return
        if (!TvLive.allowed(this, reason)) {
            cycle.consume()
            cancel()
            return
        }
        if (waitingForBoot && reason == "boot" && cycle.awaitingBootBroadcast() && TvLive.foreground == null) return
        val returning = requested && TvLive.foreground != null
        if (returning) cancel() // Cancel the confirmation timeout, not the launch.
        if (scheduled || requested) return
        scheduled = true
        val delay = when {
            // onResume can precede WebView visibility. Let the window settle
            // before dispatching the one-use live event to a warm instance.
            returning -> 400L
            reason == "boot" -> TvStartup.delay(this) * 1000L
            else -> 700L
        }
        handler.postDelayed({
            scheduled = false
            if (!interactive || !unlocked || cycle.due() != reason || !TvLive.allowed(this, reason)) return@postDelayed
            if (TvLive.foreground != null) {
                deliver(reason)
            } else {
                val early = reason == "boot" && cycle.awaitingBootBroadcast()
                requested = TvStartup.requestLaunch(this, reason)
                // A background launch may be silently blocked. Bound the attempt,
                // including when several power broadcasts arrive close together.
                if (requested) handler.postDelayed({ unconfirmed(early) }, 6000)
                else unconfirmed(early)
            }
        }, delay)
    }

    private fun deliver(reason: String) {
        val activity = TvLive.foreground ?: return
        cancel()
        cycle.consume()
        TvDiagnostics.record(this, "已进入前台，检查央视频播放器")
        activity.recoverLive(reason)
    }

    private fun unconfirmed(early: Boolean) {
        cancel()
        if (early) {
            // The system may bind us before its launcher has finished booting.
            // Only a real BOOT_COMPLETED can authorize one later attempt.
            waitingForBoot = true
            TvDiagnostics.record(this, "开机前期未确认进入前台，等待正式开机广播")
            if (!cycle.awaitingBootBroadcast()) schedule()
        } else {
            cycle.consume()
            TvDiagnostics.record(this, "系统未确认直播恢复进入前台，请检查电视启动限制")
        }
    }

    internal fun cancelForUser() {
        if (scheduled || requested) {
            cancel()
            cycle.consume()
            TvDiagnostics.record(this, "已离开应用，取消本次直播恢复")
        }
    }

    internal fun cancel() {
        handler.removeCallbacksAndMessages(null)
        scheduled = false
        requested = false
    }

    private fun detach() {
        cancel()
        if (observing) unregisterReceiver(screen)
        observing = false
        if (TvLive.service === this) TvLive.service = null
    }

    internal fun stopRecovery() {
        detach()
        runCatching { disableSelf() }
    }

    override fun onUnbind(intent: Intent?): Boolean {
        detach()
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        detach()
        super.onDestroy()
    }
}
