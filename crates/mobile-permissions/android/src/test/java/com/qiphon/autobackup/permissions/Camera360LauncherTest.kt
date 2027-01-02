package com.qiphon.autobackup.permissions

import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.os.Bundle
import android.os.Looper
import android.os.ResultReceiver
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.IntentCompat
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadow.api.Shadow
import org.robolectric.util.ReflectionHelpers.ClassParameter

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], manifest = Config.NONE)
class Camera360LauncherTest {
    private val host = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
    private val results = mutableListOf<Pair<String?, String?>>()
    private fun launcher() = Camera360Launcher(host) { cookie, error -> results.add(cookie to error) }

    private fun send(intent: Intent, cookie: String, code: Int = Activity.RESULT_OK) {
        val receiver = checkNotNull(IntentCompat.getParcelableExtra(intent, CAMERA360_RECEIVER, ResultReceiver::class.java))
        assertEquals(ResultReceiver::class.java, receiver.javaClass)
        // ShadowResultReceiver.send invokes onReceiveResult on the parcelled
        // proxy itself. Exercise Android's real Binder dispatch instead.
        val bundle = Bundle().apply { putString(CAMERA360_COOKIE, cookie) }
        Shadow.directlyOn<Any?, ResultReceiver>(receiver, ResultReceiver::class.java, "send",
            ClassParameter.from(Int::class.javaPrimitiveType!!, code),
            ClassParameter.from(Bundle::class.java, bundle))
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test fun explicitSameTaskLoginDoesNotReplaceOtherActivityCallbacks() {
        var otherResult: Int? = null
        val other = host.activityResultRegistry.register("other", ActivityResultContracts.StartActivityForResult()) {
            otherResult = it.resultCode
        }
        other.launch(Intent(Intent.ACTION_PICK))
        val pending = shadowOf(host).nextStartedActivityForResult
        val login = launcher()
        login.launch("Desktop")
        val request = shadowOf(host).nextStartedActivityForResult
        assertEquals(ComponentName(host, Camera360LoginActivity::class.java), request.intent.component)
        assertEquals(0, request.intent.flags and Intent.FLAG_ACTIVITY_NEW_TASK)
        assertEquals("Desktop", request.intent.getStringExtra(CAMERA360_AGENT))
        assertNull(request.intent.getStringExtra(CAMERA360_COOKIE))
        assertTrue(pending.requestCode != request.requestCode)
        val data = Intent().putExtra(CAMERA360_COOKIE, "Q=ignore-intent")
        host.activityResultRegistry.dispatchResult(request.requestCode, Activity.RESULT_OK, data)
        assertTrue(results.isEmpty())
        send(request.intent, "Q=one; tracking=ignored; T=two")
        send(request.intent, "Q=duplicate")
        assertEquals(listOf("Q=one; T=two" to null), results)
        assertFalse(host.activityResultRegistry.dispatchResult(request.requestCode, Activity.RESULT_OK, null))
        assertNull(otherResult)
        host.activityResultRegistry.dispatchResult(pending.requestCode, Activity.RESULT_CANCELED, null)
        assertTrue(otherResult == Activity.RESULT_CANCELED)
        other.unregister()
    }

    @Test fun cancellationInvalidSessionAndProviderErrorsCannotReturnSecrets() {
        fun deliver(code: Int, intent: Intent?) {
            launcher().launch("Desktop")
            val request = shadowOf(host).nextStartedActivityForResult
            host.activityResultRegistry.dispatchResult(request.requestCode, code, intent)
        }
        deliver(Activity.RESULT_CANCELED, null)
        deliver(Activity.RESULT_CANCELED, Intent().putExtra(CAMERA360_COOKIE, "Q=ignored")
            .putExtra(CAMERA360_ERROR, "timeout"))
        deliver(Activity.RESULT_CANCELED, Intent().putExtra(CAMERA360_ERROR, "server-private-text"))
        fun invalid(cookie: String, code: Int) {
            launcher().launch("Desktop")
            val request = shadowOf(host).nextStartedActivityForResult
            send(request.intent, cookie, code)
            host.activityResultRegistry.dispatchResult(request.requestCode, Activity.RESULT_OK, null)
        }
        invalid("tracking=invalid", Activity.RESULT_OK)
        invalid("Q=ignored", Activity.RESULT_CANCELED)
        assertEquals(listOf("cancelled", "timeout", "unavailable", "unavailable", "unavailable"), results.map { it.second })
        assertTrue(results.all { it.first == null })
    }

    @Test fun cancellationDiscardsAnAlreadyDeliveredBinderMessage() {
        launcher().launch("Desktop")
        val request = shadowOf(host).nextStartedActivityForResult
        send(request.intent, "Q=must-not-return")
        assertTrue(results.isEmpty())
        host.activityResultRegistry.dispatchResult(request.requestCode, Activity.RESULT_CANCELED, null)
        send(request.intent, "Q=late")
        assertEquals(listOf(null to "cancelled"), results)
        assertFalse(host.activityResultRegistry.dispatchResult(request.requestCode, Activity.RESULT_OK, null))
    }

    @Test fun closedLauncherIgnoresLateResultsAndCannotCompleteANewerSignIn() {
        val old = launcher()
        old.launch("Desktop")
        old.launch("Desktop")
        val stale = shadowOf(host).nextStartedActivityForResult
        assertNull(shadowOf(host).nextStartedActivityForResult)
        old.close()
        old.close()
        launcher().launch("Desktop")
        val current = shadowOf(host).nextStartedActivityForResult
        send(stale.intent, "Q=old")
        host.activityResultRegistry.dispatchResult(stale.requestCode, Activity.RESULT_CANCELED, null)
        assertTrue(results.isEmpty())
        send(current.intent, "Q=new")
        assertFalse(host.activityResultRegistry.dispatchResult(stale.requestCode, Activity.RESULT_OK, null))
        send(current.intent, "Q=duplicate")
        assertTrue(results.isEmpty())
        host.activityResultRegistry.dispatchResult(current.requestCode, Activity.RESULT_OK, null)
        assertEquals(listOf("Q=new" to null), results)
    }
}
