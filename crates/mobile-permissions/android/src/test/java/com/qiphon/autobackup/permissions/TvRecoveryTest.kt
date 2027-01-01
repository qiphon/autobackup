package com.qiphon.autobackup.permissions

import android.app.Activity
import android.app.Dialog
import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import android.os.Looper
import android.os.PowerManager
import android.app.KeyguardManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.webkit.WebView
import java.time.Duration
import org.junit.Assert.*
import org.junit.After
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowAlertDialog
import org.robolectric.shadows.ShadowNetworkCapabilities

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class TvRecoveryTest {
    private val host = Robolectric.buildActivity(Activity::class.java).setup().get()
    private var restored = 0
    private val power = shadowOf(host.getSystemService(PowerManager::class.java))
    private val keyguard = shadowOf(host.getSystemService(KeyguardManager::class.java))
    private val recovery = TvRecovery(host) { { restored++; true } }

    init {
        val pm = shadowOf(host.packageManager)
        pm.addReceiverIfNotPresent(ComponentName(host, TvBootReceiver::class.java))
        val launch = ComponentName(host.packageName, "TVEntry")
        pm.addActivityIfNotPresent(launch)
        pm.addIntentFilterForActivity(launch, IntentFilter(Intent.ACTION_MAIN).apply {
            addCategory(Intent.CATEGORY_LEANBACK_LAUNCHER)
        })
        TvStartup.update(host, "modeOn")
        TvStartup.update(host, "wakeOn")
        power.setIsInteractive(true)
        keyguard.setKeyguardLocked(false)
        recovery.configure()
        recovery.resume()
    }

    @After fun cleanup() = recovery.close()

    private fun advance(ms: Long = 0) =
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    private fun screen(on: Boolean) {
        power.setIsInteractive(on)
        host.sendBroadcast(Intent(if (on) Intent.ACTION_SCREEN_ON else Intent.ACTION_SCREEN_OFF))
        advance()
    }

    @Test fun lifecycleAttachmentDetectsRealForegroundAndDetachesAtDestroy() {
        recovery.close()
        val controller = Robolectric.buildActivity(androidx.activity.ComponentActivity::class.java).setup()
        val activity = controller.get()
        val observed = TvRecovery(activity) { { restored++; true } }
        observed.attach()
        screen(false)
        controller.pause()
        screen(true)
        controller.resume()
        advance(18000)
        assertEquals(1, restored)
        controller.pause().stop().destroy()
        screen(false)
        screen(true)
        advance(18000)
        assertEquals(1, restored)
        assertNull(shadowOf(host).nextStartedActivity)
    }

    @Test fun normalForegroundChangesAndSleepingInAnotherAppNeverTakeOver() {
        recovery.pause()
        recovery.resume()
        recovery.pause()
        screen(false)
        screen(true)
        advance(20000)
        recovery.resume()
        advance(20000)
        assertEquals(0, restored)
        assertNull(shadowOf(host).nextStartedActivity)
    }

    @Test fun waitForUnlockThenRecoverForegroundOnceEvenWithRepeatedWakeSignals() {
        screen(false)
        recovery.pause()
        keyguard.setKeyguardLocked(true)
        screen(true)
        advance(2500)
        assertNull(shadowOf(host).nextStartedActivity)
        keyguard.setKeyguardLocked(false)
        host.sendBroadcast(Intent(Intent.ACTION_USER_PRESENT))
        advance(1800)
        assertEquals("wake", TvStartup.launchReason(shadowOf(host).nextStartedActivity))
        recovery.resume()
        screen(true)
        advance(18000)
        assertEquals(1, restored)
        assertNull(shadowOf(host).nextStartedActivity)
    }

    @Test fun resumeCanRecoverWhenScreenOnIsDelayedAndOptOutCancelsPendingWake() {
        power.setIsInteractive(false)
        recovery.pause()
        power.setIsInteractive(true)
        recovery.resume()
        advance(18000)
        assertEquals(1, restored)
        screen(false)
        screen(true)
        TvStartup.update(host, "wakeOff")
        recovery.configure()
        advance(18000)
        assertEquals(1, restored)
        assertNull(shadowOf(host).nextStartedActivity)
    }

    @Test fun aBlockedBackgroundStartIsNotRetriedOnManualReturn() {
        screen(false)
        recovery.pause()
        screen(true)
        advance(19000)
        assertNotNull(shadowOf(host).nextStartedActivity)
        recovery.resume()
        advance(19000)
        assertNull(shadowOf(host).nextStartedActivity)
        assertEquals(0, restored)
    }

    @Test fun homeImmediatelyAfterWakeCancelsTheDelayedLaunch() {
        screen(false)
        recovery.pause()
        screen(true)
        recovery.resume()
        recovery.pause()
        advance(20000)
        assertEquals(0, restored)
        assertNull(shadowOf(host).nextStartedActivity)
    }

    private fun network(connected: Boolean) {
        val manager = host.getSystemService(ConnectivityManager::class.java)!!
        val caps = ShadowNetworkCapabilities.newInstance()
        if (connected) shadowOf(caps).addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        shadowOf(manager).setNetworkCapabilities(manager.activeNetwork!!, caps)
    }

    @Test fun cameraWakeRequiresForegroundSleepUnlockAndLocalNetworkAndConsumesOnlyOnce() {
        TvStartup.update(host, "startCamera")
        val events = mutableListOf<String>()
        recovery.openLive = { events.add("live") }
        recovery.openCamera = { events.add("camera") }
        recovery.pause()
        screen(false)
        screen(true)
        recovery.resume()
        advance(2000)
        assertTrue(events.isEmpty())
        val results = mutableListOf<Boolean>()
        recovery.awaitCamera { results.add(it) }
        assertEquals(listOf(false), results)

        network(false)
        screen(false)
        recovery.pause()
        keyguard.setKeyguardLocked(true)
        screen(true)
        recovery.resume()
        advance(1000)
        assertTrue(events.isEmpty())
        keyguard.setKeyguardLocked(false)
        host.sendBroadcast(Intent(Intent.ACTION_USER_PRESENT))
        screen(true)
        advance(1000)
        assertEquals(listOf("camera"), events)
        recovery.awaitLive { results.add(it) }
        recovery.awaitCamera { results.add(it) }
        advance(3000)
        assertEquals(listOf(false, false), results)
        val manager = host.getSystemService(ConnectivityManager::class.java)!!
        val caps = ShadowNetworkCapabilities.newInstance()
        shadowOf(caps).addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
        shadowOf(manager).setNetworkCapabilities(manager.activeNetwork!!, caps)
        advance(750)
        assertEquals(listOf(false, false, true), results)
        recovery.awaitCamera { results.add(it) }
        assertEquals(listOf(false, false, true, false), results)
        assertEquals(0, restored)
        assertNull(shadowOf(host).nextStartedActivity)
    }

    @Test fun cameraCanRevealMainWindowButDoesNotDismissADownloadPrompt() {
        val browser = Dialog(host)
        val menu = BrowserMenu(host, WebView(host), browser, BrowserArgs(), true)
        browser.show()
        menu.confirmDownload("https://example.org/sample.zip", "sample.zip")
        assertFalse(menu.dismissForCamera())
        assertTrue(browser.isShowing)
        ShadowAlertDialog.getLatestAlertDialog().dismiss()
        advance()
        assertTrue(menu.dismissForCamera())
        assertFalse(browser.isShowing)
    }

    @Test fun cameraRequestsExpireAndCannotOverrideNewSettingsOrAppSwitch() {
        TvStartup.update(host, "startCamera")
        val results = mutableListOf<Boolean>()
        recovery.openCamera = {}
        fun request(delay: Long = 800L) {
            screen(false)
            screen(true)
            advance(delay)
            recovery.awaitCamera { results.add(it) }
        }
        network(false)
        request(5000)
        assertEquals(listOf(false), results)
        request()
        recovery.pause()
        recovery.resume()
        advance(750)
        request()
        TvStartup.update(host, "wakeOff")
        recovery.configure()
        advance(750)
        TvStartup.update(host, "startCamera")
        recovery.configure()
        recovery.awaitPage { results.add(it) }
        request()
        TvStartup.update(host, "startYangshipin")
        network(true)
        advance(750)
        assertEquals(List(5) { false }, results)
        assertEquals(0, restored)
    }

    @Test fun waitForFirstResumeUnlockAndNetworkOnColdHomeLaunch() {
        recovery.close()
        val cold = TvRecovery(host) { null }
        host.intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        TvStartup.update(host, "delay3")
        keyguard.setKeyguardLocked(true)
        network(false)
        val results = mutableListOf<Boolean>()
        cold.awaitPage { results.add(it) }
        advance(3200)
        assertTrue(results.isEmpty())
        cold.resume()
        advance(750)
        assertTrue(results.isEmpty())
        keyguard.setKeyguardLocked(false)
        advance(750)
        assertTrue(results.isEmpty())
        network(true)
        advance(750)
        assertEquals(listOf(true), results)
        cold.close()
    }

    @Test fun startupIsBoundedAndOnlyHomeAppliesAnExtraDelay() {
        host.intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        TvStartup.update(host, "delay5")
        network(true)
        val results = mutableListOf<Boolean>()
        recovery.awaitPage { results.add(it) }
        advance(4999)
        assertTrue(results.isEmpty())
        advance(1)
        assertEquals(listOf(true), results)
        host.intent = Intent(Intent.ACTION_MAIN)
        network(false)
        recovery.awaitPage { results.add(it) }
        advance(12000)
        assertEquals(listOf(true, true), results)
        recovery.awaitPage { results.add(it) }
        advance()
        recovery.pause()
        recovery.resume()
        network(true)
        advance(20000)
        assertEquals(listOf(true, true, false), results)
    }

    @Test fun closeOrInterruptionCancelsPendingRecovery() {
        screen(false)
        screen(true)
        recovery.close()
        advance(20000)
        assertEquals(0, restored)
        assertNull(shadowOf(host).nextStartedActivity)
    }
}
