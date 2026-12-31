package com.qiphon.autobackup.permissions

import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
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

    @Test fun manualModeAndPageSurviveRecreationWithoutOptingInToBoot() {
        assertFalse(update("status").tv)
        assertTrue(update("modeOn").tv)
        val state = update("startYangshipin")
        assertFalse(state.home)
        assertFalse(state.boot)
        val next = Robolectric.buildActivity(Activity::class.java).setup().get()
        assertEquals(state, TvStartup.update(next, "status"))
        assertEquals("yangshipin", state.startPage)
        assertEquals("browser", update("startBrowser").startPage)
        assertEquals("app", update("startApp").startPage)
        assertTrue(update("bootOn").boot)
        assertTrue(TvStartup.shouldLaunch(host))
        assertFalse(update("modeAuto").tv)
        assertFalse(TvStartup.shouldLaunch(host))
        assertFalse(update("modeOn").boot)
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
        assertFalse(update("status").boot)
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
