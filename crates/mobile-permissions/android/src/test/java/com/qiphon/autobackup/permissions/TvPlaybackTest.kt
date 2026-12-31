package com.qiphon.autobackup.permissions

import android.view.KeyEvent
import org.junit.Assert.*
import org.junit.Test

class TvPlaybackTest {
    @Test fun basicRemoteAndMediaKeysControlTheNativePlayer() {
        assertEquals(TvPlayback.TOGGLE, tvPlaybackKey(KeyEvent.KEYCODE_DPAD_CENTER))
        assertEquals(TvPlayback.TOGGLE, tvPlaybackKey(KeyEvent.KEYCODE_ENTER))
        assertEquals(TvPlayback.REWIND, tvPlaybackKey(KeyEvent.KEYCODE_DPAD_LEFT))
        assertEquals(TvPlayback.FORWARD, tvPlaybackKey(KeyEvent.KEYCODE_DPAD_RIGHT))
        assertEquals(TvPlayback.FORWARD, tvPlaybackKey(KeyEvent.KEYCODE_MEDIA_FAST_FORWARD))
        assertEquals(TvPlayback.PLAY, tvPlaybackKey(KeyEvent.KEYCODE_MEDIA_PLAY))
        assertEquals(TvPlayback.PAUSE, tvPlaybackKey(KeyEvent.KEYCODE_MEDIA_PAUSE))
    }

    @Test fun leavesDismissalAndSystemActionsToAndroid() {
        assertNull(tvPlaybackKey(KeyEvent.KEYCODE_BACK))
        assertNull(tvPlaybackKey(KeyEvent.KEYCODE_HOME))
        assertNull(tvPlaybackKey(KeyEvent.KEYCODE_VOLUME_UP))
    }
}
