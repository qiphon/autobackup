package com.qiphon.autobackup.permissions

import android.annotation.SuppressLint
import android.app.Activity
import android.app.Dialog
import android.content.res.Configuration
import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.webkit.ConsoleMessage
import android.webkit.CookieManager
import android.webkit.WebStorage
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.webkit.Profile
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.net.URI
import java.util.UUID

private const val LOGIN = "https://my.jia.360.cn/"
private const val DEVICES = "${LOGIN}web/myList"
private const val PROFILE_PREFIX = "autobackup-camera360-"
private const val TIMEOUT_MS = 300_000L
private val hosts = setOf("my.jia.360.cn", "login.360.cn", "passport.360.cn", "i.360.cn", "captcha.360.cn")
private val sessionFields = setOf("Q", "T", "jia_web_sid", "sid")

private fun loginUri(url: String?): URI? {
    if (url == null) return null
    val uri = runCatching { URI(url) }.getOrNull() ?: return null
    val host = uri.host?.lowercase() ?: return null
    if (uri.scheme != "https" || host !in hosts) return null
    val authority = uri.rawAuthority.lowercase()
    return uri.takeIf { authority == host || authority == "$host:443" }
}

internal fun camera360LoginAllowed(url: String) = loginUri(url) != null

private fun isDeviceList(url: String?): Boolean {
    val uri = loginUri(url) ?: return false
    return uri.host.equals("my.jia.360.cn", true) && uri.rawPath.removeSuffix("/").equals("/web/myList", true)
}

// The provider may set Q/T before its second-factor challenge has completed.
internal fun camera360Session(url: String?, read: (String) -> String?): String? {
    if (!isDeviceList(url)) return null
    val raw = read(DEVICES) ?: return null
    if (raw.length > 16384 || raw.any { it !in ' '..'~' }) return null
    val fields = linkedMapOf<String, String>()
    for (pair in raw.split(';')) {
        val name = pair.substringBefore('=').trim()
        val value = pair.substringAfter('=', "")
        if (name in sessionFields && value.isNotEmpty() && ' ' !in value) fields.putIfAbsent(name, value)
    }
    if ("Q" !in fields && "T" !in fields) return null
    return fields.entries.joinToString("; ") { "${it.key}=${it.value}" }
}

/** One user-initiated sign-in. Never fall back to the browser's shared cookie store. */
internal class Camera360Login(
    private val host: Activity,
    private val success: (String) -> Unit,
    private val failure: (String) -> Unit
) : DefaultLifecycleObserver {
    private val handler = Handler(Looper.getMainLooper())
    private val deadline = SystemClock.elapsedRealtime() + TIMEOUT_MS
    private var dialog: Dialog? = null
    private var web: WebView? = null
    private var profile: Profile? = null
    private var launcher: Camera360Launcher? = null
    private var cookies: CookieManager? = null
    private var finished = false
    private var listed = false

    override fun onDestroy(owner: LifecycleOwner) = finish("cancelled")

    fun show(desktopAgent: String) {
        if (host.isFinishing || host.isDestroyed) return finish("cancelled")
        val owner = host as? ComponentActivity ?: return finish("unavailable")
        owner.lifecycle.addObserver(this)
        handler.postDelayed({ finish("timeout") }, TIMEOUT_MS)
        if (host is Camera360LoginActivity) {
            // Only this non-exported activity has initialized its own WebView
            // directory. Never touch the default cookie store on the main host.
            return showInPrivateProcess(host, desktopAgent)
        }
        val view = profiledView()
        if (view == null) {
            val fallback = Camera360Launcher(owner) { cookie, error ->
                if (SystemClock.elapsedRealtime() >= deadline) finish("timeout")
                else finish(error ?: "unavailable", cookie)
            }
            launcher = fallback
            fallback.launch(desktopAgent)
        } else load(view, desktopAgent)
    }

    private fun profiledView(): WebView? {
        var candidate: WebView? = null
        var name: String? = null
        return try {
            if (!WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) return null
            val store = ProfileStore.getInstance()
            // A provider can defer deleting a loaded profile until the next process.
            store.allProfileNames.filter { it.startsWith(PROFILE_PREFIX) }
                .forEach { runCatching { store.deleteProfile(it) } }
            val view = WebView(host)
            candidate = view
            name = PROFILE_PREFIX + UUID.randomUUID()
            WebViewCompat.setProfile(view, name)
            val isolated = WebViewCompat.getProfile(view).also { check(it.name == name) }
            cookies = isolated.cookieManager
            profile = isolated
            view
        } catch (_: Exception) {
            // Some vendor providers advertise profiles but reject creation.
            runCatching { candidate?.destroy() }
            name?.let { runCatching { ProfileStore.getInstance().deleteProfile(it) } }
            null
        }
    }

    private fun showInPrivateProcess(activity: Camera360LoginActivity, desktopAgent: String) {
        try {
            val manager = activity.privateCookies()
            cookies = manager
            val view = WebView(activity)
            web = view
            view.clearCache(true)
            WebStorage.getInstance().deleteAllData()
            // Wait even on a fresh launch: a force-stop can leave the previous
            // login on disk. A false callback just means the jar was empty.
            manager.removeAllCookies {
                if (finished) return@removeAllCookies
                if (activity.isFinishing || activity.isDestroyed) finish("cancelled")
                else load(view, desktopAgent)
            }
        } catch (_: Exception) {
            finish("unavailable")
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun load(view: WebView, desktopAgent: String) {
        web = view
        try {
            view.settings.apply {
                allowFileAccess = false
                allowContentAccess = false
                mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                cacheMode = WebSettings.LOAD_NO_CACHE
                javaScriptEnabled = true
                domStorageEnabled = true
                useWideViewPort = true
                loadWithOverviewMode = true
                userAgentString = desktopAgent
                builtInZoomControls = true
                displayZoomControls = false
            }
            view.isSaveEnabled = false
            view.webChromeClient = object : WebChromeClient() {
                override fun onConsoleMessage(message: ConsoleMessage) = true
            }
            view.webViewClient = LoginClient()
            showDialog(view)
            view.loadUrl(LOGIN)
        } catch (_: Exception) {
            finish("unavailable")
        }
    }

    private fun showDialog(view: WebView) {
        val dark = host.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
            Configuration.UI_MODE_NIGHT_YES
        val dialog = Dialog(host, if (dark) android.R.style.Theme_Material_NoActionBar
            else android.R.style.Theme_Material_Light_NoActionBar)
        this.dialog = dialog
        dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        val context = dialog.context
        val root = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            fitsSystemWindows = true
        }
        val inset = (12 * context.resources.displayMetrics.density).toInt()
        root.addView(TextView(context).apply {
            text = "在 360 官方网页完成验证。看到设备列表后，点「完成登录」允许 AutoBackup 访问摄像机。"
            setPadding(inset, inset, inset, inset)
        })
        root.addView(view, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        root.addView(LinearLayout(context).apply {
            addView(Button(context).apply {
                text = "取消"
                setOnClickListener { finish("cancelled") }
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(Button(context).apply {
                text = "完成登录"
                filterTouchesWhenObscured = true
                setOnClickListener { confirm(view) }
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        })
        dialog.setContentView(root)
        dialog.setOnDismissListener { finish("cancelled") }
        dialog.show()
    }

    private fun confirm(view: WebView) {
        if (finished) return
        if (SystemClock.elapsedRealtime() >= deadline) return finish("timeout")
        val cookie = if (!listed) null else try {
            camera360Session(view.url) { checkNotNull(cookies).getCookie(it) }
        } catch (_: Exception) {
            return finish("unavailable")
        }
        if (cookie == null) Toast.makeText(host, "请先完成验证并进入设备列表", Toast.LENGTH_SHORT).show()
        else finish(cookie = cookie)
    }

    private inner class LoginClient : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) =
            !camera360LoginAllowed(request.url.toString())

        // Also cover POST and redirects, which may skip shouldOverrideUrlLoading.
        override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
            if (request.isForMainFrame && !camera360LoginAllowed(request.url.toString()))
                return WebResourceResponse("text/plain", "utf-8", 403, "Forbidden", emptyMap(), null)
            return null
        }

        override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
            listed = false
            if (!camera360LoginAllowed(url)) {
                view.stopLoading()
                handler.post { finish("unavailable") }
            }
        }

        override fun onPageFinished(view: WebView, url: String) {
            listed = isDeviceList(url)
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
            if (request.isForMainFrame) handler.post { finish("unavailable") }
        }

        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, error: WebResourceResponse) {
            if (request.isForMainFrame) handler.post { finish("unavailable") }
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            finish("unavailable")
            return true
        }
    }

    private fun finish(error: String = "cancelled", cookie: String? = null) {
        if (finished) return
        finished = true
        handler.removeCallbacksAndMessages(null)
        (host as? LifecycleOwner)?.lifecycle?.removeObserver(this)
        launcher?.close()
        runCatching { dialog?.dismiss() }
        web?.let { view ->
            runCatching { view.stopLoading() }
            if (host is Camera360LoginActivity) runCatching { view.clearCache(true) }
            runCatching { (view.parent as? ViewGroup)?.removeView(view) }
            runCatching { view.destroy() }
        }
        profile?.let { isolated ->
            runCatching { isolated.cookieManager.removeAllCookies(null) }
            runCatching { isolated.webStorage.deleteAllData() }
            runCatching { ProfileStore.getInstance().deleteProfile(isolated.name) }
        }
        if (host is Camera360LoginActivity && cookies != null) {
            runCatching { WebStorage.getInstance().deleteAllData() }
            runCatching {
                val manager = checkNotNull(cookies)
                manager.removeAllCookies { runCatching { manager.flush() } }
            }
        }
        if (cookie == null) failure(error) else success(cookie)
    }
}
