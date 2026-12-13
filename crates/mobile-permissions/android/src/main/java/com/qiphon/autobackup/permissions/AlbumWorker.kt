package com.qiphon.autobackup.permissions

import android.Manifest.permission
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.provider.MediaStore
import androidx.work.*
import app.tauri.annotation.InvokeArg
import app.tauri.plugin.JSObject
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

@InvokeArg
class AlbumOptions {
    lateinit var folder: String
    var mode: String? = null
}

class AlbumWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    companion object {
        private const val PERIODIC = "album-periodic"
        private const val NOW = "album-now"
        private val running = AtomicBoolean(false)
        private fun prefs(c: Context) = c.getSharedPreferences("album-sync", Context.MODE_PRIVATE)
        private val network = Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()

        private fun allowed(c: Context, mode: String): Boolean {
            val permissions = if (Build.VERSION.SDK_INT < 33) listOf(permission.READ_EXTERNAL_STORAGE)
            else when (mode) {
                "images" -> listOf(permission.READ_MEDIA_IMAGES)
                "videos" -> listOf(permission.READ_MEDIA_VIDEO)
                else -> listOf(permission.READ_MEDIA_IMAGES, permission.READ_MEDIA_VIDEO)
            }
            return permissions.all { c.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }
        }

        fun kick(c: Context) {
            if (prefs(c).getString("mode", "off") == "off") return
            WorkManager.getInstance(c).enqueueUniqueWork(NOW, ExistingWorkPolicy.KEEP,
                OneTimeWorkRequest.Builder(AlbumWorker::class.java).setConstraints(network).build())
        }

        fun disable(c: Context) {
            prefs(c).edit().clear().commit()
            val manager = WorkManager.getInstance(c)
            manager.cancelUniqueWork(PERIODIC)
            manager.cancelUniqueWork(NOW)
        }

        fun configure(c: Context, args: AlbumOptions): JSObject {
            val p = prefs(c)
            val mode = args.mode
            if (mode == "off") disable(c)
            else if (mode != null) {
                require(mode in listOf("images", "videos", "both"))
                check(allowed(c, mode)) { "请先在备份权限中允许访问所选类别的全部媒体。" }
                check(JSONObject(checkNotNull(BaiduAuthStore(c).read())).has("app"))
                val work = PeriodicWorkRequest.Builder(AlbumWorker::class.java, 15, TimeUnit.MINUTES)
                    .setConstraints(network).setInitialDelay(15, TimeUnit.MINUTES).build()
                p.edit().putString("mode", mode).putString("folder", args.folder)
                    .putString("generation", UUID.randomUUID().toString())
                    .putString("message", "已开启，等待联网后扫描。").commit()
                WorkManager.getInstance(c).enqueueUniquePeriodicWork(PERIODIC,
                    ExistingPeriodicWorkPolicy.CANCEL_AND_REENQUEUE, work)
                WorkManager.getInstance(c).enqueueUniqueWork(NOW, ExistingWorkPolicy.REPLACE,
                    OneTimeWorkRequest.Builder(AlbumWorker::class.java).setConstraints(network).build())
            }
            return JSObject().apply {
                put("mode", p.getString("mode", "off"))
                put("message", p.getString("message", ""))
            }
        }
    }

    private external fun transfer(request: String): String
    private val p = prefs(applicationContext)
    private val generation = p.getString("generation", null)
    private val folder = p.getString("folder", null)
    private fun valid() = !isStopped && generation != null && generation == p.getString("generation", null)
    private fun report(text: String) {
        if (valid()) p.edit().putString("message", text).apply()
    }

    private fun call(op: String, setup: JSONObject.() -> Unit): JSONObject {
        check(valid())
        val request = JSONObject().put("op", op).put("folder", folder).apply(setup)
        return JSONObject(transfer(request.toString()))
    }

    override fun doWork(): Result {
        if (!valid() || !running.compareAndSet(false, true)) return Result.retry()
        try {
            val c = applicationContext
            val mode = p.getString("mode", "off") ?: return Result.success()
            if (mode !in listOf("images", "videos", "both")) return Result.success()
            if (!allowed(c, mode)) {
                report("缺少相册权限，请在下方管理访问。")
                return Result.success()
            }
            System.loadLibrary("autobackup_lib")
            report("正在核对网盘文件名…")
            val store = BaiduAuthStore(c)
            val original = store.read() ?: return Result.success()
            if (JSONObject(original).isNull("tokens")) {
                report("请重新授权百度网盘。")
                return Result.success()
            }
            val refreshed = call("refresh") { put("record", original) }
            val record = refreshed.optString("record", original)
            if (record != original) synchronized(BaiduAuthStore::class.java) {
                check(valid() && store.read() == original)
                store.write(record)
            }
            val token = JSONObject(record).getJSONObject("tokens").getString("access_token")
            val known = HashSet<String>()
            var offset = 0
            do {
                val page = call("list") { put("token", token); put("offset", offset) }
                val names = page.getJSONArray("names")
                for (i in 0 until names.length()) known.add(names.getString(i))
                offset += 100
            } while (page.getBoolean("more"))
            val images = MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            val videos = MediaStore.Video.Media.EXTERNAL_CONTENT_URI
            val collections = when (mode) {
                "images" -> listOf(images)
                "videos" -> listOf(videos)
                else -> listOf(images, videos)
            }
            val columns = arrayOf(MediaStore.MediaColumns._ID, MediaStore.MediaColumns.DISPLAY_NAME)
            val resolver = c.contentResolver
            var saved = 0
            var skipped = 0
            var failed = 0
            for (collection in collections) {
                checkNotNull(resolver.query(collection, columns, null, null, null)).use { cursor ->
                    while (cursor.moveToNext()) {
                        if (!valid()) return Result.success()
                        val name = cursor.getString(1) ?: continue
                        val key = call("name") { put("name", name) }.getString("name")
                        if (known.contains(key)) { skipped++; continue }
                        val uri = ContentUris.withAppendedId(collection, cursor.getLong(0))
                        report("后台上传 · 已完成 $saved · $name")
                        val file = File.createTempFile("album-", ".tmp", c.cacheDir)
                        try {
                            checkNotNull(resolver.openInputStream(uri)).use { input ->
                                file.outputStream().use { output -> input.copyTo(output) }
                            }
                            check(file.length() > 0)
                            call("upload") {
                                put("token", token); put("path", file.absolutePath); put("name", name)
                            }
                            known.add(key)
                            saved++
                        } catch (_: Exception) {
                            failed++
                        } finally {
                            file.delete()
                        }
                    }
                }
            }
            report("上次自动备份 · 上传 $saved · 跳过 $skipped · 失败 $failed")
            return if (failed > 0 && runAttemptCount < 2) Result.retry() else Result.success()
        } catch (_: Exception) {
            report("后台备份中断，请检查网络、存储和授权。系统将重试。")
            return Result.retry()
        } catch (_: LinkageError) {
            report("无法加载备份组件，请重新打开应用。")
            return Result.failure()
        } finally {
            running.set(false)
        }
    }
}
