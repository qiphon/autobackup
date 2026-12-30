package com.qiphon.autobackup.permissions

import android.content.ContentResolver
import android.content.ContentUris
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract as Docs
import android.provider.MediaStore
import app.tauri.annotation.InvokeArg
import app.tauri.plugin.JSObject
import org.json.JSONArray

@InvokeArg
class LibraryArgs {
    var root = ""
    var key = ""
    var offset = 0
    var limit = 60
}

// Keys are private to the plugin and the paired library server. The other
// device can only look up opaque IDs from a page it has already received.
internal class SharedLibrary(private val resolver: ContentResolver) {
    fun folder(tree: Uri): JSObject {
        val root = Docs.buildDocumentUriUsingTree(tree, Docs.getTreeDocumentId(tree))
        val name = resolver.query(root, arrayOf(Docs.Document.COLUMN_DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }
        return JSObject().apply {
            put("key", tree.toString())
            put("name", name ?: "共享文件夹")
        }
    }

    fun list(args: LibraryArgs): JSObject {
        require(args.offset >= 0 && args.limit in 1..60)
        val album = args.root == "album"
        val uri: Uri
        val columns: Array<String>
        val filter: String?
        val order: String?
        if (album) {
            require(args.key.isEmpty())
            uri = MediaStore.Files.getContentUri("external")
            columns = arrayOf("_id", "_display_name", "_size", "mime_type")
            filter = buildString {
                append("media_type IN (1,3) AND _size > 0")
                if (Build.VERSION.SDK_INT >= 29) append(" AND is_pending=0")
                if (Build.VERSION.SDK_INT >= 30) append(" AND is_trashed=0")
            }
            order = "date_added DESC, _id DESC"
        } else {
            val tree = Uri.parse(args.root)
            val parent = args.key.ifEmpty { Docs.getTreeDocumentId(tree) }
            uri = Docs.buildChildDocumentsUriUsingTree(tree, parent)
            columns = arrayOf(Docs.Document.COLUMN_DOCUMENT_ID, Docs.Document.COLUMN_DISPLAY_NAME,
                Docs.Document.COLUMN_SIZE, Docs.Document.COLUMN_MIME_TYPE)
            filter = null
            order = null
        }
        val items = JSONArray()
        val result = JSObject()
        checkNotNull(resolver.query(uri, columns, filter, null, order)).use { cursor ->
            cursor.moveToPosition(args.offset - 1)
            while (items.length() < args.limit && cursor.moveToNext()) {
                val mime = cursor.getString(3) ?: ""
                val folder = !album && mime == Docs.Document.MIME_TYPE_DIR
                val video = mime.startsWith("video/")
                if (album && !video && !mime.startsWith("image/")) continue
                val key = if (album) (if (video) "v" else "i") + cursor.getLong(0) else cursor.getString(0)
                val name = cursor.getString(1) ?: "file"
                val size = if (folder) 0L else if (!cursor.isNull(2)) cursor.getLong(2) else {
                    runCatching { resolver.openFileDescriptor(source(args.root, key), "r")?.use { it.statSize } }.getOrNull() ?: -1L
                }
                if (size < 0) continue
                items.put(JSObject().apply {
                    put("key", key)
                    put("name", name)
                    put("bytes", size)
                    put("folder", folder)
                    put("video", video)
                    put("thumbnail", Build.VERSION.SDK_INT >= 29 && (video || mime.startsWith("image/")))
                })
            }
            if (cursor.position + 1 < cursor.count) result.put("next", cursor.position + 1)
        }
        result.put("items", items)
        return result
    }

    fun thumbnail(args: LibraryArgs): JSObject {
        check(Build.VERSION.SDK_INT >= 29)
        val uri = source(args.root, args.key)
        val bitmap = resolver.loadThumbnail(uri, android.util.Size(1024, 1024), null)
        try {
            val output = java.io.ByteArrayOutputStream()
            check(bitmap.compress(android.graphics.Bitmap.CompressFormat.JPEG, 82, output))
            check(output.size() <= 1024 * 1024)
            return JSObject().apply {
                put("jpeg", android.util.Base64.encodeToString(output.toByteArray(), android.util.Base64.NO_WRAP))
            }
        } finally { bitmap.recycle() }
    }

    fun source(root: String, key: String): Uri {
        if (root != "album") return Docs.buildDocumentUriUsingTree(Uri.parse(root), key)
        val media = when (key.first()) {
            'v' -> MediaStore.Video.Media.EXTERNAL_CONTENT_URI
            'i' -> MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            else -> error("Invalid media type")
        }
        return ContentUris.withAppendedId(media, key.drop(1).toLong())
    }
}
