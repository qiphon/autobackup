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
        val pool = Executors.newFixedThreadPool(4)
        return try {
            val tasks = (0..3).map { part ->
                pool.submit<Boolean> {
                    val start = size / 4 * part
                    val end = if (part == 3) size else size / 4 * (part + 1)
                    val file = File(dir, part.toString())
                    val offset = start + file.length()
                    if (offset < end) {
                        val conn = request(url, offset, end - 1, size)
                        try {
                            conn.inputStream.use { input ->
                                java.io.FileOutputStream(file, true).use { out ->
                                    val buffer = ByteArray(65536)
                                    var cursor = offset
                                    while (cursor < end) {
                                        check(!isStopped && !Thread.currentThread().isInterrupted)
                                        val n = input.read(buffer)
                                        check(n > 0 && cursor + n <= end)
                                        out.write(buffer, 0, n)
                                        cursor += n
                                    }
                                }
                            }
                        } finally { conn.disconnect() }
                    }
                    file.length() == end - start
                }
            }
            if (tasks.all { it.get() }) Result.success() else Result.failure()
        } catch (_: Exception) {
            Result.failure()
        } finally {
            pool.shutdownNow()
        }
    }
}
