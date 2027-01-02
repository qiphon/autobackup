package com.qiphon.autobackup.permissions

import androidx.activity.ComponentActivity
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

class Camera360LoginTest {
    @Test fun onlyOfficialHttpsLoginHostsAreAllowed() {
        assertTrue(camera360LoginAllowed("https://my.jia.360.cn/"))
        assertTrue(camera360LoginAllowed("https://login.360.cn:443/verify"))
        for (url in listOf(
            "http://my.jia.360.cn/", "https://my.jia.360.cn:444/",
            "https://my.jia.360.cn.example.org/", "https://example.org@my.jia.360.cn/",
            "https://my.jia.360.cn@example.org/", "https://example.org\\@my.jia.360.cn/",
            "https://third-party.360.cn/", "file:///web/myList", "intent://login.360.cn/",
            "javascript:alert(1)", "data:text/html,360", "https:///my.jia.360.cn/"
        )) assertFalse(url, camera360LoginAllowed(url))
    }

    @Test fun neverReadCookiesBeforeReachingTheDeviceList() {
        for (url in listOf(
            null, "https://my.jia.360.cn/", "https://my.jia.360.cn/verify?next=/web/myList",
            "https://my.jia.360.cn/web/myList/verify", "https://login.360.cn/web/myList",
            "https://example.org/web/myList", "https://my.jia.360.cn/#/web/myList"
        )) assertNull(camera360Session(url) { error("premature access") })
    }

    @Test fun onlyReturnsSessionFieldsForTheFixedEndpoint() {
        val cookie = camera360Session("https://my.jia.360.cn/web/myList?foo=1#bar") { target ->
            assertEquals("https://my.jia.360.cn/web/myList", target)
            "tracking=ignored; Q=example==; Q=less-specific; T=test; jia_web_sid=x; sid=y"
        }
        assertEquals("Q=example==; T=test; jia_web_sid=x; sid=y", cookie)
    }

    @Test fun incompleteSessionsAndInvalidHeaderDataAreRejected() {
        for (cookie in listOf(null, "", "Q=; T=; sid=example", "uid=test", "Q=x\r\nOther: y", "Q=bad value")) {
            assertNull(camera360Session("https://my.jia.360.cn/web/myList") { cookie })
        }
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class Camera360LifecycleTest {
    @Test fun cancellationAndActivityDestructionCompleteOnlyOnce() {
        val host = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        val errors = mutableListOf<String>()
        val login = Camera360Login(host, { error("a cancelled login cannot return a session") }, { errors.add(it) })
        host.finish()
        login.show("Desktop")
        login.onDestroy(host)
        assertEquals(listOf("cancelled"), errors)
    }
}
