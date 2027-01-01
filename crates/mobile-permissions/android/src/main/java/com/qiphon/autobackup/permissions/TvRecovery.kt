package com.qiphon.autobackup.permissions

import android.app.Activity
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import androidx.core.content.ContextCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner

/** Screen on/off are dynamic broadcasts. Only arm when the user was in this
 * activity at sleep, never on an ordinary resume, Home press or app switch. */
internal class TvRecovery(
    private val host: Activity,
    private val captureLive: () -> (() -> Boolean)?
) : DefaultLifecycleObserver {
    companion object {
        // Both the broadcast and lifecycle callbacks run on the main thread.
        var foregroundGeneration = 0L
            private set
    }

    private val handler = Handler(Looper.getMainLooper())
    private val power by lazy { host.getSystemService(PowerManager::class.java) }
    private val keyguard by lazy { host.getSystemService(KeyguardManager::class.java) }
    private val interactive get() = power?.isInteractive == true
    private val unlocked get() = keyguard?.isKeyguardLocked == false
    var openLive: (() -> Unit)? = null
    private var liveReason: String? = null
    private var liveUntil = 0L
    private var registered = false
    private var visible = false
    private var closed = false
    private var first = true
    private var generation = 0L
    private var interruptedLive: (() -> Boolean)? = null
    private var departures = 0
    private var sleeping = false
    private var opening = false
    private var mismatch = false
    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                Intent.ACTION_SCREEN_OFF -> sleep()
                Intent.ACTION_SCREEN_ON, Intent.ACTION_USER_PRESENT -> wake()
            }
        }
    }

    fun attach() {
        if (host.isDestroyed || host.isFinishing) return
        val owner = host as? LifecycleOwner ?: return
        configure()
        owner.lifecycle.addObserver(this)
    }

    override fun onResume(owner: LifecycleOwner) = resume()
    override fun onPause(owner: LifecycleOwner) = pause()
    override fun onDestroy(owner: LifecycleOwner) = close()

    fun configure() {
        if (closed) return
        if (!TvStartup.wakeEnabled(host)) {
            unregister()
        } else if (!registered) {
            val filter = IntentFilter(Intent.ACTION_SCREEN_OFF).apply {
                addAction(Intent.ACTION_SCREEN_ON)
                addAction(Intent.ACTION_USER_PRESENT)
            }
            try {
                ContextCompat.registerReceiver(host, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
                registered = true
            } catch (_: RuntimeException) {
                TvDiagnostics.record(host, "系统不允许监听待机唤醒")
            }
        }
    }

    private fun unregister() {
        if (registered) host.unregisterReceiver(receiver)
        registered = false
        cancelWake()
    }

    fun close() {
        closed = true
        TvLive.left(this, false)
        openLive = null
        unregister()
        handler.removeCallbacksAndMessages(null)
    }

    fun resume() {
        if (closed) return
        visible = true
        foregroundGeneration++
        if (!TvStartup.isTv(host)) return
        TvLive.arrived(host, this, first)
        if (first) {
            first = false
            val source = when (TvStartup.launchReason(host.intent)) {
                "boot" -> "开机广播"
                "home" -> "系统桌面"
                "wake" -> "待机唤醒"
                else -> "普通启动"
            }
            TvDiagnostics.record(host, "$source · 应用已进入前台")
        }
        val conflict = TvDiagnostics.home(host).mismatch
        if (conflict && !mismatch) TvDiagnostics.record(host, "桌面授权与系统主页指向不一致，保留开机广播")
        mismatch = conflict
        wake()
    }

    fun pause() {
        // Some TVs pause the activity before delivering SCREEN_OFF.
        if (!interactive) sleep()
        else if (unlocked) cancelWake() // Home pressed during the wake grace period.
        TvLive.left(this, interactive && unlocked)
        visible = false
        liveReason = null
        departures++
    }

    private fun sleep() {
        if (!registered || !visible || closed) return
        if (sleeping && !opening) return
        cancelWake()
        // Xiaomi can reclaim the process after onPause but before SCREEN_OFF.
        if (TvLive.enabled(host)) TvLiveCycle(host).sleep()
        if (TvLive.bound) return
        sleeping = true
        interruptedLive = captureLive()
        TvDiagnostics.record(host, "应用在前台时进入待机")
    }

    private val checkWake = Runnable {
        if (!sleeping || !interactive || !unlocked) return@Runnable
        if (TvLive.bound) {
            cancelWake()
            TvLive.service?.schedule()
            return@Runnable
        }
        if (host.isFinishing || host.isDestroyed || !TvStartup.wakeEnabled(host)) {
            cancelWake()
        } else if (visible) {
            val restoreLive = interruptedLive
            if (TvLive.enabled(host)) TvLiveCycle(host).consume()
            cancelWake()
            TvDiagnostics.record(host, "待机唤醒 · 应用已进入前台")
            if (restoreLive == null) return@Runnable
            val current = generation
            awaitNetwork(0, { visible && generation == current }) { ready ->
                if (ready && restoreLive()) TvDiagnostics.record(host, "已请求恢复央视频直播")
            }
        } else if (!opening) {
            // Give the system a chance to restore the existing task first.
            opening = TvStartup.requestLaunch(host, "wake")
            if (opening) handler.postDelayed(expire, 4000) else cancelWake()
        }
    }

    private val expire = Runnable {
        TvDiagnostics.record(host, "唤醒后未确认进入前台，请检查后台启动限制")
        cancelWake()
    }

    private fun wake() {
        if (!sleeping || !interactive || !unlocked) return
        handler.removeCallbacks(checkWake)
        handler.postDelayed(checkWake, if (opening && visible) 0L else 650L)
    }

    private fun cancelWake() {
        generation++
        sleeping = false
        interruptedLive = null
        opening = false
        handler.removeCallbacks(checkWake)
        handler.removeCallbacks(expire)
    }

    /** A warm singleTask has no cold Vue startup. Reuse the current live
     * browser when possible, or let the main WebView open the fixed live URL. */
    fun recoverLive(reason: String) {
        if (closed || !visible || !TvLive.allowed(host, reason)) return
        cancelWake()
        val restore = captureLive()
        if (restore != null) {
            val current = generation
            awaitNetwork(0, { current == generation && visible && TvLive.bound && TvLive.allowed(host, reason) }) {
                if (it) {
                    TvDiagnostics.record(host, if (restore()) "已请求恢复央视频直播"
                        else "浏览器已切换页面或正在操作，保留当前内容")
                }
            }
        } else {
            liveReason = reason
            liveUntil = SystemClock.elapsedRealtime() + 4000
            openLive?.invoke()
        }
    }

    fun awaitLive(done: (Boolean) -> Unit) {
        // The WebView event is a notification, never authority to start playback.
        val reason = liveReason
        liveReason = null
        if (reason == null || SystemClock.elapsedRealtime() > liveUntil || !visible) {
            done(false)
            return
        }
        val current = departures
        awaitNetwork(0, { current == departures && TvLive.bound && TvLive.allowed(host, reason) }, done)
    }

    fun awaitPage(done: (Boolean) -> Unit) {
        val current = departures
        val delay = if (TvStartup.launchReason(host.intent) == "home") TvStartup.delay(host) else 0
        awaitNetwork(delay, { current == departures && TvStartup.isTv(host) }, done)
    }

    // Never block a broadcast, a UI callback or the WebView waiting for Wi-Fi.
    // If connectivity is still missing at the deadline, let the live browser
    // use its own bounded document retry policy.
    private fun awaitNetwork(delay: Int, active: () -> Boolean, done: (Boolean) -> Unit) {
        val deadline = SystemClock.uptimeMillis() + delay * 1000L + 12000
        var waiting = false
        fun check() {
            if (closed || host.isFinishing || host.isDestroyed || !active()) {
                done(false)
            } else if (!visible || !interactive || !unlocked) {
                // The WebView can become ready before the first onResume or unlock.
                if (SystemClock.uptimeMillis() < deadline) handler.postDelayed(::check, 750)
                else done(false)
            } else if (TvDiagnostics.network(host)) {
                if (waiting) TvDiagnostics.record(host, "网络已连接，继续启动")
                done(true)
            } else if (SystemClock.uptimeMillis() >= deadline) {
                TvDiagnostics.record(host, "等待网络超时，继续尝试加载")
                done(true)
            } else {
                if (!waiting) TvDiagnostics.record(host, "等待电视联网")
                waiting = true
                handler.postDelayed(::check, 750)
            }
        }
        handler.postDelayed(::check, delay * 1000L)
    }
}
