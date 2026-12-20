package org.harmion.sdk

import kotlin.coroutines.cancellation.CancellationException

/**
 * [runCatching] that never swallows coroutine cancellation.
 *
 * A cancelled SDK call must keep propagating: turning [CancellationException]
 * into a [Result.failure] lets an abandoned coroutine report a timeout or write
 * a stale result (AA-6).
 */
internal inline fun <T> runCatchingCancellable(block: () -> T): Result<T> =
    try {
        Result.success(block())
    } catch (cancellation: CancellationException) {
        throw cancellation
    } catch (failure: Throwable) {
        Result.failure(failure)
    }
