package com.qiphon.autobackup.permissions

import java.io.File
import java.io.RandomAccessFile
import java.net.URL
import java.security.MessageDigest
import javax.net.ssl.HttpsURLConnection
import org.json.JSONObject

internal object ApkBlocks {
    data class Span(val start: Long, val end: Long, val source: Long?)
    private const val MAX = 524288
    private const val MIN = 65536

    private fun index(url: String): JSONObject {
        var target = URL("$url.blocks")
        repeat(8) {
            require(target.protocol == "https" && target.userInfo == null)
            val conn = target.openConnection() as HttpsURLConnection
            try {
                conn.instanceFollowRedirects = false
                conn.connectTimeout = 8000
                conn.readTimeout = 10000
                when (conn.responseCode) {
                    200 -> {
                        val buffer = ByteArray(2 * 1024 * 1024)
                        var n = 0
                        conn.inputStream.use { stream ->
                            while (n < buffer.size) {
                                val read = stream.read(buffer, n, buffer.size - n)
                                if (read < 0) break
                                n += read
                            }
                        }
                        require(n < buffer.size)
                        return JSONObject(String(buffer, 0, n, Charsets.UTF_8))
                    }
                    301, 302, 303, 307, 308 -> target = URL(target, checkNotNull(conn.getHeaderField("Location")))
                    else -> error("No block map")
                }
            } finally { conn.disconnect() }
        }
        error("Too many redirects")
    }

    fun hex(bytes: ByteArray) = java.math.BigInteger(1, bytes).toString(16).padStart(64, '0')

    fun plan(url: String, size: Long, installed: File, mirror: String = ""): List<Span> {
        val map = if (mirror.isEmpty()) index(url) else try {
            index(mirror)
        } catch (_: Exception) {
            index(url)
        }
        require(map.getInt("version") == 1 && map.getLong("size") == size)
        val target = map.getJSONArray("blocks")
        val local = HashMap<Pair<Int,String>,Long>()
        val sha = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(MAX)
        RandomAccessFile(installed, "r").use { file ->
            var start = 0L
            val length = file.length()
            while (start < length) {
                val count = minOf(length - start, MAX.toLong()).toInt()
                file.seek(start)
                file.readFully(buf, 0, count)
                var end = count
                for (i in MIN until count - 1) {
                    if (buf[i] == 0x55.toByte() && buf[i+1] == 0xaa.toByte()) {
                        end = i + 2
                        break
                    }
                }
                sha.update(buf, 0, end)
                local[end to hex(sha.digest())] = start
                start += end
            }
        }
        val spans = mutableListOf<Span>()
        var at = 0L
        for (i in 0 until target.length()) {
            val block = target.getJSONArray(i)
            val n = block.getInt(0)
            require(n in 1..MAX && at + n <= size && (n >= MIN || at + n == size))
            val source = local[n to block.getString(1)]
            val prev = spans.lastOrNull()
            if (source == null && prev != null && prev.source == null) {
                spans[spans.lastIndex] = prev.copy(end = at + n)
            } else spans.add(Span(at, at + n, source))
            at += n
        }
        require(at == size)
        // Bridge small islands only when the extra traffic stays within 1/32 of the APK.
        var budget = size / 32
        var i = 1
        while (i < spans.lastIndex) {
            val gap = spans[i].end - spans[i].start
            if (spans[i-1].source == null && spans[i].source != null &&
                spans[i+1].source == null && gap <= minOf(budget, 98304L)) {
                spans[i-1] = spans[i-1].copy(end = spans[i+1].end)
                spans.subList(i, i + 2).clear()
                budget -= gap
            } else i++
        }
        // Avoid many small HTTP requests for fragmented or unrelated builds.
        require(spans.count { it.source == null } <= 64)
        require(spans.filter { it.source != null }.sumOf { it.end - it.start } >= size / 10)
        return spans
    }
}
