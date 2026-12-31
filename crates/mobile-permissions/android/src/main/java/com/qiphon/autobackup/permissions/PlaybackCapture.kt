package com.qiphon.autobackup.permissions

import android.annotation.SuppressLint
import android.annotation.TargetApi
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.projection.MediaProjection
import android.os.Process

/** Playback capture only. Never select a microphone source, including on failure. */
internal class PlaybackCapture {
    private val buffer = ShortArray(CastPcm.CAPACITY)
    val pcm = CastPcm()
    private var record: AudioRecord? = null
    private var closed = false

    // ScreenService verifies both explicit opt-in and RECORD_AUDIO before starting.
    @TargetApi(29)
    @SuppressLint("MissingPermission")
    @Synchronized fun start(projection: MediaProjection): Boolean {
        if (closed) return false
        return try {
            val min = AudioRecord.getMinBufferSize(
                CastPcm.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT
            )
            if (min <= 0) return false
            val policy = AudioPlaybackCaptureConfiguration.Builder(projection)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .excludeUid(Process.myUid())
                .build()
            val format = AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(CastPcm.RATE)
                .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
                .build()
            val recorder = AudioRecord.Builder()
                .setAudioPlaybackCaptureConfig(policy)
                .setAudioFormat(format)
                .setBufferSizeInBytes(maxOf(min, CastPcm.CAPACITY * 4))
                .build()
            record = recorder
            recorder.startRecording()
            check(recorder.recordingState == AudioRecord.RECORDSTATE_RECORDING)
            true
        } catch (_: RuntimeException) {
            close()
            false
        }
    }

    @Synchronized fun drain(): Boolean {
        val recorder = record ?: return false
        return try {
            val count = recorder.read(buffer, 0, buffer.size, AudioRecord.READ_NON_BLOCKING)
            check(count >= 0)
            if (count > 0) pcm.append(buffer, count)
            true
        } catch (_: RuntimeException) {
            close()
            false
        }
    }

    // May be called from the UI thread when a session is invalidated.
    @Synchronized fun close() {
        closed = true
        val recorder = record ?: return
        record = null
        runCatching { recorder.stop() }
        runCatching { recorder.release() }
    }
}
