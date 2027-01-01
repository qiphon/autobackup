package com.qiphon.autobackup.permissions

import android.app.Activity
import android.app.role.RoleManager
import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Looper
import java.time.Duration
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class TvStartupTest {
    private val host = Robolectric.buildActivity(Activity::class.java).setup().get()
    private val pm = shadowOf(host.packageManager)
    private val home = ComponentName(host.packageName, host.packageName + ".TvHome")

    init {
        pm.addActivityIfNotPresent(home)
        pm.addReceiverIfNotPresent(ComponentName(host, TvBootReceiver::class.java))
        pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, false)
    }

    private fun update(action: String) = TvStartup.update(host, action)

    @Test fun manualModeEnablesBootButNeverTakesOverHome() {
        assertFalse(update("status").tv)
        assertTrue(update("modeOn").tv)
        val state = update("startYangshipin")
        assertFalse(state.home)
        assertTrue(state.boot)
        val next = Robolectric.buildActivity(Activity::class.java).setup().get()
        assertEquals(state, TvStartup.update(next, "status"))
        assertEquals("yangshipin", state.startPage)
        assertEquals("browser", update("startBrowser").startPage)
        assertEquals("app", update("startApp").startPage)
        assertTrue(update("bootOn").boot)
        assertTrue(TvStartup.shouldLaunch(host))
        assertFalse(update("modeAuto").tv)
        assertFalse(TvStartup.shouldLaunch(host))
        assertTrue(update("modeOn").boot)
    }

    @Test fun cameraEnablesBootAndWakeButDoesNotGrantEnhancedRecoveryOrHome() {
        assertTrue(update("startCamera").unsupported)
        update("modeOn")
        update("bootOff")
        update("wakeOff")
        val state = update("startCamera")
        assertTrue(state.boot && state.wake)
        assertEquals("camera", state.startPage)
        assertFalse(state.home)
        assertFalse(TvLive.enabled(host))
        assertNull(shadowOf(host).nextStartedActivity)
        activity(host.packageName, "TVEntry", Intent.CATEGORY_LEANBACK_LAUNCHER)
        receive()
        assertEquals("boot", TvStartup.launchReason(shadowOf(host).nextStartedActivity))
        val next = Robolectric.buildActivity(Activity::class.java).setup().get()
        assertEquals(state, TvStartup.update(next, "status"))
        val withoutWake = update("wakeOff")
        assertTrue(withoutWake.boot && !withoutWake.wake)
        assertFalse(update("bootOff").boot)
        assertEquals("camera", update("status").startPage)
        receive()
        assertNull(shadowOf(host).nextStartedActivity)
    }

    @Test fun disablingOverridesLeanbackAndTurnsOffOptionalComponents() {
        pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
        assertTrue(update("status").tv)
        host.packageManager.setComponentEnabledSetting(home,
            PackageManager.COMPONENT_ENABLED_STATE_ENABLED, PackageManager.DONT_KILL_APP)
        update("bootOn")
        val state = update("modeOff")
        assertFalse(state.tv)
        assertFalse(state.boot)
        assertFalse(state.home)
        assertFalse(TvStartup.isTv(host))
        assertTrue(update("modeAuto").tv)
        assertTrue(update("status").boot)
    }

    @Test fun automaticTvDefaultsToBootButPhoneAndExplicitOptOutStayOff() {
        assertFalse(update("status").boot)
        pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
        assertTrue(update("status").boot)
        assertFalse(update("status").home)
        assertNull(shadowOf(host).nextStartedActivity)
        assertFalse(update("bootOff").boot)
        val next = Robolectric.buildActivity(Activity::class.java).setup().get()
        assertFalse(TvStartup.update(next, "status").boot)
        assertFalse(TvStartup.update(next, "modeOff").boot)
        assertFalse(TvStartup.update(next, "modeOn").boot)
        assertTrue(TvStartup.update(next, "bootOn").boot)
        assertTrue(TvStartup.shouldLaunch(next))
    }

    @Test fun existingDisabledReceiverIsAnOptOutAfterUpgrade() {
        pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
        host.packageManager.setComponentEnabledSetting(ComponentName(host, TvBootReceiver::class.java),
            PackageManager.COMPONENT_ENABLED_STATE_DISABLED, PackageManager.DONT_KILL_APP)
        assertFalse(update("status").boot)
        assertFalse(TvStartup.shouldLaunch(host))
    }

    private fun receive(action: String = Intent.ACTION_BOOT_COMPLETED) =
        TvBootReceiver().onReceive(host, Intent(action))

    @Test fun onlyTelevisionBootCanLaunchAndItPrefersLeanback() {
        activity(host.packageName, "PhoneEntry", Intent.CATEGORY_LAUNCHER)
        activity(host.packageName, "TVEntry", Intent.CATEGORY_LEANBACK_LAUNCHER)
        receive()
        assertNull(shadowOf(host).nextStartedActivity)
        update("modeOn")
        receive(Intent.ACTION_MY_PACKAGE_REPLACED)
        assertNull(shadowOf(host).nextStartedActivity)
        receive()
        val intent = shadowOf(host).nextStartedActivity
        assertEquals(ComponentName(host.packageName, "TVEntry"), intent.component)
        assertTrue(intent.flags and Intent.FLAG_ACTIVITY_NEW_TASK != 0)
        update("bootOff")
        receive()
        assertNull(shadowOf(host).nextStartedActivity)
    }

    @Test fun bootFallsBackToNormalLauncherAndSkipsSystemHome() {
        activity(host.packageName, "PhoneEntry", Intent.CATEGORY_LAUNCHER)
        update("modeOn")
        receive()
        assertEquals(ComponentName(host.packageName, "PhoneEntry"), shadowOf(host).nextStartedActivity.component)
        val roles = shadowOf(host.getSystemService(RoleManager::class.java))
        roles.addAvailableRole(RoleManager.ROLE_HOME)
        roles.addHeldRole(RoleManager.ROLE_HOME)
        assertFalse(update("status").selected)
        assertTrue(update("status").homeMismatch)
        assertTrue(TvStartup.shouldLaunch(host))
        pm.addIntentFilterForActivity(home, IntentFilter(Intent.ACTION_MAIN).apply {
            addCategory(Intent.CATEGORY_HOME)
            addCategory(Intent.CATEGORY_DEFAULT)
        })
        assertTrue(update("status").selected)
        receive()
        assertNull(shadowOf(host).nextStartedActivity)
    }

    @Test fun requestHomeForResultAndRecheckActualRoleOnReturn() {
        val roles = shadowOf(host.getSystemService(RoleManager::class.java))
        roles.addAvailableRole(RoleManager.ROLE_HOME)
        update("modeOn")
        assertFalse(update("choose").unsupported)
        val request = shadowOf(host).nextStartedActivityForResult
        assertEquals(host.getSystemService(RoleManager::class.java)!!
            .createRequestRoleIntent(RoleManager.ROLE_HOME).action, request.intent.action)
        assertTrue(request.requestCode >= 0)
        // Closing the system prompt without a grant must not count as selecting Home.
        assertFalse(update("status").selected)
        assertTrue(TvStartup.shouldLaunch(host))
        roles.addHeldRole(RoleManager.ROLE_HOME)
        assertTrue(update("status").homeMismatch)
        assertTrue(TvStartup.shouldLaunch(host))
        update("choose")
        assertEquals(android.provider.Settings.ACTION_HOME_SETTINGS, shadowOf(host).nextStartedActivity.action)
        assertTrue(update("modeOff").tv)
        assertTrue(update("remove").home)
    }

    @Test fun xiaomiDefaultsAndExplicitOverridesSurviveRecreation() {
        org.robolectric.shadows.ShadowBuild.setModel("MiTV-MSSP3")
        val state = update("status")
        assertTrue(state.tv)
        assertTrue(state.wake)
        assertEquals(3, state.delay)
        assertFalse(update("wakeOff").wake)
        assertEquals(5, update("delay5").delay)
        assertFalse(update("modeOff").tv)
        val next = Robolectric.buildActivity(Activity::class.java).setup().get()
        val restored = TvStartup.update(next, "modeAuto")
        assertTrue(restored.tv)
        assertFalse(restored.wake)
        assertEquals(5, restored.delay)
        assertEquals(0, update("delay0").delay)
        assertTrue(update("wakeOn").wake)
    }

    @Test fun bootStartsAfterDelayAndRechecksPreferenceBeforeLaunching() {
        activity(host.packageName, "TVEntry", Intent.CATEGORY_LEANBACK_LAUNCHER)
        val manual = update("modeOn")
        assertFalse(manual.wake)
        assertEquals(0, manual.delay)
        update("delay3")
        receive()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(2999))
        assertNull(shadowOf(host).nextStartedActivity)
        update("bootOff")
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2))
        assertNull(shadowOf(host).nextStartedActivity)
        update("bootOn")
        receive()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(3))
        assertEquals("boot", TvStartup.launchReason(shadowOf(host).nextStartedActivity))
        assertTrue(TvDiagnostics.events(host).any { it.contains("开机广播") })
        update("clearEvents")
        assertTrue(TvDiagnostics.events(host).isEmpty())
    }

    @Test fun manualLaunchDuringDelayDoesNotLaunchAgain() {
        activity(host.packageName, "TVEntry", Intent.CATEGORY_LEANBACK_LAUNCHER)
        update("modeOn")
        update("delay3")
        receive()
        val opened = TvRecovery(host) { null }
        opened.resume()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(4))
        assertNull(shadowOf(host).nextStartedActivity)
        opened.close()
    }

    @Test fun appSettingsTargetsOnlyThisInstallation() {
        update("modeOn")
        assertFalse(update("appSettings").unsupported)
        val intent = shadowOf(host).nextStartedActivity
        assertEquals(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, intent.action)
        assertEquals("package:" + host.packageName, intent.dataString)
    }

    private fun activity(pkg: String, name: String, category: String, exported: Boolean = true) {
        val component = ComponentName(pkg, name)
        val info = pm.addActivityIfNotPresent(component)
        info.exported = exported
        info.enabled = true
        info.applicationInfo.enabled = true
        info.nonLocalizedLabel = "App"
        pm.addOrUpdateActivity(info)
        pm.addIntentFilterForActivity(component, IntentFilter(Intent.ACTION_MAIN).apply { addCategory(category) })
    }

    @Test fun listsOnlyLaunchersAndPrefersTheTelevisionEntry() {
        activity("example.tv", "Regular", Intent.CATEGORY_LAUNCHER)
        activity("example.tv", "Leanback", Intent.CATEGORY_LEANBACK_LAUNCHER)
        activity("example.mobile", "Regular", Intent.CATEGORY_LAUNCHER)
        activity("example.hidden", "Private", Intent.CATEGORY_LAUNCHER, exported = false)
        activity("example.other", "Other", Intent.CATEGORY_DEFAULT)
        activity(host.packageName, "Self", Intent.CATEGORY_LAUNCHER)
        assertTrue(update("apps").apps.isEmpty())
        update("modeOn")
        val apps = update("apps").apps
        assertEquals(listOf("example.mobile", "example.tv"), apps.map { it.packageName }.sorted())
        assertTrue(update("launch:example.hidden").unsupported)
        assertTrue(update("launch:example.other").unsupported)
        assertTrue(update("launch:example.tv/Regular").unsupported)
        assertTrue(update("launch:" + host.packageName).unsupported)
        assertNull(shadowOf(host).nextStartedActivity)
        assertFalse(update("launch:example.tv").unsupported)
        val intent = shadowOf(host).nextStartedActivity
        assertEquals(ComponentName("example.tv", "Leanback"), intent.component)
        assertTrue(intent.hasCategory(Intent.CATEGORY_LEANBACK_LAUNCHER))
    }
}
