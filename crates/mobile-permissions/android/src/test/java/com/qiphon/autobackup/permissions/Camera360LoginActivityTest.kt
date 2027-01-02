package com.qiphon.autobackup.permissions

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.os.Looper
import android.os.ResultReceiver
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.WebView
import android.widget.Button
import androidx.core.view.descendants
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowApplication
import org.robolectric.shadows.ShadowDialog

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class Camera360LoginActivityTest {
    private val app = RuntimeEnvironment.getApplication()
    private val delivered = mutableListOf<String?>()
    private val receiver = object : ResultReceiver(null) {
        override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
            assertEquals(Activity.RESULT_OK, resultCode)
            delivered.add(resultData?.getString(CAMERA360_COOKIE))
        }
    }
    private val request = Intent(app, Camera360LoginActivity::class.java)
        .putExtra(CAMERA360_AGENT, "Desktop")
        .putExtra(CAMERA360_RECEIVER, receiver)

    @Test fun rejectsAnUnrelatedCallerBeforeOpeningTheProvider() {
        ShadowApplication.setProcessName(app.packageName + ":camera360")
        val controller = Robolectric.buildActivity(Camera360LoginActivity::class.java, request)
        val activity = controller.get()
        shadowOf(activity).setCallingPackage("other.app")
        controller.create()
        assertTrue(activity.isFinishing)
        assertEquals(Activity.RESULT_CANCELED, shadowOf(activity).resultCode)
        assertTrue(delivered.isEmpty())
    }

    @Test fun neverTouchesBrowserDataOnTheMainProcess() {
        val main = CookieManager.getInstance()
        main.setCookie("https://my.jia.360.cn/", "unrelated=browser")
        val controller = Robolectric.buildActivity(Camera360LoginActivity::class.java, request)
        val activity = controller.get()
        shadowOf(activity).setCallingPackage(app.packageName)
        controller.create()
        assertTrue(activity.isFinishing)
        assertEquals("unsupported", shadowOf(activity).resultIntent.getStringExtra(CAMERA360_ERROR))
        assertEquals("unrelated=browser", main.getCookie("https://my.jia.360.cn/"))
        assertTrue(delivered.isEmpty())
    }

    @Test fun clearsOldSessionAndRequiresDevicePageAndConfirmation() {
        ShadowApplication.setProcessName(app.packageName + ":camera360")
        val controller = Robolectric.buildActivity(Camera360LoginActivity::class.java, request)
        val activity = controller.get()
        shadowOf(activity).setCallingPackage(app.packageName)
        val jar = CookieManager.getInstance()
        jar.setCookie("https://my.jia.360.cn/", "Q=stale")
        controller.setup()
        shadowOf(Looper.getMainLooper()).idle()
        assertFalse(activity.isFinishing)
        assertNull(jar.getCookie("https://my.jia.360.cn/"))
        val root = ShadowDialog.getLatestDialog().window!!.decorView as ViewGroup
        val web = root.descendants.filterIsInstance<WebView>().single()
        val confirm = root.descendants.filterIsInstance<Button>().first { it.text == "完成登录" }
        assertEquals("https://my.jia.360.cn/", shadowOf(web).lastLoadedUrl)
        assertEquals("Desktop", web.settings.userAgentString)
        jar.setCookie("https://my.jia.360.cn/", "Q=confirmed")
        confirm.performClick()
        assertTrue(delivered.isEmpty())
        val list = "https://my.jia.360.cn/web/myList"
        web.loadUrl(list)
        web.webViewClient.onPageFinished(web, list)
        assertTrue(delivered.isEmpty())
        confirm.performClick()
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(listOf("Q=confirmed"), delivered)
        assertTrue(activity.isFinishing)
        assertNull(shadowOf(activity).resultIntent)
        assertNull(jar.getCookie("https://my.jia.360.cn/"))
        controller.pause().stop().destroy()
        assertEquals(1, delivered.size)
    }
}
