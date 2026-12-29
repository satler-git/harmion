package org.harmion.android.core

/** What the app should do when the default network becomes available again. */
internal enum class NetworkReturnAction {
    NONE,
    REQUEST_RUNNING_SYNC,
    ENQUEUE_IMMEDIATE,
}

/**
 * App-side trigger policy for network return. The runtime gate is authoritative,
 * but the user's "network return" switch decides whether a trigger is sent at
 * all, whether the runtime is already running or only a worker would start it.
 */
internal fun networkReturnAction(
    settings: SyncSettings,
    permitted: Boolean,
    running: Boolean,
): NetworkReturnAction {
    if (!settings.onNetworkReturn || !permitted) return NetworkReturnAction.NONE
    return if (running) NetworkReturnAction.REQUEST_RUNNING_SYNC else NetworkReturnAction.ENQUEUE_IMMEDIATE
}

/** Whether an SDK app's sync request (the app-connect trigger) may be honored. */
internal fun appConnectAllowed(settings: SyncSettings): Boolean = settings.onAppConnect
