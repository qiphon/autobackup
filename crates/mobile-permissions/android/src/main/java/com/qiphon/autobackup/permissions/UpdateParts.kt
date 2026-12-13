package com.qiphon.autobackup.permissions

import android.content.Context
import androidx.work.Worker
import androidx.work.WorkerParameters
import java.io.File
import java.net.URL
import java.util.concurrent.Executors
import javax.net.ssl.HttpsURLConnection

/** Each part has its own file. A retry can resume from the last persisted byte.
 * UpdateDownload verifies the ordered stream against the release SHA-256 before installation. */
class UpdateParts(context: Context, params: WorkerParameters) : Worker(context, params) {
    private fun request(source: String, first: Long, last: Long, size: Long): HttpsURLConnection {
        var url = URL(source)
        repeat(8) {
            require(url.protocol == "https" && url.userInfo == null)
            val conn = url.openConnection() as HttpsURLConnection
            try {
                conn.instanceFollowRedirects = false
                conn.connectTimeout = 15000
                conn.readTimeout = 30000
                conn.setRequestProperty("Accept-Encoding", "identity")
                conn.setRequestProperty("Range", "bytes=$first-$last")
                when (conn.responseCode) {
                    206 -> {
                        check(conn.getHeaderField("Content-Range") == "bytes $first-$last/$size")
                        return conn
                    }
                    301, 302, 303, 307, 308 -> url = URL(url, checkNotNull(conn.getHeaderField("Location")))
                    else -> error("Range unavailable")
                }
            } catch (e: Exception) {
                conn.disconnect()
                throw e
            }
            conn.disconnect()
        }
        error("Too many redirects")
    }

    override fun doWork(): Result {
        val url = inputData.getString("url") ?: return Result.failure()
        val size = inputData.getLong("size", 0)
        if (size < 4 || !url.startsWith("https://github.com/qiphon/autobackup/releases/download/")) return Result.failure()
        val dir = File(applicationContext.cacheDir, "updates/$id")
        dir.mkdirs()
        val installed = File(applicationContext.applicationInfo.sourceDir)
        val spans = try {
            ApkBlocks.plan(url, size, installed)
        } catch (_: Exception) {
            listOf(ApkBlocks.Span(0, size, null))
        }
        val reused = spans.filter { it.source != null }.sumOf { it.end - it.start }
        File(dir, "reused").writeText(reused.toString())
        val pool = Executors.newFixedThreadPool(4)
        return try {
            val tasks = (0..3).map { part ->
                pool.submit<Boolean> {
                    val start = size / 4 * part
                    val end = if (part == 3) size else size / 4 * (part + 1)
                    val file = File(dir, part.toString())
                    java.io.RandomAccessFile(installed, "r").use { old ->
                        var cursor = start + file.length()
                        val buffer = ByteArray(65536)
                        java.io.FileOutputStream(file, true).use { out ->
                            fun copy(input: java.io.InputStream, limit: Long) {
                                while (cursor < limit) {
                                    check(!isStopped && !Thread.currentThread().isInterrupted)
                                    val n = input.read(buffer, 0, minOf(limit - cursor, buffer.size.toLong()).toInt())
                                    check(n > 0)
                                    out.write(buffer, 0, n)
                                    cursor += n
                                }
                            }
                            for (span in spans) {
                                val limit = minOf(end, span.end)
                                if (cursor >= limit) continue
                                check(cursor >= span.start && !isStopped)
                                if (span.source != null) {
                                    old.seek(span.source + cursor - span.start)
                                    while (cursor < limit) {
                                        val n = minOf(limit - cursor, buffer.size.toLong()).toInt()
                                        old.readFully(buffer, 0, n)
                                        out.write(buffer, 0, n)
                                        cursor += n
                                    }
                                } else {
                                    val conn = request(url, cursor, limit - 1, size)
                                    try { conn.inputStream.use { copy(it, limit) } }
                                    finally { conn.disconnect() }
                                }
                            }
                        }
                    }
                    file.length() == end - start
                }
            }
            check(tasks.all { it.get() })
            if (reused > 0) {
                val hash = java.security.MessageDigest.getInstance("SHA-256")
                val buf = ByteArray(131072)
                for (i in 0..3) File(dir, i.toString()).inputStream().use { input ->
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        hash.update(buf, 0, n)
                    }
                }
                // A mismatched reconstruction triggers the existing full DownloadManager fallback.
                check(ApkBlocks.hex(hash.digest()).equals(inputData.getString("digest"), true))
            }
            Result.success()
        } catch (_: Exception) {
            Result.failure()
        } finally {
            pool.shutdownNow()
        }
    }
}
