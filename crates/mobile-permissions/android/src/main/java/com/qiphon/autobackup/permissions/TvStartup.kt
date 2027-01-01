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
        val unsupported: Boolean,
        val mode: String,
        val startPage: String,
        val apps: List<App>
    )

    private fun preferences(context: Context) = context.getSharedPreferences("tv_startup", Context.MODE_PRIVATE)

    @Suppress("DEPRECATION")
    private fun automatic(context: Context): Boolean {
        val mode = context.resources.configuration.uiMode and Configuration.UI_MODE_TYPE_MASK
        return mode == Configuration.UI_MODE_TYPE_TELEVISION ||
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
            }
        } catch (_: RuntimeException) {
            // Some managed TVs restrict component changes. Keep TV navigation available.
            android.util.Log.w("AutoBackup", "TV boot registration unavailable")
        }
    }

    private fun selected(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= 29) {
            try {
                val roles = context.getSystemService(RoleManager::class.java)
                if (roles?.isRoleHeld(RoleManager.ROLE_HOME) == true) return true
            } catch (_: RuntimeException) { /* Fall back to the resolved launcher on vendor ROMs. */ }
        }
        val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        return context.packageManager.resolveActivity(intent, PackageManager.MATCH_DEFAULT_ONLY)
            ?.activityInfo?.packageName == context.packageName
    }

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
            if (disabling && selected(host)) {
                // Do not disable the only current Home or leave it without TV navigation.
                // The user can retry after selecting a replacement in system settings.
                unsupported = !open(host, Intent(Settings.ACTION_HOME_SETTINGS))
            } else {
                if (disabling) {
                    // Suspend registration without recording an explicit boot opt-out.
                    if (enabled(host, boot(host))) host.packageManager.setComponentEnabledSetting(
                        boot(host), PackageManager.COMPONENT_ENABLED_STATE_DEFAULT, PackageManager.DONT_KILL_APP)
                    if (enabled(host, home(host))) set(home(host), false)
                }
                prefs.edit().putString("mode", mode).apply()
            }
        } else if (isTv(host)) {
            when (action) {
                "startApp" -> prefs.edit().putString("startPage", "app").apply()
                "startYangshipin" -> prefs.edit().putString("startPage", "yangshipin").apply()
                "startBrowser" -> prefs.edit().putString("startPage", "browser").apply()
                "bootOn", "bootOff" -> set(boot(host), action == "bootOn")
                "choose" -> {
                    if (!enabled(host, home(host))) set(home(host), true)
                    unsupported = !chooseHome(host)
                }
                "remove" -> {
                    if (selected(host)) unsupported = !open(host, Intent(Settings.ACTION_HOME_SETTINGS))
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
        return State(
            isTv(host), enabled(host, boot(host)), enabled(host, home(host)), selected(host), unsupported,
            prefs.getString("mode", "auto") ?: "auto",
            prefs.getString("startPage", "app") ?: "app",
            applications
        )
    }

    private fun open(host: Activity, intent: Intent) = try {
        host.startActivity(intent)
        true
    } catch (_: RuntimeException) { false }

    @Suppress("DEPRECATION")
    private fun chooseHome(host: Activity): Boolean {
        if (Build.VERSION.SDK_INT >= 29 && !selected(host)) {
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
        isTv(context) && enabled(context, boot(context)) && !selected(context)
}

class TvBootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        try {
            if (!TvStartup.shouldLaunch(context)) return
            val pm = context.packageManager
            val launch = try {
                pm.getLeanbackLaunchIntentForPackage(context.packageName)
            } catch (_: RuntimeException) { null }
                ?: pm.getLaunchIntentForPackage(context.packageName) ?: return
            context.startActivity(launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: RuntimeException) {
            android.util.Log.w("AutoBackup", "TV boot launch unavailable")
        }
    }
}
