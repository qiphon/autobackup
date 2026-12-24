package com.qiphon.autobackup.permissions

import android.webkit.CookieManager
import android.webkit.WebView
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.util.UUID

private const val PREFIX = "autobackup-browser-"

// Never erase the main Tauri WebView's localStorage (settings and desktop bookmarks).
internal fun WebView.beginBrowserSession(): String? {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) return null
    val store = ProfileStore.getInstance()
    // Clean abandoned sessions after an OS process kill. Live profiles cannot be deleted.
    for (name in store.allProfileNames.filter { it.startsWith(PREFIX) }) {
        try { store.deleteProfile(name) } catch (_: IllegalStateException) { /* still in use */ }
    }
    val name = PREFIX + UUID.randomUUID()
    WebViewCompat.setProfile(this, name)
    return name
}

internal fun WebView.browserCookies(url: String): String? {
    val cookies = if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
        WebViewCompat.getProfile(this).cookieManager
    } else CookieManager.getInstance()
    return cookies.getCookie(url)
}

internal fun WebView.installVideoDefaults(script: String): String? {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) return script
    WebViewCompat.addDocumentStartJavaScript(this, script, setOf("*"))
    return null
}

internal fun WebView.endBrowserSession(profile: String?) {
    stopLoading()
    clearHistory()
    clearFormData()
    clearCache(true)
    destroy()
    if (profile != null && WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
        try { ProfileStore.getInstance().deleteProfile(profile) }
        catch (_: IllegalStateException) { /* Retry cleanup on the next open. */ }
    }
}
