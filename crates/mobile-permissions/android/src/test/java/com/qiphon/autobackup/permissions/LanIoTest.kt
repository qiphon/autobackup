package com.qiphon.autobackup.permissions

import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class LanIoTest {
    @Test fun openingPeerFileDoesNotWaitForExport() {
        val copying = CountDownLatch(1)
        val release = CountDownLatch(1)
        val opened = CountDownLatch(1)
        try {
            assertTrue(LanIo.submit(true) { copying.countDown(); release.await(10, TimeUnit.SECONDS) })
            assertTrue(copying.await(3, TimeUnit.SECONDS))
            assertTrue(LanIo.submit(false) { opened.countDown() })
            assertTrue(opened.await(3, TimeUnit.SECONDS))
        } finally {
            release.countDown()
        }
    }
}
