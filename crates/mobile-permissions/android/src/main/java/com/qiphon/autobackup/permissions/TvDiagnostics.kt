package com.qiphon.autobackup.permissions

import android.Manifest
import android.app.ActivityManager
import android.app.role.RoleManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

internal object TvDiagnostics {
    private val tvModel = Regex("""^(?:xiaomi|redmi|mi|小米|红米)[ _-]*(?:smart[ _-]*)?(?:tv|电视)""",
        RegexOption.IGNORE_CASE)
    private val panelModel = Regex("""^L\d{2,3}M[A-Z0-9]{1,4}-[A-Z0-9]+$""", RegexOption.IGNORE_CASE)
    private val xiaomiNames = setOf("xiaomi", "redmi", "mi", "小米", "红米")

    // Older Mi TVs can report a phone UI and omit Leanback. A handset from
    // the same manufacturer must not gain a boot receiver just for its brand.
    @Suppress("DEPRECATION")
    fun isXiaomiTv(context: Context): Boolean {
        if (tvModel.containsMatchIn(Build.MODEL) || tvModel.containsMatchIn(Build.PRODUCT) ||
            tvModel.containsMatchIn(Build.DEVICE)) return true
        if (Build.BRAND.lowercase() !in xiaomiNames && Build.MANUFACTURER.lowercase() !in xiaomiNames)
            return false
        return panelModel.matches(Build.MODEL) ||
            (context.resources.configuration.uiMode and Configuration.UI_MODE_TYPE_MASK) == Configuration.UI_MODE_TYPE_TELEVISION ||
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK) ||
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_TELEVISION) ||
            (Build.VERSION.SDK_INT >= 26 && context.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK_ONLY))
    }

    private val hyper = Regex("""(?:^|[ _-])(?:HyperOS|澎湃\s*OS|OS)\s*(\d+\.\d+(?:\.[a-z0-9]+)*)""",
        RegexOption.IGNORE_CASE)
    private val miui = Regex("""(?:^|[ _-])(?:MIUI(?: TV)?\s*V?|V(?=1[0-4]\.))(\d+\.\d+(?:\.[a-z0-9]+)*)""",
        RegexOption.IGNORE_CASE)

    // Do not derive a vendor OS version from the Android API level or query
    // hidden system properties. Keep the build label if the family is unknown.
    fun device(context: Context): String {
        val brand = Build.BRAND.takeUnless { it == Build.UNKNOWN || Build.MODEL.startsWith(it, true) }
        val labels = listOf(Build.VERSION.INCREMENTAL, Build.DISPLAY).filter { it.isNotBlank() && it != Build.UNKNOWN }
        val firmware = if (isXiaomiTv(context)) labels.firstNotNullOfOrNull { label ->
            hyper.find(label)?.let { "澎湃 OS " + it.groupValues[1] }
                ?: miui.find(label)?.let { "MIUI " + it.groupValues[1] }
        } else null
        return listOfNotNull(
            listOfNotNull(brand, Build.MODEL).joinToString(" "),
            "Android " + Build.VERSION.RELEASE,
            firmware ?: labels.firstOrNull()?.let { "固件 " + it.take(72) }
        ).joinToString(" · ")
    }

    data class Home(val selected: Boolean, val held: Boolean) {
        val mismatch: Boolean get() = held && !selected
    }

    fun home(context: Context): Home {
        // On some TV firmware Android grants ROLE_HOME but the vendor launcher
        // still handles HOME. The grant alone must not suppress the boot path.
        val held = Build.VERSION.SDK_INT >= 29 && runCatching {
            context.getSystemService(RoleManager::class.java)?.isRoleHeld(RoleManager.ROLE_HOME) == true
        }.getOrDefault(false)
        val selected = runCatching {
            val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
            context.packageManager.resolveActivity(intent, PackageManager.MATCH_DEFAULT_ONLY)
                ?.activityInfo?.packageName == context.packageName
        }.getOrDefault(false)
        return Home(selected, held)
    }

    fun backgroundRestricted(context: Context): Boolean = Build.VERSION.SDK_INT >= 28 && runCatching {
        context.getSystemService(ActivityManager::class.java)?.isBackgroundRestricted == true
    }.getOrDefault(false)

    fun bootPermission(context: Context): Boolean =
        context.checkSelfPermission(Manifest.permission.RECEIVE_BOOT_COMPLETED) == PackageManager.PERMISSION_GRANTED

    fun network(context: Context, local: Boolean = false): Boolean = runCatching {
        val manager = context.getSystemService(ConnectivityManager::class.java) ?: return false
        val caps = manager.getNetworkCapabilities(manager.activeNetwork ?: return false) ?: return false
        // A camera LAN may have no internet uplink.
        val lan = local && (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))
        (lan || caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) &&
            !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL)
    }.getOrDefault(false)

    private const val LIMIT = 24
    private fun prefs(context: Context) = context.getSharedPreferences("tv_diagnostics", Context.MODE_PRIVATE)

    // Only callers in the native startup path supply fixed messages. No web
    // addresses, exception text, user input or device identifiers belong here.
    @Synchronized
    fun record(context: Context, message: String) {
        val time = SimpleDateFormat("MM-dd HH:mm:ss", Locale.ROOT).format(Date())
        val entry = time + "  " + message.lineSequence().first().take(100)
        val log = listOf(entry) + events(context).take(LIMIT - 1)
        prefs(context).edit().putString("events", log.joinToString("\n")).apply()
    }

    fun events(context: Context): List<String> =
        prefs(context).getString("events", null)?.lines().orEmpty()

    @Synchronized
    fun clear(context: Context) {
        prefs(context).edit().remove("events").apply()
    }
}
