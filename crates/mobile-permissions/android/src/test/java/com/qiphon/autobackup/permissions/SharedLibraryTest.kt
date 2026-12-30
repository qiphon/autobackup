package com.qiphon.autobackup.permissions

import android.content.ContentProvider
import android.content.ContentValues
import android.database.MatrixCursor
import android.net.Uri
import android.provider.DocumentsContract
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowContentResolver

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class SharedLibraryTest {
    private class Data : ContentProvider() {
        var accessed = ""
        override fun onCreate() = true
        override fun getType(uri: Uri): String? = null
        override fun insert(uri: Uri, values: ContentValues?): Uri? = error("read only")
        override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?): Int = error("read only")
        override fun delete(uri: Uri, selection: String?, args: Array<out String>?): Int = error("read only")

        override fun query(uri: Uri, projection: Array<out String>?, selection: String?,
                           selectionArgs: Array<out String>?, sortOrder: String?): MatrixCursor {
            accessed = uri.toString()
            val cursor = MatrixCursor(checkNotNull(projection))
            if (uri.authority == "media") {
                assertTrue(selection!!.contains("is_trashed=0"))
                assertTrue(selection.contains("is_pending=0"))
                cursor.addRow(arrayOf<Any?>(18, "video.mp4", 40_000_000L, "video/mp4"))
                cursor.addRow(arrayOf<Any?>(20, "photo.heic", 1234L, "image/heic"))
            } else {
                cursor.addRow(arrayOf<Any?>("a/sub", "子目录", null, DocumentsContract.Document.MIME_TYPE_DIR))
                cursor.addRow(arrayOf<Any?>("a/test", "test.txt", 0L, "text/plain"))
            }
            return cursor
        }
    }

    @Test fun albumIncludesVideosAndPhotosAndPagesByCursorPosition() {
        val resolver = RuntimeEnvironment.getApplication().contentResolver
        ShadowContentResolver.registerProviderInternal("media", Data())
        val library = SharedLibrary(resolver)
        val args = LibraryArgs().apply { root = "album"; limit = 1 }
        val page = library.list(args)
        val video = page.getJSONArray("items").getJSONObject(0)
        assertTrue(video.getBoolean("video"))
        assertEquals("content://media/external/video/media/18", library.source("album",video.getString("key")).toString())
        args.offset = page.getInt("next")
        val next = library.list(args)
        assertFalse(next.has("next"))
        assertEquals("photo.heic", next.getJSONArray("items").getJSONObject(0).getString("name"))
    }

    @Test fun treeUsesTheSelectedRootEvenInSubdirectories() {
        val resolver = RuntimeEnvironment.getApplication().contentResolver
        val data = Data()
        ShadowContentResolver.registerProviderInternal("docs",data)
        val args = LibraryArgs().apply { root = "content://docs/tree/a" }
        val library = SharedLibrary(resolver)
        val items = library.list(args).getJSONArray("items")
        assertTrue(items.getJSONObject(0).getBoolean("folder"))
        assertEquals(0L, items.getJSONObject(1).getLong("bytes"))
        args.key = items.getJSONObject(0).getString("key")
        library.list(args)
        assertEquals("content://docs/tree/a/document/a%2Fsub/children", data.accessed)
    }
}
