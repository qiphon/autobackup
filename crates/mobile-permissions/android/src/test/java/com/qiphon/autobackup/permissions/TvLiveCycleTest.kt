package com.qiphon.autobackup.permissions

import android.app.Application
import android.provider.Settings
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class TvLiveCycleTest {
    private val context: Application = RuntimeEnvironment.getApplication()
    private var boot = 17
    private var elapsed = 100_000L
    private var uptime = 50_000L
    private fun cycle() = TvLiveCycle(context) { TvLiveCycle.Sample(boot, elapsed, uptime) }

    @Test fun firstGrantIsQuietAndLateCallbacksCannotReenableAfterOptOut() {
        cycle().sleep()
        cycle().noteBoot()
        cycle().consume()
        boot++
        assertNull(cycle().due())
        cycle().arm()
        cycle().noteBoot()
        assertNull(cycle().due())
        cycle().sleep()
        cycle().clear()
        cycle().consume()
        cycle().sleep()
        boot++
        cycle().noteBoot()
        assertNull(cycle().due())
        cycle().arm()
        assertNull(cycle().due())
    }

    @Test fun shortSleepSurvivesReconstructionAndLateBootDoesNotClobberIt() {
        cycle().arm()
        cycle().sleep()
        elapsed += 10
        cycle().sleep()
        cycle().arm()
        cycle().noteBoot()
        assertEquals("wake", cycle().due())
        assertEquals("wake", cycle().due())
        cycle().consume()
        cycle().noteBoot()
        assertNull(cycle().due())
        cycle().sleep()
        assertEquals("wake", cycle().due())
    }

    @Test fun bootBeforeBroadcastSupersedesOldSleepAndIsNotReplayed() {
        cycle().arm()
        cycle().sleep()
        boot++
        assertEquals("boot", cycle().due())
        cycle().consume()
        cycle().noteBoot()
        assertNull(cycle().due())
        boot++
        cycle().noteBoot()
        cycle().noteBoot()
        assertEquals("boot", cycle().due())
        cycle().consume()
        assertNull(cycle().due())
    }

    @Test fun bootConfirmationIsScopedToTheCurrentBootEvenAfterServiceRecreation() {
        cycle().arm()
        assertFalse(cycle().awaitingBootBroadcast())
        repeat(2) {
            boot++
            assertTrue(cycle().awaitingBootBroadcast())
            cycle().noteBoot()
            assertFalse(cycle().awaitingBootBroadcast())
            assertEquals("boot", cycle().due())
            cycle().consume()
            assertNull(cycle().due())
        }
    }

    @Test fun deepSleepFallbackIgnoresAwakeTimeAndIsConsumedOnce() {
        cycle().arm()
        elapsed += 90_000
        uptime += 90_000
        assertNull(cycle().due())
        elapsed += 30_000
        assertNull(cycle().due())
        elapsed++
        assertEquals("wake", cycle().due())
        cycle().consume()
        assertNull(cycle().due())
    }

    @Test fun missingCounterDoesNotInventABootAndClockResetCanBeLatched() {
        cycle().arm()
        boot = -1
        cycle().noteBoot()
        assertNull(cycle().due())
        elapsed = 12_000
        uptime = 11_000
        cycle().noteBoot()
        elapsed = 112_000
        uptime = 111_000
        assertEquals("boot", cycle().due())
        cycle().consume()
        cycle().noteBoot()
        assertNull(cycle().due())
    }

    @Test fun protectedBootBroadcastCanConfirmRebootOnTvsWithNoCounter() {
        boot = -1
        cycle().arm()
        elapsed += 30_000
        uptime += 30_000
        cycle().noteBoot(allowMissingCounter = true)
        assertEquals("boot", cycle().due())
        cycle().consume()
        cycle().sleep()
        cycle().noteBoot(allowMissingCounter = true)
        assertEquals("wake", cycle().due())
    }

    @Test fun readsAndroidBootCounterAfterReconstruction() {
        Settings.Global.putInt(context.contentResolver, Settings.Global.BOOT_COUNT, 30)
        TvLiveCycle(context).arm()
        Settings.Global.putInt(context.contentResolver, Settings.Global.BOOT_COUNT, 31)
        assertEquals("boot", TvLiveCycle(context).due())
        TvLiveCycle(context).consume()
        assertNull(TvLiveCycle(context).due())
    }
}
