package org.harmion.android.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SyncTriggersTest {
    @Test
    fun networkReturnDisabledDoesNotTriggerEvenWhileTheRuntimeIsRunning() {
        val settings = SyncSettings(onNetworkReturn = false)
        assertEquals(
            NetworkReturnAction.NONE,
            networkReturnAction(settings, permitted = true, running = true),
        )
        assertEquals(
            NetworkReturnAction.NONE,
            networkReturnAction(settings, permitted = true, running = false),
        )
    }

    @Test
    fun networkReturnEnabledNudgesARunningRuntimeOrEnqueuesWhenStopped() {
        val settings = SyncSettings(onNetworkReturn = true)
        assertEquals(
            NetworkReturnAction.REQUEST_RUNNING_SYNC,
            networkReturnAction(settings, permitted = true, running = true),
        )
        assertEquals(
            NetworkReturnAction.ENQUEUE_IMMEDIATE,
            networkReturnAction(settings, permitted = true, running = false),
        )
    }

    @Test
    fun aBlockedPolicySuppressesTheNetworkReturnTrigger() {
        assertEquals(
            NetworkReturnAction.NONE,
            networkReturnAction(
                SyncSettings(onNetworkReturn = true),
                permitted = false,
                running = true,
            ),
        )
    }

    @Test
    fun appConnectSettingGatesTheSdkSyncRequest() {
        assertFalse(appConnectAllowed(SyncSettings(onAppConnect = false)))
        assertTrue(appConnectAllowed(SyncSettings(onAppConnect = true)))
    }
}
