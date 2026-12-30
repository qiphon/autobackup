package com.qiphon.autobackup.permissions

import android.app.Activity
import android.app.Dialog
import android.webkit.WebView
import android.widget.Button
import android.widget.Toast
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowToast

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class BrowserProgressTest {
    private fun progress() = ProgressArgs().apply {
        badge = "下载中"
        summary = "file.zip"
        notice = ""
    }

    @Test fun directLinkStillNotifiesAfterBrowserIsDismissed() {
        val host = Robolectric.buildActivity(Activity::class.java).setup().get()
        showBrowserProgress(host, null, progress().apply { started = true })
        showBrowserProgress(host, null, progress())
        assertEquals(1, ShadowToast.shownToastCount())
        assertEquals("下载中", ShadowToast.getTextOfLatestToast())
        assertEquals(Toast.LENGTH_SHORT, ShadowToast.getLatestToast().duration)
    }

    @Test fun progressAndRejectionDoNotRepeatStartAndFinalNoticesRemainVisible() {
        val host = Robolectric.buildActivity(Activity::class.java).setup().get()
        val button = Button(host)
        val menu = BrowserMenu(host, WebView(host), Dialog(host), BrowserArgs(), false)
        menu.attach(button)
        showBrowserProgress(host, menu, progress().apply { started = true })
        showBrowserProgress(host, menu, progress())
        showBrowserProgress(host, menu, progress().apply { badge = "50%" })
        assertEquals("50%", button.text.toString())
        assertEquals(1, ShadowToast.shownToastCount())
        assertEquals("下载中", ShadowToast.getTextOfLatestToast())
        for (message in listOf("下载失败 · 同时最多下载两个文件", "已保存 · file.zip")) {
            showBrowserProgress(host, menu, progress().apply { notice = message })
            assertEquals(message, ShadowToast.getTextOfLatestToast())
        }
        assertEquals(3, ShadowToast.shownToastCount())
    }
}
