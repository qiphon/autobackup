package com.qiphon.autobackup.permissions

import android.app.Activity
import android.app.KeyguardManager
import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import java.time.Duration
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class TvLiveServiceTest {
    private val host = Robolectric.buildActivity(Activity::class.java).setup().get()
    private val pm = shadowOf(host.packageManager)
    private val component = ComponentName(host, TvLiveService::class.java)
    private val power = shadowOf(host.getSystemService(PowerManager::class.java))
    private val lock = shadowOf(host.getSystemService(KeyguardManager::class.java))
    private var service: TvLiveService? = null
    private var activity: TvRecovery? = null
    private fun update(action: String) = TvStartup.update(host, action)
    private fun advance(ms: Long = 0) = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))
    private fun next(): Intent? = shadowOf(host).nextStartedActivity
    private fun bind() {
        service = Robolectric.buildService(TvLiveService::class.java).create().get().also { it.onServiceConnected() }
    }
    private fun detach() { service?.onDestroy(); service = null }
    private fun screen(on: Boolean) {
        power.setIsInteractive(on)
        host.sendBroadcast(Intent(if (on) Intent.ACTION_SCREEN_ON else Intent.ACTION_SCREEN_OFF))
        advance()
    }

    init {
        pm.addReceiverIfNotPresent(ComponentName(host, TvBootReceiver::class.java))
        pm.addServiceIfNotPresent(component)
        val entry = ComponentName(host.packageName, "TvEntry")
        pm.addActivityIfNotPresent(entry)
        pm.addIntentFilterForActivity(entry, IntentFilter(Intent.ACTION_MAIN).apply {
            addCategory(Intent.CATEGORY_LEANBACK_LAUNCHER)
        })
        power.setIsInteractive(true)
        lock.setKeyguardLocked(false)
        Settings.Global.putInt(host.contentResolver, Settings.Global.BOOT_COUNT, 12)
        update("modeOn")
    }

    @After fun cleanup() { activity?.close(); detach() }

    @Test fun explicitChoiceIsSeparateFromPermissionAndActualBinding() {
        assertFalse(TvLive.enabled(host))
        val state = update("liveOn")
        assertTrue(state.boot && state.wake)
        assertEquals("yangshipin", state.startPage)
        assertTrue(TvLive.enabled(host))
        assertNull(next())
        assertFalse(TvLive.registered(host))
        Settings.Secure.putString(host.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
            component.flattenToString() + "Other")
        assertFalse(TvLive.registered(host))
        Settings.Secure.putString(host.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
            component.flattenToString())
        assertTrue(TvLive.registered(host))
        assertFalse(TvLive.bound)
        update("liveSettings")
        assertEquals(Settings.ACTION_ACCESSIBILITY_SETTINGS, next()?.action)
        bind()
        assertTrue(TvLive.bound)
        advance(10000)
        assertNull(next())
        screen(false)
        update("liveOff")
        assertFalse(TvLive.enabled(host))
        assertFalse(TvLive.bound)
        screen(true)
        advance(10000)
        assertNull(next())
    }

    @Test fun enhancedCameraKeepsTheSelectedPageAndNeverRestoresAnInterruptedBrowser() {
        update("startCamera")
        assertEquals("camera", update("liveOn").startPage)
        assertTrue(TvLive.enabled(host))
        update("startYangshipin")
        update("startCamera")
        assertTrue(TvLive.enabled(host))
        val events = mutableListOf<String>()
        val results = mutableListOf<Boolean>()
        val active = TvRecovery(host) { error("must not restore the interrupted browser") }
        activity = active
        active.openCamera = { events.add("camera") }
        active.openLive = { events.add("live") }
        active.configure()
        active.resume()
        bind()
        screen(false)
        screen(true)
        advance(1200)
        active.awaitCamera { results.add(it) }
        advance(13000)
        assertEquals(listOf(true), results)
        Settings.Global.putInt(host.contentResolver, Settings.Global.BOOT_COUNT, 13)
        TvBootReceiver().onReceive(host, Intent(Intent.ACTION_BOOT_COMPLETED))
        advance(4000)
        assertEquals(listOf("camera", "camera"), events)
        active.awaitCamera { results.add(it) }
        update("liveOff")
        advance(13000)
        assertEquals(listOf(true, false), results)
        assertNull(next())
    }

    @Test fun enhancedCameraRebindAfterProcessLossLaunchesOnceAndUsesColdStartup() {
        update("startCamera")
        update("liveOn")
        bind()
        screen(false)
        detach()
        screen(true)
        bind()
        advance(1800)
        host.intent = next()!!
        assertEquals("wake", TvStartup.launchReason(host.intent))
        assertEquals("camera", update("status").startPage)
        val cold = TvRecovery(host) { null }
        activity = cold
        cold.openCamera = { fail("no warm event on cold startup") }
        cold.resume()
        val results = mutableListOf<Boolean>()
        cold.awaitPage { results.add(it) }
        advance(13000)
        assertEquals(listOf(true), results)
        assertNull(next())
    }

    @Test fun reconnectAfterLosingBothActivityAndScreenOnRestoresOnce() {
        update("liveOn")
        bind()
        screen(false)
        detach()
        screen(true)
        bind()
        advance(1600)
        assertEquals("wake", TvStartup.launchReason(next()))
        val cold = TvRecovery(host) { null }
        activity = cold
        cold.resume()
        detach()
        bind()
        host.sendBroadcast(Intent(Intent.ACTION_USER_PRESENT))
        advance(10000)
        assertNull(next())
        assertNull(TvLiveCycle(host).due())
    }

    @Test fun pauseBeforeScreenOffIsEnoughEvenIfTheProcessDisappearsImmediately() {
        update("liveOn")
        bind()
        val prior = TvRecovery(host) { null }
        prior.configure()
        prior.resume()
        power.setIsInteractive(false)
        prior.pause()
        prior.close()
        detach()
        power.setIsInteractive(true)
        bind()
        advance(1500)
        assertEquals("wake", TvStartup.launchReason(next()))
    }

    @Test fun anUnconfirmedEarlyRequestCanUseTheActualBootBroadcastOnce() {
        update("liveOn")
        update("delay0")
        Settings.Global.putInt(host.contentResolver, Settings.Global.BOOT_COUNT, 13)
        bind()
        advance(8000)
        assertEquals("boot", TvStartup.launchReason(next()))
        assertNull(next())
        TvBootReceiver().onReceive(host, Intent(Intent.ACTION_BOOT_COMPLETED))
        advance(8000)
        assertEquals("boot", TvStartup.launchReason(next()))
        TvBootReceiver().onReceive(host, Intent(Intent.ACTION_BOOT_COMPLETED))
        advance(8000)
        assertNull(next())
    }

    @Test fun warmActivityCanClaimOnlyOneTicketAfterItIsVisible() {
        update("liveOn")
        bind()
        var opens = 0
        val active = TvRecovery(host) { null }.also { it.openLive = { opens++ } }
        activity = active
        active.configure()
        active.resume()
        screen(false)
        active.pause()
        screen(true)
        advance(900)
        assertEquals("wake", TvStartup.launchReason(next()))
        active.resume()
        assertEquals(0, opens)
        advance(1000)
        assertEquals(1, opens)
        val results = mutableListOf<Boolean>()
        active.awaitLive { results.add(it) }
        advance(13000)
        active.awaitLive { results.add(it) }
        assertEquals(listOf(true, false), results)
    }

    @Test fun rebootMayRebindBeforeOrAfterBootBroadcastWithoutDoubleLaunch() {
        update("liveOn")
        update("delay3")
        Settings.Global.putInt(host.contentResolver, Settings.Global.BOOT_COUNT, 13)
        bind()
        TvBootReceiver().onReceive(host, Intent(Intent.ACTION_BOOT_COMPLETED))
        advance(2999)
        assertNull(next())
        advance(10)
        assertEquals("boot", TvStartup.launchReason(next()))
        activity = TvRecovery(host) { null }.also { it.resume() }
        TvBootReceiver().onReceive(host, Intent(Intent.ACTION_BOOT_COMPLETED))
        advance(10000)
        assertNull(next())
    }

    @Test fun warmHostGetsOneLiveRequestAndUserDepartureCancelsTheNextOne() {
        update("liveOn")
        bind()
        var events = 0
        val active = TvRecovery(host) { null }.also { it.openLive = { events++ } }
        activity = active
        active.configure()
        active.resume()
        screen(false)
        active.pause()
        screen(true)
        active.resume()
        advance(2000)
        assertEquals(1, events)
        assertNull(next())
        screen(false)
        active.pause()
        screen(true)
        active.resume()
        active.pause()
        advance(9000)
        assertEquals(1, events)
        assertNull(next())
    }

    @Test fun lockedScreenOptOutAndNonLivePagesDoNotLaunch() {
        update("liveOn")
        bind()
        lock.setKeyguardLocked(true)
        screen(false)
        screen(true)
        advance(2000)
        assertNull(next())
        update("wakeOff")
        lock.setKeyguardLocked(false)
        host.sendBroadcast(Intent(Intent.ACTION_USER_PRESENT))
        advance(20000)
        assertNull(next())
        update("startBrowser")
        assertFalse(TvLive.enabled(host))
        assertFalse(TvLive.bound)
        update("liveOn")
        update("modeOff")
        assertFalse(TvLive.enabled(host))
    }
}
