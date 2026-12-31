package com.qiphon.autobackup.permissions

import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Only touched by the screen encoding thread. At most 256 ms can be buffered. */
internal class CastPcm {
    companion object {
        const val RATE = 16_000
        const val CAPACITY = 4096
        const val FRAME_LIMIT = 1_125_000
        private const val HEADER = 12 // APP15 marker, length, ABA1, sample position
        const val IMAGE_LIMIT = FRAME_LIMIT - HEADER - 2 * CAPACITY
    }

    private val samples = ShortArray(CAPACITY)
    private var buffered = 0
    private var end = 0L
    private var sent = 0L

    fun append(input: ShortArray, count: Int) {
        require(count in 0..input.size)
        val added = minOf(count, CAPACITY)
        val retained = minOf(buffered, CAPACITY - added)
        if (retained < buffered) samples.copyInto(samples, 0, buffered - retained, buffered)
        input.copyInto(samples, retained, count - added, count)
        buffered = retained + added
        end += count
    }

    /** Repeat a bounded tail for readers that skip video frames. The end
     * position lets them schedule each sample only once. */
    fun take(jpeg: ByteArray): ByteArray? {
        if (end == sent || buffered == 0 || jpeg.size < 3 || jpeg[0] != 0xff.toByte() || jpeg[1] != 0xd8.toByte()) return null
        val n = minOf(buffered, (FRAME_LIMIT - jpeg.size - HEADER) / 2)
        if (n <= 0) return null
        val start = buffered - n
        val fresh = minOf(n.toLong(), end - sent).toInt()
        sent = end
        // AudioRecord also delivers silence for restricted content and idle sources.
        if ((buffered - fresh until buffered).all { samples[it] == 0.toShort() }) return null
        val output = ByteBuffer.allocate(jpeg.size + HEADER + n * 2)
        output.put(jpeg, 0, 2)
        output.putShort(0xffef.toShort())
        output.putShort((10 + n * 2).toShort())
        output.putInt(0x41424131) // ABA1
        output.putInt(end.toInt())
        output.order(ByteOrder.LITTLE_ENDIAN)
        for (index in start until start + n) output.putShort(samples[index])
        output.put(jpeg, 2, jpeg.size - 2)
        return output.array()
    }
}
