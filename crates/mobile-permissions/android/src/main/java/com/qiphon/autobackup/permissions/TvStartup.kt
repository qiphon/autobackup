package com.qiphon.autobackup.permissions

import android.app.Activity
import android.app.role.RoleManager
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import java.text.Collator

internal object TvStartup {
    private const val REQUEST_TV_HOME = 0x5456

    data class App(val packageName: String, val label: String)
    data class State(
        val tv: Boolean,
        val boot: Boolean,
        val home: Boolean,
        val selected: Boolean,
        val homeMismatch: Boolean,
        val wake: Boolean,
        val delay: Int,
        val unsupported: Boolean,
        val mode: String,
        val startPage: String,
        val apps: List<App>
    )

    private fun preferences(context: Context) = context.getSharedPreferences("tv_startup", Context.MODE_PRIVATE)

    @Suppress("DEPRECATION")
    private fun automatic(context: Context): Boolean {
        val mode = context.resources.configuration.uiMode and Configuration.UI_MODE_TYPE_MASK
        return mode == Configuration.UI_MODE_TYPE_TELEVISION || TvDiagnostics.isXiaomiTv(context) ||
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK) ||
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_TELEVISION) ||
            (Build.VERSION.SDK_INT >= 26 && context.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK_ONLY))
    }

    fun isTv(context: Context): Boolean = when (preferences(context).getString("mode", "auto")) {
        "on" -> true
        "off" -> false
        else -> automatic(context)
    }

    private fun home(context: Context) = ComponentName(context, context.packageName + ".TvHome")
    private fun boot(context: Context) = ComponentName(context, TvBootReceiver::class.java)

    private fun enabled(context: Context, component: ComponentName) =
        context.packageManager.getComponentEnabledSetting(component) == PackageManager.COMPONENT_ENABLED_STATE_ENABLED

    // DEFAULT means the manifest default (off). An explicit DISABLED is a
    // previous choice, including on installs upgraded from an older release.
    fun registerBootIfNeeded(context: Context) {
        if (!isTv(context)) return
        val receiver = boot(context)
        try {
            val pm = context.packageManager
            if (pm.getComponentEnabledSetting(receiver) == PackageManager.COMPONENT_ENABLED_STATE_DEFAULT) {
                pm.setComponentEnabledSetting(receiver, PackageManager.COMPONENT_ENABLED_STATE_ENABLED,
                    PackageManager.DONT_KILL_APP)
                TvDiagnostics.record(context, "已登记开机广播")
            }
        } catch (_: RuntimeException) {
            // Some managed TVs restrict component changes. Keep TV navigation available.
            TvDiagnostics.record(context, "无法登记开机广播，请检查系统限制")
        }
    }

    fun startPage(context: Context) = preferences(context).getString("startPage", "app") ?: "app"

    fun bootEnabled(context: Context) = enabled(context, boot(context))

    fun wakeEnabled(context: Context) = isTv(context) &&
        preferences(context).getBoolean("wake", TvDiagnostics.isXiaomiTv(context))

    fun delay(context: Context): Int = when (
        val seconds = preferences(context).getInt("delay", if (TvDiagnostics.isXiaomiTv(context)) 3 else 0)
    ) {
        3, 5 -> seconds
        else -> 0
    }

    private fun homeInUse(context: Context) = TvDiagnostics.home(context).let { it.selected || it.held }

    // Only query exported launcher entries. A TV-specific activity wins over its
    // phone counterpart. A component or arbitrary intent supplied by JS is never used.
    private fun launchers(host: Activity, target: String? = null): Sequence<Pair<String, ActivityInfo>> =
        sequenceOf(Intent.CATEGORY_LEANBACK_LAUNCHER, Intent.CATEGORY_LAUNCHER).flatMap { category ->
            val intent = Intent(Intent.ACTION_MAIN).addCategory(category)
            if (target != null) intent.setPackage(target)
            host.packageManager.queryIntentActivities(intent, 0).asSequence().mapNotNull { match ->
                val info = match.activityInfo ?: return@mapNotNull null
                if (info.packageName == host.packageName || (target != null && info.packageName != target) ||
                    !info.exported || !info.enabled || !info.applicationInfo.enabled ||
                    (info.permission != null && host.checkSelfPermission(info.permission) != PackageManager.PERMISSION_GRANTED)
                ) null else category to info
            }
        }.distinctBy { it.second.packageName }

    private fun apps(host: Activity): List<App> {
        val collator = Collator.getInstance()
        return launchers(host).map { (_, info) ->
            val name = info.loadLabel(host.packageManager).toString().trim().take(80)
            App(info.packageName, name.ifBlank { info.packageName })
        }.sortedWith { a, b -> collator.compare(a.label, b.label) }.toList()
    }

    private fun launch(host: Activity, target: String): Boolean {
        if (target.isBlank() || target.length > 255 || target.contains('/')) return false
        // Re-resolve on every launch in case the app was removed or disabled.
        val (category, info) = launchers(host, target).firstOrNull() ?: return false
        return open(host, Intent(Intent.ACTION_MAIN).addCategory(category)
            .setClassName(info.packageName, info.name)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED))
    }

    // The package manager owns the boot and Home switches. Keep the remaining
    // choices in native preferences so WebView, browser and boot agree on TV mode.
    fun update(host: Activity, action: String): State {
        val prefs = preferences(host)
        fun set(component: ComponentName, on: Boolean) {
            val value = if (on) PackageManager.COMPONENT_ENABLED_STATE_ENABLED
                        else PackageManager.COMPONENT_ENABLED_STATE_DISABLED
            host.packageManager.setComponentEnabledSetting(component, value, PackageManager.DONT_KILL_APP)
        }
        var unsupported = false
        var applications = emptyList<App>()
        val mode = when (action) {
            "modeAuto" -> "auto"
            "modeOn" -> "on"
            "modeOff" -> "off"
            else -> null
        }
        if (mode != null) {
            val disabling = mode == "off" || (mode == "auto" && !automatic(host))
            if (disabling && homeInUse(host)) {
                // Do not disable the only current Home or leave it without TV navigation.
                // The user can retry after selecting a replacement in system settings.
                unsupported = !open(host, Intent(Settings.ACTION_HOME_SETTINGS))
            } else {
                if (disabling) {
                    TvLive.setEnabled(host, false)
                    // Suspend registration without recording an explicit boot opt-out.
                    if (enabled(host, boot(host))) host.packageManager.setComponentEnabledSetting(
                        boot(host), PackageManager.COMPONENT_ENABLED_STATE_DEFAULT, PackageManager.DONT_KILL_APP)
                    if (enabled(host, home(host))) set(home(host), false)
                }
                prefs.edit().putString("mode", mode).apply()
            }
        } else if (isTv(host)) {
            when (action) {
                "startApp", "startBrowser" -> {
                    TvLive.setEnabled(host, false)
                    prefs.edit().putString("startPage", if (action == "startApp") "app" else "browser").apply()
                }
                "startYangshipin" -> prefs.edit().putString("startPage", "yangshipin").apply()
                "startCamera", "liveOn" -> {
                    val page = if (action == "startCamera" || startPage(host) == "camera") "camera" else "yangshipin"
                    set(boot(host), true)
                    prefs.edit().putString("startPage", page).putBoolean("wake", true).apply()
                    // Selecting cameras never turns on the optional accessibility service.
                    if (action == "liveOn") TvLive.setEnabled(host, true)
                }
                "liveOff" -> TvLive.setEnabled(host, false)
                "liveSettings" -> unsupported = !open(host, Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
                "bootOn", "bootOff" -> {
                    set(boot(host), action == "bootOn")
                    TvDiagnostics.record(host, if (action == "bootOn") "已登记开机广播" else "已关闭开机广播")
                }
                "wakeOn", "wakeOff" -> {
                    prefs.edit().putBoolean("wake", action == "wakeOn").apply()
                    TvDiagnostics.record(host, if (action == "wakeOn") "已开启待机恢复" else "已关闭待机恢复")
                }
                "delay0", "delay3", "delay5" -> prefs.edit().putInt("delay", action.last().digitToInt()).apply()
                "clearEvents" -> TvDiagnostics.clear(host)
                "choose" -> {
                    if (!enabled(host, home(host))) set(home(host), true)
                    unsupported = !chooseHome(host)
                }
                "remove" -> {
                    if (homeInUse(host)) unsupported = !open(host, Intent(Settings.ACTION_HOME_SETTINGS))
                    else set(home(host), false)
                }
                "appSettings" -> unsupported = !open(host, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", host.packageName, null)))
                "settings" -> unsupported = !open(host, Intent(Settings.ACTION_SETTINGS))
                "apps" -> applications = apps(host)
                "status" -> Unit
                else -> {
                    require(action.startsWith("launch:")) { "Unknown TV setting" }
                    unsupported = !launch(host, action.removePrefix("launch:"))
                }
            }
        } else {
            unsupported = action != "status"
        }
        if (action == "status" || mode != null) registerBootIfNeeded(host)
        val resolved = TvDiagnostics.home(host)
        return State(
            isTv(host), enabled(host, boot(host)), enabled(host, home(host)), resolved.selected,
            resolved.mismatch, wakeEnabled(host), delay(host), unsupported,
            prefs.getString("mode", "auto") ?: "auto",
            startPage(host),
            applications
        )
    }

    private fun open(host: Activity, intent: Intent) = try {
        host.startActivity(intent)
        true
    } catch (_: RuntimeException) { false }

    @Suppress("DEPRECATION")
    private fun chooseHome(host: Activity): Boolean {
        if (Build.VERSION.SDK_INT >= 29 && !homeInUse(host)) {
            try {
                val roles = host.getSystemService(RoleManager::class.java)
                if (roles != null && roles.isRoleAvailable(RoleManager.ROLE_HOME)) {
                    // PermissionController identifies the requester via getCallingPackage().
                    // Recheck the actual role on focus instead of assuming a grant.
                    host.startActivityForResult(roles.createRequestRoleIntent(RoleManager.ROLE_HOME), REQUEST_TV_HOME)
                    return true
                }
            } catch (_: RuntimeException) { /* Some TV builds only expose Home settings. */ }
        }
        return open(host, Intent(Settings.ACTION_HOME_SETTINGS))
    }

    fun shouldLaunch(context: Context) =
        isTv(context) && enabled(context, boot(context)) && !TvDiagnostics.home(context).selected

    private const val SOURCE = "com.qiphon.autobackup.tv.SOURCE"

    // This label is for timing and diagnostics only. No settings or external
    // destination are accepted from the exported activity's launch intent.
    fun launchReason(intent: Intent?): String = when {
        intent?.hasCategory(Intent.CATEGORY_HOME) == true -> "home"
        intent?.getStringExtra(SOURCE) == "boot" -> "boot"
        intent?.getStringExtra(SOURCE) == "wake" -> "wake"
        else -> "manual"
    }

    fun requestLaunch(context: Context, reason: String): Boolean {
        val label = if (reason == "boot") "开机" else "唤醒"
        return try {
            val pm = context.packageManager
            val launch = runCatching { pm.getLeanbackLaunchIntentForPackage(context.packageName) }.getOrNull()
                ?: pm.getLaunchIntentForPackage(context.packageName)
            if (launch == null) {
                TvDiagnostics.record(context, "找不到电视启动入口")
                return false
            }
            context.startActivity(launch.putExtra(SOURCE, reason).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            // Android can silently block a background start. Only the activity
            // lifecycle can confirm that the request actually reached the screen.
            TvDiagnostics.record(context, "${label}时已请求打开应用，等待前台确认")
            true
        } catch (_: RuntimeException) {
            TvDiagnostics.record(context, "${label}时无法打开应用，请检查自启动权限")
            false
        }
    }
}

class TvBootReceiver : BroadcastReceiver() {
    // Only needed for a vendor without a readable BOOT_COUNT, in which
    // case we can accept one protected boot broadcast per cold process.
    private companion object { var bootReceived = false }

    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED || !TvStartup.isTv(context)) return
        val app = context.applicationContext
        val enhanced = TvLive.enabled(app)
        if (enhanced) {
            val cycle = TvLiveCycle(app)
            cycle.noteBoot(allowMissingCounter = !bootReceived && TvRecovery.foregroundGeneration == 0L)
            bootReceived = true
            if (!TvStartup.bootEnabled(app) || cycle.due() != "boot") return
            TvDiagnostics.record(app, "已收到开机广播，准备恢复启动页")
            // Even a resolved HOME can be ignored by a vendor at boot. If
            // Android has already bound our service, it owns this launch.
            TvLive.service?.let { it.schedule(); return }
        } else if (!TvStartup.shouldLaunch(app)) {
            TvDiagnostics.record(app, "已收到开机广播，由默认桌面接管或自启已关闭")
            return
        }
        val seconds = TvStartup.delay(app)
        TvDiagnostics.record(app, "已收到开机广播，启动延迟 ${seconds} 秒")
        if (seconds == 0) {
            TvStartup.requestLaunch(app, "boot")
            return
        }
        // Keep this broadcast bounded to five seconds. Network waiting belongs
        // to the foreground activity, not to a receiver or background service.
        val pending = goAsync()
        val generation = TvRecovery.foregroundGeneration
        Handler(Looper.getMainLooper()).postDelayed({
            try {
                if (enhanced && TvLive.bound) {
                    TvLive.service?.schedule()
                } else if (generation == TvRecovery.foregroundGeneration && (if (enhanced)
                        TvLive.allowed(app, "boot") && TvLiveCycle(app).due() == "boot"
                    else TvStartup.shouldLaunch(app))) {
                    TvStartup.requestLaunch(app, "boot")
                } else {
                    TvDiagnostics.record(app, "已打开应用或启动设置已变化，取消延迟启动")
                }
            } finally {
                pending?.finish()
            }
        }, seconds * 1000L)
    }
}
