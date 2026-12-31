package com.qiphon.autobackup.permissions

import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

// Keep long MediaStore copies off both the backup queue and the path that
// opens files for the peer. A single reader also owns the selection map.
internal object LanIo {
    private fun queue(capacity: Int) = ThreadPoolExecutor(
        1, 1, 30, TimeUnit.SECONDS, ArrayBlockingQueue(capacity)
    ).apply { allowCoreThreadTimeOut(true) }

    private val copies = queue(8)
    private val sources = queue(32)

    fun submit(export: Boolean, work: () -> Unit): Boolean = try {
        (if (export) copies else sources).execute(work)
        true
    } catch (_: RejectedExecutionException) {
        false
    }
}
