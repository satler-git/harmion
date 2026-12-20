package org.harmion.folio

import kotlin.coroutines.cancellation.CancellationException

/**
 * [runCatching] that never swallows coroutine cancellation.
 *
 * A cancelled read must keep propagating: turning [CancellationException] into a
 * [Result.failure] lets an abandoned coroutine write its result or error into the
 * state of the screen that replaced it. Only real failures become a failure
 * result, and [CancellationException] is rethrown so structured concurrency and
 * scope teardown keep working.
 */
internal inline fun <T> runCatchingCancellable(block: () -> T): Result<T> =
    try {
        Result.success(block())
    } catch (cancellation: CancellationException) {
        throw cancellation
    } catch (failure: Throwable) {
        Result.failure(failure)
    }
