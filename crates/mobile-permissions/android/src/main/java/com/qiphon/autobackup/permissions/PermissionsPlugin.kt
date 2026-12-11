package com.qiphon.autobackup.permissions

import android.Manifest.permission
import android.app.Activity
import android.app.ActivityManager
import android.app.PendingIntent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.provider.Settings
import androidx.browser.customtabs.CustomTabsIntent
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

private const val LAN_PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"

@InvokeArg
class AuthorizationPageArgs {
    lateinit var url: String
}

@TauriPlugin(permissions = [
    Permission(alias = "lan", strings = [LAN_PERMISSION]),
    Permission(alias = "legacy", strings = [permission.READ_EXTERNAL_STORAGE]),
    Permission(alias = "media", strings = [permission.READ_MEDIA_IMAGES, permission.READ_MEDIA_VIDEO]),
    Permission(alias = "selection", strings = [permission.READ_MEDIA_VISUAL_USER_SELECTED])
])
class PermissionsPlugin(private val host: Activity) : Plugin(host) {
    @Command
    fun openAuthorizationPage(invoke: Invoke) {
        host.runOnUiThread {
            try {
                val args = invoke.parseArgs(AuthorizationPageArgs::class.java)
                val returnIntent = Intent(host, host.javaClass)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                val returnToApp = PendingIntent.getActivity(host, 0, returnIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
                val tabs = CustomTabsIntent.Builder()
                    .setShowTitle(true)
                    .addMenuItem("关闭授权页并返回 AutoBackup", returnToApp)
                host.getDrawable(android.R.drawable.ic_menu_revert)?.let { drawable ->
                    val size = (24 * host.resources.displayMetrics.density).toInt().coerceAtLeast(1)
                    val icon = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
                    drawable.setBounds(0, 0, size, size)
                    drawable.draw(Canvas(icon))
                    tabs.setActionButton(icon, "关闭授权页并返回 AutoBackup", returnToApp, true)
                }
                tabs.build().launchUrl(host, Uri.parse(args.url))
                invoke.resolve(JSObject())
            } catch (_: Exception) {
                invoke.reject("无法打开百度授权页")
            }
        }
    }

    private val preferences by lazy { host.getSharedPreferences("backup-permissions", Activity.MODE_PRIVATE) }
    private fun granted(name: String) = host.checkSelfPermission(name) == PackageManager.PERMISSION_GRANTED

    private fun mediaStatus(): String {
        if (Build.VERSION.SDK_INT < 33) {
            if (granted(permission.READ_EXTERNAL_STORAGE)) return "granted"
        } else {
            val images = granted(permission.READ_MEDIA_IMAGES)
            val videos = granted(permission.READ_MEDIA_VIDEO)
            if (images && videos) return "granted"
            if (images || videos || (Build.VERSION.SDK_INT >= 34 &&
                    granted(permission.READ_MEDIA_VISUAL_USER_SELECTED))) return "limited"
        }
        return if (preferences.getBoolean("requested_media", false)) "denied" else "prompt"
    }

    @Command
    fun status(invoke: Invoke) {
        val manager = host.getSystemService(ActivityManager::class.java)
        val restricted = Build.VERSION.SDK_INT >= 28 && manager.isBackgroundRestricted
        invoke.resolve(JSObject().apply {
            put("media", mediaStatus())
            put("background", if (restricted) "restricted" else "system_managed")
        })
    }

    @Command
    fun requestMedia(invoke: Invoke) {
        host.runOnUiThread {
            val current = mediaStatus()
            if (current == "granted") {
                status(invoke)
                return@runOnUiThread
            }
            val permissions = if (Build.VERSION.SDK_INT >= 33) {
                arrayOf(permission.READ_MEDIA_IMAGES, permission.READ_MEDIA_VIDEO)
            } else {
                arrayOf(permission.READ_EXTERNAL_STORAGE)
            }
            if (current == "denied" && permissions.none(host::shouldShowRequestPermissionRationale)) {
                openSettings(invoke)
                return@runOnUiThread
            }
            preferences.edit().putBoolean("requested_media", true).apply()
            val aliases = when {
                Build.VERSION.SDK_INT >= 34 -> arrayOf("media", "selection")
                Build.VERSION.SDK_INT >= 33 -> arrayOf("media")
                else -> arrayOf("legacy")
            }
            requestPermissionForAliases(aliases, invoke, "mediaResult")
        }
    }

    @PermissionCallback
    fun mediaResult(invoke: Invoke) = status(invoke)

    private var discoveryLock: WifiManager.MulticastLock? = null

    @Command
    fun startDiscovery(invoke: Invoke) {
        host.runOnUiThread {
            try {
                if (discoveryLock == null) {
                    val wifi = host.applicationContext.getSystemService(WifiManager::class.java)
                    discoveryLock = wifi.createMulticastLock("AutoBackup discovery").apply {
                        setReferenceCounted(false)
                        acquire()
                    }
                }
                invoke.resolve(JSObject())
            } catch (_: SecurityException) {
                invoke.reject("无法启用 Wi-Fi 设备发现")
            }
        }
    }

    @Command
    fun stopDiscovery(invoke: Invoke) {
        host.runOnUiThread {
            discoveryLock?.let { if (it.isHeld) it.release() }
            discoveryLock = null
            invoke.resolve(JSObject())
        }
    }

    @Command
    fun requestLan(invoke: Invoke) {
        host.runOnUiThread {
            if (Build.VERSION.SDK_INT < 37 || granted(LAN_PERMISSION)) {
                invoke.resolve(JSObject().apply { put("granted", true) })
            } else if (preferences.getBoolean("requested_lan", false)
                && !host.shouldShowRequestPermissionRationale(LAN_PERMISSION)) {
                openSettings(invoke)
            } else {
                preferences.edit().putBoolean("requested_lan", true).apply()
                requestPermissionForAliases(arrayOf("lan"), invoke, "lanResult")
            }
        }
    }

    @PermissionCallback
    fun lanResult(invoke: Invoke) {
        invoke.resolve(JSObject().apply { put("granted", granted(LAN_PERMISSION)) })
    }

    @Command
    fun openSettings(invoke: Invoke) {
        host.runOnUiThread {
            try {
                host.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", host.packageName, null)))
                status(invoke)
            } catch (_: android.content.ActivityNotFoundException) {
                invoke.reject("系统无法打开应用设置")
            }
        }
    }
}
