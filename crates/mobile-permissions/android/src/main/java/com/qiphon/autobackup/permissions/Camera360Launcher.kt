package com.qiphon.autobackup.permissions

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Parcel
import android.os.ResultReceiver
import androidx.activity.ComponentActivity
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import java.util.UUID

internal const val CAMERA360_AGENT = "camera360.agent"
internal const val CAMERA360_RECEIVER = "camera360.receiver"
internal const val CAMERA360_COOKIE = "camera360.session"
internal const val CAMERA360_ERROR = "camera360.error"

/** AndroidX can persist result Intents. Require the Activity's confirmation,
 * but transport the actual session over a single-use private Binder. */
internal class Camera360Launcher(host: ComponentActivity, onResult: (String?, String?) -> Unit) {
    private var owner: ComponentActivity? = host
    private var callback: ((String?, String?) -> Unit)? = onResult
    private val handler = Handler(Looper.getMainLooper())
    private var launched = false
    private var confirmed = false
    private var received = false
    private var session: String? = null

    private val receiver = object : ResultReceiver(handler) {
        override fun onReceiveResult(resultCode: Int, resultData: Bundle?) {
            if (callback == null || received) return
            received = true
            session = if (resultCode == Activity.RESULT_OK) {
                camera360Session("https://my.jia.360.cn/web/myList") { resultData?.getString(CAMERA360_COOKIE) }
            } else null
            deliverIfReady()
        }
    }

    private fun deliverIfReady() {
        if (confirmed && received) complete(session, if (session == null) "unavailable" else null)
    }

    // Marshal the framework ResultReceiver, not the local callback subclass.
    // The other process only needs its Binder endpoint and the platform CREATOR.
    private fun remoteReceiver(): ResultReceiver {
        val parcel = Parcel.obtain()
        return try {
            receiver.writeToParcel(parcel, 0)
            parcel.setDataPosition(0)
            ResultReceiver.CREATOR.createFromParcel(parcel)
        } finally {
            parcel.recycle()
        }
    }

    fun launch(desktopAgent: String) {
        val host = owner ?: return
        if (launched) return
        if (host.isFinishing || host.isDestroyed) return complete(null, "cancelled")
        launched = true
        var registration: ActivityResultLauncher<Intent>? = null
        try {
            // Tauri's legacy launcher has one shared callback for unrelated
            // pickers and permissions. Register our own key on the active host.
            val entry = host.activityResultRegistry.register(
                "camera360-" + UUID.randomUUID(), ActivityResultContracts.StartActivityForResult()
            ) { result ->
                // AndroidX removes a launched key only after this callback returns.
                // Even after timeout, drain a late result without retaining its Intent.
                handler.post { registration?.unregister() }
                if (callback == null) return@register
                if (result.resultCode == Activity.RESULT_OK) {
                    confirmed = true
                    return@register deliverIfReady()
                }
                val code = when (val reason = result.data?.getStringExtra(CAMERA360_ERROR)) {
                    null -> "cancelled"
                    "cancelled", "timeout", "unsupported", "busy" -> reason
                    else -> "unavailable"
                }
                complete(null, code)
            }
            registration = entry
            entry.launch(Intent(host, Camera360LoginActivity::class.java)
                .putExtra(CAMERA360_AGENT, desktopAgent)
                .putExtra(CAMERA360_RECEIVER, remoteReceiver()))
        } catch (_: RuntimeException) {
            registration?.unregister()
            complete(null, "unavailable")
        }
    }

    private fun complete(cookie: String?, code: String?) {
        val notify = callback ?: return
        close()
        notify(cookie, code)
    }

    fun close() {
        callback = null
        owner = null
        session = null
    }
}
