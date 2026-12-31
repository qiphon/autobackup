package com.qiphon.autobackup.permissions

import android.Manifest
import android.app.*
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.*
import android.util.Base64
import java.io.ByteArrayOutputStream

class ScreenService : Service() {
    data class Frame(val seq: Long, val jpeg: String)

    companion object {
        @Volatile var ended = true
            private set
        @Volatile private var latest: Frame? = null
        @Volatile private var pressure = 0
        @Volatile private var generation = 0L
        @Volatile private var consumed = 0L
        private var playback: PlaybackCapture? = null

        @Synchronized fun begin(): Long {
            end()
            generation++
            pressure = 0
            consumed = 0L
            ended = false
            return generation
        }

        @Synchronized fun end(session: Long = generation) {
            if (session != generation) return
            ended = true
            latest = null
            playback?.close()
            playback = null
        }

        @Synchronized private fun attachAudio(session: Long): PlaybackCapture? {
            if (ended || session != generation) return null
            return PlaybackCapture().also { playback = it }
        }

        @Synchronized fun read(level: Int): Frame? {
            pressure = level.coerceIn(0, 3)
            return latest?.also { consumed = it.seq }
        }

        @Synchronized private fun publish(session: Long, jpeg: String) {
            if (session == generation && !ended) {
                latest = Frame((latest?.seq ?: 0L) + 1, jpeg)
            }
        }
    }

    private var session = -1L
    private val thread = HandlerThread("LAN screen")
    private var projection: MediaProjection? = null
    private var virtual: VirtualDisplay? = null
    private var reader: ImageReader? = null
    private var last = 0L
    private var bitmap: Bitmap? = null
    @Volatile private var closed = false

    override fun onBind(intent: Intent?) = null

    @Suppress("DEPRECATION")
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val requested = intent?.getLongExtra("session", generation) ?: -1L
        if (ended || requested != generation) {
            if (projection == null) stopSelf(startId)
            return START_NOT_STICKY
        }
        if (intent?.action == "stop") {
            end(requested)
            stopSelf()
            return START_NOT_STICKY
        }
        if (projection != null) return START_NOT_STICKY
        session = requested
        try {
            val channel = "lan_screen"
            val builder = if (Build.VERSION.SDK_INT >= 26) {
                requireNotNull(getSystemService(NotificationManager::class.java))
                    .createNotificationChannel(NotificationChannel(channel, "局域网投屏", NotificationManager.IMPORTANCE_LOW))
                Notification.Builder(this, channel)
            } else Notification.Builder(this)
            val stop = PendingIntent.getService(this, 0, Intent(this, ScreenService::class.java)
                .setAction("stop").putExtra("session", session),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            startForeground(4827, builder.setSmallIcon(android.R.drawable.ic_menu_view)
                .setContentTitle("正在向局域网设备投屏").setOngoing(true)
                .addAction(android.R.drawable.ic_media_pause, "停止投屏", stop).build())
            val permission = requireNotNull(intent?.getParcelableExtra<Intent>("permission"))
            val capture = requireNotNull(requireNotNull(getSystemService(MediaProjectionManager::class.java))
                .getMediaProjection(Activity.RESULT_OK, permission))
            projection = capture
            thread.start()
            val handler = Handler(thread.looper)
            capture.registerCallback(object : MediaProjection.Callback() {
                override fun onStop() { end(session); stopSelf() }
            }, Handler(Looper.getMainLooper()))
            val metrics = resources.displayMetrics
            val edge = intent?.getIntExtra("edge", 1440) ?: 1440
            val quality = when (edge) { 960 -> 65; 1920, 2560 -> 90; else -> 80 }
            val scale = minOf(1.0, edge.toDouble() / maxOf(metrics.widthPixels, metrics.heightPixels))
            val width = (metrics.widthPixels * scale).toInt().coerceAtLeast(1)
            val height = (metrics.heightPixels * scale).toInt().coerceAtLeast(1)
            val images = ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 2)
            reader = images
            val bytes = ByteArrayOutputStream(64 * 1024)
            var previous: ByteArray? = null
            var changed = false
            var audio: PlaybackCapture? = null
            fun sendFrame() {
                val image = previous ?: return
                if (closed || ended || session != generation) return
                // Keep pending PCM until the sender has fetched the preceding packet.
                if (audio != null && (latest?.seq ?: 0L) != consumed) return
                val packet = audio?.pcm?.take(image) ?: (if (changed) image else return)
                changed = false
                publish(session, Base64.encodeToString(packet, Base64.NO_WRAP))
            }
            if (Build.VERSION.SDK_INT >= 29 && intent?.getBooleanExtra("audio", false) == true &&
                checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                val playback = attachAudio(session)
                if (playback != null) handler.post {
                    if (!closed && playback.start(capture)) {
                        audio = playback
                        // ImageReader can stop producing frames while the screen is static.
                        handler.post(object : Runnable {
                            override fun run() {
                                if (closed || ended || session != generation) return
                                if (!playback.drain()) audio = null
                                sendFrame()
                                if (audio != null) handler.postDelayed(this, 32L)
                            }
                        })
                    }
                }
            }
            images.setOnImageAvailableListener({ source ->
                if (closed || ended || session != generation) return@setOnImageAvailableListener
                try {
                    source.acquireLatestImage()?.use { image ->
                        val now = SystemClock.elapsedRealtime()
                        val level = pressure
                        if (now - last < 64 + 32 * level) return@use
                        last = now
                        val plane = image.planes[0]
                        val stride = plane.rowStride / plane.pixelStride
                        val raw = bitmap ?: Bitmap.createBitmap(stride, height, Bitmap.Config.ARGB_8888).also { bitmap = it }
                        raw.copyPixelsFromBuffer(plane.buffer)
                        val crop = if (stride == width) raw else Bitmap.createBitmap(raw, 0, 0, width, height)
                        val limit = if (audio == null) CastPcm.FRAME_LIMIT else CastPcm.IMAGE_LIMIT
                        bytes.reset()
                        crop.compress(Bitmap.CompressFormat.JPEG, (quality - level * 12).coerceAtLeast(45), bytes)
                        if (bytes.size() > limit) {
                            bytes.reset()
                            crop.compress(Bitmap.CompressFormat.JPEG, 45, bytes)
                        }
                        if (bytes.size() > limit) {
                            bytes.reset()
                            crop.compress(Bitmap.CompressFormat.JPEG, 20, bytes)
                        }
                        if (bytes.size() > limit) {
                            bytes.reset()
                            crop.compress(Bitmap.CompressFormat.JPEG, 9, bytes)
                        }
                        if (crop !== raw) crop.recycle()
                        if (!closed && bytes.size() in 1..limit) {
                            val jpeg = bytes.toByteArray()
                            if (!jpeg.contentEquals(previous)) {
                                previous = jpeg
                                changed = true
                                sendFrame()
                            }
                        }
                    }
                } catch (_: Exception) { stopSelf() }
            }, handler)
            virtual = requireNotNull(capture.createVirtualDisplay("AutoBackup", width, height, metrics.densityDpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, images.surface, null, handler))
        } catch (_: Exception) { stopSelf() }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        closed = true
        end(session)
        virtual?.release()
        projection?.stop()
        if (thread.isAlive) {
            Handler(thread.looper).post { reader?.close(); bitmap?.recycle() }
            thread.quitSafely()
        }
        super.onDestroy()
    }

    override fun onTaskRemoved(rootIntent: Intent?) { end(session); stopSelf() }
}
