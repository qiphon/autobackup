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
    check(directDownloadName("https://example.org/linux.torrent?x=1") == "linux.torrent")
    val release = "https://github.com/qiphon/autobackup/releases/"
    check(directDownloadName(release + "download/v1/SHA256SUMS") == "SHA256SUMS")
    check(directDownloadName(release + "latest/download/AutoBackup.AppImage?x=1") == "AutoBackup.AppImage")
    check(directDownloadName(release + "tag/v1") == null)
    check(directDownloadName(release + "download/v1/foo", false) == null)
    check(directDownloadName(release + "download/v1/foo", true, "POST") == null)
    check(directDownloadName(release.replace("github.com", "github.com.invalid") + "download/v1/foo") == null)
    val apk = "https://ext-stats.chost.dev/dl/v0.55.0/codexhost-0.55.0-android.apk"
    check(directDownloadName(apk) == "codexhost-0.55.0-android.apk")
    check(directDownloadName("https://example.org/a%20b.APK?key=123#x") == "a b.APK")
    check(directDownloadName(apk, false) == null)
    check(directDownloadName(apk, true, "POST") == null)
    for (url in listOf("https://example.org/?next=foo.apk", "$apk/index.html",
        "https://example.org/a%2Fb.apk", "https://example.org/%00.apk", "file:///a.apk",
        "https://tauri.localhost/a.apk", "https://example.org/stream.mp4")) {
        check(directDownloadName(url) == null)
    }
    println("Browser QR validation passed")
}
