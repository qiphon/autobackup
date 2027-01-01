package com.qiphon.autobackup.permissions

import android.net.Uri
import android.view.View
import android.webkit.WebChromeClient
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.activity.ComponentDialog
import androidx.activity.addCallback
import org.json.JSONObject
import org.json.JSONTokener

internal fun WebView.configurePlayback(url: String) {
    settings.mediaPlaybackRequiresUserGesture = !isYangshipin(Uri.parse(url))
}

private fun isYangshipin(uri: Uri): Boolean =
    uri.scheme == "https" && uri.encodedAuthority?.lowercase() in setOf(
        "www.yangshipin.cn", "yangshipin.cn", "www.yangshipin.cn:443", "yangshipin.cn:443"
    )

internal fun isLivePage(url: String?): Boolean {
    val uri = Uri.parse(url ?: return false)
    return isYangshipin(uri) && uri.encodedPath in setOf("/tv/home", "/tv/home/")
}

private val channelName = Regex("CCTV(?:1[0-7]|[1-9])(?:K|[+])?|[一-龥]{2,8}卫视")
private const val CHANNEL = "lastLiveChannel"
private val retryDelays = longArrayOf(1000, 2000, 4000, 8000, 16000)

/** Handles both the page's HTML fullscreen player and the browser menu's in-place video. */
internal class BrowserVideo(
    private val dialog: ComponentDialog,
    private val frame: FrameLayout,
    private val web: WebView,
    private val button: View,
    script: String,
    private val liveDefaults: String,
    private val television: Boolean
) : WebChromeClient() {
    private var custom: View? = null
    val liveCustomView: View? get() = custom?.takeIf { television && isLivePage(web.url) }
    private var callback: CustomViewCallback? = null
    private var checkingBack = false
    private val fallback = web.installVideoDefaults(script)
    private val preferences by lazy { web.context.getSharedPreferences("browser", 0) }
    private var page: String? = null
    private var attempt = 0
    private var networkFailure = false
    private var closed = false
    private var retry: Runnable? = null
    private var generation = 0

    // The page has no native bridge. Only request a short station name, and
    // validate both the active document and the result before storing it.
    private val sample = Runnable {
        if (!closed && dialog.isShowing && isLivePage(web.url)) {
            val current = generation
            web.evaluateJavascript("window.__autoBackupLive && window.__autoBackupLive.channel()") { raw ->
                if (current != generation || closed || !isLivePage(web.url) || raw == null || raw.length > 100) {
                    return@evaluateJavascript
                }
                val name = runCatching { JSONTokener(raw).nextValue() as? String }.getOrNull()
                if (name != null && channelName.matches(name) && name != preferences.getString(CHANNEL, null)) {
                    preferences.edit().putString(CHANNEL, name).apply()
                }
            }
        }
    }

    init {
        web.webChromeClient = this
        dialog.onBackPressedDispatcher.addCallback {
            if (custom != null) {
                onHideCustomView()
            } else if (!checkingBack) {
                checkingBack = true
                web.evaluateJavascript("window.__autoBackupVideo && window.__autoBackupVideo.exit()") { result ->
                    checkingBack = false
                    if (result != "true" && dialog.isShowing && custom == null) dialog.cancel()
                }
            }
        }
    }

    fun pageStarted(url: String) {
        invalidate()
        networkFailure = false
        if (url != page) attempt = 0
        page = url
    }

    // A TV may boot before networking. Retry only a failed live home
    // document, never redirects to another origin, HTTP errors or subresources.
    fun pageFailed(url: String, error: Int) {
        if (closed || !television || page != url || !isLivePage(url) || retry != null ||
            error !in setOf(WebViewClient.ERROR_HOST_LOOKUP,
                WebViewClient.ERROR_CONNECT, WebViewClient.ERROR_IO, WebViewClient.ERROR_TIMEOUT)) return
        networkFailure = true
        if (attempt >= retryDelays.size) return
        val task = Runnable {
            retry = null
            if (!closed && dialog.isShowing && page == url && web.url == url) web.loadUrl(url)
        }
        retry = task
        web.postDelayed(task, retryDelays[attempt++])
    }

    fun pageReady() {
        if (closed || networkFailure) return
        fallback?.let { web.evaluateJavascript(it, null) }
        if (!television || liveDefaults.isBlank() || !isLivePage(web.url)) return
        installLive(waking = false)
    }

    fun restoreLiveAfterWake(): Boolean {
        if (!television || closed || !dialog.isShowing || liveDefaults.isBlank()) return false
        val url = web.url ?: return false
        if (!isLivePage(url)) return false
        web.onResume()
        if (networkFailure && page == url) {
            // A failed main document has no player to resume. Retry only the
            // same live URL, including when retries expired during standby.
            invalidate()
            attempt = 0
            web.loadUrl(url)
        } else {
            installLive(waking = true)
        }
        return true
    }

    private fun installLive(waking: Boolean) {
        val saved = preferences.getString(CHANNEL, null)?.takeIf { channelName.matches(it) }.orEmpty()
        web.evaluateJavascript("($liveDefaults)(${JSONObject.quote(saved)}, $waking)", null)
        sampleChannel(if (saved.isEmpty()) 3500 else 12500)
    }

    fun sampleChannel(delay: Long = 100) {
        if (!television || closed || !isLivePage(web.url)) return
        web.removeCallbacks(sample)
        web.postDelayed(sample, delay)
    }

    private fun invalidate() {
        generation++
        retry?.let { web.removeCallbacks(it) }
        retry = null
        web.removeCallbacks(sample)
    }

    fun close() {
        closed = true
        invalidate()
    }

    override fun onShowCustomView(view: View, callback: CustomViewCallback) {
        if (custom != null || !dialog.isShowing) {
            callback.onCustomViewHidden()
            return
        }
        this.callback = callback
        custom = view
        button.visibility = View.INVISIBLE
        frame.addView(view, FrameLayout.LayoutParams(-1, -1))
        view.requestFocus()
    }

    override fun onHideCustomView() {
        val view = custom ?: return
        custom = null
        frame.removeView(view)
        button.visibility = View.VISIBLE
        val previous = callback
        callback = null
        previous?.onCustomViewHidden()
        if (!closed && dialog.isShowing) {
            // Android can dismantle the native player as the TV goes to sleep.
            if (television && dialog.window?.decorView?.hasWindowFocus() == true && isLivePage(web.url)) {
                web.evaluateJavascript("window.__autoBackupLive && window.__autoBackupLive.leave()", null)
            }
            web.requestFocus()
        }
    }
}
