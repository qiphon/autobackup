package com.qiphon.autobackup.permissions

import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.junit.Assert.*
import org.junit.Test

class CastPcmTest {
    private val jpeg = byteArrayOf(-1, -40, -1, -32, 0, 2, -1, -39)

    @Test fun app15IsSkippableAndCarriesSignedLittleEndianSamples() {
        val pcm = CastPcm()
        assertNull(pcm.take(jpeg))
        pcm.append(shortArrayOf(0x1234, Short.MIN_VALUE, Short.MAX_VALUE, -2, 99), 4)
        val packet = requireNotNull(pcm.take(jpeg))
        assertArrayEquals(
            byteArrayOf(-1, -40, -1, -17, 0, 18, 65, 66, 65, 49, 0, 0, 0, 4,
                0x34, 0x12, 0, -128, -1, 127, -2, -1, -1, -32, 0, 2, -1, -39),
            packet
        )
        val length = ByteBuffer.wrap(packet).getShort(4).toInt()
        assertArrayEquals(jpeg, packet.take(2).toByteArray() + packet.copyOfRange(4 + length, packet.size))
        assertNull(pcm.take(jpeg))
    }

    @Test fun staticScreenOnlySendsNewAudioAndSilenceAdvancesClock() {
        val pcm = CastPcm()
        pcm.append(shortArrayOf(9, 5), 2)
        assertNotNull(pcm.take(jpeg))
        pcm.append(ShortArray(17), 17)
        assertNull(pcm.take(jpeg))
        pcm.append(shortArrayOf(-31), 1)
        val packet = ByteBuffer.wrap(requireNotNull(pcm.take(jpeg)))
        assertEquals(50, packet.getShort(4).toInt())
        assertEquals(20, packet.getInt(10))
        assertEquals(-31, packet.order(ByteOrder.LITTLE_ENDIAN).getShort(14 + 19 * 2).toInt())
        assertNull(pcm.take(jpeg))
    }

    @Test fun skippedPictureIsRecoveredFromTheNextAudioWindow() {
        val pcm = CastPcm()
        for (index in 0 until 3) {
            pcm.append(ShortArray(1024) { (index * 1024 + it).toShort() }, 1024)
            val packet = ByteBuffer.wrap(requireNotNull(pcm.take(jpeg)))
            if (index != 2) continue
            assertEquals(3072, packet.getInt(10))
            packet.order(ByteOrder.LITTLE_ENDIAN).position(14)
            for (sample in 0 until 3072) assertEquals(sample, packet.short.toInt())
        }
    }

    @Test fun backpressureRetainsNewest256msAndRespectsTransportLimit() {
        val pcm = CastPcm()
        pcm.append(ShortArray(4000) { it.toShort() }, 4000)
        pcm.append(ShortArray(300) { (4000 + it).toShort() }, 300)
        val packet = ByteBuffer.wrap(requireNotNull(pcm.take(jpeg.copyOf(CastPcm.IMAGE_LIMIT))))
        assertEquals(1_125_000, packet.capacity())
        assertEquals(10 + 2 * 4096, packet.getShort(4).toInt())
        assertEquals(4300, packet.getInt(10))
        packet.order(ByteOrder.LITTLE_ENDIAN).position(14)
        for (i in 204 until 4300) assertEquals(i, packet.short.toInt())
        assertNull(pcm.take(jpeg))
    }

    @Test fun malformedAndFullFramesAreSkippedAndNearLimitGetsOnlyTail() {
        val pcm = CastPcm()
        pcm.append(shortArrayOf(4, 3, 2, 1), 4)
        assertNull(pcm.take(byteArrayOf(0, 0, 0)))
        assertNull(pcm.take(jpeg.copyOf(CastPcm.FRAME_LIMIT)))
        val packet = ByteBuffer.wrap(requireNotNull(pcm.take(jpeg.copyOf(CastPcm.FRAME_LIMIT - 14))))
        assertEquals(1_125_000, packet.capacity())
        assertEquals(12, packet.getShort(4).toInt())
        assertEquals(4, packet.getInt(10))
        assertEquals(1, packet.order(ByteOrder.LITTLE_ENDIAN).getShort(14).toInt())
        assertNull(pcm.take(jpeg))
    }

    @Test fun delayedStopCannotInvalidateANewerSession() {
        val first = ScreenService.begin()
        val second = ScreenService.begin()
        try {
            assertNotEquals(first, second)
            ScreenService.end(first)
            assertFalse(ScreenService.ended)
            assertNull(ScreenService.read(0))
        } finally {
            ScreenService.end(second)
        }
        assertTrue(ScreenService.ended)
    }
}
