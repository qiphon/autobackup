package com.qiphon.autobackup.permissions

import android.Manifest.permission
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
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

internal fun walkDocuments(c: Context, tree: Uri, visit: (Uri, String) -> Unit) {
    val root = DocumentsContract.getTreeDocumentId(tree)
    val remaining = ArrayDeque<String>().apply { add(root) }
    val seen = mutableSetOf(root)
    val columns = arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID,
        DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_MIME_TYPE)
    while (remaining.isNotEmpty()) {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, remaining.removeFirst())
        checkNotNull(c.contentResolver.query(children, columns, null, null, null)).use { cursor ->
            while (cursor.moveToNext()) {
                val id = cursor.getString(0)
                if (!seen.add(id)) continue
                if (cursor.getString(2) == DocumentsContract.Document.MIME_TYPE_DIR) {
                    remaining.add(id)
                } else {
                    visit(DocumentsContract.buildDocumentUriUsingTree(tree, id),
                        (cursor.getString(1) ?: "file"))
                }
            }
        }
    }
}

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

        private fun hourly(c: Context) {
            val work = PeriodicWorkRequest.Builder(AlbumWorker::class.java, 1, TimeUnit.HOURS)
                .setConstraints(network).setInitialDelay(1, TimeUnit.HOURS).build()
            WorkManager.getInstance(c).enqueueUniquePeriodicWork(PERIODIC,
                ExistingPeriodicWorkPolicy.CANCEL_AND_REENQUEUE, work)
            prefs(c).edit().putBoolean("hourly", true).apply()
        }

        private fun release(c: Context, tree: String?) {
            if (tree != null) runCatching {
                c.contentResolver.releasePersistableUriPermission(Uri.parse(tree), Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
        }

        fun disable(c: Context) {
            release(c, prefs(c).getString("tree", null))
            prefs(c).edit().clear().commit()
            val manager = WorkManager.getInstance(c)
            manager.cancelUniqueWork(PERIODIC)
            manager.cancelUniqueWork(NOW)
        }

        fun configure(c: Context, args: AlbumOptions, picked: Uri? = null): JSObject {
            val p = prefs(c)
            val previous = p.getString("tree", null)
            val tree = when (args.mode) {
                "pickFolder" -> requireNotNull(picked).toString()
                "removeFolder", "off" -> null
                else -> previous
            }
            val mode = when (args.mode) {
                "pickFolder", "removeFolder" -> p.getString("mode", "off") ?: "off"
                "mediaOff" -> "off"
                else -> args.mode
            }
            if (mode == "off" && tree == null) disable(c)
            else if (mode != null) {
                require(mode in listOf("images", "videos", "both", "off"))
                if (mode != "off" && args.mode == mode) check(allowed(c, mode))
                check(JSONObject(checkNotNull(BaiduAuthStore(c).read())).has("app"))
                if (picked != null) {
                    c.contentResolver.takePersistableUriPermission(picked, Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                p.edit().putString("tree", tree).putString("mode", mode).putString("folder", args.folder)
                    .putString("generation", UUID.randomUUID().toString())
                    .putString("message", "已开启，等待联网后扫描。").commit()
                if (previous != tree) release(c, previous)
                hourly(c)
                WorkManager.getInstance(c).enqueueUniqueWork(NOW, ExistingWorkPolicy.REPLACE,
                    OneTimeWorkRequest.Builder(AlbumWorker::class.java).setConstraints(network).build())
            }
            if (mode == null && p.contains("generation") && !p.getBoolean("hourly", false)) hourly(c)
            return JSObject().apply {
                put("lastCheck", p.getLong("lastCheck", 0L))
                put("lastUpload", p.getLong("lastUpload", 0L))
                p.getString("tree", null)?.let {
                    put("treeName", DocumentsContract.getTreeDocumentId(Uri.parse(it))
                        .substringAfterLast('/').substringAfterLast(':').ifBlank { "已授权文件夹" })
                }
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
            val tree = p.getString("tree", null)?.let { Uri.parse(it) }
            val media = mode != "off" && allowed(c, mode)
            if (!media && tree == null) {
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
            val collections = if (!media) emptyList() else when (mode) {
                "images" -> listOf(images)
                "videos" -> listOf(videos)
                else -> listOf(images, videos)
            }
            val columns = arrayOf(MediaStore.MediaColumns._ID, MediaStore.MediaColumns.DISPLAY_NAME)
            val resolver = c.contentResolver
            var saved = 0
            var skipped = 0
            var failed = 0
            fun upload(uri: Uri, name: String) {
                check(valid())
                val key = call("name") { put("name", name) }.getString("name")
                if (known.contains(key)) { skipped++; return }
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
                    if (valid()) p.edit().putLong("lastUpload", System.currentTimeMillis()).apply()
                } catch (_: Exception) {
                    failed++
                } finally {
                    file.delete()
                }
            }
            val pending = mutableListOf<Pair<Uri, String>>()
            fun collect(uri: Uri, name: String) {
                check(valid())
                pending.add(uri to name)
            }
            report("正在检查本地文件…")
            for (collection in collections) {
                checkNotNull(resolver.query(collection, columns, null, null, null)).use { cursor ->
                    while (cursor.moveToNext()) {
                        if (!valid()) return Result.success()
                        collect(ContentUris.withAppendedId(collection, cursor.getLong(0)), cursor.getString(1) ?: continue)
                    }
                }
            }
            if (tree != null) {
                try {
                    walkDocuments(c, tree, ::collect)
                } catch (_: SecurityException) {
                    report("文件夹权限已失效，请重新选择文件夹。")
                    return Result.success()
                }
            }
            if (!valid()) return Result.success()
            if (media || mode == "off") p.edit().putLong("lastCheck", System.currentTimeMillis()).apply()
            for ((uri, name) in pending) upload(uri, name)
            val warning = if (!media && mode != "off") " · 缺少相册权限" else ""
            report("上次自动备份 · 上传 $saved · 跳过 $skipped · 失败 $failed$warning")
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
