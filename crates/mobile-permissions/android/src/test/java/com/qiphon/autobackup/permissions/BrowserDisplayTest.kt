package com.qiphon.autobackup.permissions

import org.junit.Assert.*
import org.junit.Test

class BrowserDisplayTest {
    private fun request(agent: String?, desktop: Boolean = false) = BrowserArgs().apply {
        userAgent = agent
        desktopUserAgent = "Windows desktop"
        desktopMode = desktop
        desktopViewport = "desktop layout"
    }

    @Test fun tvOverridesMissingOrCustomAgentBeforeInitialLoadAndResume() {
        for (agent in listOf(null, "Android mobile", "Reader/1")) {
            val args = request(agent)
            args.applyDisplayMode(true)
            assertEquals("Windows desktop", args.userAgent)
            assertEquals("desktop layout", args.desktopViewport)
        }
    }

    @Test fun regularBrowserKeepsCustomAgentsAndUsesDesktopLayoutOnlyWhenRequested() {
        for (agent in listOf(null, "Android mobile", "Reader/1")) {
            val args = request(agent)
            args.applyDisplayMode(false)
            assertEquals(agent, args.userAgent)
            assertNull(args.desktopViewport)
        }
        val desktop = request("Windows desktop", true)
        desktop.applyDisplayMode(false)
        assertEquals("Windows desktop", desktop.userAgent)
        assertEquals("desktop layout", desktop.desktopViewport)
    }
}
