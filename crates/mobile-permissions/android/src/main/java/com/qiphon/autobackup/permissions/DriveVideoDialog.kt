package com.qiphon.autobackup.permissions

import android.app.Activity
import android.app.Dialog
import android.graphics.Color
import android.media.MediaPlayer
import android.net.Uri
import android.os.Bundle
import android.view.Gravity
import android.view.KeyEvent
import android.widget.TextView
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.Button
import android.widget.FrameLayout
import android.widget.MediaController
import android.widget.ProgressBar
import android.widget.VideoView

internal enum class TvPlayback { TOGGLE, PLAY, PAUSE, REWIND, FORWARD }

internal fun tvPlaybackKey(code: Int) = when (code) {
    KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER,
    KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> TvPlayback.TOGGLE
    KeyEvent.KEYCODE_MEDIA_PLAY -> TvPlayback.PLAY
    KeyEvent.KEYCODE_MEDIA_PAUSE -> TvPlayback.PAUSE
    KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_MEDIA_REWIND -> TvPlayback.REWIND
    KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_MEDIA_FAST_FORWARD -> TvPlayback.FORWARD
    else -> null
}

/** Play inside the app, using only the ticketed loopback stream. */
internal class DriveVideoDialog(host: Activity, url: String, private val position: Int) :
    Dialog(host, android.R.style.Theme_Material_NoActionBar) {
    private val uri = Uri.parse(url).also {
        require(it.scheme == "http" && it.host == "127.0.0.1" && it.port in 1..65535)
    }
    private val video = VideoView(context)
    private val television = TvStartup.isTv(host)
    private val controls = if (television) null else MediaController(context)
    private val hint = TextView(context).apply {
        setTextColor(Color.WHITE)
        setBackgroundColor(0xb0000000.toInt())
        textSize = 18f
        gravity = Gravity.CENTER
        setPadding(24, 12, 24, 12)
        visibility = View.GONE
    }
    private val hideHint = Runnable { hint.visibility = View.GONE }
    private var prepared = false
    private val spinner = ProgressBar(context)
    private val timeout = Runnable { finishWith("timeout") }
    var failure: String? = null
        private set

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val frame = FrameLayout(context).apply {
            fitsSystemWindows = true
            setBackgroundColor(Color.BLACK)
        }
        frame.addView(video, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT, Gravity.CENTER))
        frame.addView(spinner, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.CENTER))
        if (television) frame.addView(hint, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM))
        else frame.addView(Button(context).apply {
            text = "关闭预览"
            setOnClickListener { dismiss() }
        }, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.TOP or Gravity.END))
        setContentView(frame)
        controls?.let { video.setMediaController(it) }
        video.setOnPreparedListener {
            buffering(false)
            if (position in 1 until it.duration) video.seekTo(position)
            prepared = true
            video.start()
            if (television) showHint("确认键播放或暂停　左右键快退或快进 10 秒　返回键关闭")
        }
        if (television) video.setOnCompletionListener { showHint("播放结束　按确认键重播", false) }
        video.setOnInfoListener { _, what, _ ->
            when (what) {
                MediaPlayer.MEDIA_INFO_BUFFERING_START -> buffering(true)
                MediaPlayer.MEDIA_INFO_BUFFERING_END,
                MediaPlayer.MEDIA_INFO_VIDEO_RENDERING_START -> buffering(false)
            }
            false
        }
        video.setOnErrorListener { _, _, extra ->
            finishWith(when (extra) {
                MediaPlayer.MEDIA_ERROR_UNSUPPORTED, MediaPlayer.MEDIA_ERROR_MALFORMED -> "decode"
                MediaPlayer.MEDIA_ERROR_TIMED_OUT -> "timeout"
                else -> "read"
            })
            true
        }
        video.setVideoURI(uri)
        buffering(true)
    }

    private fun showHint(text: String, temporary: Boolean = true) {
        hint.removeCallbacks(hideHint)
        hint.text = text
        hint.visibility = View.VISIBLE
        if (temporary) hint.postDelayed(hideHint, 3500)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val action = if (television) tvPlaybackKey(event.keyCode) else null
        if (action == null) return super.dispatchKeyEvent(event)
        if (event.action != KeyEvent.ACTION_DOWN || !prepared) return true
        if (action == TvPlayback.REWIND || action == TvPlayback.FORWARD) {
            if (video.duration <= 0 || event.repeatCount % 3 != 0) return true
            val delta = if (action == TvPlayback.REWIND) -10_000L else 10_000L
            val position = (video.currentPosition + delta).coerceIn(0L, video.duration.toLong()).toInt()
            video.seekTo(position)
            fun time(ms: Int) = "%d:%02d".format(ms / 60000, ms / 1000 % 60)
            showHint("${time(position)} / ${time(video.duration)}")
        } else if (event.repeatCount == 0) {
            if (action == TvPlayback.PAUSE || (action == TvPlayback.TOGGLE && video.isPlaying)) {
                video.pause()
                showHint("已暂停　按确认键继续", false)
            } else {
                if (video.duration > 0 && video.currentPosition >= video.duration) video.seekTo(0)
                video.start()
                showHint("正在播放")
            }
        }
        return true
    }

    private fun buffering(active: Boolean) {
        spinner.visibility = if (active) View.VISIBLE else View.GONE
        video.removeCallbacks(timeout)
        if (active) video.postDelayed(timeout, 45_000)
    }

    private fun finishWith(reason: String) {
        failure = reason
        dismiss()
    }

    override fun onStop() {
        video.removeCallbacks(timeout)
        prepared = false
        hint.removeCallbacks(hideHint)
        controls?.hide()
        video.stopPlayback()
        super.onStop()
    }
}
