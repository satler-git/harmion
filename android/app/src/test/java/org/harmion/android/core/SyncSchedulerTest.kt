package org.harmion.android.core

import androidx.work.NetworkType
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SyncSchedulerTest {
    @Test
    fun pauseLowRequiresBatteryNotLow() {
        val constraints = constraintsFor(SyncSettings(battery = BatteryRule.PAUSE_LOW))
        assertTrue(constraints.requiresBatteryNotLow)
        assertFalse(constraints.requiresCharging)
    }

    @Test
    fun chargingOnlyRequiresChargingAndNotTheLowBatteryFlag() {
        val constraints = constraintsFor(SyncSettings(battery = BatteryRule.CHARGING_ONLY))
        assertTrue(constraints.requiresCharging)
        assertFalse(constraints.requiresBatteryNotLow)
    }

    @Test
    fun unrestrictedBatteryAddsNoBatteryConstraint() {
        val constraints = constraintsFor(SyncSettings(battery = BatteryRule.UNRESTRICTED))
        assertFalse(constraints.requiresCharging)
        assertFalse(constraints.requiresBatteryNotLow)
    }

    @Test
    fun wifiOnlyUsesUnmeteredEvenWhenRoamingIsDisallowed() {
        val constraints =
            constraintsFor(
                SyncSettings(network = NetworkRule.WIFI_ONLY, allowRoaming = false),
            )
        assertEquals(NetworkType.UNMETERED, constraints.networkType)
    }

    @Test
    fun unmeteredRuleDoesNotDegradeToNotRoaming() {
        val constraints =
            constraintsFor(
                SyncSettings(network = NetworkRule.UNMETERED, allowRoaming = false),
            )
        assertEquals(NetworkType.UNMETERED, constraints.networkType)
    }

    @Test
    fun anyNetworkKeepsTheRoamingAndConnectedChoices() {
        assertEquals(
            NetworkType.NOT_ROAMING,
            constraintsFor(SyncSettings(network = NetworkRule.ANY, allowRoaming = false)).networkType,
        )
        assertEquals(
            NetworkType.CONNECTED,
            constraintsFor(SyncSettings(network = NetworkRule.ANY, allowRoaming = true)).networkType,
        )
    }

    @Test
    fun builtWorkManagerConstraintsCarryBothBatteryAndNetworkRules() {
        val built =
            constraintsFor(
                SyncSettings(
                    network = NetworkRule.WIFI_ONLY,
                    battery = BatteryRule.PAUSE_LOW,
                    allowRoaming = false,
                ),
            ).toConstraints()
        assertEquals(NetworkType.UNMETERED, built.requiredNetworkType)
        assertTrue(built.requiresBatteryNotLow())
        assertFalse(built.requiresCharging())
    }
}
