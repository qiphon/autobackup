package com.qiphon.autobackup.permissions

import android.Manifest
import android.app.Activity
import android.app.ActivityManager
import android.app.role.RoleManager
import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowBuild
import org.robolectric.shadows.ShadowNetworkCapabilities

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class TvDiagnosticsTest {
    private val host = Robolectric.buildActivity(Activity::class.java).setup().get()
    private val pm = shadowOf(host.packageManager)

    @Test fun recognizesMiTv5AndRedmiButNotAnOrdinaryXiaomiPhone() {
        pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, false)
        ShadowBuild.setBrand("Redmi")
        ShadowBuild.setManufacturer("Xiaomi")
        ShadowBuild.setModel("Redmi Note 14")
        assertFalse(TvDiagnostics.isXiaomiTv(host))
        for (model in listOf("MiTV-MSSP0", "Mi TV 5", "小米电视5", "Redmi Smart TV", "L65M6-5")) {
            ShadowBuild.setModel(model)
            assertTrue(model, TvDiagnostics.isXiaomiTv(host))
        }
        ShadowBuild.setModel("Generic")
        pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
        assertTrue(TvDiagnostics.isXiaomiTv(host))
        ShadowBuild.setBrand("Other")
        ShadowBuild.setManufacturer("Other")
        assertFalse(TvDiagnostics.isXiaomiTv(host))
    }

    @Test fun onlyReportsOsFamilyWhenTheFirmwareContainsAnIdentifiableVersion() {
        ShadowBuild.setModel("MiTV-MFTR0")
        ShadowBuild.setVersionIncremental("OS3.0.28.0.UFTMATV")
        val device = TvDiagnostics.device(host)
        assertTrue(device.contains("MiTV-MFTR0"))
        assertTrue(device.contains("Android " + Build.VERSION.RELEASE))
        assertTrue(device.contains("澎湃 OS 3.0.28.0.UFTMATV"))
        ShadowBuild.setVersionIncremental("V12.5.1.0.RELEASE")
        assertTrue(TvDiagnostics.device(host).contains("MIUI 12.5.1.0.RELEASE"))
        ShadowBuild.setVersionIncremental("20240101.009")
        val fallback = TvDiagnostics.device(host)
        assertTrue(fallback.contains("20240101.009"))
        assertFalse(fallback.contains("澎湃"))
        assertFalse(fallback.contains("MIUI"))
    }

    private fun setHome(pkg: String) {
        val component = ComponentName(pkg, "$pkg.Home")
        pm.addActivityIfNotPresent(component)
        pm.addIntentFilterForActivity(component, IntentFilter(Intent.ACTION_MAIN).apply {
            addCategory(Intent.CATEGORY_HOME)
            addCategory(Intent.CATEGORY_DEFAULT)
        })
    }

    @Test fun homeRoleAloneDoesNotProveHomeWillLaunchUs() {
        val roles = shadowOf(host.getSystemService(RoleManager::class.java))
        roles.addAvailableRole(RoleManager.ROLE_HOME)
        roles.addHeldRole(RoleManager.ROLE_HOME)
        assertTrue(TvDiagnostics.home(host).mismatch)
        setHome("com.mitv.tvhome")
        val home = TvDiagnostics.home(host)
        assertTrue(home.held)
        assertFalse(home.selected)
        assertTrue(home.mismatch)
    }

    @Test fun realResolvedHomeCanWorkWithoutRoleManager() {
        setHome(host.packageName)
        val home = TvDiagnostics.home(host)
        assertTrue(home.selected)
        assertFalse(home.held)
        assertFalse(home.mismatch)
    }

    @Test fun checksAndroidRestrictionsAndBootPermissionIndependently() {
        val manager = shadowOf(host.getSystemService(ActivityManager::class.java))
        manager.setBackgroundRestricted(true)
        shadowOf(host.application).grantPermissions(Manifest.permission.RECEIVE_BOOT_COMPLETED)
        assertTrue(TvDiagnostics.backgroundRestricted(host))
        assertTrue(TvDiagnostics.bootPermission(host))
        manager.setBackgroundRestricted(false)
        shadowOf(host.application).denyPermissions(Manifest.permission.RECEIVE_BOOT_COMPLETED)
        assertFalse(TvDiagnostics.backgroundRestricted(host))
        assertFalse(TvDiagnostics.bootPermission(host))
    }

    @Test fun waitsForInternetCapabilityWithoutRequiringAndroidProbeValidation() {
        val manager = host.getSystemService(ConnectivityManager::class.java)!!
        val active = manager.activeNetwork!!
        val caps = ShadowNetworkCapabilities.newInstance()
        shadowOf(caps).addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        shadowOf(caps).removeCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
        shadowOf(manager).setNetworkCapabilities(active, caps)
        assertTrue(TvDiagnostics.network(host))
        shadowOf(caps).addCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL)
        shadowOf(manager).setNetworkCapabilities(active, caps)
        assertFalse(TvDiagnostics.network(host))
        shadowOf(manager).setNetworkCapabilities(active, ShadowNetworkCapabilities.newInstance())
        assertFalse(TvDiagnostics.network(host))
    }

    @Test fun historySurvivesActivityRecreationIsBoundedAndCanBeCleared() {
        repeat(40) { TvDiagnostics.record(host, "启动 $it") }
        val next = Robolectric.buildActivity(Activity::class.java).setup().get()
        val entries = TvDiagnostics.events(next)
        assertEquals(24, entries.size)
        assertTrue(entries.first().endsWith("启动 39"))
        assertTrue(entries.last().endsWith("启动 16"))
        TvDiagnostics.clear(next)
        assertTrue(TvDiagnostics.events(host).isEmpty())
    }
}
