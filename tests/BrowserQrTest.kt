package com.qiphon.autobackup.permissions

fun main() {
    val link = "https://example.org/路径?a=1&next=https%3A%2F%2Fa.org#part"
    check(browserQrAddress("  $link\n") == link)
    check(browserQrAddress("HTTP://192.168.1.3:8080/share") == "http://192.168.1.3:8080/share")
    for (value in listOf(null, "", "example.org", "WiFi:abc", "javascript:alert(1)", "file:///etc",
        "intent://open", "data:text/plain,test", "https:///nohost", "https://user:pw@example.org",
        "https://example.org:70000", "https://example.org\n/path", "https://example.org\\@other.org",
        "https://TAURI.localhost./", "http://asset.localhost", "https://ipc.localhost",
        "http://127.0.0.1:1420", "http://[::1]:1420/", "https://localhost:1420")) {
        check(browserQrAddress(value) == null) { "Unexpected QR navigation for $value" }
    }
    println("Browser QR validation passed")
}
