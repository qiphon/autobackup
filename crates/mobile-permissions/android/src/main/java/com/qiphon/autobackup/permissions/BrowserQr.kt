package com.qiphon.autobackup.permissions

import java.net.URI

// A scan must supply its own scheme. Never turn arbitrary QR text into a URL.
internal fun browserQrAddress(contents: String?): String? {
    val text = contents?.trim() ?: return null
    val url = try { URI(text) } catch (_: java.net.URISyntaxException) { return null }
    val scheme = url.scheme?.lowercase() ?: return null
    val host = url.host?.lowercase()?.trimEnd('.') ?: return null
    if (scheme !in setOf("http", "https") || host.isEmpty() || url.userInfo != null ||
        url.port > 65535 || host in setOf("tauri.localhost", "ipc.localhost", "asset.localhost") ||
        (url.port == 1420 && host in setOf("localhost", "127.0.0.1", "[::1]"))) return null
    return scheme + text.substring(scheme.length)
}
