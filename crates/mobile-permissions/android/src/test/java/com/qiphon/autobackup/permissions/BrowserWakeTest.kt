package com.qiphon.autobackup.permissions

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class BrowserWakeTest {
    @Test fun wakeTargetsOnlyTheExactHttpsLivePage() {
        assertTrue(isLivePage("https://www.yangshipin.cn/tv/home?pid=12345"))
        assertTrue(isLivePage("https://yangshipin.cn:443/tv/home/"))
        for (url in listOf(null, "http://www.yangshipin.cn/tv/home",
            "https://www.yangshipin.cn.example.org/tv/home", "https://www.yangshipin.cn@evil.org/tv/home",
            "https://yangshipin.cn:444/tv/home", "https://www.yangshipin.cn/tv/home/other",
            "https://www.yangshipin.cn/tv%2Fhome", "https://www.yangshipin.cn/video")) {
            assertFalse(url, isLivePage(url))
        }
    }
}
