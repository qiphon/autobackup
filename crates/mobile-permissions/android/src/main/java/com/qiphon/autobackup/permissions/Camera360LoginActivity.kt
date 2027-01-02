package com.qiphon.autobackup.permissions

import android.app.ActivityManager
import android.app.Application
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.Process
import android.os.ResultReceiver
import android.view.WindowManager
import android.webkit.CookieManager
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.core.content.IntentCompat
import androidx.webkit.ProcessGlobalConfig
import androidx.webkit.WebViewFeature

// This activity is private to the app. Its WebView is the only user of this
// process and directory, even when the app's ordinary browser is already open.
private const val SUFFIX = "camera360"

internal fun camera360ProcessName(context: Context): String? {
    if (Build.VERSION.SDK_INT >= 28) return Application.getProcessName()
    val manager = context.getSystemService(ActivityManager::class.java) ?: return null
    return manager.runningAppProcesses?.firstOrNull { it.pid == Process.myPid() }?.processName
}

internal class Camera360Directory {
    private var configured: Boolean? = null

    // A second sign-in can reuse the same process. WebView permits the suffix
    // to be set only once, before the first WebView or CookieManager call.
    @Synchronized
    fun configure(packageName: String, process: String?, install: (String) -> Unit): Boolean {
        if (process != "$packageName:$SUFFIX") return false
        configured?.let { return it }
        configured = runCatching { install(SUFFIX) }.isSuccess
        return configured == true
    }
}

class Camera360LoginActivity : ComponentActivity() {
    private companion object {
        val directory = Camera360Directory()
    }

    private var isolated = false

    internal fun privateCookies(): CookieManager {
        check(isolated)
        return CookieManager.getInstance()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        // No state restoration for an interrupted provider login.
        super.onCreate(null)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (savedInstanceState != null || callingPackage != packageName) return finish()
        val agent = intent.getStringExtra(CAMERA360_AGENT)?.takeIf { it.isNotBlank() } ?: return finish()
        val receiver = IntentCompat.getParcelableExtra(intent, CAMERA360_RECEIVER, ResultReceiver::class.java)
            ?: return finish()
        intent.removeExtra(CAMERA360_RECEIVER)

        isolated = directory.configure(packageName, camera360ProcessName(this)) { suffix ->
            if (Build.VERSION.SDK_INT >= 28) {
                WebView.setDataDirectorySuffix(suffix)
            } else {
                // Some providers backport isolated directories to Android 7–8.
                check(WebViewFeature.isStartupFeatureSupported(
                    this, WebViewFeature.STARTUP_FEATURE_SET_DATA_DIRECTORY_SUFFIX
                ))
                ProcessGlobalConfig.apply(ProcessGlobalConfig().setDataDirectorySuffix(this, suffix))
            }
        }
        if (!isolated) return fail("unsupported")

        Camera360Login(this, { cookie ->
            // Keep the session out of activity results and saved instance state.
            receiver.send(RESULT_OK, Bundle().apply { putString(CAMERA360_COOKIE, cookie) })
            setResult(RESULT_OK)
            finish()
        }, ::fail).show(agent)
    }

    private fun fail(code: String) {
        setResult(RESULT_CANCELED, Intent().putExtra(CAMERA360_ERROR, code))
        finish()
    }
}
