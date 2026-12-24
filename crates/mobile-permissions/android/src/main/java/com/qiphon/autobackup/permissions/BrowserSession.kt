package com.qiphon.autobackup.permissions

import android.net.Uri
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewDatabase
import androidx.webkit.ProfileStore
import androidx.webkit.WebStorageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.util.UUID

private const val PREFIX = "autobackup-browser-"

private fun deleteProfile(name: String) {
    try { ProfileStore.getInstance().deleteProfile(name) }
    catch (_: IllegalStateException) { /* Loaded profiles are retried after a process restart. */ }
}

internal fun WebView.beginBrowserSession(): String? {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) return null
    val store = ProfileStore.getInstance()
    store.allProfileNames.filter { it.startsWith(PREFIX) }.forEach(::deleteProfile)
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

// Legacy providers share WebStorage with Tauri. Never erase the app's own origin.
internal fun browserOrigin(url: String): String? {
    val uri = Uri.parse(url)
    val host = uri.host?.lowercase()?.trimEnd('.') ?: return null
    if (uri.scheme !in listOf("http", "https") || host == "localhost" || host.endsWith(".localhost")
        || (host in listOf("127.0.0.1", "[::1]") && uri.port == 1420)) return null
    return "${uri.scheme}://$host" + if (uri.port >= 0) ":${uri.port}" else ""
}

@Suppress("DEPRECATION")
internal fun WebView.endBrowserSession(profile: String?, origins: Set<String>) {
    val isolated = profile?.let { WebViewCompat.getProfile(this) }
    val cookies = isolated?.cookieManager ?: CookieManager.getInstance()
    val storage = isolated?.webStorage ?: WebStorage.getInstance()
    val geo = isolated?.geolocationPermissions ?: GeolocationPermissions.getInstance()
    val modern = WebViewFeature.isFeatureSupported(WebViewFeature.DELETE_BROWSING_DATA)
    stopLoading()
    clearHistory()
    clearFormData()
    clearCache(true)
    clearSslPreferences()
    WebViewDatabase.getInstance(context).apply {
        clearFormData()
        clearHttpAuthUsernamePassword()
        clearUsernamePassword()
    }
    WebView.clearClientCertPreferences {}
    if (profile != null) {
        geo.clearAll()
        destroy()
        if (modern) {
            // Includes HttpOnly cookies, network cache, IndexedDB, WebSQL, DOM
            // storage, CacheStorage and service workers across every origin.
            WebStorageCompat.deleteBrowsingData(storage) { deleteProfile(profile) }
        } else {
            storage.deleteAllData()
            cookies.removeAllCookies { cookies.flush(); deleteProfile(profile) }
        }
        return
    }

    val sites = origins.toMutableSet()
    url?.let(::browserOrigin)?.let(sites::add)
    cookies.removeAllCookies { cookies.flush() }
    fun clearSite(site: String) {
        geo.clear(site)
        if (modern) {
            try { WebStorageCompat.deleteBrowsingDataForSite(storage, site) {} }
            catch (_: IllegalArgumentException) { storage.deleteOrigin(site) }
        } else storage.deleteOrigin(site)
    }
    sites.forEach(::clearSite)
    // Include old WebSQL origins, even after a redirect or a process restart.
    // The default WebView profile also contains the Tauri application's settings.
    if (!modern) storage.getOrigins { known ->
        known?.keys?.filterIsInstance<String>()?.mapNotNull(::browserOrigin)
            ?.filterNot { it in sites }?.forEach(::clearSite)
    }
    if (modern || url?.let(::browserOrigin) == null) {
        destroy()
        return
    }
    // Old WebStorage.deleteOrigin only handles WebSQL on some devices.
    // Give the active document a bounded opportunity to clear the remaining stores.
    val handler = android.os.Handler(android.os.Looper.getMainLooper())
    var ended = false
    val finish = Runnable {
        if (!ended) {
            ended = true
            destroy()
        }
    }
    // evaluateJavascript returns before promises settle. Never expose a native
    // bridge to a remote page, or let a blocked database hold the WebView open.
    fun checkCompletion() {
        if (ended) return
        evaluateJavascript("window.__abStorageCleared === true") { done ->
            if (done == "true") finish.run()
            else if (!ended) handler.postDelayed({ checkCompletion() }, 50)
        }
    }
    handler.postDelayed(finish, 1000)
    evaluateJavascript(LEGACY_CLEANUP) { checkCompletion() }
}

private const val LEGACY_CLEANUP = """
(() => {
  window.__abStorageCleared = false;
  const attempt = work => Promise.resolve().then(work).catch(() => {});
  const removeDB = name => new Promise(resolve => {
    const request = indexedDB.deleteDatabase(name);
    request.onsuccess = request.onerror = request.onblocked = resolve;
  });
  Promise.all([
    attempt(() => localStorage.clear()),
    attempt(() => sessionStorage.clear()),
    attempt(() => indexedDB.databases().then(dbs => Promise.all(dbs.map(db => removeDB(db.name))))),
    attempt(() => caches.keys().then(keys => Promise.all(keys.map(key => caches.delete(key))))),
    attempt(() => navigator.serviceWorker.getRegistrations().then(list => Promise.all(list.map(r => r.unregister()))))
  ]).then(() => { window.__abStorageCleared = true; });
})()
"""
